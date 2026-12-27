use super::{api::ApiError, dto::LyricsAsset, settings};
use crate::{
    application::Backend,
    infrastructure::diagnostics,
    lyrics::{
        self,
        parser::{self, GeneratedTtml, PreparedLyrics},
        LoadLyricsError, LocalLyricSource, LyricSkips, TrackFingerprint,
    },
    model::{Lyrics, Track, TrackSource},
};
use axum::http::StatusCode;
use futures_util::FutureExt;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    panic::AssertUnwindSafe,
    sync::{Arc, LazyLock, Mutex as StdMutex},
    time::Duration,
};
use tauri::Manager;
use tokio::sync::{Mutex, Notify, Semaphore};

static CONVERSIONS: Semaphore = Semaphore::const_new(2);
static IN_FLIGHT: LazyLock<Mutex<HashMap<String, Arc<Flight>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

struct Flight {
    done: Notify,
    result: StdMutex<Option<Result<Option<LyricsAsset>, Failure>>>,
}

#[derive(Clone)]
struct Failure {
    status: StatusCode,
    code: &'static str,
    message: &'static str,
}

impl Failure {
    fn unavailable() -> Self {
        Self {
            status: StatusCode::SERVICE_UNAVAILABLE,
            code: "unavailable",
            message: "歌词暂时不可用",
        }
    }

    fn stale() -> Self {
        Self {
            status: StatusCode::CONFLICT,
            code: "stale_track",
            message: "当前曲目已变化",
        }
    }

    fn api_error(self) -> ApiError {
        ApiError {
            status: self.status,
            code: self.code,
            message: self.message,
        }
    }
}

impl From<LoadLyricsError> for Failure {
    fn from(error: LoadLyricsError) -> Self {
        match error {
            LoadLyricsError::Unavailable(message) => {
                diagnostics::warn("open_api.lyrics.unavailable", message);
                Self::unavailable()
            }
            LoadLyricsError::Parse(error) => {
                diagnostics::warn("open_api.lyrics.parse", error);
                Self::unavailable()
            }
        }
    }
}

pub(crate) async fn load(
    app: &tauri::AppHandle,
    track: Track,
) -> Result<Option<LyricsAsset>, ApiError> {
    let requested = TrackFingerprint::of(&track);
    let (cache, cache_global_generation) = {
        let backend = app.state::<Backend>();
        (backend.cache.clone(), backend.cache.global_generation())
    };
    let mut fingerprint = Sha256::new();
    requested.hash_into(&mut fingerprint).map_err(|error| {
        diagnostics::warn("open_api.lyrics.track.fingerprint", error);
        Failure::unavailable().api_error()
    })?;
    fingerprint.update(cache_global_generation.to_le_bytes());
    let key = format!("{:x}", fingerprint.finalize());
    let (flight, leader) = {
        let mut flights = IN_FLIGHT.lock().await;
        if let Some(flight) = flights.get(&key) {
            (flight.clone(), false)
        } else {
            let flight = Arc::new(Flight {
                done: Notify::new(),
                result: StdMutex::new(None),
            });
            flights.insert(key.clone(), flight.clone());
            (flight, true)
        }
    };

    if leader {
        let app = app.clone();
        let spawned = flight.clone();
        let spawned_key = key.clone();
        tauri::async_runtime::spawn(async move {
            let result = match tokio::time::timeout(
                Duration::from_secs(30),
                AssertUnwindSafe(load_inner(
                    app,
                    track,
                    requested,
                    cache,
                    cache_global_generation,
                ))
                .catch_unwind(),
            )
            .await
            {
                Ok(Ok(result)) => result,
                Ok(Err(panic)) => {
                    diagnostics::warn(
                        "open_api.lyrics.panic",
                        panic
                            .downcast_ref::<&str>()
                            .copied()
                            .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
                            .unwrap_or("lyrics loader panicked"),
                    );
                    Err(Failure::unavailable())
                }
                Err(_) => {
                    diagnostics::warn("open_api.lyrics.timeout", "lyrics load exceeded 30s");
                    Err(Failure::unavailable())
                }
            };
            if let Ok(mut slot) = spawned.result.lock() {
                *slot = Some(result);
            } else {
                diagnostics::warn("open_api.lyrics.flight.lock", "flight result lock poisoned");
            }
            {
                let mut flights = IN_FLIGHT.lock().await;
                if flights
                    .get(&spawned_key)
                    .is_some_and(|current| Arc::ptr_eq(current, &spawned))
                {
                    flights.remove(&spawned_key);
                }
            }
            spawned.done.notify_waiters();
        });
    }

    loop {
        let mut notified = Box::pin(flight.done.notified());
        notified.as_mut().enable();
        if let Ok(slot) = flight.result.lock() {
            if let Some(result) = slot.as_ref() {
                return result.clone().map_err(Failure::api_error);
            }
        }
        notified.await;
    }
}

