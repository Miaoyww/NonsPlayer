use super::history::PlaybackHistory;
use super::publication::{PlayerBootstrap, Publication};
use super::thumbar::ThumbarControls;
use crate::model::RepeatMode;
use crate::{
    media::{MediaControls, MediaCover},
    model::{
        AppResult, PlaybackMode, PlaybackOptions, PlaybackStatus, PlayerSnapshot, ResolvedTrack,
        Track, TrackSource,
    },
    music::{manager::ResourceTicket, service::MusicService},
    storage::{DownloadedLocal, Store},
};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc, Mutex, RwLock,
    },
    time::{Duration, Instant},
};
use tauri::{Emitter, Manager};

mod cache;
mod command;
mod device;
mod failure;
mod feedback;
mod load;
mod publish;
mod run;

pub enum Command {
    SourceAttempt {
        generation: u64,
        index: usize,
        key: String,
        source: crate::music::manager::PlaybackSource,
    },
    SelectSource {
        revision: u64,
        selection: crate::music::service::PlaybackSelection,
        reply: tokio::sync::oneshot::Sender<AppResult<()>>,
    },
    SetPlaybackMode {
        revision: u64,
        mode: PlaybackMode,
        reply: tokio::sync::oneshot::Sender<AppResult<()>>,
    },
    #[cfg(target_os = "android")]
    Media {
        command: Box<Command>,
        reply:
            tokio::sync::oneshot::Sender<AppResult<crate::platform::android::playback::Snapshot>>,
    },
    Collection {
        entity: crate::music::identity::EntityRef,
        track: Option<Box<Track>>,
        cached: Option<crate::music::collections::CachedCollection>,
        scope: String,
        fallback_cover: String,
        reply: tokio::sync::oneshot::Sender<AppResult<bool>>,
    },
    CollectionReady {
        serial: u64,
        scope: String,
        prefix: Vec<String>,
        entity: crate::music::identity::EntityRef,
        fallback_cover: String,
        result: AppResult<(Vec<Track>, bool)>,
        reply: tokio::sync::oneshot::Sender<AppResult<bool>>,
    },
    Queue(Vec<Track>, usize),
    RefreshTrack(Track),
    FmQueue(Vec<Track>),
    AppendFm {
        session: u64,
        queue_len: usize,
        tracks: Vec<Track>,
    },
    PlayNext(Vec<Track>),
    PlayNextNow(Vec<Track>),
    Jump(usize),
    JumpTrack {
        queue_revision: u64,
        key: String,
    },
    SetShuffle {
        queue_revision: u64,
        value: bool,
    },
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    SetShuffleNow(bool),
    SetRepeat {
        queue_revision: u64,
        mode: RepeatMode,
    },
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    SetRepeatNow(RepeatMode),
    External {
        command: Box<Command>,
        reply: tokio::sync::oneshot::Sender<AppResult<()>>,
    },
    Retry {
        revision: u64,
        key: String,
    },
    Pause,
    Toggle,
    Resume,
    Stop,
    Clear,
    Remove(usize, String),
    Next,
    Previous,
    Repeat,
    Shuffle,
    Seek(u64),
    Volume(f64),
    Theme(tauri::Theme),
    Device(Option<String>, mpsc::Sender<AppResult<()>>),
    OutputDevices(mpsc::Sender<AppResult<Vec<super::engine::OutputDevice>>>),
    #[cfg_attr(not(windows), allow(dead_code))]
    DefaultDeviceChanged,
    Options(PlaybackOptions, mpsc::Sender<AppResult<()>>),
    Resolved {
        generation: u64,
        index: usize,
        key: String,
        quality: String,
        result: Box<AppResult<crate::music::service::ResolvedPlayback>>,
        next: bool,
    },
    Shutdown,
}

fn next_available(
    state: &PlayerSnapshot,
    failed: &std::collections::HashSet<String>,
) -> Option<usize> {
    let current = state.index?;
    let count = state.queue.len();
    let slot = if state.shuffle {
        state.shuffle_order.iter().position(|i| *i == current)?
    } else {
        current
    };
    for step in 1..=count {
        let candidate = slot + step;
        if candidate >= count
            && !state.shuffle
            && state.repeat_mode == crate::model::RepeatMode::Off
        {
            break;
        }
        let index = if state.shuffle {
            *state.shuffle_order.get(candidate % count)?
        } else {
            candidate % count
        };
        if !failed.contains(&state.queue[index].key) {
            return Some(index);
        }
    }
    None
}

fn skipped_notice(title: &str, error: &str) -> String {
    format!("「{title}」无法播放：{error}，已跳到下一首")
}

