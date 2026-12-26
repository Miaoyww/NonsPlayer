//! 识别结果 → 各已启用搜索适配器的并行元数据匹配。
//!
//! 宿主只下发元数据与查询词，不直接依赖任何平台客户端或响应结构。

use std::sync::Arc;

use crate::music::{
    adapter::{Capability, PageRequest},
    business::{BusinessRequest, BusinessResponse},
    identity::{EntityKind, EntityRef, MusicTrack, SourceId},
    manager::AdapterManager,
};

use super::types::{RecognitionGroup, RecognizedMetadata};

const SEARCH_LIMIT: u16 = 10;
const MAX_TRACKS_PER_SOURCE: usize = 4;

/// 文本归一化：去括号内容，保留字母数字与 CJK 字符并转小写。
fn norm_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut paren = 0usize;
    for ch in value.chars() {
        match ch {
            '(' | '（' | '[' | '【' => paren += 1,
            ')' | '）' | ']' | '】' => paren = paren.saturating_sub(1),
            _ if paren > 0 => {}
            _ if ch.is_alphanumeric() || ('\u{4E00}'..='\u{9FFF}').contains(&ch) => {
                for lower in ch.to_lowercase() {
                    out.push(lower);
                }
            }
            _ => {}
        }
    }
    out
}

/// 候选与识别元数据的匹配分，原版优先、DJ/翻唱/伴奏降权。
fn match_score(
    target_title: &str,
    target_artist: &str,
    candidate_title: &str,
    candidate_artist: &str,
) -> i32 {
    let lower_candidate = candidate_title.to_lowercase();
    let lower_target = target_title.to_lowercase();
    let title = norm_text(target_title);
    let artist = norm_text(target_artist);
    let candidate_title = norm_text(candidate_title);
    let candidate_artist = norm_text(candidate_artist);
    let mut score = 0i32;

    if !title.is_empty() && !candidate_title.is_empty() {
        if candidate_title == title {
            score += 100;
        } else if candidate_title.contains(&title) || title.contains(&candidate_title) {
            score += 60;
        }
    }
    if !artist.is_empty() && !candidate_artist.is_empty() {
        if candidate_artist == artist {
            score += 80;
        } else if candidate_artist.contains(&artist) || artist.contains(&candidate_artist) {
            score += 50;
        } else {
            for token in target_artist
                .split(['/', ',', '&', '、', '·', ' '])
                .map(norm_text)
                .filter(|token| token.chars().count() >= 2)
            {
                if candidate_artist.contains(&token) {
                    score += 25;
                    break;
                }
            }
        }
    }

    for noisy in ["dj", "伴奏", "翻唱", "cover", "karaoke", "纯音乐", "remix"] {
        if lower_candidate.contains(noisy) && !lower_target.contains(noisy) {
            score -= 35;
        }
    }
    score
}

/// 候选准入校验：标题必须相等或互相包含；双方歌手都存在时至少命中一个歌手 token。
fn is_same_recording(
    target_title: &str,
    target_artist: &str,
    candidate_title: &str,
    candidate_artist: &str,
) -> bool {
    let title = norm_text(target_title);
    let candidate_title = norm_text(candidate_title);
    if title.is_empty() || candidate_title.is_empty() {
        return false;
    }
    let shorter = title.chars().count().min(candidate_title.chars().count());
    let title_matches = title == candidate_title
        || (shorter >= 2 && (candidate_title.contains(&title) || title.contains(&candidate_title)));
    if !title_matches {
        return false;
    }

    let artist = norm_text(target_artist);
    let candidate_artist = norm_text(candidate_artist);
    if artist.is_empty() || candidate_artist.is_empty() {
        return true;
    }
    if candidate_artist == artist
        || candidate_artist.contains(&artist)
        || artist.contains(&candidate_artist)
    {
        return true;
    }
    target_artist
        .split(['/', ',', '&', '、', '·', ' '])
        .map(norm_text)
        .filter(|token| token.chars().count() >= 2)
        .any(|token| candidate_artist.contains(&token))
}

