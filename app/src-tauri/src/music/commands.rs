use crate::{
    application::Backend,
    model::{AppResult, Track},
    player::Command,
    plugins,
};
use std::sync::Arc;
use tauri::State;

#[tauri::command]
pub(crate) fn music_sources(
    backend: State<'_, Backend>,
) -> crate::music::MusicResult<Vec<crate::music::adapter::SourceDescriptor>> {
    backend.music.adapters.descriptors()
}

#[tauri::command]
pub(crate) fn music_context(
    source: crate::music::identity::SourceId,
    backend: State<'_, Backend>,
) -> crate::music::MusicResult<String> {
    backend.music.adapters.cache_identity(&source)
}

#[tauri::command]
pub(crate) async fn music_query(
    source: crate::music::identity::SourceId,
    request: crate::music::business::BusinessRequest,
    scope: String,
    refresh: Option<bool>,
    backend: State<'_, Backend>,
) -> crate::music::MusicResult<crate::music::business::BusinessResponse> {
    if request.is_write() {
        return Err(crate::music::ErrorCode::PermissionDenied.into());
    }
    if backend.music.adapters.cache_identity(&source)? != scope {
        return Err(crate::music::ErrorCode::StaleContext.into());
    }
    let response = backend
        .music
        .query(&source, &request, refresh.unwrap_or(false))
        .await?;
    if backend.music.adapters.cache_identity(&source)? != scope {
        return Err(crate::music::ErrorCode::StaleContext.into());
    }
    Ok(response)
}

#[tauri::command]
pub(crate) async fn music_playlist_contains(
    source: crate::music::identity::SourceId,
    playlist: crate::music::identity::EntityRef,
    tracks: Vec<crate::music::identity::EntityRef>,
    scope: String,
    refresh: Option<bool>,
    backend: State<'_, Backend>,
) -> crate::music::MusicResult<Vec<bool>> {
    if backend.music.adapters.cache_identity(&source)? != scope {
        return Err(crate::music::ErrorCode::StaleContext.into());
    }
    let response = backend
        .music
        .playlist_contains(&source, &playlist, &tracks, refresh.unwrap_or(false))
        .await?;
    if backend.music.adapters.cache_identity(&source)? != scope {
        return Err(crate::music::ErrorCode::StaleContext.into());
    }
    Ok(response)
}

#[tauri::command]
pub(crate) async fn music_read_track(
    reference: crate::music::identity::EntityRef,
    scope: String,
    backend: State<'_, Backend>,
) -> crate::music::MusicResult<crate::music::identity::MusicTrack> {
    if backend.music.adapters.cache_identity(&reference.source)? != scope {
        return Err(crate::music::ErrorCode::StaleContext.into());
    }
    let track = backend.music.adapters.read_track(&reference).await?;
    if backend.music.adapters.cache_identity(&reference.source)? != scope {
        return Err(crate::music::ErrorCode::StaleContext.into());
    }
    Ok(track)
}

#[tauri::command]
pub(crate) async fn music_queue_tracks(
    source: crate::music::identity::SourceId,
    scope: String,
    tracks: Vec<crate::music::identity::MusicTrack>,
    backend: State<'_, Backend>,
) -> Result<Vec<Track>, crate::infrastructure::diagnostics::CommandError> {
    if tracks.len() > 100 || tracks.iter().any(|track| track.reference.source != source) {
        return Err(crate::music::ErrorCode::InvalidData.into());
    }
    if backend.music.adapters.cache_identity(&source)? != scope {
        return Err(crate::music::ErrorCode::StaleContext.into());
    }
    let mut tracks = tracks
        .into_iter()
        .map(|mut track| {
            backend.music.adapters.unrewrite_music_track(&mut track);
            Track::from_music(track)
        })
        .collect::<crate::music::MusicResult<Vec<_>>>()?;
    let store = backend.store.clone();
    let to_save = tracks.clone();
    tauri::async_runtime::spawn_blocking(move || store.save_tracks(&to_save))
        .await
        .map_err(|error| {
            crate::infrastructure::diagnostics::internal_error(
                "save_queue_tracks",
                &error.to_string(),
            )
        })?
        .map_err(|error| {
            crate::infrastructure::diagnostics::internal_error("save_queue_tracks", &error)
        })?;
    for track in &mut tracks {
        backend.music.adapters.rewrite_track_cover(track);
    }
    Ok(tracks)
}

#[tauri::command]
pub(crate) async fn music_stored_tracks(
    source: crate::music::identity::SourceId,
    scope: String,
    tracks: Vec<crate::music::identity::MusicTrack>,
    backend: State<'_, Backend>,
) -> crate::music::MusicResult<Vec<Track>> {
    backend
        .music
        .collections
        .as_ref()
        .ok_or(crate::music::ErrorCode::Internal)?
        .stored_tracks(&source, &scope, tracks)
        .await
}