fn previous_command(state: &PlayerSnapshot) -> Option<Command> {
    state.current()?;
    // Manual navigation always selects a queue entry, regardless of position.
    // Jump goes through load(), invalidating pending preload work.
    state.previous().map(Command::Jump)
}

fn set_shuffle(state: &mut PlayerSnapshot, value: bool) {
    if state.shuffle != value {
        state.toggle_shuffle(state.index);
    }
}

fn set_repeat(state: &mut PlayerSnapshot, mode: RepeatMode) {
    if state.repeat_mode == mode {
        return;
    }
    state.repeat_mode = mode;
    if mode != RepeatMode::Off {
        state.shuffle = false;
        state.shuffle_order = Arc::default();
    }
}

fn collection_start_index(count: usize, shuffle: bool) -> usize {
    if shuffle && count > 1 {
        fastrand::usize(..count)
    } else {
        0
    }
}

fn retry_position(state: &PlayerSnapshot, revision: u64, key: &str) -> Option<(usize, u64)> {
    if state.revision != revision
        || state.current()?.key != key
        || !matches!(
            state.status,
            PlaybackStatus::Stopped | PlaybackStatus::Error
        )
    {
        return None;
    }
    Some((state.index?, state.position_ms))
}

const MAX_RESOURCE_RETRIES: u8 = 3;
const PLAYBACK_RESOLVE_TIMEOUT: Duration = Duration::from_secs(15);
const BUFFERING_RETRY_TIMEOUT: Duration = Duration::from_secs(10);
const INITIAL_BUFFERING_RETRY_TIMEOUT: Duration = Duration::from_secs(15);

struct CacheTaskGuard(Arc<AtomicBool>);

impl Drop for CacheTaskGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn resource_retry_allowed(
    retryable: bool,
    mode: Option<PlaybackMode>,
    current_key: Option<&str>,
    retried: Option<(&str, u8)>,
) -> bool {
    retryable
        && mode.is_some_and(|mode| mode != PlaybackMode::Local)
        && current_key.is_some_and(|key| {
            retried
                .filter(|(retried_key, _)| *retried_key == key)
                .is_none_or(|(_, attempts)| attempts < MAX_RESOURCE_RETRIES)
        })
}

fn prefers_local(
    track: &Track,
    selection: Option<&crate::music::service::PlaybackSelection>,
    stream_override: bool,
) -> bool {
    matches!(track.source, TrackSource::Online { .. })
        && !stream_override
        && !selection.is_some_and(|selection| selection.streaming)
}

fn restore_player(mut state: PlayerSnapshot) -> PlayerSnapshot {
    // Android volume and output routing are controlled by the system, including for older saved sessions.
    if cfg!(target_os = "android") {
        state.volume = 1.0;
        state.device_id = None;
    }
    state.deduplicate_queue();
    state.status = PlaybackStatus::Stopped;
    state.error = None;
    state.media_error = None;
    state.revision = 0;
    state.actual_quality = None;
    state.playback_source = None;
    state.playback_mode = None;
    state.local_playback_available = false;
    state.local_playback_quality = None;
    if let Some(track) = state.current() {
        if track.duration_ms > 0 {
            state.duration_ms = track.duration_ms;
        }
        if state.duration_ms > 0 {
            state.position_ms = state.position_ms.min(state.duration_ms);
        }
    } else {
        state.index = None;
        state.position_ms = 0;
        state.duration_ms = 0;
    }
    state.restore_shuffle_order();
    state
}

fn should_autoplay_on_startup(state: &PlayerSnapshot) -> bool {
    state.playback_options.autoplay
        && state.status == PlaybackStatus::Stopped
        && state.current().is_some()
}

fn stored_options(store: &Store, fallback: PlaybackOptions) -> AppResult<PlaybackOptions> {
    Ok(match store.setting("playbackOptions")? {
        Some(value) => serde_json::from_str(&value)
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("playback.restore.decode_options", error);
            })
            .unwrap_or(fallback),
        None => fallback,
    })
}

pub struct Player {
    sender: SyncSender<Command>,
    snapshot: Arc<RwLock<Publication>>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    device_monitor: Mutex<Option<super::native_audio::OutputDeviceMonitor>>,
    history: Arc<PlaybackHistory>,
}

struct Prepared {
    generation: u64,
    index: usize,
    resolved: ResolvedTrack,
    resource: Option<Arc<ResourceTicket>>,
    source: Option<crate::music::manager::PlaybackSource>,
}

