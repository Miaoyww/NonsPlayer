//! Device-owned playlists. Remote relationships are durable user data, not caches.
mod store;
pub(crate) mod sync;
#[cfg(test)]
mod tests;
use crate::{model::AppResult, Backend};
pub(crate) use store::{
    apply_sync_snapshot, contains, create_local, initialize, local_tracks, playlist, playlist_type,
    playlists, sync_snapshot, tracks, write, Link, Member, Playlist, PlaylistType, ReadPage,
    SyncPlaylist, Write,
};
pub(crate) use sync::SyncJobs;
use tauri::{Emitter, State};

fn rewrite_playlist_covers(
    store: &crate::storage::Store,
    adapters: &crate::music::manager::AdapterManager,
    playlist: &mut Playlist,
) -> AppResult<()> {
    use nons_music_adapter_sdk::cover::{CoverImage, CoverSize};
    if playlist.playlist_type != PlaylistType::Aggregate {
        return Ok(());
    }
    let raw = store::playlist_covers(store, &playlist.id)?;
    let mut covers = Vec::with_capacity(raw.len());
    for (source, cover) in raw {
        let rewritten = match (&source, &cover) {
            (Some(source), CoverImage::Reference(_)) => {
                match crate::music::identity::SourceId::try_from(source.clone()) {
                    Ok(source) => adapters.rewrite_cover_for_source(&source, cover),
                    Err(error) => {
                        crate::infrastructure::diagnostics::warn(
                            "aggregate.cover_source_invalid",
                            error,
                        );
                        CoverImage::default()
                    }
                }
            }
            _ => cover,
        };
        let url = rewritten.url(CoverSize::Original);
        if !url.is_empty() {
            covers.push(url.to_owned());
        }
    }
    playlist.covers = covers;
    Ok(())
}

#[tauri::command]
pub async fn aggregate_play(
    id: String,
    key: Option<String>,
    next: Option<bool>,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<u32> {
    let store = backend.store.clone();
    let (mut tracks, skipped) =
        tauri::async_runtime::spawn_blocking(move || store::queue(&store, &id))
            .await
            .map_err(|e| e.to_string())??;
    for track in &mut tracks {
        backend.music.adapters.rewrite_track_cover(track);
    }
    if tracks.is_empty() {
        if skipped > 0 && !next.unwrap_or(false) {
            backend.player.send(crate::player::Command::Stop)?;
        }
        return Err("歌单中没有可播放的歌曲".into());
    }
    let index = match key {
        Some(key) => tracks
            .iter()
            .position(|t| t.key == key)
            .ok_or("所选歌曲已移除、已排除或不可用")?,
        None => {
            if backend.player.snapshot()?.shuffle && tracks.len() > 1 {
                fastrand::usize(..tracks.len())
            } else {
                0
            }
        }
    };
    backend.player.send(if next.unwrap_or(false) {
        crate::player::Command::PlayNext(tracks)
    } else {
        crate::player::Command::Queue(tracks, index)
    })?;
    if skipped > 0 {
        let _ = app.emit(
            "playback-notice",
            format!("已跳过 {skipped} 首已退出曲库的歌曲。"),
        );
    }
    Ok(skipped)
}

#[tauri::command]
pub async fn aggregate_playlists(backend: State<'_, Backend>) -> AppResult<Vec<Playlist>> {
    let store = backend.store.clone();
    let mut items = tauri::async_runtime::spawn_blocking(move || playlists(&store))
        .await
        .map_err(|e| e.to_string())??;
    for item in &mut items {
        rewrite_playlist_covers(&backend.store, &backend.music.adapters, item)?;
    }
    Ok(items)
}
#[tauri::command]
pub async fn aggregate_playlist(id: String, backend: State<'_, Backend>) -> AppResult<Playlist> {
    let store = backend.store.clone();
    let mut item = tauri::async_runtime::spawn_blocking(move || playlist(&store, &id))
        .await
        .map_err(|e| e.to_string())??;
    rewrite_playlist_covers(&backend.store, &backend.music.adapters, &mut item)?;
    Ok(item)
}

#[tauri::command]
pub async fn aggregate_contains_tracks(
    id: String,
    keys: Vec<String>,
    backend: State<'_, Backend>,
) -> AppResult<Vec<bool>> {
    if keys.len() > store::MAX_TRACKS {
        return Err("一次最多检测 10000 首歌曲".into());
    }
    let store = backend.store.clone();
    tauri::async_runtime::spawn_blocking(move || contains(&store, &id, &keys))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn aggregate_tracks(
    id: String,
    offset: u32,
    excluded: Option<bool>,
    backend: State<'_, Backend>,
) -> AppResult<ReadPage> {
    let store = backend.store.clone();
    let mut page = tauri::async_runtime::spawn_blocking(move || {
        tracks(&store, &id, offset, excluded.unwrap_or(false))
    })
    .await
    .map_err(|e| e.to_string())??;
    for member in &mut page.items {
        backend
            .music
            .adapters
            .rewrite_track_cover(&mut member.track);
    }
    Ok(page)
}
pub(crate) async fn execute_write(
    store: std::sync::Arc<crate::storage::Store>,
    jobs: std::sync::Arc<SyncJobs>,
    app: &tauri::AppHandle,
    request: Write,
) -> AppResult<String> {
    let id = tauri::async_runtime::spawn_blocking(move || {
        // Remove completed links before cancelling their outstanding task.
        let mut active = jobs.active.lock().map_err(|_| "同步状态不可用")?;
        let result = write(&store, &request)?;
        if matches!(request, Write::Delete { .. } | Write::Unlink { .. }) {
            if let Some(job) = active.remove(&result) {
                job.cancel.send_replace(true);
            }
        }
        Ok::<_, String>(result)
    })
    .await
    .map_err(|e| e.to_string())??;
    changed(app, &id);
    Ok(id)
}
#[tauri::command]
pub async fn aggregate_write(
    request: Write,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<String> {
    execute_write(
        backend.store.clone(),
        backend.aggregate.clone(),
        &app,
        request,
    )
    .await
}
pub(crate) fn changed(app: &tauri::AppHandle, id: &str) {
    if let Err(error) = app.emit("aggregate-playlist-updated", id) {
        crate::infrastructure::diagnostics::warn("aggregate.emit", error);
    }
}
