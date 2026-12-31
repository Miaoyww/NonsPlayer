use crate::{
    application::Backend,
    infrastructure::storage::Store,
    model::{self, AppResult, Track},
    player::Command,
};
use std::sync::Arc;
use tauri::{Emitter, State};

async fn load_tracks_batch(
    store: Arc<Store>,
    adapters: &crate::music::manager::AdapterManager,
    keys: Vec<String>,
) -> AppResult<Vec<Track>> {
    let mut tracks = tokio::task::spawn_blocking(move || -> AppResult<Vec<Track>> {
        let map = store.tracks_by_keys(&keys).map_err(String::from)?;
        let mut tracks = Vec::with_capacity(keys.len());
        for key in &keys {
            let track = map
                .get(key)
                .cloned()
                .ok_or_else(|| "歌曲不存在或已被删除".to_owned())?;
            tracks.push(track);
        }
        Ok(tracks)
    })
    .await
    .map_err(|error| error.to_string())??;
    for track in &mut tracks {
        adapters.rewrite_track_cover(track);
    }
    Ok(tracks)
}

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
pub(crate) async fn waveform_peaks(
    key: String,
    quality: Option<String>,
    backend: State<'_, Backend>,
) -> AppResult<crate::playback::waveform::WaveformResult> {
    if key.trim().is_empty() {
        return Err("歌曲标识无效".into());
    }
    backend.waveforms.peaks(key, quality).await
}

#[tauri::command]
pub(crate) fn player_snapshot(
    backend: State<'_, Backend>,
) -> AppResult<crate::playback::publication::PlayerBootstrap> {
    backend.player.bootstrap()
}

#[tauri::command]
pub(crate) async fn listening_statistics(
    backend: State<'_, Backend>,
) -> AppResult<crate::model::ListeningStatistics> {
    let store = backend.store.clone();
    tokio::task::spawn_blocking(move || store.listening_statistics())
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn listening_days(
    backend: State<'_, Backend>,
) -> AppResult<Vec<crate::infrastructure::storage::ListeningDay>> {
    let store = backend.store.clone();
    tokio::task::spawn_blocking(move || store.listening_days())
        .await
        .map_err(|error| error.to_string())?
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
pub(crate) fn move_queue_track(
    from: usize,
    to: usize,
    key: String,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    backend.player.send(Command::MoveTrack { from, to, key })
}

#[tauri::command]
pub(crate) async fn play_queue(
    keys: Vec<String>,
    index: usize,
    origin: Option<nons_music_adapter_sdk::playback_report::PlaybackOrigin>,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    if keys.is_empty() || keys.len() > 10000 || index >= keys.len() {
        return Err("播放队列无效".into());
    }
    if let Some(origin) = &origin {
        origin.validate().map_err(|e| e.to_string())?;
    }
    let tracks = load_tracks_batch(backend.store.clone(), &backend.music.adapters, keys).await?;
    backend
        .player
        .send(Command::QueueWithOrigin(tracks, index, origin))
}

#[tauri::command]
pub(crate) async fn play_private_fm(
    keys: Vec<String>,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    if keys.is_empty() || keys.len() > 1000 {
        return Err("播放队列无效".into());
    }
    let tracks = load_tracks_batch(backend.store.clone(), &backend.music.adapters, keys).await?;
    backend.player.send(Command::FmQueue(tracks))
}

#[tauri::command]
pub(crate) async fn append_private_fm(
    session: u64,
    queue_len: usize,
    keys: Vec<String>,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    if keys.is_empty() || keys.len() > 1000 {
        return Err("待添加的歌曲无效".into());
    }
    let tracks = load_tracks_batch(backend.store.clone(), &backend.music.adapters, keys).await?;
    backend.player.send(Command::AppendFm {
        session,
        queue_len,
        tracks,
    })
}

#[tauri::command]
pub(crate) async fn append_queue(
    keys: Vec<String>,
    play: Option<bool>,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    if keys.is_empty() || keys.len() > 10000 {
        return Err("待添加的歌曲无效".into());
    }
    let tracks = load_tracks_batch(backend.store.clone(), &backend.music.adapters, keys).await?;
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
    player.set_device_async(device_id).await
}

#[tauri::command]
pub(crate) async fn player_devices(
    backend: State<'_, Backend>,
) -> AppResult<Vec<crate::playback::OutputDevice>> {
    let player = backend.player.clone();
    player.output_devices_async().await
}

#[tauri::command]
pub(crate) async fn set_playback_options(
    options: model::PlaybackOptions,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    let player = backend.player.clone();
    player.set_options_async(options).await
}

#[tauri::command]
pub(crate) fn player_loudness_mode(
    backend: State<'_, Backend>,
) -> AppResult<crate::playback::native_audio::dsp::LoudnessMode> {
    Ok(backend.player.dsp_options()?.loudness.mode)
}

#[tauri::command]
pub(crate) async fn set_player_loudness_mode(
    mode: crate::playback::native_audio::dsp::LoudnessMode,
    backend: State<'_, Backend>,
) -> AppResult<crate::playback::native_audio::dsp::LoudnessMode> {
    let mut options = backend.player.dsp_options()?;
    options.loudness.mode = mode;
    let saved = backend.player.set_dsp_options_async(options).await?;
    Ok(saved.loudness.mode)
}

#[tauri::command]
pub(crate) fn player_dsp(
    backend: State<'_, Backend>,
) -> AppResult<crate::playback::native_audio::dsp::AudioDspOptions> {
    backend.player.dsp_options()
}

#[tauri::command]
pub(crate) async fn set_player_dsp(
    options: crate::playback::native_audio::dsp::AudioDspOptions,
    backend: State<'_, Backend>,
) -> AppResult<crate::playback::native_audio::dsp::AudioDspOptions> {
    backend.player.set_dsp_options_async(options).await
}

#[tauri::command]
pub(crate) fn set_player_dsp_bypass(bypass: bool, backend: State<'_, Backend>) -> AppResult<()> {
    backend.player.set_dsp_bypass(bypass)
}
