use crate::{
    application::Backend,
    infrastructure::{
        diagnostics,
        error::{AppError, TypedResult},
    },
    lyrics::{self, lyric_cache, parser, LyricNotifier, LyricUpdate},
    model::{AppResult, Lyrics, TrackSource},
};
use std::sync::Arc;
use tauri::{Emitter, State};

pub(crate) fn app_notifier(app: tauri::AppHandle) -> LyricNotifier {
    Arc::new(move |update: LyricUpdate| {
        if let Err(error) = app.emit(
            "lyrics-updated",
            serde_json::json!({
                "key": update.track.key,
                "track": update.track,
                "lyrics": update.lyrics,
            }),
        ) {
            diagnostics::warn("lyrics.emit", error);
        }
    })
}

#[allow(dead_code)] // Registered in `application/ipc.rs` in Stage 1.2.
fn effective_offset_ms(
    store: &crate::storage::Store,
    correction: &lyrics::correction::Correction,
) -> AppResult<i64> {
    let global = lyrics::global_offset_ms(store)?;
    Ok(global + i64::from(correction.offset_ms.unwrap_or_default()))
}

#[tauri::command]
pub(crate) async fn local_cache_status(
    backend: State<'_, Backend>,
) -> AppResult<lyric_cache::CacheStatus> {
    let cache = backend.cache.clone();
    tauri::async_runtime::spawn_blocking(move || cache.status())
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn set_local_cache_options(
    options: lyric_cache::CacheOptions,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    let cache = backend.cache.clone();
    tauri::async_runtime::spawn_blocking(move || cache.configure(options))
        .await
        .map_err(|e| e.to_string())??;
    app.emit("lyric-cache-changed", ())
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) async fn clear_local_cache(
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    let cache = backend.cache.clone();
    tauri::async_runtime::spawn_blocking(move || cache.clear())
        .await
        .map_err(|e| e.to_string())??;
    app.emit("lyric-cache-changed", ())
        .map_err(|error| error.to_string())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // Flat IPC arguments retain the existing source-skip contract.
pub(crate) async fn track_lyrics(
    key: String,
    refresh: bool,
    skip_amll: bool,
    skip_qq: bool,
    skip_qrc: Option<bool>,
    skip_netease: Option<bool>,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<Option<Lyrics>> {
    let track = backend.store.track(&key)?;
    backend
        .lyrics
        .get(
            track,
            refresh,
            lyrics::LyricSkips {
                amll: skip_amll,
                qq: skip_qq,
                qrc: skip_qrc.unwrap_or(false),
                netease: skip_netease.unwrap_or(false),
            },
            Some(app_notifier(app)),
        )
        .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments, dead_code)] // Registered in `application/ipc.rs` in Stage 1.2.
pub(crate) async fn track_parsed_lyrics(
    key: String,
    refresh: bool,
    skip_amll: bool,
    skip_qq: bool,
    skip_qrc: Option<bool>,
    skip_netease: Option<bool>,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> TypedResult<Option<parser::ParsedLyrics>> {
    let store = backend.store.clone();
    let lyric_service = backend.lyrics.clone();
    let track = store.track(&key).map_err(AppError::from)?;
    let (sources, correction, offset_ms) = tauri::async_runtime::spawn_blocking({
        let store = store.clone();
        let lyric_service = lyric_service.clone();
        let key = key.clone();
        move || {
            let sources = lyric_service.sources()?;
            let correction = lyric_service.correction(&key)?;
            let offset_ms = effective_offset_ms(&store, &correction)?;
            Ok::<_, String>((sources, correction, offset_ms))
        }
    })
    .await
    .map_err(|error| AppError::Internal(error.to_string()))?
    .map_err(AppError::from)?;
    let base_skips = lyrics::LyricSkips {
        amll: skip_amll,
        qq: skip_qq,
        qrc: skip_qrc.unwrap_or(false),
        netease: skip_netease.unwrap_or(false),
    };
    let Some((_, prepared)) = lyric_service
        .load_online_prepared(
            track,
            refresh,
            sources,
            correction,
            base_skips,
            Some(app_notifier(app)),
        )
        .await
        .map_err(AppError::from)?
    else {
        return Ok(None);
    };
    let parsed =
        tauri::async_runtime::spawn_blocking(move || prepared.into_parsed_lyrics(offset_ms))
            .await
            .map_err(|error| AppError::Internal(error.to_string()))?;
    Ok(Some(parsed))
}

#[tauri::command]
pub(crate) fn bind_local_lyrics(
    key: String,
    netease_id: Option<u64>,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    if netease_id == Some(0) {
        return Err("网易云歌曲 ID 无效".into());
    }
    let mut track = backend.store.track(&key)?;
    match &mut track.source {
        TrackSource::Local { netease_id: id, .. } => *id = netease_id,
        _ => return Err("仅本地音乐需要手动绑定歌词".into()),
    }
    backend.store.save_tracks(&[track])
}

#[tauri::command]
pub(crate) async fn local_track_lyrics(
    key: String,
    skip_embedded: Option<bool>,
    skip_ttml: Option<bool>,
    backend: State<'_, Backend>,
) -> AppResult<Option<Lyrics>> {
    let track = backend.store.track(&key)?;
    lyrics::local_lyrics::get(
        track,
        skip_embedded.unwrap_or(false),
        skip_ttml.unwrap_or(false),
    )
    .await
}

#[tauri::command]
#[allow(dead_code)] // Registered in `application/ipc.rs` in Stage 1.2.
pub(crate) async fn local_track_parsed_lyrics(
    key: String,
    skip_embedded: Option<bool>,
    skip_ttml: Option<bool>,
    backend: State<'_, Backend>,
) -> TypedResult<Option<parser::ParsedLyrics>> {
    let store = backend.store.clone();
    let lyric_service = backend.lyrics.clone();
    let track = store.track(&key).map_err(AppError::from)?;
    let offset_ms = tauri::async_runtime::spawn_blocking(move || {
        let correction = lyric_service.correction(&key)?;
        effective_offset_ms(&store, &correction)
    })
    .await
    .map_err(|error| AppError::Internal(error.to_string()))?
    .map_err(AppError::from)?;
    let Some((_, prepared)) = lyrics::load_local_prepared(
        track,
        skip_embedded.unwrap_or(false),
        skip_ttml.unwrap_or(false),
    )
    .await
    .map_err(AppError::from)?
    else {
        return Ok(None);
    };
    let parsed =
        tauri::async_runtime::spawn_blocking(move || prepared.into_parsed_lyrics(offset_ms))
            .await
            .map_err(|error| AppError::Internal(error.to_string()))?;
    Ok(Some(parsed))
}

#[tauri::command]
pub(crate) fn lyric_sources(backend: State<'_, Backend>) -> AppResult<lyrics::LyricSources> {
    backend.lyrics.sources()
}

#[tauri::command]
pub(crate) fn android_media_lyrics(
    key: String,
    lines: Vec<crate::lyrics::media_metadata::Line>,
) -> AppResult<()> {
    crate::lyrics::media_metadata::validate(&lines)?;
    #[cfg(target_os = "android")]
    {
        static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let sequence = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        crate::platform::android::playback::call(
            "mediaLyrics",
            serde_json::json!({"key": key, "sequence": sequence, "lines": lines}),
        )?;
    }
    #[cfg(not(target_os = "android"))]
    let _ = key;
    Ok(())
}

#[tauri::command]
pub(crate) fn android_media_status() -> AppResult<serde_json::Value> {
    if !cfg!(debug_assertions) {
        return Err("媒体诊断仅供调试构建使用".into());
    }
    #[cfg(target_os = "android")]
    return crate::platform::android::playback::debug_status();
    #[cfg(not(target_os = "android"))]
    Err("仅 Android 支持媒体诊断".into())
}

#[tauri::command]
pub(crate) fn set_lyric_sources(
    sources: lyrics::LyricSources,
    backend: State<'_, Backend>,
    app: tauri::AppHandle,
) -> AppResult<()> {
    backend.lyrics.set_sources(sources.clone())?;
    let _ = app.emit("lyric-sources-changed", sources);
    Ok(())
}

#[tauri::command]
pub(crate) fn set_lyric_endpoints(
    endpoints: Vec<String>,
    platform: Option<String>,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    backend.lyrics.set_endpoints(platform, endpoints)?;
    app.emit("lyric-cache-changed", ())
        .map_err(|error| error.to_string())
}