impl Player {
    pub fn start(
        app: tauri::AppHandle,
        store: Arc<Store>,
        music: Arc<MusicService>,
        song_cache: Arc<crate::playback::song_cache::SongCache>,
        hwnd: isize,
        cover_runtime: crate::infrastructure::covers::CoverRuntime,
    ) -> AppResult<Self> {
        let mut restored = store
            .setting("player")?
            .and_then(|s| {
                serde_json::from_str::<PlayerSnapshot>(&s)
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "playback.restore.decode_snapshot",
                            error,
                        );
                    })
                    .ok()
            })
            .map(restore_player)
            .unwrap_or_default();
        restored.playback_options = stored_options(&store, restored.playback_options)?;
        restored.device_id = store
            .setting("webAudioDevice")?
            .and_then(|value| {
                serde_json::from_str(&value)
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "playback.restore.decode_web_audio_device",
                            error,
                        );
                    })
                    .ok()
            })
            .flatten();
        let snapshot = Arc::new(RwLock::new(Publication::new(restored)));
        let shared = Arc::clone(&snapshot);
        let history = PlaybackHistory::start(Arc::clone(&store));
        let actor_history = Arc::clone(&history);
        let (sender, receiver) = mpsc::sync_channel(64);
        let actor_sender = sender.clone();
        let device_monitor = super::native_audio::OutputDeviceMonitor::start(sender.clone());
        let media_cover_runtime = cover_runtime.clone();
        let thumbar = app
            .get_webview_window("main")
            .ok_or_else(|| "主窗口不可用".to_string())
            .and_then(|window| ThumbarControls::new(&window, sender.clone(), cover_runtime));
        let thread = std::thread::Builder::new()
            .name("nons-audio".into())
            .spawn(move || {
                #[cfg(windows)]
                let _com = super::native_audio::ComScope::initialize();
                let result = Actor::new(
                    app.clone(),
                    store,
                    music,
                    song_cache,
                    actor_history,
                    shared.clone(),
                    actor_sender,
                    hwnd,
                    thumbar,
                    media_cover_runtime,
                );
                match result {
                    Ok(mut actor) => actor.run(receiver),
                    Err(error) => {
                        if let Ok(mut state) = (shared.write()).inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "playback.start.failure_state_lock",
                                error,
                            );
                        }) {
                            let mut failed = state.snapshot.clone();
                            failed.status = PlaybackStatus::Error;
                            failed.error = Some(error);
                            let (event, _, progress) = state.update(&failed);
                            let _ = (app.emit("player-state", event)).inspect_err(|error| {
                                crate::infrastructure::diagnostics::warn("app.emit", error);
                            });
                            if let Some(progress) = progress {
                                let _ =
                                    (app.emit("player-progress", progress)).inspect_err(|error| {
                                        crate::infrastructure::diagnostics::warn("app.emit", error);
                                    });
                            }
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            sender,
            snapshot,
            thread: Mutex::new(Some(thread)),
            device_monitor: Mutex::new(Some(device_monitor)),
            history,
        })
    }

    pub fn send(&self, command: Command) -> AppResult<()> {
        self.sender.try_send(command).map_err(|error| match error {
            mpsc::TrySendError::Full(_) => "播放核心忙碌，请稍后重试".into(),
            mpsc::TrySendError::Disconnected(_) => self
                .snapshot
                .read()
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "playback.send.failure_state_read",
                        error,
                    );
                })
                .ok()
                .and_then(|state| state.snapshot.error.clone())
                .unwrap_or_else(|| "播放核心不可用，请重启应用".into()),
        })
    }

    pub async fn send_external(&self, command: Command) -> AppResult<()> {
        let (reply, receiver) = tokio::sync::oneshot::channel();
        self.send(Command::External {
            command: Box::new(command),
            reply,
        })?;
        tokio::time::timeout(Duration::from_secs(5), receiver)
            .await
            .map_err(|_| "播放核心命令处理超时".to_string())?
            .map_err(|_| "播放核心未返回命令结果".to_string())?
    }

    pub fn theme_changed(&self, theme: tauri::Theme) {
        let _ = (self.sender.try_send(Command::Theme(theme))).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("playback.theme.enqueue", error);
        });
    }

    pub fn snapshot(&self) -> AppResult<PlayerSnapshot> {
        self.snapshot
            .read()
            .map(|s| s.snapshot.clone())
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("playback.snapshot.read", error);
            })
            .map_err(|_| "播放状态不可用".into())
    }

    pub fn bootstrap(&self) -> AppResult<PlayerBootstrap> {
        self.snapshot
            .read()
            .map(|s| s.bootstrap())
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("playback.bootstrap.read", error);
            })
            .map_err(|_| "播放状态不可用".into())
    }

    pub fn set_device(&self, id: Option<String>) -> AppResult<()> {
        let (sender, receiver) = mpsc::channel();
        self.send(Command::Device(id, sender))?;
        receiver
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "切换音频设备超时".to_string())?
    }

    pub fn set_options(&self, options: PlaybackOptions) -> AppResult<()> {
        let (sender, receiver) = mpsc::channel();
        self.send(Command::Options(options, sender))?;
        receiver
            .recv_timeout(Duration::from_secs(3))
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("playback.options.reply_timeout", error);
            })
            .map_err(|_| "保存播放设置超时".to_string())?
    }

    pub fn output_devices(&self) -> AppResult<Vec<super::engine::OutputDevice>> {
        let (sender, receiver) = mpsc::channel();
        self.send(Command::OutputDevices(sender))?;
        receiver
            .recv_timeout(Duration::from_secs(5))
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("playback.devices.reply_timeout", error);
            })
            .map_err(|_| "读取音频设备超时".to_string())?
    }

    pub fn autoplay_on_startup(&self) -> AppResult<()> {
        let should_autoplay = {
            let state = self
                .snapshot
                .read()
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("playback.autoplay.state_read", error);
                })
                .map_err(|_| "播放状态不可用")?;
            should_autoplay_on_startup(&state.snapshot)
        };
        if should_autoplay {
            self.send(Command::Resume)?;
        }
        Ok(())
    }

    pub fn shutdown(&self) {
        if let Ok(mut monitor) = (self.device_monitor.lock()).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn(
                "playback.shutdown.device_monitor_lock",
                error,
            );
        }) {
            monitor.take();
        }
        let _ = (self.sender.send(Command::Shutdown)).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("playback.shutdown.enqueue", error);
        });
        if let Ok(mut thread) = (self.thread.lock()).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("playback.shutdown.thread_lock", error);
        }) {
            if let Some(thread) = thread.take() {
                let _ = (thread.join()).inspect_err(|error| {
                    let reason = error
                        .downcast_ref::<String>()
                        .map(String::as_str)
                        .or_else(|| error.downcast_ref::<&str>().copied())
                        .unwrap_or("audio worker panicked with a non-text payload");
                    crate::infrastructure::diagnostics::warn("audio.join", reason);
                });
            }
        }
        self.history.shutdown();
    }
}