async fn load_inner(
    app: tauri::AppHandle,
    track: Track,
    requested: TrackFingerprint,
    cache: Arc<lyrics::lyric_cache::LyricCache>,
    cache_global_generation: u64,
) -> Result<Option<LyricsAsset>, Failure> {
    let permit = tokio::time::timeout(Duration::from_secs(5), CONVERSIONS.acquire())
        .await
        .map_err(|_| Failure {
            status: StatusCode::TOO_MANY_REQUESTS,
            code: "busy",
            message: "歌词转换繁忙",
        })?
        .map_err(|_| Failure::unavailable())?;

    let (store, lyric_service) = {
        let backend = app.state::<Backend>();
        (backend.store.clone(), backend.lyrics.clone())
    };
    let key = track.key.clone();
    let settings_service = lyric_service.clone();
    let (correction, sources) = tauri::async_runtime::spawn_blocking(move || {
        Ok::<_, String>((
            settings_service.correction(&key)?,
            settings_service.sources()?,
        ))
    })
    .await
    .map_err(|error| {
        diagnostics::warn("open_api.lyrics.settings.join", error);
        Failure::unavailable()
    })?
    .map_err(|error| {
        diagnostics::warn("open_api.lyrics.settings", &error);
        Failure::unavailable()
    })?;

    let local_mode = matches!(track.source, TrackSource::Local { .. })
        && sources.local_source == LocalLyricSource::Local
        && correction.local_ttml.is_none()
        && correction.candidate.is_none()
        && correction.source.is_none();
    let outcome = if local_mode {
        lyrics::load_local_prepared(track.clone(), false, false)
            .await
            .map_err(Failure::from)?
    } else {
        let base_skips = LyricSkips {
            amll: false,
            qq: false,
            qrc: false,
            netease: false,
        };
        let notifier = lyrics::commands::app_notifier(app.clone());
        lyric_service
            .load_online_prepared(
                track.clone(),
                false,
                sources.clone(),
                correction,
                base_skips,
                Some(notifier),
            )
            .await
            .map_err(Failure::from)?
    };
    // Online absence returns Ok(None) so /v1/lyrics maps both local and online misses to HTTP 404.
    let Some((lyrics, prepared)) = outcome else {
        return Ok(None);
    };
    let generated = generate_blocking(prepared).await?;

    let final_store = store.clone();
    let final_service = lyric_service.clone();
    let final_track_key = track.key.clone();
    let final_sources = sources.clone();
    let final_result = tauri::async_runtime::spawn_blocking(move || {
        if cache.global_generation() != cache_global_generation {
            return Ok::<_, String>(Err(Failure::stale()));
        }
        let current = final_store.track(&final_track_key)?;
        if !requested.matches(&current) {
            return Ok(Err(Failure::stale()));
        }
        let current_sources = final_service.sources()?;
        if current_sources.local_source != final_sources.local_source
            || current_sources.amll != final_sources.amll
            || current_sources.qq != final_sources.qq
        {
            return Ok(Err(Failure::stale()));
        }
        let correction = final_service.correction(&final_track_key)?;
        Ok(Ok((settings::read(&final_store)?, correction)))
    })
    .await
    .map_err(|error| {
        diagnostics::warn("open_api.lyrics.offset.join", error);
        Failure::unavailable()
    })?
    .map_err(|error| {
        diagnostics::warn("open_api.lyrics.offset", &error);
        Failure::unavailable()
    })??;
    let (global_offset, correction) = final_result;
    let effective_offset = global_offset + i64::from(correction.offset_ms.unwrap_or_default());
    drop(permit);
    Ok(Some(asset(lyrics, generated, effective_offset)))
}

async fn generate_blocking(prepared: PreparedLyrics) -> Result<GeneratedTtml, Failure> {
    tauri::async_runtime::spawn_blocking(move || prepared.generate_ttml())
        .await
        .map_err(|error| {
            diagnostics::warn("open_api.lyrics.generate.join", error);
            Failure::unavailable()
        })?
        .map_err(|error: parser::ConversionError| {
            diagnostics::warn(
                &format!("open_api.lyrics.generate.{}", error.stage.as_str()),
                &error.detail,
            );
            Failure::unavailable()
        })
}

fn asset(lyrics: Lyrics, generated: GeneratedTtml, offset: i64) -> LyricsAsset {
    let profile = "nons-amll-v1".to_owned();
    let mut etag_hash = Sha256::new();
    etag_hash.update(generated.content.as_bytes());
    etag_hash.update(profile.as_bytes());
    LyricsAsset {
        body: generated.content,
        source: lyrics.source,
        profile,
        effective_offset_ms: offset,
        etag: format!("{:x}", etag_hash.finalize()),
    }
}
