use crate::{
    application::Backend,
    model::{self, AppResult},
    player::Command,
};
use tauri::{Emitter, State};

#[tauri::command]
pub(crate) async fn song_cache_status(
    backend: State<'_, Backend>,
) -> AppResult<crate::playback::song_cache::CacheStatus> {
    let cache = backend.song_cache.clone();
    tauri::async_runtime::spawn_blocking(move || cache.status())
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn set_song_cache_options(
    options: crate::playback::song_cache::CacheOptions,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    let cache = backend.song_cache.clone();
    tauri::async_runtime::spawn_blocking(move || cache.configure(options))
        .await
        .map_err(|error| error.to_string())??;
    app.emit("song-cache-changed", ())
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) async fn clear_song_cache(
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    let cache = backend.song_cache.clone();
    tauri::async_runtime::spawn_blocking(move || cache.clear())
        .await
        .map_err(|error| error.to_string())??;
    app.emit("song-cache-changed", ())
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) fn player_snapshot(
    backend: State<'_, Backend>,
) -> AppResult<crate::playback::publication::PlayerBootstrap> {
    backend.player.bootstrap()
}

#[tauri::command]
pub(crate) fn listening_statistics(
    backend: State<'_, Backend>,
) -> AppResult<crate::model::ListeningStatistics> {
    backend.store.listening_statistics()
}

#[tauri::command]
pub(crate) fn remove_queue_track(
    index: usize,
    key: String,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    backend.player.send(Command::Remove(index, key))
}

#[tauri::command]
pub(crate) fn play_queue(
    keys: Vec<String>,
    index: usize,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    if keys.is_empty() || keys.len() > 10000 || index >= keys.len() {
        return Err("播放队列无效".into());
    }
    let tracks = keys
        .iter()
        .map(|key| backend.store.track(key))
        .collect::<AppResult<Vec<_>>>()?;
    backend.player.send(Command::Queue(tracks, index))
}

#[tauri::command]
pub(crate) fn play_private_fm(keys: Vec<String>, backend: State<'_, Backend>) -> AppResult<()> {
    if keys.is_empty() || keys.len() > 1000 {
        return Err("播放队列无效".into());
    }
    let tracks = keys
        .iter()
        .map(|key| backend.store.track(key))
        .collect::<AppResult<Vec<_>>>()?;
    backend.player.send(Command::FmQueue(tracks))
}

#[tauri::command]
pub(crate) fn append_private_fm(
    session: u64,
    queue_len: usize,
    keys: Vec<String>,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    if keys.is_empty() || keys.len() > 1000 {
        return Err("待添加的歌曲无效".into());
    }
    let tracks = keys
        .iter()
        .map(|key| backend.store.track(key))
        .collect::<AppResult<Vec<_>>>()?;
    backend.player.send(Command::AppendFm {
        session,
        queue_len,
        tracks,
    })
}

#[tauri::command]
pub(crate) fn append_queue(
    keys: Vec<String>,
    play: Option<bool>,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    if keys.is_empty() || keys.len() > 10000 {
        return Err("待添加的歌曲无效".into());
    }
    let tracks = keys
        .iter()
        .map(|key| backend.store.track(key))
        .collect::<AppResult<Vec<_>>>()?;
    backend.player.send(if play.unwrap_or(false) {
        Command::PlayNextNow(tracks)
    } else {
        Command::PlayNext(tracks)
    })
}

#[tauri::command]
pub(crate) fn player_action(action: &str, backend: State<'_, Backend>) -> AppResult<()> {
    let command = match action {
        "toggle" => Command::Toggle,
        "pause" => Command::Pause,
        "resume" => Command::Resume,
        "stop" => Command::Stop,
        "clear" => Command::Clear,
        "next" => Command::Next,
        "previous" => Command::Previous,
        "repeat" => Command::Repeat,
        "shuffle" => Command::Shuffle,
        _ => return Err("播放操作无效".into()),
    };
    backend.player.send(command)
}

#[tauri::command]
pub(crate) fn player_jump(index: usize, backend: State<'_, Backend>) -> AppResult<()> {
    backend.player.send(Command::Jump(index))
}

#[tauri::command]
pub(crate) fn player_retry(
    revision: u64,
    key: String,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    backend.player.send(Command::Retry { revision, key })
}

#[tauri::command]
pub(crate) fn player_seek(position_ms: u64, backend: State<'_, Backend>) -> AppResult<()> {
    backend.player.send(Command::Seek(position_ms))
}

#[tauri::command]
pub(crate) fn player_volume(volume: f64, backend: State<'_, Backend>) -> AppResult<()> {
    backend.player.send(Command::Volume(volume))
}

#[tauri::command]
pub(crate) async fn player_device(
    device_id: Option<String>,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    let player = backend.player.clone();
    tauri::async_runtime::spawn_blocking(move || player.set_device(device_id))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn player_devices(
    backend: State<'_, Backend>,
) -> AppResult<Vec<crate::playback::engine::OutputDevice>> {
    let player = backend.player.clone();
    tauri::async_runtime::spawn_blocking(move || player.output_devices())
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn set_playback_options(
    options: model::PlaybackOptions,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    let player = backend.player.clone();
    tauri::async_runtime::spawn_blocking(move || player.set_options(options))
        .await
        .map_err(|e| e.to_string())?
}
