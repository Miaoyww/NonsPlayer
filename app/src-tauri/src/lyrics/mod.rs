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
    model::{AppResult, Lyrics, Track, TrackSource},
    music::manager::AdapterManager,
    netease::Netease,
    storage::{now_seconds, Store, MAX_LYRIC_BYTES},
};
use lyric_cache::LyricCache;
use quick_xml::{events::Event, Reader};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::Emitter;

const MISS_TTL: i64 = 86400;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricSources {
    #[serde(default)]
    pub local_source: LocalLyricSource,
    pub amll: bool,
    pub qq: bool,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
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
        }
    }
}

pub struct LyricService {
    store: Arc<Store>,
    netease: Arc<Netease>,
    adapters: Arc<AdapterManager>,
    #[allow(dead_code)]
    http: Arc<crate::infrastructure::http::Http>,
    client: reqwest::Client,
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

pub struct LyricSkips {
    pub amll: bool,
    pub qq: bool,
    pub qrc: bool,
    pub netease: bool,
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
                crate::infrastructure::diagnostics::warn("lyrics.sources.set.retry_lock", error);
            })
            .map_err(|_| "歌词状态不可用")?
            .clear();
        *self
            .qq_rate_limited_until
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("lyrics.sources.set.qq_retry_lock", error);
            })
            .map_err(|_| "歌词状态不可用")? = 0;
        Ok(())
    }
    pub fn new(
        store: Arc<Store>,
        netease: Arc<Netease>,
        adapters: Arc<AdapterManager>,
        cache: Arc<LyricCache>,
        http: Arc<crate::infrastructure::http::Http>,
    ) -> AppResult<Self> {
        let client = crate::infrastructure::http::client_builder()
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("NonsPlayer/0.1")
            .connect_timeout(Duration::from_millis(500))
            .timeout(Duration::from_secs(1))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            store,
            netease,
            adapters,
            http,
            client,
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
        app: tauri::AppHandle,
    ) -> AppResult<Option<Lyrics>> {
        let correction = self.correction(&track.key)?;
        if let Some(local) = &correction.local_ttml {
            correction.validate()?;
            let generation = self.cache.generation();
            let value = self.local_ttml_lyrics(local).await?;
            if self.cache.generation() != generation
                || self.correction(&track.key)?.local_ttml.as_ref() != Some(local)
            {
                return Ok(None);
            }
            return Ok(Some(value));
        }
        if let Some(candidate) = correction.candidate {
            let generation = self.cache.generation();
            let value = self
                .candidate_lyrics(&candidate, skips.qrc, refresh)
                .await?;
            // Refresh advances the cache generation once. A later setting change invalidates delivery.
            if self.cache.generation() != generation + u64::from(refresh)
                || self.correction(&track.key)?.candidate.as_ref() != Some(&candidate)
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
        let generation = self.cache.generation() + u64::from(refresh);
        let requested = serde_json::to_vec(&track).map_err(|e| e.to_string())?;
        let key = track.key.clone();
        let value = self
            .get_online(track, refresh, skips, separators, correction.source, app)
            .await?;
        if self.cache.generation() != generation
            || self
                .store
                .track(&key)
                .ok()
                .and_then(|v| serde_json::to_vec(&v).ok())
                .as_ref()
                != Some(&requested)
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
        app: tauri::AppHandle,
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
        let digest = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(&track, &separators, &subject)).map_err(|e| e.to_string())?
            )
        );
        let mode = if qq_lyrics::has_exact_identity(&track) {
            "exact-v4"
        } else {
            "search-v4"
        };
        let qrc_key = format!("qq:qrc-{mode}:{digest}");
        let lrc_key = format!("qq:lrc-{mode}:{digest}");
        let search_key = format!("netease:search-v1:{digest}");
        let qq_key = if skips.qrc { &lrc_key } else { &qrc_key };
        if refresh {
            self.cache
                .refresh_lyrics(&[&amll_key, &ncm_key, &qrc_key, &lrc_key, &search_key])?;
            let mut retries = self
                .retry_after
                .lock()
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("lyrics.refresh.retry_lock", error);
                })
                .map_err(|_| "歌词状态不可用")?;
            retries.remove(&amll_key);
            retries.remove(&qrc_key);
            retries.remove(&lrc_key);
            retries.remove(&search_key);
        }
        if let Some(request) = amll_request.filter(|_| sources.amll && !skips.amll) {
            // A cache read failure is a miss; it must never prevent online fallback.
            let cached = self
                .cache
                .get(&amll_key)
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("lyrics.amll.cache_read", error);
                })
                .ok()
                .flatten();
            if let Some(cached) = cached {
                if let Some(value) = cached.value {
                    if !cached.fresh {
                        let mut refreshing = self
                            .refreshing
                            .lock()
                            .inspect_err(|error| {
                                crate::infrastructure::diagnostics::warn(
                                    "lyrics.amll.refresh.pending_lock",
                                    error,
                                );
                            })
                            .map_err(|_| "歌词状态不可用")?;
                        if refreshing.insert(amll_key.clone()) {
                            let this = Arc::clone(self);
                            let refreshed_track = track.clone();
                            let generation = self.cache.generation();
                            let request = request.clone();
                            let cache_key = amll_key.clone();
                            tauri::async_runtime::spawn(async move {
                                if let Ok(Some(lyrics)) = (this.update_amll(&request).await)
                                    .inspect_err(|error| {
                                        crate::infrastructure::diagnostics::warn(
                                            "lyrics.amll.refresh.fetch",
                                            error,
                                        );
                                    })
                                {
                                    this.emit_update(&refreshed_track, generation, lyrics, &app);
                                }
                                if let Ok(mut pending) =
                                    (this.refreshing.lock()).inspect_err(|error| {
                                        crate::infrastructure::diagnostics::warn(
                                            "lyrics.amll.refresh.complete_lock",
                                            error,
                                        );
                                    })
                                {
                                    pending.remove(&cache_key);
                                }
                            });
                        }
                    }
                    return Ok(Some(value));
                }
                if !cached.fresh {
                    if let Some(value) = self.update_amll(&request).await? {
                        return Ok(Some(value));
                    }
                }
            } else if let Some(value) = self.update_amll(&request).await? {
                return Ok(Some(value));
            }
        }
        let preferred = if sources.qq && !skips.qq {
            self.get_qq(
                &track,
                &subject,
                qq_key,
                skips.qrc,
                &separators,
                app.clone(),
            )
            .await
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("lyrics.qq.lookup", error);
            })
            .ok()
            .flatten()
        } else {
            None
        };
        if preferred.as_ref().is_some_and(|value| {
            value.match_score.unwrap_or(0) >= crate::lyric_matching::PREFERRED_MINIMUM_SCORE
        }) {
            return Ok(preferred);
        }
        if skips.netease {
            return Ok(preferred);
        }
        let fallback = if id.is_some() {
            if !refresh {
                if let Some(cached) = self.cache.get(&ncm_key)? {
                    if cached.fresh {
                        return Ok(cached.value.or(preferred));
                    }
                }
            }
            let generation = self.cache.generation();
            let budget = Duration::from_secs(12)
                .saturating_sub(started.elapsed())
                .min(Duration::from_secs(6));
            let fetch = async {
                let mut failed = false;
                for id in &netease_ids {
                    match self.netease.lyrics(*id).await {
                        Ok(Some(value)) => return Ok(Some(value)),
                        Ok(None) => {}
                        Err(error) => {
                            crate::infrastructure::diagnostics::warn("lyrics.netease.fetch", error);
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
                    let _ = (self.cache.cache_result(
                        &ncm_key,
                        value.as_ref(),
                        value.is_none().then_some(MISS_TTL),
                        generation,
                    ))
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "lyrics.netease.cache.store",
                            error,
                        );
                    });
                    if generation != self.cache.generation() {
                        return Ok(None);
                    }
                    value
                }
                Ok(Err(error)) => {
                    crate::infrastructure::diagnostics::warn("lyrics.netease.fetch", error);
                    None
                }
                Err(error) => {
                    crate::infrastructure::diagnostics::warn("lyrics.netease.timeout", error);
                    None
                }
            }
        } else {
            let budget = Duration::from_secs(12)
                .saturating_sub(started.elapsed())
                .min(Duration::from_secs(6));
            tokio::time::timeout(
                budget,
                self.get_searched_netease(&track, &subject, &search_key, &separators, app),
            )
            .await
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("lyrics.netease.search.timeout", error);
            })
            .ok()
            .and_then(|result| {
                result
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn("lyrics.netease.search", error)
                    })
                    .ok()
            })
            .flatten()
        };
        // Known playback/bound ID overrides scores; otherwise compare scores with QQ winning ties.
        Ok(if id.is_some() {
            fallback.or(preferred)
        } else {
            crate::lyric_matching::select(preferred, fallback)
        })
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
                crate::infrastructure::diagnostics::warn("lyrics.match_subject", error);
                fallback
            }
            Err(error) => {
                crate::infrastructure::diagnostics::warn("lyrics.match_subject.timeout", error);
                fallback
            }
        }
    }

    async fn get_searched_netease(
        self: &Arc<Self>,
        track: &Track,
        subject: &lyric_matching::Subject,
        key: &str,
        separators: &[String],
        app: tauri::AppHandle,
    ) -> AppResult<Option<Lyrics>> {
        if let Some(cached) = self.cache.get(key)? {
            if cached.fresh {
                return Ok(cached.value);
            }
            if let Some(value) = cached.value {
                let mut refreshing = self
                    .refreshing
                    .lock()
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "lyrics.netease.search.refresh.pending_lock",
                            error,
                        );
                    })
                    .map_err(|_| "歌词状态不可用")?;
                if refreshing.insert(key.into()) {
                    let this = Arc::clone(self);
                    let generation = self.cache.generation();
                    let track = track.clone();
                    let subject = subject.clone();
                    let key = key.to_owned();
                    let separators = separators.to_vec();
                    tauri::async_runtime::spawn(async move {
                        if let Ok(Some(lyrics)) = (this
                            .update_searched_netease(&track, &subject, &key, &separators)
                            .await)
                            .inspect_err(|error| {
                                crate::infrastructure::diagnostics::warn(
                                    "lyrics.netease.search.refresh.fetch",
                                    error,
                                );
                            })
                        {
                            this.emit_update(&track, generation, lyrics, &app);
                        }
                        if let Ok(mut pending) = (this.refreshing.lock()).inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "lyrics.netease.search.refresh.complete_lock",
                                error,
                            );
                        }) {
                            pending.remove(&key);
                        }
                    });
                }
                return Ok(Some(value));
            }
        }
        self.update_searched_netease(track, subject, key, separators)
            .await
    }

    async fn update_searched_netease(
        &self,
        track: &Track,
        subject: &lyric_matching::Subject,
        key: &str,
        separators: &[String],
    ) -> AppResult<Option<Lyrics>> {
        let generation = self.cache.generation();
        if self
            .retry_after
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("lyrics.netease.search.retry_lock", error);
            })
            .map_err(|_| "歌词状态不可用")?
            .get(key)
            .is_some_and(|t| *t > now_seconds())
        {
            return Ok(None);
        }
        match crate::netease_lyrics::lookup(&self.netease, track, subject, separators).await {
            Ok(value) => {
                let _ = (self.cache.cache_result(
                    key,
                    value.as_ref(),
                    value.is_none().then_some(MISS_TTL),
                    generation,
                ))
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "lyrics.netease.search.cache.store",
                        error,
                    );
                });
                if generation != self.cache.generation() {
                    return Ok(None);
                }
                Ok(value)
            }
            Err(error) => {
                crate::infrastructure::diagnostics::warn("lyrics.netease.search.fetch", error);
                let mut retries = self
                    .retry_after
                    .lock()
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "lyrics.netease.search.backoff_lock",
                            error,
                        );
                    })
                    .map_err(|_| "歌词状态不可用")?;
                retries.retain(|_, t| *t > now_seconds());
                if generation == self.cache.generation() && retries.len() < 2000 {
                    retries.insert(key.into(), now_seconds() + 30);
                }
                Ok(None)
            }
        }
    }

    async fn get_qq(
        self: &Arc<Self>,
        track: &Track,
        subject: &lyric_matching::Subject,
        key: &str,
        skip_qrc: bool,
        separators: &[String],
        app: tauri::AppHandle,
    ) -> AppResult<Option<Lyrics>> {
        if let Some(cached) = self.cache.get(key)? {
            if cached.fresh {
                return Ok(cached.value);
            }
            if let Some(value) = cached.value {
                let mut refreshing = self
                    .refreshing
                    .lock()
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "lyrics.qq.refresh.pending_lock",
                            error,
                        );
                    })
                    .map_err(|_| "歌词状态不可用")?;
                if refreshing.insert(key.into()) {
                    let this = Arc::clone(self);
                    let generation = self.cache.generation();
                    let track = track.clone();
                    let subject = subject.clone();
                    let cache_key = key.to_owned();
                    let separators = separators.to_vec();
                    tauri::async_runtime::spawn(async move {
                        if let Ok(Some(lyrics)) = (this
                            .update_qq(&track, &subject, &cache_key, skip_qrc, &separators)
                            .await)
                            .inspect_err(|error| {
                                crate::infrastructure::diagnostics::warn(
                                    "lyrics.qq.refresh.fetch",
                                    error,
                                );
                            })
                        {
                            this.emit_update(&track, generation, lyrics, &app);
                        }
                        if let Ok(mut pending) = (this.refreshing.lock()).inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "lyrics.qq.refresh.complete_lock",
                                error,
                            );
                        }) {
                            pending.remove(&cache_key);
                        }
                    });
                }
                return Ok(Some(value));
            }
        }
        self.update_qq(track, subject, key, skip_qrc, separators)
            .await
    }

    async fn update_qq(
        &self,
        track: &Track,
        subject: &lyric_matching::Subject,
        key: &str,
        skip_qrc: bool,
        separators: &[String],
    ) -> AppResult<Option<Lyrics>> {
        let generation = self.cache.generation();
        let now = now_seconds();
        if *self
            .qq_rate_limited_until
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("lyrics.qq.rate_limit_lock", error);
            })
            .map_err(|_| "歌词状态不可用")?
            > now
        {
            return Ok(None);
        }
        if self
            .retry_after
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("lyrics.qq.retry_lock", error);
            })
            .map_err(|_| "歌词状态不可用")?
            .get(key)
            .is_some_and(|t| *t > now_seconds())
        {
            return Ok(None);
        }
        match crate::qq_lyrics::lookup(&self.client, track, subject, skip_qrc, separators).await {
            Ok(value) => {
                let _ = (self.cache.cache_result(
                    key,
                    value.as_ref(),
                    value.is_none().then_some(MISS_TTL),
                    generation,
                ))
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("lyrics.qq.cache.store", error);
                });
                if generation != self.cache.generation() {
                    return Ok(None);
                }
                Ok(value)
            }
            Err(error) => {
                crate::infrastructure::diagnostics::warn("lyrics.qq.fetch", &error);
                let mut retries = self
                    .retry_after
                    .lock()
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn("lyrics.qq.backoff_lock", error);
                    })
                    .map_err(|_| "歌词状态不可用")?;
                retries.retain(|_, t| *t > now_seconds());
                if generation == self.cache.generation() && retries.len() < 2000 {
                    retries.insert(key.into(), now_seconds() + 30);
                }
                if error == qq_lyrics::RATE_LIMITED_ERROR {
                    let deadline = now_seconds() + 30;
                    let mut until = self
                        .qq_rate_limited_until
                        .lock()
                        .inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "lyrics.qq.rate_limit_set_lock",
                                error,
                            );
                        })
                        .map_err(|_| "歌词状态不可用")?;
                    if *until < deadline {
                        *until = deadline;
                    }
                }
                Ok(None)
            }
        }
    }

    async fn update_amll(&self, request: &amll::Request) -> AppResult<Option<Lyrics>> {
        let generation = self.cache.generation();
        let key = request.key()?;
        if self
            .retry_after
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("lyrics.amll.retry_lock", error);
            })
            .map_err(|_| "歌词状态不可用")?
            .get(&key)
            .is_some_and(|t| *t > now_seconds())
        {
            return Ok(None);
        }
        match request.lookup(&self.client).await {
            Lookup::Found(lyrics) => {
                let _ = (self
                    .cache
                    .cache_result(&key, Some(&lyrics), None, generation))
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("lyrics.amll.cache.store", error);
                });
                if generation != self.cache.generation() {
                    return Ok(None);
                }
                Ok(Some(lyrics))
            }
            Lookup::Missing => {
                let _ = (self
                    .cache
                    .cache_result(&key, None, Some(MISS_TTL), generation))
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "lyrics.amll.cache.store_absence",
                        error,
                    );
                });
                Ok(None)
            }
            Lookup::Failed => {
                let mut retries = self
                    .retry_after
                    .lock()
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn("lyrics.amll.backoff_lock", error);
                    })
                    .map_err(|_| "歌词状态不可用")?;
                retries.retain(|_, t| *t > now_seconds());
                if generation == self.cache.generation() && retries.len() < 2000 {
                    retries.insert(key, now_seconds() + 30);
                }
                Ok(None)
            }
        }
    }

    fn emit_update(&self, track: &Track, generation: u64, lyrics: Lyrics, app: &tauri::AppHandle) {
        if self.cache.generation() != generation {
            return;
        }
        let current = self
            .store
            .track(&track.key)
            .ok()
            .and_then(|v| serde_json::to_vec(&v).ok());
        if current != serde_json::to_vec(track).ok() {
            return;
        }
        if let Err(error) = app.emit(
            "lyrics-updated",
            serde_json::json!({"key":track.key,"track":track,"lyrics":lyrics}),
        ) {
            crate::infrastructure::diagnostics::warn("lyrics.emit", error);
        }
    }
}

// This only validates the XML envelope. The AMLL parser owns lyric semantics.
pub fn valid_ttml(content: &str) -> bool {
    if content.len() > MAX_LYRIC_BYTES {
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
                crate::infrastructure::diagnostics::warn("lyrics.validate_ttml", error);
                return false;
            }
            Ok(Event::Eof) => return root && body && closed && depth == 0,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_source_settings_keep_online_default_and_local_selection_roundtrips() {
        let old: LyricSources = serde_json::from_str(r#"{"amll":true,"qq":false}"#).unwrap();
        assert_eq!(old.local_source, LocalLyricSource::Online);
        let mut selected = old;
        selected.local_source = LocalLyricSource::Local;
        let restored: LyricSources =
            serde_json::from_str(&serde_json::to_string(&selected).unwrap()).unwrap();
        assert_eq!(restored.local_source, LocalLyricSource::Local);
        assert!(restored.amll && !restored.qq);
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
