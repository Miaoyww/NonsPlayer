use crate::{
    infrastructure::{
        http::Http,
        storage::Store,
        transfer::{self, DownloadOptions, PartFileGuard, TransferError},
    },
    model::{AppResult, Track},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio_util::sync::CancellationToken;

const SETTING: &str = "songCacheOptions";
const DEFAULT_MAX_MB: u64 = 4096;
const MIN_MAX_MB: u64 = 256;
const MAX_MAX_MB: u64 = 10 * 1024;
const MAX_CONCURRENT: usize = 2;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);
const CHUNK_TIMEOUT: Duration = Duration::from_secs(20);
const EVICT_BATCH: usize = 64;

#[derive(Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename = "SongCacheOptions", rename_all = "camelCase")]
pub struct CacheOptions {
    pub enabled: bool,
    pub max_mb: u64,
}

#[derive(Serialize, specta::Type)]
#[serde(rename = "SongCacheStatus", rename_all = "camelCase")]
pub struct CacheStatus {
    pub options: CacheOptions,
    pub used_bytes: i64,
    pub entries: i64,
}

pub struct SongCache {
    store: Arc<Store>,
    root: PathBuf,
    http: Arc<Http>,
    options: Mutex<CacheOptions>,
    inflight: tokio::sync::Mutex<std::collections::HashSet<String>>,
    slots: tokio::sync::Semaphore,
    generation: AtomicU64,
}