fn build_query(meta: &RecognizedMetadata) -> String {
    let clean_title = meta
        .title
        .split(['(', '（'])
        .next()
        .unwrap_or(&meta.title)
        .trim();
    let primary_artist = meta
        .artist
        .split(['&', ',', '，', '/'])
        .next()
        .unwrap_or(&meta.artist)
        .trim();
    if primary_artist.is_empty() {
        clean_title.to_string()
    } else {
        format!("{clean_title} {primary_artist}")
    }
}

pub(crate) async fn match_sources(
    adapters: Arc<AdapterManager>,
    meta: &RecognizedMetadata,
    direct: Option<&EntityRef>,
) -> Vec<RecognitionGroup> {
    let direct_track = match direct {
        Some(reference) => match adapters.read_track(reference).await {
            Ok(track) => Some(track),
            Err(error) => {
                crate::infrastructure::diagnostics::warn("recognition.match.direct", error);
                None
            }
        },
        None => None,
    };

    let statuses = match adapters.statuses() {
        Ok(statuses) => statuses,
        Err(error) => {
            crate::infrastructure::diagnostics::warn("recognition.match.statuses", error);
            return Vec::new();
        }
    };
    let sources: Vec<(SourceId, String)> = statuses
        .into_iter()
        .filter(|status| {
            status.enabled
                && status.load_error.is_none()
                && !status.account_expired
                && status.descriptor.capabilities.contains(&Capability::Search)
        })
        .map(|status| (status.descriptor.source, status.descriptor.display_name))
        .collect();

    let query = build_query(meta);
    let title = meta.title.clone();
    let artist = meta.artist.clone();
    let tasks = sources.into_iter().map(|(source, display_name)| {
        let adapters = adapters.clone();
        let query = query.clone();
        let title = title.clone();
        let artist = artist.clone();
        async move {
            let request = BusinessRequest::Search {
                keyword: query,
                kind: EntityKind::Track,
                page: PageRequest {
                    cursor: None,
                    limit: SEARCH_LIMIT,
                },
            };
            let mut tracks: Vec<MusicTrack> = match adapters.business(&source, &request).await {
                Ok(BusinessResponse::Tracks(page)) => page.page.items,
                Ok(_) => Vec::new(),
                Err(error) => {
                    crate::infrastructure::diagnostics::warn(
                        "recognition.match.search",
                        format!("source={} error={error}", source.as_str()),
                    );
                    Vec::new()
                }
            };
            tracks.retain(|track| is_same_recording(&title, &artist, &track.title, &track.artist));
            tracks.sort_by_key(|track| -match_score(&title, &artist, &track.title, &track.artist));
            tracks.truncate(MAX_TRACKS_PER_SOURCE);
            (source, display_name, tracks)
        }
    });
    let mut results = futures_util::future::join_all(tasks).await;

    if let Some(track) = direct_track {
        let source = track.reference.source.clone();
        let index = match results.iter().position(|(item, _, _)| *item == source) {
            Some(index) => {
                let (_, _, tracks) = &mut results[index];
                tracks.retain(|candidate| candidate.reference != track.reference);
                tracks.insert(0, track);
                tracks.truncate(MAX_TRACKS_PER_SOURCE);
                index
            }
            None => {
                results.push((source, String::new(), vec![track]));
                results.len() - 1
            }
        };
        if index > 0 {
            let group = results.remove(index);
            results.insert(0, group);
        }
    }

    results
        .into_iter()
        .filter(|(_, _, tracks)| !tracks.is_empty())
        .map(|(source, display_name, tracks)| RecognitionGroup {
            source: source.as_str().to_owned(),
            display_name: if display_name.is_empty() {
                source.as_str().to_owned()
            } else {
                display_name
            },
            tracks,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::music::account::SessionContext;
    use crate::music::adapter::{AdapterFuture, MusicAdapter, RequestContext, SourceDescriptor};
    use crate::music::identity::OpaqueId;
    use crate::music::resource::{PlaybackResource, ResolveRequest};
    use crate::music::{ErrorCode, CONTRACT_VERSION};
    use std::sync::atomic::{AtomicU64, Ordering};

    struct RejectingAdapter {
        descriptor: SourceDescriptor,
        calls: Arc<AtomicU64>,
    }
    impl MusicAdapter for RejectingAdapter {
        fn descriptor(&self) -> &SourceDescriptor {
            &self.descriptor
        }
        fn business<'a>(
            &'a self,
            _: &'a BusinessRequest,
            _: &'a RequestContext,
        ) -> AdapterFuture<'a, BusinessResponse> {
            Box::pin(async move {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Err(ErrorCode::Unauthenticated.into())
            })
        }
        fn read_track<'a>(
            &'a self,
            _: &'a EntityRef,
            _: &'a RequestContext,
        ) -> AdapterFuture<'a, MusicTrack> {
            Box::pin(async { Err(ErrorCode::Unsupported.into()) })
        }
        fn resolve_playback<'a>(
            &'a self,
            _: &'a ResolveRequest,
            _: &'a RequestContext,
        ) -> AdapterFuture<'a, PlaybackResource> {
            Box::pin(async { Err(ErrorCode::Unsupported.into()) })
        }
    }

    #[test]
    fn match_score_prefers_original_over_dj() {
        let original = match_score("七里香", "周杰伦", "七里香", "周杰伦");
        let dj = match_score("七里香", "周杰伦", "七里香 (DJ版)", "某主播");
        assert!(original > dj + 80, "original={original}, dj={dj}");
    }

    #[test]
    fn build_query_strips_brackets_and_secondary_artists() {
        let meta = RecognizedMetadata {
            title: "晴天 (Live)".into(),
            artist: "周杰伦 / 某合唱".into(),
            album: String::new(),
            cover: None,
        };
        assert_eq!(build_query(&meta), "晴天 周杰伦");
    }

    #[test]
    fn is_same_recording_requires_title_and_artist_evidence() {
        assert!(is_same_recording("Snowman", "Sia", "Snowman", "Sia"));
        assert!(is_same_recording("晴天 (Live)", "周杰伦", "晴天", "周杰伦"));
        assert!(is_same_recording(
            "千里之外",
            "周杰伦 / 费玉清",
            "千里之外",
            "周杰伦"
        ));
        assert!(is_same_recording("晴天", "周杰伦", "晴天", ""));
        assert!(!is_same_recording("Snowman", "Sia", "Snowman", "某主播"));
        assert!(!is_same_recording(
            "Snowman",
            "Sia",
            "Snowman (Live)",
            "某主播"
        ));
        assert!(!is_same_recording("雪", "Sia", "雪人", "Sia"));
    }

    #[tokio::test]
    async fn expired_account_sources_are_skipped() {
        let manager = Arc::new(AdapterManager::default());
        let source = SourceId::try_from("jellyfin-emby".to_owned()).unwrap();
        let calls = Arc::new(AtomicU64::new(0));
        let session_source = source.clone();
        manager
            .register(
                Arc::new(RejectingAdapter {
                    descriptor: SourceDescriptor {
                        source: source.clone(),
                        display_name: "Jellyfin".into(),
                        description: None,
                        platforms: Default::default(),
                        contract_version: CONTRACT_VERSION,
                        login_methods: Vec::new(),
                        share_link_templates: Default::default(),
                        capabilities: [Capability::Search].into_iter().collect(),
                    },
                    calls: calls.clone(),
                }),
                Arc::new(move || SessionContext {
                    source: session_source.clone(),
                    account: Some(OpaqueId::try_from("user".to_owned()).unwrap()),
                    generation: 0,
                }),
            )
            .unwrap();
        let meta = RecognizedMetadata {
            title: "晴天".into(),
            artist: "周杰伦".into(),
            album: String::new(),
            cover: None,
        };
        assert!(match_sources(manager.clone(), &meta, None).await.is_empty());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(match_sources(manager.clone(), &meta, None).await.is_empty());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
