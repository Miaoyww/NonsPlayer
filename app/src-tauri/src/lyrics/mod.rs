mod amll;
pub(crate) mod commands;
pub(crate) mod correction;
mod identity;
pub(crate) mod local_lyrics;
pub(crate) mod lyric_cache;
pub(crate) mod lyric_matching;
pub(crate) mod media_metadata;
pub(crate) mod netease_lyrics;
pub(crate) mod qq_lyrics;
pub(crate) mod qrc_decrypt;

use crate::{
    infrastructure::{diagnostics, http::Http},
    model::{AppResult, Lyrics, Track, TrackSource, MAX_LYRIC_BYTES},
    music::manager::AdapterManager,
    storage::{now_seconds, Store},
};
use lyric_cache::LyricCache;
use nons_adapter_netease::platform::Netease;
use nons_music_adapter_sdk::identity::EntityKind;
use quick_xml::{events::Event, Reader};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};

const MISS_TTL: i64 = 86400;
const BACKOFF_SECONDS: i64 = 30;
const MAX_BACKOFF_ENTRIES: usize = 2000;
const MAX_XML_DEPTH: usize = 64;

/// Validates the TTML XML envelope (size, no DOCTYPE, root `<tt>`, `<body>`,
/// balanced nesting, and `MAX_XML_DEPTH`) in a single `quick_xml` pass.
pub fn valid_ttml(content: &str) -> bool {
    if content.len() > MAX_LYRIC_BYTES || content.contains("<!DOCTYPE") {
        return false;
    }
    let mut reader = Reader::from_str(content);
    let mut root = false;
    let mut body = false;
    let mut depth = 0usize;
    let mut closed = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                if closed {
                    return false;
                }
                if !root {
                    if e.local_name().as_ref() != b"tt" {
                        return false;
                    }
                    root = true;
                }
                if e.local_name().as_ref() == b"body" {
                    body = true;
                }
                depth += 1;
                if depth > MAX_XML_DEPTH {
                    return false;
                }
            }
            Ok(Event::Empty(e)) => {
                if closed || !root {
                    return false;
                }
                if e.local_name().as_ref() == b"body" {
                    body = true;
                }
            }
            Ok(Event::End(_)) => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
                if depth == 0 {
                    closed = true;
                }
            }
            Ok(Event::DocType(_)) => return false,
            Err(error) => {
                diagnostics::warn("lyrics.validate_ttml", error);
                return false;
            }
            Ok(Event::Eof) => return root && body && closed && depth == 0,
            _ => {}
        }
    }
}

/// Notification delivered when a background SWR refresh produces newer lyrics.
#[derive(Clone, Debug)]
pub struct LyricUpdate {
    pub track: Track,
    pub lyrics: Lyrics,
}

pub type LyricNotifier = Arc<dyn Fn(LyricUpdate) + Send + Sync>;

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LyricSources {
    #[serde(default)]
    pub local_source: LocalLyricSource,
    pub amll: bool,
    pub qq: bool,
    #[serde(default = "default_true")]
    pub adapters: bool,
    #[serde(default)]
    pub disabled_adapters: Vec<String>,
}