impl SongCache {
    pub fn new(store: Arc<Store>, root: PathBuf, http: Arc<Http>) -> AppResult<Self> {
        std::fs::create_dir_all(&root).map_err(|error| error.to_string())?;
        transfer::cleanup_part_files(&root, None);
        let options = store
            .setting(SETTING)?
            .and_then(|value| {
                serde_json::from_str::<CacheOptions>(&value)
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "playback.song_cache.load_options",
                            error,
                        );
                    })
                    .ok()
            })
            .filter(|options| (MIN_MAX_MB..=MAX_MAX_MB).contains(&options.max_mb))
            .unwrap_or(CacheOptions {
                enabled: true,
                max_mb: DEFAULT_MAX_MB,
            });
        Ok(Self {
            store,
            root,
            http,
            options: Mutex::new(options),
            inflight: Default::default(),
            slots: tokio::sync::Semaphore::new(MAX_CONCURRENT),
            generation: AtomicU64::new(0),
        })
    }

    pub fn status(&self) -> AppResult<CacheStatus> {
        let options = self
            .options
            .lock()
            .map_err(|_| "歌曲缓存配置不可用")?
            .clone();
        let (used_bytes, entries) = self.store.song_cache_usage()?;
        Ok(CacheStatus {
            options,
            used_bytes,
            entries,
        })
    }

    pub fn configure(&self, options: CacheOptions) -> AppResult<()> {
        if !(MIN_MAX_MB..=MAX_MAX_MB).contains(&options.max_mb) {
            return Err(format!("歌曲缓存上限须为 {MIN_MAX_MB}–{MAX_MAX_MB} MB"));
        }
        self.store.set_setting(
            SETTING,
            &serde_json::to_string(&options).map_err(|e| e.to_string())?,
        )?;
        *self.options.lock().map_err(|_| "歌曲缓存配置不可用")? = options;
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.evict()?;
        Ok(())
    }

    pub fn clear(&self) -> AppResult<()> {
        self.generation.fetch_add(1, Ordering::AcqRel);
        let paths = self.store.clear_song_cache()?;
        for path in paths {
            let path = PathBuf::from(path);
            if path.starts_with(&self.root) {
                let _ = std::fs::remove_file(&path).inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("playback.song_cache.remove", error);
                });
            }
        }
        transfer::cleanup_part_files(&self.root, None);
        Ok(())
    }

    pub fn lookup(&self, track: &Track, quality: &str) -> AppResult<Option<PathBuf>> {
        if !self.enabled()? {
            return Ok(None);
        }
        let key = cache_key(&track.key, quality);
        let Some((path, _)) = self.store.song_cache_lookup(&key)? else {
            return Ok(None);
        };
        let path = PathBuf::from(path);
        if !path.starts_with(&self.root) || !path.is_file() {
            let _ = self.store.delete_song_cache(&key);
            return Ok(None);
        }
        self.store.touch_song_cache(&key)?;
        Ok(Some(path))
    }

    /// Async-safe lookup running SQLite and filesystem checks on a blocking worker.
    pub async fn lookup_async(
        self: &Arc<Self>,
        track: Track,
        quality: String,
    ) -> AppResult<Option<PathBuf>> {
        let this = Arc::clone(self);
        tokio::task::spawn_blocking(move || this.lookup(&track, &quality))
            .await
            .map_err(|error| error.to_string())?
    }

    pub fn remove(&self, track: &Track, quality: &str) -> AppResult<()> {
        let key = cache_key(&track.key, quality);
        if let Some((path, _)) = self.store.song_cache_lookup(&key)? {
            let path = PathBuf::from(path);
            if path.starts_with(&self.root) {
                let _ = std::fs::remove_file(&path).inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "playback.song_cache.invalidate",
                        error,
                    );
                });
            }
        }
        self.store.delete_song_cache(&key)
    }

    /// Caches a resolved online resource keyed by its actual (possibly downgraded) quality.
    pub async fn cache_resource(
        self: &Arc<Self>,
        track: &Track,
        requested_quality: &str,
        ticket: Arc<crate::music::manager::ResourceTicket>,
        playback_generation: u64,
        cancel: &CancellationToken,
    ) -> AppResult<Option<PathBuf>> {
        if !self.enabled()? || cancel.is_cancelled() {
            return Ok(None);
        }
        ticket
            .check(playback_generation)
            .map_err(|error| error.to_string())?;
        let actual_quality = ticket.quality().trim();
        let effective_quality = if actual_quality.is_empty() {
            requested_quality
        } else {
            actual_quality
        };
        let key = cache_key(&track.key, effective_quality);
        if let Some(path) = self
            .lookup_async(track.clone(), effective_quality.to_owned())
            .await?
        {
            return Ok(Some(path));
        }
        {
            let mut inflight = self.inflight.lock().await;
            if !inflight.insert(key.clone()) {
                return Ok(None);
            }
        }
        let cache_generation = self.generation.load(Ordering::Acquire);
        let result = self
            .cache_resource_inner(&key, ticket, playback_generation, cache_generation, cancel)
            .await;
        self.inflight.lock().await.remove(&key);
        result
    }

    async fn cache_resource_inner(
        self: &Arc<Self>,
        key: &str,
        ticket: Arc<crate::music::manager::ResourceTicket>,
        playback_generation: u64,
        cache_generation: u64,
        cancel: &CancellationToken,
    ) -> AppResult<Option<PathBuf>> {
        let _permit = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Ok(None),
            permit = self.slots.acquire() => permit.map_err(|_| "歌曲缓存任务已停止")?,
        };
        if cancel.is_cancelled() || self.generation.load(Ordering::Acquire) != cache_generation {
            return Ok(None);
        }
        ticket
            .check(playback_generation)
            .map_err(|error| error.to_string())?;

        let limit = self.max_bytes()?;
        let partial = self.root.join(format!("{key}.part"));
        let _ = tokio::fs::remove_file(&partial).await;
        let mut guard = PartFileGuard::new(partial.clone());
        let urls = ticket.urls();
        let headers = ticket.headers();
        let check_ticket = ticket.clone();
        let allow = move || {
            !cancel.is_cancelled()
                && self.generation.load(Ordering::Acquire) == cache_generation
                && check_ticket.check(playback_generation).is_ok()
        };
        let options = DownloadOptions {
            headers,
            max_bytes: limit,
            connect_timeout: DOWNLOAD_TIMEOUT,
            chunk_timeout: CHUNK_TIMEOUT,
            max_network_wait: Some(DOWNLOAD_TIMEOUT),
            follow_redirects: true,
            require_exact_length: false,
            cancel: Some(cancel),
            allow: Some(&allow),
            log_target: "playback.song_cache.http",
        };
        let stats = match transfer::download_with_fallback(
            &self.http,
            &urls,
            &partial,
            &options,
            |_, _| {},
            |stats| looks_like_audio(&stats.head),
        )
        .await
        {
            Ok(stats) => stats,
            Err(TransferError::Cancelled) => return Ok(None),
            Err(error) => return Err(error.message()),
        };
        if cancel.is_cancelled()
            || self.generation.load(Ordering::Acquire) != cache_generation
            || ticket.check(playback_generation).is_err()
        {
            return Ok(None);
        }
        let extension = extension_for(&stats.final_url, &stats.content_type);
        let final_path = self.root.join(format!("{key}.{extension}"));
        transfer::atomic_commit(&partial, &final_path, true)
            .await
            .map_err(|error| error.to_string())?;
        guard.disarm();

        let this = Arc::clone(self);
        let key_owned = key.to_owned();
        let path_for_db = final_path.clone();
        let bytes = stats.bytes;
        let committed = tokio::task::spawn_blocking(move || -> AppResult<bool> {
            if this.generation.load(Ordering::Acquire) != cache_generation {
                let _ = std::fs::remove_file(&path_for_db);
                return Ok(false);
            }
            this.store.upsert_song_cache(
                &key_owned,
                &path_for_db.to_string_lossy(),
                bytes as i64,
            )?;
            this.evict()?;
            Ok(true)
        })
        .await
        .map_err(|error| error.to_string())??;

        Ok(committed.then_some(final_path))
    }

    fn enabled(&self) -> AppResult<bool> {
        Ok(self
            .options
            .lock()
            .map_err(|_| "歌曲缓存配置不可用")?
            .enabled)
    }

    pub fn is_enabled(&self) -> AppResult<bool> {
        self.enabled()
    }

    fn max_bytes(&self) -> AppResult<u64> {
        Ok(self
            .options
            .lock()
            .map_err(|_| "歌曲缓存配置不可用")?
            .max_mb
            .saturating_mul(1024 * 1024))
    }

    fn evict(&self) -> AppResult<()> {
        let limit = self.max_bytes()? as i64;
        self.evict_to(limit)
    }

    fn evict_to(&self, limit: i64) -> AppResult<()> {
        let (mut used, _) = self.store.song_cache_usage()?;
        while used > limit {
            let batch = self.store.song_cache_lru(EVICT_BATCH)?;
            if batch.is_empty() {
                break;
            }
            for (key, path, bytes) in batch {
                if used <= limit {
                    break;
                }
                let path = PathBuf::from(path);
                if path.starts_with(&self.root) {
                    let _ = std::fs::remove_file(&path).inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "playback.song_cache.evict",
                            error,
                        );
                    });
                }
                self.store.delete_song_cache(&key)?;
                used = used.saturating_sub(bytes);
            }
        }
        Ok(())
    }
}