struct Actor {
    audio_engine: super::engine::AudioEngine,
    selections: std::collections::BTreeMap<String, crate::music::service::PlaybackSelection>,
    stream_overrides: std::collections::BTreeSet<String>,
    app: tauri::AppHandle,
    store: Arc<Store>,
    history: Arc<PlaybackHistory>,
    music: Arc<MusicService>,
    song_cache: Arc<crate::playback::song_cache::SongCache>,
    shared: Arc<RwLock<Publication>>,
    sender: SyncSender<Command>,
    state: PlayerSnapshot,
    media: Option<MediaControls>,
    thumbar: Option<ThumbarControls>,
    desired_playing: bool,
    failed_keys: std::collections::HashSet<String>,
    resource_retry: Option<(String, u8)>,
    current_from_cache: bool,
    current_cache_quality: Option<String>,
    generation: Arc<AtomicU64>,
    prepared: Arc<Mutex<Option<Prepared>>>,
    current_job: Option<tauri::async_runtime::JoinHandle<()>>,
    collection_job: Option<tauri::async_runtime::JoinHandle<()>>,
    collection_request: super::collection::CollectionRequest,
    next_job: Option<tauri::async_runtime::JoinHandle<()>>,
    next_cache_job: Option<tauri::async_runtime::JoinHandle<()>>,
    next_cache_key: Option<String>,
    next_cache_running: Arc<AtomicBool>,
    next_attempt: Option<Instant>,
    next_attempts: u8,
    buffering_since: Option<Instant>,
    last_tick: Instant,
    last_save: Instant,
    listen_last: Instant,
    listen_pending_ms: u64,
    play_instance_id: String,
    recorded_instance_id: Option<String>,
}
impl Actor {
    fn download_mapping(&self, track: &Track) -> Option<DownloadedLocal> {
        if matches!(track.source, TrackSource::Local { .. }) {
            return None;
        }
        self.store
            .download_local(&track.key)
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("playback.local_download", error);
            })
            .ok()
            .flatten()
    }

    fn local_playback(&self, track: &Track) -> Option<DownloadedLocal> {
        self.download_mapping(track)
            .filter(|local| std::path::Path::new(&local.path).is_file())
    }

    fn refresh_local_playback(&mut self) {
        let local = self
            .state
            .current()
            .and_then(|track| self.local_playback(track));
        self.state.local_playback_available = local.is_some();
        self.state.local_playback_quality = local.and_then(|local| local.quality);
    }

    fn local_track(track: &Track, path: &str) -> Track {
        let mut local = track.clone();
        local.source = TrackSource::Local {
            path: path.to_owned(),
            netease_id: track.netease_id(),
            cue: None,
        };
        local
    }
}

#[cfg(test)]
mod tests;