#[tauri::command]
pub(crate) async fn music_queue_track(
    reference: crate::music::identity::EntityRef,
    scope: String,
    backend: State<'_, Backend>,
) -> Result<Track, crate::infrastructure::diagnostics::CommandError> {
    if backend.music.adapters.cache_identity(&reference.source)? != scope {
        return Err(crate::music::ErrorCode::StaleContext.into());
    }
    let music = backend.music.adapters.read_track_raw(&reference).await?;
    let mut track = Track::from_music(music)?;
    if backend.music.adapters.cache_identity(&reference.source)? != scope {
        return Err(crate::music::ErrorCode::StaleContext.into());
    }
    let store = backend.store.clone();
    let to_save = track.clone();
    tauri::async_runtime::spawn_blocking(move || store.save_tracks(std::slice::from_ref(&to_save)))
        .await
        .map_err(|error| {
            crate::infrastructure::diagnostics::internal_error(
                "save_queue_track",
                &error.to_string(),
            )
        })?
        .map_err(|error| {
            crate::infrastructure::diagnostics::internal_error("save_queue_track", &error)
        })?;
    backend.music.adapters.rewrite_track_cover(&mut track);
    Ok(track)
}

#[tauri::command]
pub(crate) async fn music_write(
    source: crate::music::identity::SourceId,
    request: crate::music::business::BusinessRequest,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> crate::music::MusicResult<crate::music::business::BusinessResponse> {
    if !request.is_write() {
        return Err(crate::music::ErrorCode::InvalidData.into());
    }
    let response = backend.music.query(&source, &request, false).await?;
    crate::music::events::emit_write(&app, &source, &request);
    Ok(response)
}

#[tauri::command]
pub(crate) async fn music_account(
    source: crate::music::identity::SourceId,
    request: crate::music::business::AccountRequest,
    backend: State<'_, Backend>,
    plugins: State<'_, Arc<plugins::PluginManager>>,
) -> crate::music::MusicResult<crate::music::business::AccountPresentation> {
    let accounts = backend
        .music
        .accounts
        .as_ref()
        .ok_or(crate::music::ErrorCode::Internal)?;
    let before = accounts.session(&source);
    let result = backend
        .music
        .adapters
        .account(&source, &request, accounts)
        .await;
    if accounts.session(&source) != before {
        backend.music.adapters.notify_session_change(&source);
        plugins.account_changed().await;
    }
    result
}

#[tauri::command]
pub(crate) async fn music_connection(
    source: crate::music::identity::SourceId,
    request: crate::music::connection::ConnectionRequest,
    backend: State<'_, Backend>,
    plugins: State<'_, Arc<plugins::PluginManager>>,
) -> crate::music::MusicResult<crate::music::connection::ConnectionPresentation> {
    let accounts = backend
        .music
        .accounts
        .as_ref()
        .ok_or(crate::music::ErrorCode::Internal)?;
    let before = accounts.session(&source);
    let result = backend
        .music
        .adapters
        .connection(&source, &request, accounts)
        .await;
    if accounts.session(&source) != before {
        backend.music.adapters.notify_session_change(&source);
        plugins.account_changed().await;
    }
    result
}

#[tauri::command]
pub(crate) fn music_current_account(
    source: crate::music::identity::SourceId,
    backend: State<'_, Backend>,
) -> crate::music::MusicResult<Option<crate::music::account::AccountRecord>> {
    backend
        .music
        .accounts
        .as_ref()
        .ok_or(crate::music::ErrorCode::Internal)?
        .current_record(&source)
}

#[tauri::command]
pub(crate) fn music_cancel_login(
    source: crate::music::identity::SourceId,
    key: String,
    backend: State<'_, Backend>,
) -> crate::music::MusicResult<()> {
    backend.music.adapters.cancel_login(&source, &key)
}

#[tauri::command]
pub(crate) fn music_accounts(
    source: crate::music::identity::SourceId,
    backend: State<'_, Backend>,
) -> crate::music::MusicResult<Vec<crate::music::account::AccountRecord>> {
    backend
        .music
        .accounts
        .as_ref()
        .ok_or(crate::music::ErrorCode::Internal)?
        .records(&source)
}

#[tauri::command]
pub(crate) async fn music_select_account(
    reference: crate::music::account::AccountRef,
    backend: State<'_, Backend>,
    plugins: State<'_, Arc<plugins::PluginManager>>,
) -> crate::music::MusicResult<()> {
    let accounts = backend
        .music
        .accounts
        .as_ref()
        .ok_or(crate::music::ErrorCode::Internal)?;
    let selected = reference.clone();
    accounts
        .blocking(move |accounts| accounts.select(&selected))
        .await?;
    backend
        .music
        .adapters
        .notify_session_change(&reference.source);
    plugins.account_changed().await;

    Ok(())
}

#[tauri::command]
pub(crate) async fn music_remove_account(
    reference: crate::music::account::AccountRef,
    backend: State<'_, Backend>,
    plugins: State<'_, Arc<plugins::PluginManager>>,
) -> crate::music::MusicResult<()> {
    let accounts = backend
        .music
        .accounts
        .as_ref()
        .ok_or(crate::music::ErrorCode::Internal)?;
    let before = accounts.session(&reference.source);
    let removed = reference.clone();
    let result = accounts
        .blocking(move |accounts| accounts.remove(&removed))
        .await;
    if result.is_ok()
        || accounts
            .records(&reference.source)?
            .iter()
            .all(|record| record.reference != reference)
    {
        if let Some(collections) = &backend.music.collections {
            collections.remove_account(reference.clone()).await?;
        }
    }
    if accounts.session(&reference.source) != before {
        backend
            .music
            .adapters
            .notify_session_change(&reference.source);
        plugins.account_changed().await;
    }
    result
}

#[tauri::command]
pub(crate) async fn music_play_collection(
    entity: crate::music::identity::EntityRef,
    next: bool,
    key: Option<String>,
    backend: State<'_, Backend>,
) -> AppResult<bool> {
    if entity.kind == crate::music::identity::EntityKind::Track {
        return Err("收藏参数无效".into());
    }
    if next {
        let mut page = backend.music.collection_queue_raw(&entity).await?;
        if entity.kind != crate::music::identity::EntityKind::Playlist
            || backend.music.collections.is_none()
        {
            let store = backend.store.clone();
            let fallback_cover = backend.fallback_cover.clone();
            let mut to_save = page.tracks.clone();
            tauri::async_runtime::spawn_blocking(move || {
                for track in to_save.iter_mut() {
                    if track.cover.is_empty() && track.cover.as_reference().is_none() {
                        track.cover = fallback_cover.clone().into();
                    }
                }
                store.save_tracks(&to_save)?;
                Ok::<_, String>(to_save)
            })
            .await
            .map_err(|error| error.to_string())??
            .into_iter()
            .zip(page.tracks.iter_mut())
            .for_each(|(saved, target)| *target = saved);
        }
        for track in &mut page.tracks {
            backend.music.adapters.rewrite_track_cover(track);
        }
        backend.player.send(Command::PlayNext(page.tracks))?;
        return Ok(page.more);
    }
    let scope = backend
        .music
        .adapters
        .cache_identity(&entity.source)
        .map_err(|e| e.to_string())?;
    let cached = backend.music.cached_collection(&entity).await?;
    let mut track = if let Some(key) = key {
        let store = backend.store.clone();
        Some(
            tauri::async_runtime::spawn_blocking(move || store.track(&key))
                .await
                .map_err(|error| error.to_string())??,
        )
    } else {
        None
    };
    if let Some(track) = track.as_mut() {
        backend.music.adapters.rewrite_track_cover(track);
    }
    let (reply, completion) = tokio::sync::oneshot::channel();
    if track
        .as_ref()
        .is_some_and(|track| track.source_id() != entity.source.as_str())
    {
        return Err("曲目与收藏来源不一致".into());
    }
    backend.player.send(Command::Collection {
        entity,
        track: track.map(Box::new),
        cached,
        scope,
        fallback_cover: backend.fallback_cover.clone(),
        reply,
    })?;
    // Superseded requests are silent; their actor-owned preparation task drops the sender.
    completion.await.unwrap_or(Ok(false))
}

#[tauri::command]
pub(crate) async fn music_options(backend: State<'_, Backend>) -> AppResult<serde_json::Value> {
    let store = backend.store.clone();
    tauri::async_runtime::spawn_blocking(move || -> AppResult<_> {
        Ok(serde_json::json!({
            "quality": store.setting("quality")?.unwrap_or_else(|| "exhigh".into()),
            "allowDowngrade": store.setting("allowDowngrade")?.as_deref() != Some("false")
        }))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn set_music_options(
    quality: String,
    allow_downgrade: bool,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    if !["standard", "higher", "exhigh", "lossless", "hires"].contains(&quality.as_str()) {
        return Err("音质设置无效".into());
    }
    let store = backend.store.clone();
    tauri::async_runtime::spawn_blocking(move || -> AppResult<()> {
        store.set_setting("quality", &quality)?;
        store.set_setting(
            "allowDowngrade",
            if allow_downgrade { "true" } else { "false" },
        )
    })
    .await
    .map_err(|e| e.to_string())?
}