fn cache_key(track_key: &str, quality: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(track_key.as_bytes());
    hasher.update([0]);
    hasher.update(quality.as_bytes());
    format!("{:x}", hasher.finalize())
}

fn extension_for(url: &url::Url, content_type: &str) -> &'static str {
    if let Some(extension) = Path::new(url.path())
        .extension()
        .and_then(|value| value.to_str())
    {
        match extension.to_ascii_lowercase().as_str() {
            "mp3" => return "mp3",
            "flac" => return "flac",
            "m4a" => return "m4a",
            "aac" => return "aac",
            "ogg" | "oga" => return "ogg",
            "opus" => return "opus",
            "wav" => return "wav",
            "ape" => return "ape",
            "wma" => return "wma",
            "alac" => return "alac",
            "dsf" => return "dsf",
            "dff" => return "dff",
            _ => {}
        }
    }
    let lower = content_type.to_ascii_lowercase();
    if lower.contains("flac") {
        "flac"
    } else if lower.contains("mpeg") || lower.contains("mp3") {
        "mp3"
    } else if lower.contains("mp4") || lower.contains("m4a") {
        "m4a"
    } else if lower.contains("ogg") {
        "ogg"
    } else if lower.contains("opus") {
        "opus"
    } else if lower.contains("wav") {
        "wav"
    } else if lower.contains("aac") {
        "aac"
    } else {
        "audio"
    }
}