impl LyricSources {
    pub fn adapter_enabled(&self, source: &str) -> bool {
        self.adapters && !self.disabled_adapters.iter().any(|item| item == source)
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum LocalLyricSource {
    #[default]
    Online,
    Local,
}

impl Default for LyricSources {
    fn default() -> Self {
        Self {
            local_source: LocalLyricSource::Online,
            amll: true,
            qq: true,
            adapters: true,
            disabled_adapters: Vec::new(),
        }
    }
}

/// Lightweight metadata & identifier fingerprint used for staleness checks and
/// cache keys instead of serializing full `Track` structs (which include cover URLs).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct TrackFingerprint {
    key: String,
    title: String,
    aliases: Vec<String>,
    artist: String,
    album: String,
    duration_ms: u64,
    source: TrackSourceFingerprint,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum TrackSourceFingerprint {
    Local {
        path: String,
        netease_id: Option<u64>,
        cue: Option<(u64, u64)>,
    },
    Online {
        source: String,
        kind: EntityKind,
        id: String,
        lyric_identifiers: Vec<(String, String)>,
        associations: Vec<(String, EntityKind, String)>,
    },
}

impl TrackFingerprint {
    pub(crate) fn of(track: &Track) -> Self {
        let source = match &track.source {
            TrackSource::Local {
                path,
                netease_id,
                cue,
            } => TrackSourceFingerprint::Local {
                path: path.clone(),
                netease_id: *netease_id,
                cue: cue.as_ref().map(|cue| (cue.start_ms, cue.end_ms)),
            },
            TrackSource::Online { track: online } => {
                let mut lyric_identifiers: Vec<_> = online
                    .lyric_identifiers
                    .iter()
                    .map(|item| (item.kind.clone(), item.id.as_str().to_owned()))
                    .collect();
                lyric_identifiers.sort();
                let mut associations: Vec<_> = online
                    .associations
                    .iter()
                    .map(|item| {
                        (
                            item.source.as_str().to_owned(),
                            item.kind,
                            item.id.as_str().to_owned(),
                        )
                    })
                    .collect();
                associations.sort();
                TrackSourceFingerprint::Online {
                    source: online.reference.source.as_str().to_owned(),
                    kind: online.reference.kind,
                    id: online.reference.id.as_str().to_owned(),
                    lyric_identifiers,
                    associations,
                }
            }
        };
        Self {
            key: track.key.clone(),
            title: track.title.clone(),
            aliases: track.aliases.clone(),
            artist: track.artist.clone(),
            album: track.album.clone(),
            duration_ms: track.duration_ms,
            source,
        }
    }

    pub(crate) fn matches(&self, track: &Track) -> bool {
        self == &Self::of(track)
    }

    pub(crate) fn hash_into(&self, hasher: &mut Sha256) -> AppResult<()> {
        let encoded = serde_json::to_vec(self).map_err(|error| error.to_string())?;
        hasher.update(encoded);
        Ok(())
    }
}

pub struct LyricService {
    store: Arc<Store>,
    netease: Arc<Netease>,
    adapters: Arc<AdapterManager>,
    http: Arc<Http>,
    refreshing: Mutex<HashSet<String>>,
    retry_after: Mutex<HashMap<String, i64>>,
    qq_rate_limited_until: Mutex<i64>,
    cache: Arc<LyricCache>,
    correction_requests: tokio::sync::Semaphore,
}

enum Lookup {
    Found(Lyrics),
    Missing,
    Failed,
}

const ADAPTER_LYRIC_TIMEOUT: Duration = Duration::from_secs(4);
const TOTAL_LYRIC_BUDGET: Duration = Duration::from_secs(12);

#[derive(Clone, Debug, Default)]
pub struct LyricSkips {
    pub amll: bool,
    pub qq: bool,
    pub qrc: bool,
    pub netease: bool,
    pub adapters: Vec<String>,
}

impl LyricSkips {
    fn skips_adapter(&self, source: &str) -> bool {
        self.adapters.iter().any(|item| item == source)
    }
}

impl LyricService {
    pub fn set_endpoints(&self, platform: Option<String>, endpoints: Vec<String>) -> AppResult<()> {
        let platform = platform.unwrap_or_else(|| "netease".into());
        if identity::directory(&platform).is_none() {
            return Err("该平台尚无 AMLL 歌词索引".into());
        }
        amll::validate_endpoints(&endpoints)?;
        let mut retries = self.retry_after.lock().map_err(|_| "歌词状态不可用")?;
        let mut configured: std::collections::BTreeMap<String, Vec<String>> = self
            .store
            .setting("lyricEndpointsV2")?
            .map(|v| serde_json::from_str(&v).map_err(|e| e.to_string()))
            .transpose()?
            .unwrap_or_default();
        configured.insert(platform, endpoints);
        self.cache.set_lyric_setting(
            "lyricEndpointsV2",
            &serde_json::to_string(&configured).map_err(|e| e.to_string())?,
        )?;
        retries.clear();
        Ok(())
    }

    pub fn sources(&self) -> AppResult<LyricSources> {
        self.store
            .setting("lyricSources")?
            .map(|value| serde_json::from_str(&value).map_err(|e| e.to_string()))
            .unwrap_or_else(|| Ok(LyricSources::default()))
    }

    pub fn set_sources(&self, sources: LyricSources) -> AppResult<()> {
        self.cache
            .set_lyric_sources(&serde_json::to_string(&sources).map_err(|e| e.to_string())?)?;
        self.retry_after
            .lock()
            .inspect_err(|error| {
                diagnostics::warn("lyrics.sources.set.retry_lock", error);
            })
            .map_err(|_| "歌词状态不可用")?
            .clear();
        *self
            .qq_rate_limited_until
            .lock()
            .inspect_err(|error| {
                diagnostics::warn("lyrics.sources.set.qq_retry_lock", error);
            })
            .map_err(|_| "歌词状态不可用")? = 0;
        Ok(())
    }

    pub fn new(
        store: Arc<Store>,
        netease: Arc<Netease>,
        adapters: Arc<AdapterManager>,
        cache: Arc<LyricCache>,
        http: Arc<Http>,
    ) -> AppResult<Self> {
        Ok(Self {
            store,
            netease,
            adapters,
            http,
            refreshing: Mutex::new(HashSet::new()),
            retry_after: Mutex::new(HashMap::new()),
            qq_rate_limited_until: Mutex::new(0),
            cache,
            correction_requests: tokio::sync::Semaphore::new(2),
        })
    }

    pub async fn get(
        self: &Arc<Self>,
        track: Track,
        refresh: bool,
        skips: LyricSkips,
        on_update: Option<LyricNotifier>,
    ) -> AppResult<Option<Lyrics>> {
        let correction = self.correction(&track.key)?;
        if let Some(local) = &correction.local_ttml {
            correction.validate()?;
            let global_gen = self.cache.global_generation();
            let value = self.local_ttml_lyrics(local).await?;
            if self.cache.global_generation() != global_gen
                || self.correction(&track.key)?.local_ttml.as_ref() != Some(local)
            {
                return Ok(None);
            }
            return Ok(Some(value));
        }
        if let Some(candidate) = correction.candidate {
            let global_gen = self.cache.global_generation();
            let value = self
                .candidate_lyrics(&candidate, skips.qrc, refresh)
                .await?;
            if self.cache.global_generation() != global_gen
                || self.correction(&track.key)?.candidate.as_ref() != Some(&candidate)
            {
                return Ok(None);
            }
            return Ok(value);
        }
        if let Some(ref adapter_source) = correction.adapter {
            correction.validate()?;
            let separators = if matches!(track.source, TrackSource::Local { .. }) {
                crate::local_library::preferences(&self.store)?.artist_separators
            } else {
                vec![" / ".into()]
            };
            let subject = self.subject(&track, &separators).await;
            let global_gen = self.cache.global_generation();
            let local_gen = self.cache.generation();
            let Some(adapter_gen) = self.adapters.lyric_adapter_generation(adapter_source) else {
                return Ok(None);
            };
            let digest = Self::track_digest(&track, &separators, &subject)?;
            let cache_key = Self::adapter_cache_key(adapter_source, adapter_gen, &digest);
            if refresh {
                self.cache.refresh_lyrics(&[cache_key.as_str()])?;
                let mut retries = self
                    .retry_after
                    .lock()
                    .inspect_err(|error| {
                        diagnostics::warn("lyrics.refresh.retry_lock", error);
                    })
                    .map_err(|_| "歌词状态不可用")?;
                retries.remove(&cache_key);
            }
            let value = self
                .get_adapter_lyrics(
                    adapter_source,
                    &cache_key,
                    &track,
                    &subject,
                    local_gen,
                    global_gen,
                    ADAPTER_LYRIC_TIMEOUT,
                    on_update,
                )
                .await?;
            if self.cache.global_generation() != global_gen
                || self
                    .cache
                    .keys_refreshed_since(&[cache_key.as_str()], local_gen)
                || self.correction(&track.key)?.adapter.as_deref() != Some(adapter_source.as_str())
            {
                return Ok(None);
            }
            return Ok(value);
        }
        let separators = if matches!(track.source, TrackSource::Local { .. }) {
            crate::local_library::preferences(&self.store)?.artist_separators
        } else {
            vec![" / ".into()]
        };
        let requested = TrackFingerprint::of(&track);
        let key = track.key.clone();
        let value = self
            .get_online(
                track,
                refresh,
                skips,
                separators,
                correction.source,
                on_update,
            )
            .await?;
        let current = self.store.track(&key).ok();
        if current
            .as_ref()
            .is_none_or(|current| !requested.matches(current))
        {
            return Ok(None);
        }
        Ok(value)
    }

    async fn get_online(
        self: &Arc<Self>,
        track: Track,
        refresh: bool,
        skips: LyricSkips,
        separators: Vec<String>,
        selected_source: Option<correction::Source>,
        on_update: Option<LyricNotifier>,
    ) -> AppResult<Option<Lyrics>> {
        let started = std::time::Instant::now();
        let identity = identity::Identity::of(&track);
        let mut netease_ids: Vec<u64> = identity
            .as_ref()
            .filter(|v| v.platform == "netease")
            .map(|v| {
                v.identifiers
                    .iter()
                    .filter(|v| v.kind == "song-id")
                    .filter_map(|v| v.id.as_str().parse().ok())
                    .collect()
            })
            .unwrap_or_default();
        if netease_ids.is_empty() {
            netease_ids.extend(track.netease_id());
        }
        netease_ids.sort_unstable();
        netease_ids.dedup();
        let id = netease_ids.first().copied();
        let amll_request = identity
            .map(|identity| amll::Request::new(identity, &self.store))
            .transpose()?
            .flatten();
        let mut sources = self.sources()?;
        let mut skips = skips;
        if let Some(source) = selected_source {
            source.select(&mut sources, &mut skips);
        }
        let subject = self.subject(&track, &separators).await;
        let amll_key = amll_request
            .as_ref()
            .map(amll::Request::key)
            .transpose()?
            .unwrap_or_else(|| "amll:unavailable".into());
        let ncm_key = if matches!(track.source, TrackSource::Local { .. }) {
            format!("netease:{}", id.unwrap_or(0))
        } else {
            format!(
                "netease:exact-v2:{}",
                serde_json::to_string(&netease_ids).map_err(|e| e.to_string())?
            )
        };
        // Metadata belongs in the key: local bindings and corrected tags can change matching.
        let digest = Self::track_digest(&track, &separators, &subject)?;
        let mode = if qq_lyrics::has_exact_identity(&track) {
            "exact-v4"
        } else {
            "search-v4"
        };
        let qrc_key = format!("qq:qrc-{mode}:{digest}");
        let lrc_key = format!("qq:lrc-{mode}:{digest}");
        let search_key = format!("netease:search-v1:{digest}");
        let qq_key = if skips.qrc { &lrc_key } else { &qrc_key };
        let track_platform = match &track.source {
            TrackSource::Online { track } => Some(track.reference.source.as_str()),
            TrackSource::Local { .. } => None,
        };
        let adapter_candidates = if selected_source.is_none() && sources.adapters {
            self.adapters.lyric_adapters(track_platform)
        } else {
            Vec::new()
        };
        let mut track_keys = vec![
            amll_key.clone(),
            ncm_key.clone(),
            qrc_key.clone(),
            lrc_key.clone(),
            search_key.clone(),
        ];
        for candidate in &adapter_candidates {
            track_keys.push(Self::adapter_cache_key(
                candidate.source.as_str(),
                candidate.generation,
                &digest,
            ));
        }
        let track_key_refs: Vec<&str> = track_keys.iter().map(String::as_str).collect();
        let global_gen = self.cache.global_generation();
        if refresh {
            self.cache.refresh_lyrics(&track_key_refs)?;
            let mut retries = self
                .retry_after
                .lock()
                .inspect_err(|error| {
                    diagnostics::warn("lyrics.refresh.retry_lock", error);
                })
                .map_err(|_| "歌词状态不可用")?;
            for key in &track_key_refs {
                retries.remove(*key);
            }
        }
        let local_gen = self.cache.generation();

        if let Some(request) = amll_request.filter(|_| sources.amll && !skips.amll) {
            let req = request.clone();
            if let Some(value) = self
                .get_cached_or_fetch(
                    &amll_key,
                    &track,
                    local_gen,
                    global_gen,
                    true,
                    on_update.clone(),
                    "lyrics.amll",
                    move |service| {
                        let req = req.clone();
                        async move { service.update_amll(&req).await }
                    },
                )
                .await
                .unwrap_or_else(|error| {
                    diagnostics::warn("lyrics.amll.lookup", error);
                    None
                })
            {
                return Ok(Some(value));
            }
        }

        let preferred = if sources.qq && !skips.qq {
            let qq_track = track.clone();
            let qq_subject = subject.clone();
            let qq_cache_key = qq_key.to_owned();
            let qq_separators = separators.clone();
            let skip_qrc = skips.qrc;
            self.get_cached_or_fetch(
                qq_key,
                &track,
                local_gen,
                global_gen,
                false,
                on_update.clone(),
                "lyrics.qq",
                move |service| {
                    let qq_track = qq_track.clone();
                    let qq_subject = qq_subject.clone();
                    let qq_cache_key = qq_cache_key.clone();
                    let qq_separators = qq_separators.clone();
                    async move {
                        service
                            .update_qq(
                                &qq_track,
                                &qq_subject,
                                &qq_cache_key,
                                skip_qrc,
                                &qq_separators,
                            )
                            .await
                    }
                },
            )
            .await
            .inspect_err(|error| {
                diagnostics::warn("lyrics.qq.lookup", error);
            })
            .ok()
            .flatten()
        } else {
            None
        };

        if preferred.as_ref().is_some_and(|value| {
            value.match_score.unwrap_or(0) >= lyric_matching::PREFERRED_MINIMUM_SCORE
        }) {
            return self.guard_delivery(preferred, &track_key_refs, local_gen, global_gen);
        }

        // Own track adapter runs after QQ (>=80 short-circuits above) and before Netease fallback.
        let mut own_adapter_attempted: Option<String> = None;
        if let Some(own_platform) = track_platform {
            if selected_source.is_none()
                && sources.adapter_enabled(own_platform)
                && !skips.skips_adapter(own_platform)
            {
                if let Some(candidate) = adapter_candidates
                    .iter()
                    .find(|item| item.source.as_str() == own_platform)
                {
                    own_adapter_attempted = Some(own_platform.to_owned());
                    let budget = TOTAL_LYRIC_BUDGET
                        .saturating_sub(started.elapsed())
                        .min(ADAPTER_LYRIC_TIMEOUT);
                    if !budget.is_zero() {
                        let adapter_key =
                            Self::adapter_cache_key(own_platform, candidate.generation, &digest);
                        if let Some(value) = self
                            .get_adapter_lyrics(
                                own_platform,
                                &adapter_key,
                                &track,
                                &subject,
                                local_gen,
                                global_gen,
                                budget,
                                on_update.clone(),
                            )
                            .await
                            .unwrap_or_else(|error| {
                                diagnostics::warn("lyrics.adapter.own.lookup", error);
                                None
                            })
                        {
                            return self.guard_delivery(
                                Some(value),
                                &track_key_refs,
                                local_gen,
                                global_gen,
                            );
                        }
                    }
                }
            }
        }

        let selected = if skips.netease {
            preferred
        } else {
            let fallback = if id.is_some() {
                if !refresh {
                    if let Some(cached) = self.cache.get(&ncm_key)? {
                        if cached.fresh {
                            return self.guard_delivery(
                                cached.value.or(preferred),
                                &track_key_refs,
                                local_gen,
                                global_gen,
                            );
                        }
                    }
                }
                let budget = TOTAL_LYRIC_BUDGET
                    .saturating_sub(started.elapsed())
                    .min(Duration::from_secs(6));
                let fetch = async {
                    let mut failed = false;
                    for id in &netease_ids {
                        match self.netease.lyrics(*id).await {
                            Ok(Some(value)) => return Ok(Some(value)),
                            Ok(None) => {}
                            Err(error) => {
                                diagnostics::warn("lyrics.netease.fetch", error);
                                failed = true;
                            }
                        }
                    }
                    if failed {
                        Err("网易云精准歌词查询失败".to_string())
                    } else {
                        Ok(None)
                    }
                };
                match tokio::time::timeout(budget, fetch).await {
                    Ok(Ok(value)) => {
                        let outcome = match value {
                            Some(lyrics) => Lookup::Found(lyrics),
                            None => Lookup::Missing,
                        };
                        self.finish_fetch(
                            &ncm_key,
                            local_gen,
                            global_gen,
                            outcome,
                            "lyrics.netease",
                        )?
                    }
                    Ok(Err(error)) => {
                        diagnostics::warn("lyrics.netease.fetch", error);
                        None
                    }
                    Err(error) => {
                        diagnostics::warn("lyrics.netease.timeout", error);
                        None
                    }
                }
            } else {
                let budget = TOTAL_LYRIC_BUDGET
                    .saturating_sub(started.elapsed())
                    .min(Duration::from_secs(6));
                let ncm_track = track.clone();
                let ncm_subject = subject.clone();
                let ncm_search_key = search_key.clone();
                let ncm_separators = separators.clone();
                tokio::time::timeout(
                    budget,
                    self.get_cached_or_fetch(
                        &search_key,
                        &track,
                        local_gen,
                        global_gen,
                        false,
                        on_update.clone(),
                        "lyrics.netease.search",
                        move |service| {
                            let ncm_track = ncm_track.clone();
                            let ncm_subject = ncm_subject.clone();
                            let ncm_search_key = ncm_search_key.clone();
                            let ncm_separators = ncm_separators.clone();
                            async move {
                                service
                                    .update_searched_netease(
                                        &ncm_track,
                                        &ncm_subject,
                                        &ncm_search_key,
                                        &ncm_separators,
                                    )
                                    .await
                            }
                        },
                    ),
                )
                .await
                .inspect_err(|error| {
                    diagnostics::warn("lyrics.netease.search.timeout", error);
                })
                .ok()
                .and_then(|result| {
                    result
                        .inspect_err(|error| diagnostics::warn("lyrics.netease.search", error))
                        .ok()
                })
                .flatten()
            };

            // Known playback/bound ID overrides scores; otherwise compare scores with QQ winning ties.
            if id.is_some() {
                fallback.or(preferred)
            } else {
                lyric_matching::select(preferred, fallback)
            }
        };

        if selected.is_some() {
            return self.guard_delivery(selected, &track_key_refs, local_gen, global_gen);
        }

        // Cross-platform lyric adapters act as the final fallback in lexicographical source order.
        if selected_source.is_none() && sources.adapters {
            for candidate in &adapter_candidates {
                let source = candidate.source.as_str();
                if own_adapter_attempted.as_deref() == Some(source)
                    || !sources.adapter_enabled(source)
                    || skips.skips_adapter(source)
                {
                    continue;
                }
                let budget = TOTAL_LYRIC_BUDGET
                    .saturating_sub(started.elapsed())
                    .min(ADAPTER_LYRIC_TIMEOUT);
                if budget.is_zero() {
                    break;
                }
                let adapter_key = Self::adapter_cache_key(source, candidate.generation, &digest);
                if let Some(value) = self
                    .get_adapter_lyrics(
                        source,
                        &adapter_key,
                        &track,
                        &subject,
                        local_gen,
                        global_gen,
                        budget,
                        on_update.clone(),
                    )
                    .await
                    .unwrap_or_else(|error| {
                        diagnostics::warn("lyrics.adapter.cross.lookup", error);
                        None
                    })
                {
                    return self.guard_delivery(
                        Some(value),
                        &track_key_refs,
                        local_gen,
                        global_gen,
                    );
                }
            }
        }

        self.guard_delivery(None, &track_key_refs, local_gen, global_gen)
    }

    fn guard_delivery(
        &self,
        value: Option<Lyrics>,
        track_keys: &[&str],
        local_gen: u64,
        global_gen: u64,
    ) -> AppResult<Option<Lyrics>> {
        if self.cache.global_generation() != global_gen
            || self.cache.keys_refreshed_since(track_keys, local_gen)
        {
            return Ok(None);
        }
        Ok(value)
    }

    async fn subject(&self, track: &Track, separators: &[String]) -> lyric_matching::Subject {
        let fallback = lyric_matching::Subject::from_track(track, separators);
        let TrackSource::Online { track: online } = &track.source else {
            return fallback;
        };
        let source = online.reference.source.as_str();
        if !self.adapters.supports(
            source,
            nons_music_adapter_sdk::adapter::Capability::LyricMatch,
        ) {
            return fallback;
        }
        match tokio::time::timeout(
            Duration::from_millis(2500),
            self.adapters.lyric_match(source, online),
        )
        .await
        {
            Ok(Ok(value)) => lyric_matching::Subject::from_match(track, &value, separators),
            Ok(Err(error)) => {
                diagnostics::warn("lyrics.match_subject", error);
                fallback
            }
            Err(error) => {
                diagnostics::warn("lyrics.match_subject.timeout", error);
                fallback
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn get_cached_or_fetch<F, Fut>(
        self: &Arc<Self>,
        key: &str,
        track: &Track,
        local_gen: u64,
        global_gen: u64,
        ignore_cache_read_error: bool,
        on_update: Option<LyricNotifier>,
        op: &'static str,
        fetch: F,
    ) -> AppResult<Option<Lyrics>>
    where
        F: FnOnce(Arc<Self>) -> Fut + Send + 'static,
        Fut: Future<Output = AppResult<Option<Lyrics>>> + Send + 'static,
    {
        let cached = match self.cache.get(key) {
            Ok(value) => value,
            Err(error) if ignore_cache_read_error => {
                diagnostics::warn(&format!("{op}.cache_read"), error);
                None
            }
            Err(error) => return Err(error),
        };
        if let Some(cached) = cached {
            if cached.fresh {
                return Ok(cached.value);
            }
            if let Some(value) = cached.value {
                self.spawn_swr_refresh(key, track, local_gen, global_gen, on_update, op, fetch)?;
                return Ok(Some(value));
            }
        }
        fetch(Arc::clone(self)).await
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_swr_refresh<F, Fut>(
        self: &Arc<Self>,
        cache_key: &str,
        track: &Track,
        local_gen: u64,
        global_gen: u64,
        on_update: Option<LyricNotifier>,
        op: &'static str,
        fetch: F,
    ) -> AppResult<()>
    where
        F: FnOnce(Arc<Self>) -> Fut + Send + 'static,
        Fut: Future<Output = AppResult<Option<Lyrics>>> + Send + 'static,
    {
        let inserted = self
            .refreshing
            .lock()
            .inspect_err(|error| {
                diagnostics::warn(&format!("{op}.refresh.pending_lock"), error);
            })
            .map_err(|_| "歌词状态不可用")?
            .insert(cache_key.to_owned());
        if !inserted {
            return Ok(());
        }
        let this = Arc::clone(self);
        let refreshed_track = track.clone();
        let key = cache_key.to_owned();
        tauri::async_runtime::spawn(async move {
            if let Ok(Some(lyrics)) = fetch(Arc::clone(&this)).await.inspect_err(|error| {
                diagnostics::warn(&format!("{op}.refresh.fetch"), error);
            }) {
                this.emit_update(
                    &refreshed_track,
                    &key,
                    local_gen,
                    global_gen,
                    lyrics,
                    on_update.as_deref(),
                );
            }
            if let Ok(mut pending) = this.refreshing.lock().inspect_err(|error| {
                diagnostics::warn(&format!("{op}.refresh.complete_lock"), error);
            }) {
                pending.remove(&key);
            }
        });
        Ok(())
    }

    fn is_in_backoff(&self, key: &str, op: &str) -> AppResult<bool> {
        let now = now_seconds();
        Ok(self
            .retry_after
            .lock()
            .inspect_err(|error| {
                diagnostics::warn(&format!("{op}.retry_lock"), error);
            })
            .map_err(|_| "歌词状态不可用")?
            .get(key)
            .is_some_and(|until| *until > now))
    }

    fn record_backoff(&self, key: &str, global_gen: u64, op: &str) -> AppResult<()> {
        let now = now_seconds();
        let mut retries = self
            .retry_after
            .lock()
            .inspect_err(|error| {
                diagnostics::warn(&format!("{op}.backoff_lock"), error);
            })
            .map_err(|_| "歌词状态不可用")?;
        retries.retain(|_, until| *until > now);
        if global_gen == self.cache.global_generation() && retries.len() < MAX_BACKOFF_ENTRIES {
            retries.insert(key.to_owned(), now + BACKOFF_SECONDS);
        }
        Ok(())
    }

    fn finish_fetch(
        &self,
        key: &str,
        local_gen: u64,
        global_gen: u64,
        outcome: Lookup,
        op: &str,
    ) -> AppResult<Option<Lyrics>> {
        match outcome {
            Lookup::Found(lyrics) => {
                let _ = self
                    .cache
                    .cache_result_checked(key, Some(&lyrics), None, local_gen, global_gen)
                    .inspect_err(|error| {
                        diagnostics::warn(&format!("{op}.cache.store"), error);
                    });
                if self.cache.is_key_stale(key, local_gen, global_gen) {
                    return Ok(None);
                }
                Ok(Some(lyrics))
            }
            Lookup::Missing => {
                let _ = self
                    .cache
                    .cache_result_checked(key, None, Some(MISS_TTL), local_gen, global_gen)
                    .inspect_err(|error| {
                        diagnostics::warn(&format!("{op}.cache.store_absence"), error);
                    });
                Ok(None)
            }
            Lookup::Failed => {
                self.record_backoff(key, global_gen, op)?;
                Ok(None)
            }
        }
    }

    async fn update_searched_netease(
        &self,
        track: &Track,
        subject: &lyric_matching::Subject,
        key: &str,
        separators: &[String],
    ) -> AppResult<Option<Lyrics>> {
        let local_gen = self.cache.generation();
        let global_gen = self.cache.global_generation();
        if self.is_in_backoff(key, "lyrics.netease.search")? {
            return Ok(None);
        }
        let outcome = match netease_lyrics::lookup(&self.netease, track, subject, separators).await
        {
            Ok(Some(value)) => Lookup::Found(value),
            Ok(None) => Lookup::Missing,
            Err(error) => {
                diagnostics::warn("lyrics.netease.search.fetch", error);
                Lookup::Failed
            }
        };
        self.finish_fetch(key, local_gen, global_gen, outcome, "lyrics.netease.search")
    }

    async fn update_qq(
        &self,
        track: &Track,
        subject: &lyric_matching::Subject,
        key: &str,
        skip_qrc: bool,
        separators: &[String],
    ) -> AppResult<Option<Lyrics>> {
        let local_gen = self.cache.generation();
        let global_gen = self.cache.global_generation();
        let now = now_seconds();
        if *self
            .qq_rate_limited_until
            .lock()
            .inspect_err(|error| {
                diagnostics::warn("lyrics.qq.rate_limit_lock", error);
            })
            .map_err(|_| "歌词状态不可用")?
            > now
        {
            return Ok(None);
        }
        if self.is_in_backoff(key, "lyrics.qq")? {
            return Ok(None);
        }
        let outcome = match qq_lyrics::lookup_with(
            &|url| self.http.client_with_redirects(url, false),
            track,
            subject,
            skip_qrc,
            separators,
        )
        .await
        {
            Ok(Some(value)) => Lookup::Found(value),
            Ok(None) => Lookup::Missing,
            Err(error) => {
                diagnostics::warn("lyrics.qq.fetch", &error);
                if error == qq_lyrics::RATE_LIMITED_ERROR {
                    let deadline = now_seconds() + BACKOFF_SECONDS;
                    let mut until = self
                        .qq_rate_limited_until
                        .lock()
                        .inspect_err(|error| {
                            diagnostics::warn("lyrics.qq.rate_limit_set_lock", error);
                        })
                        .map_err(|_| "歌词状态不可用")?;
                    if *until < deadline {
                        *until = deadline;
                    }
                }
                Lookup::Failed
            }
        };
        self.finish_fetch(key, local_gen, global_gen, outcome, "lyrics.qq")
    }

    async fn update_amll(&self, request: &amll::Request) -> AppResult<Option<Lyrics>> {
        let local_gen = self.cache.generation();
        let global_gen = self.cache.global_generation();
        let key = request.key()?;
        if self.is_in_backoff(&key, "lyrics.amll")? {
            return Ok(None);
        }
        let outcome = request.lookup(&self.http).await;
        self.finish_fetch(&key, local_gen, global_gen, outcome, "lyrics.amll")
    }

    fn track_digest(
        track: &Track,
        separators: &[String],
        subject: &lyric_matching::Subject,
    ) -> AppResult<String> {
        let mut hasher = Sha256::new();
        TrackFingerprint::of(track).hash_into(&mut hasher)?;
        hasher.update(serde_json::to_vec(&(separators, subject)).map_err(|e| e.to_string())?);
        Ok(format!("{:x}", hasher.finalize()))
    }

    fn adapter_cache_key(source: &str, adapter_generation: u64, digest: &str) -> String {
        format!("adapter:v1:{source}:{adapter_generation}:{digest}")
    }

    fn lyric_request(
        track: &Track,
        subject: &lyric_matching::Subject,
    ) -> nons_music_adapter_sdk::lyric::LyricRequest {
        let title_source = if subject.title.trim().is_empty() {
            track.title.trim()
        } else {
            subject.title.trim()
        };
        let title: String = title_source.chars().take(256).collect();
        let artists: Vec<String> = subject
            .artists
            .iter()
            .filter(|artist| !artist.trim().is_empty())
            .take(8)
            .map(|artist| artist.trim().chars().take(128).collect())
            .collect();
        let album = (!subject.album.trim().is_empty())
            .then(|| subject.album.trim().chars().take(256).collect());
        nons_music_adapter_sdk::lyric::LyricRequest {
            track: match &track.source {
                TrackSource::Online { track: online } => Some((**online).clone()),
                TrackSource::Local { .. } => None,
            },
            subject: nons_music_adapter_sdk::lyric::LyricMatchSubject {
                title,
                artists,
                album,
                duration_ms: (subject.duration_ms > 0).then_some(subject.duration_ms),
            },
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn get_adapter_lyrics(
        self: &Arc<Self>,
        source: &str,
        cache_key: &str,
        track: &Track,
        subject: &lyric_matching::Subject,
        local_gen: u64,
        global_gen: u64,
        budget: Duration,
        on_update: Option<LyricNotifier>,
    ) -> AppResult<Option<Lyrics>> {
        let source_owned = source.to_owned();
        let key_owned = cache_key.to_owned();
        let request = Self::lyric_request(track, subject);
        tokio::time::timeout(
            budget,
            self.get_cached_or_fetch(
                cache_key,
                track,
                local_gen,
                global_gen,
                true,
                on_update,
                "lyrics.adapter",
                move |service| {
                    let source = source_owned.clone();
                    let key = key_owned.clone();
                    let request = request.clone();
                    async move { service.update_adapter(&source, &key, &request).await }
                },
            ),
        )
        .await
        .inspect_err(|error| {
            diagnostics::warn("lyrics.adapter.timeout", error);
        })
        .unwrap_or_else(|_| Ok(None))
    }

    async fn update_adapter(
        &self,
        source: &str,
        key: &str,
        request: &nons_music_adapter_sdk::lyric::LyricRequest,
    ) -> AppResult<Option<Lyrics>> {
        let local_gen = self.cache.generation();
        let global_gen = self.cache.global_generation();
        if self.is_in_backoff(key, "lyrics.adapter")? {
            return Ok(None);
        }
        let outcome = match self.adapters.get_lyrics(source, request).await {
            Ok(Some(lyrics)) => {
                if lyrics.format == "ttml" && !valid_ttml(&lyrics.content) {
                    diagnostics::warn("lyrics.adapter.invalid_ttml", format!("source={source}"));
                    Lookup::Failed
                } else {
                    Lookup::Found(lyrics)
                }
            }
            Ok(None) => Lookup::Missing,
            Err(error) => {
                diagnostics::warn("lyrics.adapter.fetch", format!("source={source}: {error}"));
                Lookup::Failed
            }
        };
        self.finish_fetch(key, local_gen, global_gen, outcome, "lyrics.adapter")
    }

    fn emit_update(
        &self,
        track: &Track,
        cache_key: &str,
        local_gen: u64,
        global_gen: u64,
        lyrics: Lyrics,
        on_update: Option<&(dyn Fn(LyricUpdate) + Send + Sync)>,
    ) {
        let Some(on_update) = on_update else {
            return;
        };
        if self.cache.is_key_stale(cache_key, local_gen, global_gen) {
            return;
        }
        let expected = TrackFingerprint::of(track);
        let Ok(current) = self.store.track(&track.key) else {
            return;
        };
        if !expected.matches(&current) {
            return;
        }
        on_update(LyricUpdate {
            track: track.clone(),
            lyrics,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_source_settings_keep_online_default_and_local_selection_roundtrips() {
        let old: LyricSources = serde_json::from_str(r#"{"amll":true,"qq":false}"#).unwrap();
        assert_eq!(old.local_source, LocalLyricSource::Online);
        assert!(old.adapters);
        assert!(old.disabled_adapters.is_empty());
        assert!(old.adapter_enabled("custom"));
        let mut selected = old;
        selected.local_source = LocalLyricSource::Local;
        selected.disabled_adapters.push("custom".into());
        assert!(!selected.adapter_enabled("custom"));
        let restored: LyricSources =
            serde_json::from_str(&serde_json::to_string(&selected).unwrap()).unwrap();
        assert_eq!(restored.local_source, LocalLyricSource::Local);
        assert!(restored.amll && !restored.qq && restored.adapters);
        assert!(!restored.adapter_enabled("custom"));
    }

    #[test]
    fn track_fingerprint_ignores_cover_and_tracks_metadata_changes() {
        let mut track = Track {
            key: "local:1".into(),
            title: "Song".into(),
            aliases: vec!["Alias".into()],
            artist: "Artist".into(),
            artists: vec![],
            album: "Album".into(),
            duration_ms: 100_000,
            cover: Default::default(),
            source: TrackSource::Local {
                path: "/music/a.flac".into(),
                netease_id: Some(42),
                cue: None,
            },
        };
        let baseline = TrackFingerprint::of(&track);
        track.cover = nons_music_adapter_sdk::cover::CoverImage::reference("https://cover/1.png");
        assert!(baseline.matches(&track));
        track.title = "Edited".into();
        assert!(!baseline.matches(&track));
    }

    #[test]
    fn server_error_pages_and_truncated_xml_are_not_lyrics() {
        assert!(!valid_ttml("<html><body>Unavailable</body></html>"));
        assert!(!valid_ttml("<tt><body>"));
        assert!(!valid_ttml(
            "<!DOCTYPE tt SYSTEM 'example'><tt><body/></tt>"
        ));
        assert!(valid_ttml(
            "<tt xmlns='http://www.w3.org/ns/ttml'><body/></tt>"
        ));
    }
}
