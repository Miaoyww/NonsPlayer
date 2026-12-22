use crate::{
    infrastructure::{http::Http, storage::Store},
    model::{AppResult, Track},
};
use futures_util::StreamExt;
use reqwest::header;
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
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const SETTING: &str = "songCacheOptions";
const DEFAULT_MAX_MB: u64 = 4096;
const MIN_MAX_MB: u64 = 256;
const MAX_MAX_MB: u64 = 10 * 1024;
const MAX_CONCURRENT: usize = 2;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);
const CHUNK_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheOptions {
    pub enabled: bool,
    pub max_mb: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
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
        if let Ok(entries) = std::fs::read_dir(&root) {
            for entry in entries.flatten() {
                if entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("part"))
                {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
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
        if let Ok(entries) = std::fs::read_dir(&self.root) {
            for entry in entries.flatten() {
                if entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("part"))
                {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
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

    pub async fn cache_resource(
        &self,
        track: &Track,
        quality: &str,
        ticket: Arc<crate::music::manager::ResourceTicket>,
    ) -> AppResult<Option<PathBuf>> {
        if !self.enabled()? {
            return Ok(None);
        }
        let key = cache_key(&track.key, quality);
        if let Some(path) = self.lookup(track, quality)? {
            return Ok(Some(path));
        }
        {
            let mut inflight = self.inflight.lock().await;
            if !inflight.insert(key.clone()) {
                return Ok(None);
            }
        }
        let generation = self.generation.load(Ordering::Acquire);
        let result = self.cache_resource_inner(&key, ticket, generation).await;
        self.inflight.lock().await.remove(&key);
        result
    }

    async fn cache_resource_inner(
        &self,
        key: &str,
        ticket: Arc<crate::music::manager::ResourceTicket>,
        generation: u64,
    ) -> AppResult<Option<PathBuf>> {
        let _permit = self
            .slots
            .acquire()
            .await
            .map_err(|_| "歌曲缓存任务已停止")?;
        let limit = self.max_bytes()?;
        let headers = ticket.headers();
        let mut last_error = None;
        for url in ticket.urls() {
            match self.download(key, url, headers, limit).await {
                Ok(Some((path, bytes))) => {
                    if self.generation.load(Ordering::Acquire) != generation {
                        let _ = tokio::fs::remove_file(&path).await;
                        return Ok(None);
                    }
                    self.store
                        .upsert_song_cache(key, &path.to_string_lossy(), bytes as i64)?;
                    self.evict()?;
                    return Ok(Some(path));
                }
                Ok(None) => {
                    last_error = Some("下载内容不是有效音频".to_owned());
                }
                Err(error) => {
                    last_error = Some(error);
                }
            }
        }
        Err(last_error.unwrap_or_else(|| "没有可缓存的音频地址".into()))
    }

    async fn download(
        &self,
        key: &str,
        url: &str,
        headers: &[(String, String)],
        limit: u64,
    ) -> AppResult<Option<(PathBuf, u64)>> {
        let url = crate::infrastructure::http::checked_url(url)?;
        let client = self.http.client_with_redirects(&url, true);
        let mut request = client.get(url).header(header::ACCEPT_ENCODING, "identity");
        for (name, value) in headers {
            if let (Ok(name), Ok(value)) = (
                reqwest::header::HeaderName::from_bytes(name.as_bytes()),
                reqwest::header::HeaderValue::from_str(value),
            ) {
                request = request.header(name, value);
            }
        }
        let response = tokio::time::timeout(DOWNLOAD_TIMEOUT, request.send())
            .await
            .map_err(|_| "歌曲缓存连接超时".to_owned())?
            .map_err(|error| error.without_url().to_string())?;
        if !response.status().is_success() {
            return Err(format!("歌曲缓存请求失败：HTTP {}", response.status()));
        }
        if response
            .content_length()
            .is_some_and(|length| length > limit)
        {
            return Err("歌曲缓存文件超过容量上限".into());
        }
        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let extension = extension_for(response.url(), &content_type);
        let partial = self.root.join(format!("{key}.part"));
        let final_path = self.root.join(format!("{key}.{extension}"));
        let mut file = tokio::fs::File::create(&partial)
            .await
            .map_err(|error| error.to_string())?;
        let mut stream = response.bytes_stream();
        let mut written = 0u64;
        while let Some(chunk) = tokio::time::timeout(CHUNK_TIMEOUT, stream.next())
            .await
            .map_err(|_| "歌曲缓存读取超时".to_owned())?
        {
            let chunk = chunk.map_err(|error| error.without_url().to_string())?;
            written = written.saturating_add(chunk.len() as u64);
            if written > limit {
                drop(file);
                let _ = tokio::fs::remove_file(&partial).await;
                return Err("歌曲缓存文件超过容量上限".into());
            }
            file.write_all(&chunk)
                .await
                .map_err(|error| error.to_string())?;
        }
        file.flush().await.map_err(|error| error.to_string())?;
        drop(file);
        if written == 0 || !looks_like_audio(&partial).await? {
            let _ = tokio::fs::remove_file(&partial).await;
            return Ok(None);
        }
        let _ = tokio::fs::remove_file(&final_path).await;
        tokio::fs::rename(&partial, &final_path)
            .await
            .map_err(|error| error.to_string())?;
        Ok(Some((final_path, written)))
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
        let (mut used, _) = self.store.song_cache_usage()?;
        if used <= limit {
            return Ok(());
        }
        for (key, path, bytes) in self.store.song_cache_lru(64)? {
            if used <= limit {
                break;
            }
            let path = PathBuf::from(path);
            if path.starts_with(&self.root) {
                let _ = std::fs::remove_file(&path).inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("playback.song_cache.evict", error);
                });
            }
            self.store.delete_song_cache(&key)?;
            used = used.saturating_sub(bytes);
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

async fn looks_like_audio(path: &Path) -> AppResult<bool> {
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|error| error.to_string())?;
    let mut head = [0u8; 4];
    let count = file
        .read(&mut head)
        .await
        .map_err(|error| error.to_string())?;
    Ok(count > 0 && ![b'<', b'{', b'['].contains(&head[0]))
}