fn looks_like_audio(head: &[u8]) -> bool {
    !head.is_empty() && ![b'<', b'{', b'['].contains(&head[0])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::music::manager::ResourceTicket;
    use axum::{body::Body, response::Response, routing::get, Router};

    fn test_track(id: &str) -> Track {
        Track::from_music(nons_music_adapter_sdk::identity::MusicTrack {
            title: format!("Track {id}"),
            aliases: vec![],
            artist: "Artist".into(),
            artists: vec![],
            album: "Album".into(),
            album_reference: None,
            duration_ms: 180_000,
            cover: String::new().into(),
            reference: nons_music_adapter_sdk::identity::EntityRef {
                source: "netease".to_string().try_into().unwrap(),
                kind: nons_music_adapter_sdk::identity::EntityKind::Track,
                id: id.to_string().try_into().unwrap(),
            },
            associations: vec![],
            lyric_identifiers: vec![],
            unavailable_reason: None,
        })
        .unwrap()
    }

    fn make_cache(dir: &Path) -> Arc<SongCache> {
        let store = Arc::new(Store::open(&dir.join("cache.sqlite3")).unwrap());
        let http = Arc::new(Http::for_test(
            crate::infrastructure::http::client_builder()
                .build()
                .unwrap(),
        ));
        Arc::new(SongCache::new(store, dir.join("songs"), http).unwrap())
    }

    #[test]
    fn evict_loops_past_64_entries_until_usage_fits_limit() {
        let dir = tempfile::tempdir().unwrap();
        let cache = make_cache(dir.path());
        for i in 0..80 {
            let path = cache.root.join(format!("item-{i}.flac"));
            std::fs::write(&path, [0u8; 10]).unwrap();
            cache
                .store
                .upsert_song_cache(&format!("k{i}"), &path.to_string_lossy(), 10)
                .unwrap();
        }
        assert_eq!(cache.store.song_cache_usage().unwrap().0, 800);
        cache.evict_to(100).unwrap();
        let (used, entries) = cache.store.song_cache_usage().unwrap();
        assert!(used <= 100, "used={used} entries={entries}");
        assert_eq!(entries, 10);
    }

    #[tokio::test]
    async fn cache_keys_by_actual_quality_and_checks_ticket() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                Router::new().route(
                    "/audio.flac",
                    get(|| async {
                        Response::builder()
                            .header("content-type", "audio/flac")
                            .body(Body::from("fLaC-audio-bytes"))
                            .unwrap()
                    }),
                ),
            )
            .await
            .unwrap();
        });

        let dir = tempfile::tempdir().unwrap();
        let cache = make_cache(dir.path());
        let track = test_track("42");
        let cancel = CancellationToken::new();

        // Expired ticket is rejected before starting any HTTP request.
        let expired = ResourceTicket::for_audio_test_expired(format!("http://{addr}/audio.flac"));
        assert!(cache
            .cache_resource(&track, "lossless", expired, 0, &cancel)
            .await
            .is_err());

        // Test ticket reports actual_quality = "test"; cache must be keyed under "test".
        let ticket = ResourceTicket::for_audio_test(format!("http://{addr}/audio.flac"), vec![]);
        let cached = cache
            .cache_resource(&track, "lossless", ticket, 0, &cancel)
            .await
            .unwrap()
            .expect("should cache audio");
        assert!(cached.is_file());
        assert!(cache.lookup(&track, "lossless").unwrap().is_none());
        assert_eq!(cache.lookup(&track, "test").unwrap(), Some(cached));
        server.abort();
    }

    #[tokio::test]
    async fn cancellation_cleans_up_part_files() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                Router::new().route(
                    "/slow.flac",
                    get(|| async { std::future::pending::<Vec<u8>>().await }),
                ),
            )
            .await
            .unwrap();
        });

        let dir = tempfile::tempdir().unwrap();
        let cache = make_cache(dir.path());
        let track = test_track("99");
        let ticket = ResourceTicket::for_audio_test(format!("http://{addr}/slow.flac"), vec![]);
        let cancel = CancellationToken::new();
        let trigger = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            trigger.cancel();
        });
        let result = cache
            .cache_resource(&track, "lossless", ticket, 0, &cancel)
            .await;
        assert!(matches!(result, Ok(None)));
        let parts: Vec<_> = std::fs::read_dir(&cache.root)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|ext| ext == "part"))
            .collect();
        assert!(parts.is_empty(), "orphaned .part files found: {parts:?}");
        server.abort();
    }
}
