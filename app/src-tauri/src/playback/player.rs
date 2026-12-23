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

    fn adopt_prepared(
        &mut self,
        next: Prepared,
        position_ms: u64,
        duration_ms: u64,
        handoff: bool,
    ) -> AppResult<()> {
        self.state.index = Some(next.index);
        self.state.revision += 1;
        self.state.position_ms = crate::audio::track_position(self.state.current(), position_ms);
        let duration = if duration_ms > 0 {
            duration_ms
        } else {
            next.resolved.track.duration_ms
        };
        self.state.duration_ms = crate::audio::track_duration(self.state.current(), duration);
        self.state.playback_mode = Some(
            if matches!(next.resolved.track.source, TrackSource::Local { .. }) {
                PlaybackMode::Local
            } else {
                PlaybackMode::Stream
            },
        );
        let current_from_cache = matches!(&next.resolved.track.source, TrackSource::Online { .. })
            && next.resolved.uri.starts_with("file:");
        let current_cache_quality = current_from_cache
            .then(|| next.resolved.quality.clone())
            .flatten();
        self.state.actual_quality = next.resolved.quality;
        self.state.playback_source = next.source;
        self.refresh_local_playback();
        self.state.status = if self.desired_playing {
            PlaybackStatus::Playing
        } else {
            PlaybackStatus::Paused
        };
        self.state.error = None;
        self.resource_retry = None;
        self.current_from_cache = current_from_cache;
        self.current_cache_quality = current_cache_quality;
        self.play_instance_id = uuid::Uuid::new_v4().to_string();
        self.recorded_instance_id = None;
        if handoff {
            self.audio_engine
                .promote_at_end(&self.app, self.state.position_ms)?;
        } else {
            self.audio_engine
                .promote(&self.app, self.state.position_ms)?;
        }
        if self.desired_playing {
            self.record_playback_history();
        }
        self.next_attempt = None;
        self.next_attempts = 0;
        self.next_cache_job = None;
        self.next_cache_key = None;
        self.publish();
        Ok(())
    }

    fn engine_feedback(&mut self, feedback: super::engine::Feedback) -> AppResult<()> {
        use super::engine::FeedbackKind;
        if !self.audio_engine.accepts(&feedback) {
            return Ok(());
        }
        if feedback.kind == FeedbackKind::Stopped {
            return Ok(());
        }
        if self.audio_engine.control().source.is_none() || self.current_job.is_some() {
            return Ok(());
        }
        if feedback.kind == FeedbackKind::DeviceDefault {
            self.state.position_ms =
                crate::audio::track_position(self.state.current(), feedback.position_ms);
            let result = self.select_device(None);
            if let Err(error) = result {
                return self.stop_with_output_error(error);
            }
            return result;
        }
        if feedback.kind == FeedbackKind::OutputStalled {
            {
                log::warn!(
                    target: "nons::playback",
                    "operation=playback_output_recover stage=stalled position_ms={}",
                    self.state.position_ms
                );
                if let Err(error) = self.audio_engine.recover_output(&self.app) {
                    log::warn!(
                        target: "nons::playback",
                        "operation=playback_output_recover stage=reinit_failed reason={}",
                        crate::infrastructure::diagnostics::field(&error)
                    );
                    if let Some(index) = self.state.index {
                        if let Err(error) = self.load_at_internal(
                            index,
                            self.desired_playing,
                            self.state.position_ms,
                            true,
                        ) {
                            self.state.error = Some(error);
                            self.publish();
                        }
                    }
                }
            }
            return Ok(());
        }
        if feedback.kind == FeedbackKind::Transition {
            let control = self.audio_engine.control();
            if control.next.as_ref().map(|n| n.source.as_str()) != feedback.next_source.as_deref() {
                return Ok(());
            }
            let next = self.prepared.lock().map_err(|_| "预加载状态不可用")?.take();
            if let Some(next) = next.filter(|p| {
                self.state.following(false) == Some(p.index)
                    && p.resource
                        .as_ref()
                        .is_none_or(|r| r.check(p.generation).is_ok())
            }) {
                self.adopt_prepared(next, feedback.position_ms, feedback.duration_ms, false)?;
            } else {
                self.audio_engine.cancel_preload(&self.app)?;
            }
            return Ok(());
        }
        if feedback.kind == FeedbackKind::HandoffReady {
            let control = self.audio_engine.control();
            if control.next.as_ref().map(|n| n.source.as_str()) != feedback.next_source.as_deref() {
                return Ok(());
            }
            let next = self.prepared.lock().map_err(|_| "预加载状态不可用")?.take();
            if let Some(next) = next.filter(|p| {
                self.state.following(false) == Some(p.index)
                    && p.resource
                        .as_ref()
                        .is_none_or(|r| r.check(p.generation).is_ok())
            }) {
                let duration = next.resolved.track.duration_ms;
                self.adopt_prepared(next, 0, duration, true)?;
            } else {
                self.audio_engine.cancel_preload(&self.app)?;
            }
            return Ok(());
        }
        if feedback.kind == FeedbackKind::TransitionEnd {
            self.audio_engine.retire()?;
            return Ok(());
        }
        if feedback.kind == FeedbackKind::PreloadError {
            if self
                .audio_engine
                .control()
                .next
                .as_ref()
                .map(|n| n.source.as_str())
                == feedback.next_source.as_deref()
            {
                self.prepared.lock().map_err(|_| "预加载状态不可用")?.take();
                self.audio_engine.cancel_preload(&self.app)?;
            }
            return Ok(());
        }
        self.state.position_ms =
            crate::audio::track_position(self.state.current(), feedback.position_ms);
        if self.state.position_ms >= 1000 && feedback.kind == FeedbackKind::Playing {
            self.failed_keys.clear();
        }
        if feedback.duration_ms > 0 {
            self.state.duration_ms =
                crate::audio::track_duration(self.state.current(), feedback.duration_ms);
        }
        #[cfg(feature = "performance-probe")]
        if feedback.kind == FeedbackKind::Playing && self.desired_playing {
            crate::performance::browser_playing();
        }
        let status = match feedback.kind {
            FeedbackKind::Playing if self.desired_playing => Some(PlaybackStatus::Playing),
            FeedbackKind::Paused if !self.desired_playing => Some(PlaybackStatus::Paused),
            FeedbackKind::Buffering if self.desired_playing => Some(PlaybackStatus::Buffering),
            FeedbackKind::Ended => {
                self.buffering_since = None;
                if self.desired_playing {
                    if let Some(index) = self.state.following(false) {
                        return self.load(index, true);
                    }
                }
                self.desired_playing = false;
                self.state.status = PlaybackStatus::Stopped;
                self.state.position_ms = self.state.duration_ms;
                self.audio_engine.stop(&self.app)?;
                self.publish();
                return Ok(());
            }
            FeedbackKind::Error => {
                self.buffering_since = None;
                if self.current_from_cache {
                    self.current_from_cache = false;
                    if let Some(track) = self.state.current().cloned() {
                        let quality = self
                            .current_cache_quality
                            .take()
                            .unwrap_or_else(|| "default".into());
                        let _ = self.song_cache.remove(&track, &quality).inspect_err(|error| {
                            log::warn!(
                                target: "nons::playback",
                                "operation=playback_song_cache stage=invalidate_failed key={} reason={}",
                                crate::infrastructure::diagnostics::field(&track.key),
                                crate::infrastructure::diagnostics::field(&error.to_string())
                            );
                        });
                    }
                }
                let error = feedback
                    .error
                    .filter(|e| e.len() <= 256)
                    .unwrap_or_else(|| "无法解码或播放此音频".into());
                let current_key = self.state.current().map(|track| track.key.clone());
                let retried = self
                    .resource_retry
                    .as_ref()
                    .map(|(key, attempts)| (key.as_str(), *attempts));
                if resource_retry_allowed(
                    feedback.retryable,
                    self.state.playback_mode,
                    current_key.as_deref(),
                    retried,
                ) {
                    if let (Some(index), Some(track)) =
                        (self.state.index, self.state.current().cloned())
                    {
                        let position = self.state.position_ms;
                        let playing = self.desired_playing;
                        let attempt = retried
                            .filter(|(key, _)| *key == track.key.as_str())
                            .map_or(1, |(_, attempts)| attempts.saturating_add(1));
                        log::warn!(
                            target: "nons::playback",
                            "operation=playback_retry stage=start attempt={attempt} key={} position_ms={position} reason={}",
                            crate::infrastructure::diagnostics::field(&track.key),
                            crate::infrastructure::diagnostics::field(&error),
                        );
                        self.resource_retry = Some((track.key, attempt));
                        return self.load_at_internal(index, playing, position, true);
                    }
                }
                if feedback.retryable
                    && self
                        .state
                        .playback_mode
                        .is_some_and(|mode| mode != PlaybackMode::Local)
                    && current_key.as_deref().is_some_and(|key| {
                        retried.is_some_and(|(retried_key, attempts)| {
                            retried_key == key && attempts >= MAX_RESOURCE_RETRIES
                        })
                    })
                {
                    log::warn!(
                        target: "nons::playback",
                        "operation=playback_retry stage=exhausted key={} position_ms={} reason={}",
                        current_key
                            .as_deref()
                            .map_or("-".into(), crate::infrastructure::diagnostics::field),
                        self.state.position_ms,
                        crate::infrastructure::diagnostics::field(&error),
                    );
                }
                let local = self.state.current().cloned().filter(|track| {
                    self.state.playback_mode == Some(PlaybackMode::Local)
                        && matches!(&track.source, TrackSource::Online { .. })
                        && self.local_playback(track).is_some()
                });
                if let (Some(track), Some(index)) = (local, self.state.index) {
                    log::info!(
                        target: "nons::playback",
                        "operation=playback_local_fallback stage=stream key={} position_ms={} reason={}",
                        crate::infrastructure::diagnostics::field(&track.key),
                        self.state.position_ms,
                        crate::infrastructure::diagnostics::field(&error),
                    );
                    self.stream_overrides.insert(track.key.clone());
                    return self.load_at(index, self.desired_playing, self.state.position_ms);
                }
                self.audio_engine.stop(&self.app)?;
                self.skip_failed(error)?;
                return Ok(());
            }
            FeedbackKind::DeviceError => {
                return self.stop_with_output_error(
                    feedback
                        .error
                        .unwrap_or_else(|| "音频输出设备不可用".into()),
                );
            }
            _ => None,
        };
        if let Some(status) = status {
            if status == PlaybackStatus::Buffering {
                self.buffering_since.get_or_insert_with(Instant::now);
            } else {
                self.buffering_since = None;
            }
            if self.state.status != status {
                self.state.status = status;
                if status == PlaybackStatus::Playing {
                    self.record_playback_history();
                }
                self.publish();
            }
        }
        Ok(())
    }

    fn new(
        app: tauri::AppHandle,
        store: Arc<Store>,
        music: Arc<MusicService>,
        song_cache: Arc<crate::playback::song_cache::SongCache>,
        history: Arc<PlaybackHistory>,
        shared: Arc<RwLock<Publication>>,
        sender: SyncSender<Command>,
        hwnd: isize,
        thumbar: AppResult<ThumbarControls>,
        media_cover_runtime: crate::infrastructure::covers::CoverRuntime,
    ) -> AppResult<Self> {
        let mut state = shared
            .read()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("playback.actor.restore_lock", error);
            })
            .map_err(|_| "播放状态不可用")?
            .snapshot
            .clone();
        let media = match MediaControls::new(
            hwnd,
            sender.clone(),
            Some(MediaCover {
                runtime: media_cover_runtime,
                app: app.clone(),
            }),
        ) {
            Ok(m) => Some(m),
            Err(e) => {
                log::error!(target: "nons::media", "operation=initialize reason={e}");
                state.media_error = Some(format!("系统媒体控制初始化失败：{e}"));
                None
            }
        };
        let thumbar = match thumbar {
            Ok(controls) => Some(controls),
            Err(error) => {
                log::error!(
                    target: "nons::media",
                    "operation=thumbar_initialize reason={error}"
                );
                state
                    .media_error
                    .get_or_insert_with(|| format!("任务栏媒体控制初始化失败：{error}"));
                None
            }
        };
        let prepared = Arc::new(Mutex::new(None::<Prepared>));
        let generation = Arc::new(AtomicU64::new(0));
        let mut audio_engine = super::engine::create(sender.clone())?;
        if let Err(error) = audio_engine.configure(&state) {
            crate::infrastructure::diagnostics::warn("playback.restore.device", error);
            state.device_id = None;
            store.set_setting("webAudioDevice", "null")?;
            audio_engine.configure(&state)?;
        }
        Ok(Self {
            audio_engine,
            selections: Default::default(),
            stream_overrides: Default::default(),
            app,
            store,
            history,
            music,
            song_cache,
            shared,
            sender,
            state,
            media,
            thumbar,
            desired_playing: false,
            failed_keys: Default::default(),
            resource_retry: None,
            current_from_cache: false,
            current_cache_quality: None,
            generation,
            prepared,
            current_job: None,
            collection_job: None,
            collection_request: Default::default(),
            next_job: None,
            next_cache_job: None,
            next_cache_key: None,
            next_cache_running: Arc::new(AtomicBool::new(false)),
            next_attempt: None,
            next_attempts: 0,
            buffering_since: None,
            last_tick: Instant::now(),
            last_save: Instant::now(),
            listen_last: Instant::now(),
            listen_pending_ms: 0,
            play_instance_id: uuid::Uuid::new_v4().to_string(),
            recorded_instance_id: None,
        })
    }

    fn run(&mut self, receiver: Receiver<Command>) {
        self.publish();
        loop {
            match receiver.recv_timeout(Duration::from_millis(20)) {
                Ok(Command::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Ok(command) => {
                    if let Err(error) = self.command(command) {
                        self.state.error = Some(error);
                        self.publish();
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if let Some(feedback) = self.audio_engine.poll() {
                if let Err(error) = self.engine_feedback(feedback) {
                    self.state.error = Some(error);
                    self.publish();
                }
            }
            if self.last_tick.elapsed() >= Duration::from_millis(250) {
                self.tick();
                self.last_tick = Instant::now();
            }
            if self.last_save.elapsed() >= Duration::from_secs(5) {
                if let Err(e) = self.store.save_player(&self.state) {
                    self.state.error = Some(format!("播放记录保存失败：{e}"));
                    self.publish();
                }
                self.last_save = Instant::now();
            }
        }
        self.flush_listening();
        self.cancel_jobs();
        let _ = (self.store.save_player(&self.state)).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("playback.persist.snapshot", error);
        });
    }

    fn command(&mut self, command: Command) -> AppResult<()> {
        if let Command::Retry { revision, key } = &command {
            if retry_position(&self.state, *revision, key).is_none() {
                return Ok(());
            }
        }
        if !matches!(
            &command,
            Command::Resolved { .. }
                | Command::SourceAttempt { .. }
                | Command::CollectionReady { .. }
        ) {
            self.failed_keys.clear();
        }

        #[cfg(target_os = "android")]
        let command = match command {
            Command::Media { command, reply } => {
                let result = self.command(*command);
                let _ = (reply.send(result.clone().map(|_| {
                    crate::platform::android::playback::Snapshot::from_player(&self.state)
                })))
                .inspect_err(|_| {
                    crate::infrastructure::diagnostics::warn(
                        "media.reply.send",
                        "媒体会话响应接收端已关闭",
                    );
                });
                return result;
            }
            command => command,
        };
        if let Command::External { command, reply } = command {
            let result = self.command(*command);
            let validation_error = matches!(
                &result,
                Err(error)
                    if error.contains("播放队列已变化")
                        || error.contains("歌曲不在播放队列")
            );
            if let Err(error) = &result {
                crate::infrastructure::diagnostics::warn("playback.external.command", error);
            }
            let _ = (reply.send(result.clone())).inspect_err(|_| {
                crate::infrastructure::diagnostics::warn(
                    "playback.external.reply",
                    "reply receiver dropped",
                );
            });
            return if validation_error { Ok(()) } else { result };
        }
        if matches!(&command, Command::Toggle) {
            return self.command(if self.desired_playing {
                Command::Pause
            } else {
                Command::Resume
            });
        }
        match &command {
            Command::Queue(queue, index)
                if queue.is_empty() || queue.len() > 10000 || *index >= queue.len() =>
            {
                return Err("播放队列无效，最多支持 10000 首歌曲".into());
            }
            Command::Jump(index) if *index >= self.state.queue.len() => {
                return Err("歌曲不在播放队列中".into());
            }
            Command::JumpTrack { queue_revision, .. }
            | Command::SetShuffle { queue_revision, .. }
            | Command::SetRepeat { queue_revision, .. } => {
                let current = self
                    .shared
                    .read()
                    .map_err(|_| "播放队列版本不可用")?
                    .queue_revision();
                if *queue_revision != current {
                    return Err("播放队列已变化，请重新同步".into());
                }
            }
            Command::Next if self.state.following(true).is_none() => return Ok(()),
            _ => {}
        }
        if matches!(
            &command,
            Command::PlayNext(_)
                | Command::PlayNextNow(_)
                | Command::Remove(_, _)
                | Command::Repeat
                | Command::Shuffle
                | Command::SetShuffle { .. }
                | Command::SetShuffleNow(_)
                | Command::SetRepeat { .. }
                | Command::SetRepeatNow(_)
                | Command::Seek(_)
                | Command::AppendFm { .. }
                | Command::SelectSource { .. }
                | Command::SetPlaybackMode { .. }
        ) {
            if let Some(job) = self.next_job.take() {
                job.abort();
            }
            self.prepared.lock().map_err(|_| "预加载状态不可用")?.take();
            self.audio_engine.cancel_preload(&self.app)?;
            self.next_attempt = None;
            self.next_attempts = 0;
        }
        self.command_now(command)
    }

    fn command_now(&mut self, command: Command) -> AppResult<()> {
        debug_assert!(!matches!(&command, Command::External { .. }));
        if matches!(
            &command,
            Command::PlayNext(_)
                | Command::PlayNextNow(_)
                | Command::Remove(_, _)
                | Command::Pause
                | Command::Next
                | Command::Previous
        ) {
            self.cancel_collection();
        }
        let play_now = matches!(&command, Command::PlayNextNow(_));
        match command {
            Command::External { .. } => unreachable!("external commands are unwrapped first"),
            Command::Theme(theme) => {
                if let Some(thumbar) = &mut self.thumbar {
                    thumbar.set_theme(theme)?;
                }
            }
            Command::Retry { revision, key } => {
                if let Some((index, position)) = retry_position(&self.state, revision, &key) {
                    let play_instance_id = self.play_instance_id.clone();
                    let recorded_instance_id = self.recorded_instance_id.clone();
                    self.load_at(index, true, position)?;
                    self.play_instance_id = play_instance_id;
                    self.recorded_instance_id = recorded_instance_id;
                }
            }
            #[cfg(target_os = "android")]
            Command::Media { .. } => unreachable!("Media commands are unwrapped before dispatch"),
            Command::Collection {
                entity,
                track,
                cached,
                scope,
                fallback_cover,
                reply,
            } => {
                if self
                    .music
                    .adapters
                    .cache_identity(&entity.source)
                    .map_err(|e| e.to_string())?
                    != scope
                {
                    let _ = reply.send(Ok(false));
                    return Ok(());
                }
                let known = track.as_ref().map(|track| track.key.clone());
                let (mut initial, ready, cached_more) = cached
                    .map(|cached| (cached.tracks, cached.ready, cached.more))
                    .unwrap_or_default();
                if known
                    .as_ref()
                    .is_some_and(|key| !initial.iter().any(|track| &track.key == key))
                {
                    initial.clear();
                }
                let random_start = track.is_none() && self.state.shuffle;
                let cached_ready = ready && !initial.is_empty();
                if initial.is_empty() {
                    if let Some(track) = track {
                        initial.push(*track);
                    }
                }
                let index = known
                    .as_ref()
                    .and_then(|key| initial.iter().position(|track| &track.key == key))
                    .unwrap_or_else(|| collection_start_index(initial.len(), random_start));
                let key = initial.get(index).map(|track| track.key.clone());
                let prefix = initial
                    .iter()
                    .map(|track| track.key.clone())
                    .collect::<Vec<_>>();
                if !initial.is_empty() {
                    self.command_now(Command::Queue(initial, index))?;
                    if cached_ready {
                        let _ = reply.send(Ok(cached_more));
                        return Ok(());
                    }
                } else {
                    self.command_now(Command::Clear)?;
                    self.state.status = PlaybackStatus::Loading;
                    self.desired_playing = true;
                    self.publish();
                }
                let first = key.is_none();
                let serial = self.collection_request.begin(key);
                let music = self.music.clone();
                let store = self.store.clone();
                let sender = self.sender.clone();
                self.collection_job = Some(tauri::async_runtime::spawn(async move {
                    let result = async {
                        let mut page = if first {
                            music.collection_first(&entity).await?
                        } else {
                            music.collection_queue(&entity).await?
                        };
                        for track in &mut page.tracks {
                            if track.cover.is_empty() {
                                track.cover = fallback_cover.clone().into();
                            }
                        }
                        // Metadata persistence must not block the audio actor.
                        let tracks = page.tracks.clone();
                        if entity.kind != crate::music::identity::EntityKind::Playlist
                            || music.collections.is_none()
                        {
                            tauri::async_runtime::spawn_blocking(move || {
                                store.save_tracks(&tracks)
                            })
                            .await
                            .map_err(|error| error.to_string())??;
                        }
                        Ok((page.tracks, page.more))
                    }
                    .await;
                    let _ = tauri::async_runtime::spawn_blocking(move || {
                        let _ = (sender.send(Command::CollectionReady {
                            serial,
                            scope,
                            prefix,
                            entity,
                            fallback_cover,
                            result,
                            reply,
                        }))
                        .inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn("sender.send", error);
                        });
                    })
                    .await
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn("collection.deliver.join", error);
                    });
                }));
            }
            Command::CollectionReady {
                serial,
                scope,
                prefix,
                entity,
                fallback_cover,
                result,
                reply,
            } => {
                let Some(key) = self.collection_request.take(serial) else {
                    let _ = (reply.send(Ok(false))).inspect_err(|_| {
                        crate::infrastructure::diagnostics::warn(
                            "collection.reply",
                            "reply receiver dropped",
                        );
                    });
                    return Ok(());
                };
                self.collection_job = None;
                if self
                    .music
                    .adapters
                    .cache_identity(&entity.source)
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "playback.collection.context",
                            error,
                        );
                    })
                    .ok()
                    .as_ref()
                    != Some(&scope)
                {
                    if self.state.current().is_none() {
                        self.desired_playing = false;
                        self.state.status = PlaybackStatus::Stopped;
                        self.publish();
                    }
                    let _ = (reply.send(Ok(false))).inspect_err(|_| {
                        crate::infrastructure::diagnostics::warn(
                            "collection.reply",
                            "reply receiver dropped",
                        );
                    });
                    return Ok(());
                }
                if key.is_none() {
                    if let Ok((tracks, true)) = &result {
                        if let Some(track) =
                            tracks.get(collection_start_index(tracks.len(), self.state.shuffle))
                        {
                            // Start the opening song now; a new actor-owned request hydrates
                            // the full collection without restarting this song.
                            return self.command_now(Command::Collection {
                                entity,
                                track: Some(Box::new(track.clone())),
                                cached: None,
                                scope: scope.clone(),
                                fallback_cover,
                                reply,
                            });
                        }
                    }
                }
                let result = result.and_then(|(tracks, more)| {
                    if tracks.is_empty() {
                        return Err("这个收藏还没有可播放的歌曲".into());
                    }
                    if let Some(key) = key {
                        if entity.kind == crate::music::identity::EntityKind::Playlist
                            && self.music.collections.is_some()
                        {
                            super::collection::hydrate_prefix(
                                &mut self.state,
                                &key,
                                &prefix,
                                tracks,
                            )?;
                        } else {
                            super::collection::hydrate(&mut self.state, &key, tracks)?;
                        }
                        self.publish();
                    } else {
                        let index = collection_start_index(tracks.len(), self.state.shuffle);
                        self.command_now(Command::Queue(tracks, index))?;
                    }
                    Ok(more)
                });
                if let Err(error) = &result {
                    crate::infrastructure::diagnostics::warn("collection.prepare", error);
                    // A known song remains playable even if its collection cannot be expanded.
                    self.state.error = Some(format!("歌单准备失败：{error}"));
                    if self.state.current().is_none() {
                        self.state.status = PlaybackStatus::Error;
                        self.desired_playing = false;
                    }
                    self.publish();
                }
                let _ = (reply.send(result)).inspect_err(|_| {
                    crate::infrastructure::diagnostics::warn(
                        "collection.reply",
                        "reply receiver dropped",
                    );
                });
            }
            Command::Queue(queue, index) => {
                if queue.is_empty() || queue.len() > 10000 || index >= queue.len() {
                    return Err("播放队列无效，最多支持 10000 首歌曲".into());
                }
                self.state.private_fm_session = None;
                self.selections.clear();
                self.stream_overrides.clear();
                self.state.queue = queue.into();
                self.state.index = Some(index);
                self.state.deduplicate_queue();
                let index = self.state.index.unwrap_or(0);
                self.state.reset_shuffle_order(Some(index));
                self.load(index, true)?;
            }
            Command::RefreshTrack(track) => {
                let queue = Arc::make_mut(&mut self.state.queue);
                let mut changed = false;
                for item in queue {
                    if item.key == track.key {
                        *item = track.clone();
                        changed = true;
                    }
                }
                if changed {
                    self.publish();
                }
            }
            Command::FmQueue(queue) => {
                self.command_now(Command::Queue(queue, 0))?;
                self.state.shuffle = false;
                self.state.shuffle_order = Arc::default();
                self.state.repeat_mode = crate::model::RepeatMode::Off;
                self.state.private_fm_session = Some(self.state.revision);
                self.publish();
            }
            Command::AppendFm {
                session,
                queue_len,
                tracks,
            } => {
                let exhausted = self.state.status == PlaybackStatus::Stopped
                    && self.state.duration_ms > 0
                    && self.state.position_ms >= self.state.duration_ms
                    && self.state.index == self.state.queue.len().checked_sub(1);
                // Keep any prepared successor aligned with the trimmed queue.
                let (trim, displaced) = {
                    let mut prepared = self
                        .prepared
                        .lock()
                        .inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "playback.fm.prepared_lock",
                                error,
                            );
                        })
                        .map_err(|_| "预加载状态不可用")?;
                    let Some(trim) = self.state.append_private_fm(session, queue_len, tracks)?
                    else {
                        return Ok(());
                    };
                    let mut displaced = false;
                    if trim > 0 {
                        for slot in [&mut *prepared] {
                            if let Some(next) = slot {
                                if let Some(index) = next.index.checked_sub(trim) {
                                    next.index = index;
                                } else {
                                    *slot = None;
                                    displaced = true;
                                }
                            }
                        }
                    }
                    (trim, displaced)
                };
                if trim > 0 {
                    let retained: std::collections::HashSet<_> = self
                        .state
                        .queue
                        .iter()
                        .map(|track| track.key.as_str())
                        .collect();
                    self.selections
                        .retain(|key, _| retained.contains(key.as_str()));
                    if let Some(job) = self.next_job.take() {
                        job.abort();
                    }
                    self.next_attempt = None;
                    self.next_attempts = 0;
                    if displaced || self.state.status == PlaybackStatus::Loading {
                        self.load(self.state.index.unwrap_or(0), self.desired_playing)?;
                    }
                }
                if exhausted {
                    if let Some(index) = self.state.index {
                        self.load(index + 1, true)?;
                    }
                }
                self.publish();
            }
            Command::PlayNext(tracks) | Command::PlayNextNow(tracks) => {
                if !play_now
                    && tracks.iter().all(|t| {
                        self.state
                            .current()
                            .is_some_and(|current| current.key == t.key)
                    })
                {
                    return Ok(());
                }
                let position = self.state.insert_next(tracks)?;
                if play_now {
                    self.load(position, true)?;
                    return Ok(());
                }
                if let Some(job) = self.next_job.take() {
                    job.abort();
                }
                self.prepared.lock().map_err(|_| "预加载状态不可用")?.take();
                self.next_attempt = None;
                self.next_attempts = 0;
                self.publish();
            }
            Command::Remove(index, key) => {
                let removed_current = self.state.remove_track(index, &key)?;
                self.selections.remove(&key);
                self.stream_overrides.remove(&key);
                let loading = self.state.status == PlaybackStatus::Loading;
                self.cancel_jobs();
                if self.state.queue.is_empty() {
                    self.command(Command::Clear)?;
                } else if let Some(current) = self.state.index {
                    if removed_current || loading {
                        self.load(current, self.desired_playing)?;
                    } else {
                        self.publish();
                    }
                } else {
                    self.publish();
                }
            }
            Command::SelectSource {
                revision,
                selection,
                reply,
            } => {
                let result = (|| {
                    if revision != self.state.revision {
                        return Err("播放歌曲已变化，请重新选择音源".into());
                    }
                    let index = self.state.index.ok_or("没有正在播放的歌曲")?;
                    let current = self.state.current().ok_or("没有正在播放的歌曲")?;
                    if matches!(current.source, crate::model::TrackSource::Local { .. }) {
                        return Err("本地歌曲不切换在线音源".into());
                    }
                    let key = current.key.clone();
                    if selection.streaming {
                        self.stream_overrides.insert(key.clone());
                    } else {
                        self.stream_overrides.remove(&key);
                    }
                    self.selections.insert(key, selection);
                    self.load_at(
                        index,
                        self.desired_playing || self.state.status == PlaybackStatus::Error,
                        self.state.position_ms,
                    )
                })();
                let _ = (reply.send(result.clone())).inspect_err(|_| {
                    crate::infrastructure::diagnostics::warn(
                        "source.reply",
                        "reply receiver dropped",
                    );
                });
                result?;
            }
            Command::SetPlaybackMode {
                revision,
                mode,
                reply,
            } => {
                let result = (|| {
                    if revision != self.state.revision {
                        return Err("播放歌曲已变化，请重新选择播放方式".into());
                    }
                    let index = self.state.index.ok_or("没有正在播放的歌曲")?;
                    let current = self.state.current().ok_or("没有正在播放的歌曲")?;
                    if matches!(current.source, TrackSource::Local { .. }) {
                        return Err("本地音乐无需切换播放方式".into());
                    }
                    let key = current.key.clone();
                    match mode {
                        PlaybackMode::Local => {
                            if self.local_playback(current).is_none() {
                                return Err("当前歌曲没有可用的本地下载".into());
                            }
                            self.stream_overrides.remove(&key);
                            self.selections.remove(&key);
                        }
                        PlaybackMode::Stream => {
                            self.stream_overrides.insert(key);
                        }
                    }
                    self.load_at(
                        index,
                        self.desired_playing || self.state.status == PlaybackStatus::Error,
                        self.state.position_ms,
                    )
                })();
                let _ = reply.send(result.clone()).inspect_err(|_| {
                    crate::infrastructure::diagnostics::warn(
                        "playback.mode.reply",
                        "reply receiver dropped",
                    );
                });
                result?;
            }
            Command::SourceAttempt {
                generation,
                index,
                key,
                source,
            } => {
                if generation == self.generation.load(Ordering::Acquire)
                    && self.state.index == Some(index)
                    && self.state.current().is_some_and(|track| track.key == key)
                {
                    self.state.playback_source = Some(source);
                    self.publish();
                }
            }
            Command::Jump(index) => self.load(index, true)?,
            Command::JumpTrack { key, .. } => {
                let index = self
                    .state
                    .queue
                    .iter()
                    .position(|track| track.key == key)
                    .ok_or("歌曲不在播放队列中")?;
                self.load(index, true)?;
            }
            Command::Repeat | Command::Shuffle => {
                self.prepared.lock().map_err(|_| "预加载状态不可用")?.take();
                if matches!(command, Command::Shuffle) {
                    self.state.toggle_shuffle(self.state.index);
                } else {
                    self.state.cycle_repeat();
                }
                if let Some(job) = self.next_job.take() {
                    job.abort();
                }
                self.next_attempt = None;
                self.next_attempts = 0;
                self.publish();
            }
            Command::SetShuffle { value, .. } | Command::SetShuffleNow(value) => {
                self.prepared.lock().map_err(|_| "预加载状态不可用")?.take();
                set_shuffle(&mut self.state, value);
                if let Some(job) = self.next_job.take() {
                    job.abort();
                }
                self.next_attempt = None;
                self.next_attempts = 0;
                self.publish();
            }
            Command::SetRepeat { mode, .. } | Command::SetRepeatNow(mode) => {
                self.prepared.lock().map_err(|_| "预加载状态不可用")?.take();
                set_repeat(&mut self.state, mode);
                if let Some(job) = self.next_job.take() {
                    job.abort();
                }
                self.next_attempt = None;
                self.next_attempts = 0;
                self.publish();
            }
            Command::Next => {
                if let Some(index) = self.state.following(true) {
                    self.load(index, true)?;
                }
            }
            Command::Previous => {
                if let Some(command) = previous_command(&self.state) {
                    self.command_now(command)?;
                }
            }
            Command::Pause => {
                self.desired_playing = false;

                self.audio_engine
                    .intent(&self.app, false, self.state.volume, None)?;

                self.state.status = PlaybackStatus::Paused;
                self.publish();
            }
            Command::Resume => {
                if self.state.current().is_some() {
                    if matches!(
                        self.state.status,
                        PlaybackStatus::Stopped | PlaybackStatus::Error
                    ) {
                        let position = if self.state.duration_ms > 0
                            && self.state.position_ms >= self.state.duration_ms
                        {
                            0
                        } else {
                            self.state.position_ms
                        };
                        self.load_at(self.state.index.unwrap_or(0), true, position)?;
                    } else {
                        self.desired_playing = true;

                        self.audio_engine
                            .intent(&self.app, true, self.state.volume, None)?;
                        return Ok(());
                    }
                }
            }
            Command::Stop | Command::Clear => {
                let clear = matches!(command, Command::Clear);
                self.cancel_jobs();
                self.desired_playing = false;

                self.audio_engine.stop(&self.app)?;

                if clear {
                    self.selections.clear();
                    self.stream_overrides.clear();
                    self.state.private_fm_session = None;
                    self.state.queue = Arc::default();
                    self.state.shuffle_order = Arc::default();
                    self.state.index = None;
                    self.state.duration_ms = 0;
                    self.state.actual_quality = None;
                    self.state.playback_source = None;
                    self.state.playback_mode = None;
                    self.state.local_playback_available = false;
                    self.state.local_playback_quality = None;
                    self.state.media_error = None;
                    self.state.revision += 1;
                }
                self.state.status = PlaybackStatus::Stopped;
                self.state.position_ms = 0;
                self.state.error = None;
                self.publish();
            }
            Command::Seek(ms) => self.seek(ms)?,
            Command::Volume(value) => {
                if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                    return Err("音量必须介于 0 和 1".into());
                }
                let value = if cfg!(target_os = "android") {
                    1.0
                } else {
                    value
                };

                self.state.volume = value;

                self.audio_engine
                    .intent(&self.app, self.desired_playing, value, None)?;

                self.publish();
            }
            Command::Device(id, reply) => {
                let result = self.select_device(id);
                let _ = reply.send(result.clone());
                result?;
            }
            Command::OutputDevices(reply) => {
                let result = super::engine::output_devices();
                if let Err(error) = &result {
                    crate::infrastructure::diagnostics::warn("playback.audio.devices", error);
                }
                let _ = (reply.send(result)).inspect_err(|_| {
                    crate::infrastructure::diagnostics::warn(
                        "playback.audio.devices_reply",
                        "音频设备列表接收端已关闭",
                    );
                });
            }
            Command::DefaultDeviceChanged => self.default_device_changed()?,
            Command::Options(options, reply) => {
                let result = self.apply_options(options);
                let _ = (reply.send(result.clone())).inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("reply.send", error);
                });
                result?;
            }
            Command::Resolved {
                generation,
                index,
                key,
                quality,
                result,
                next,
            } => {
                if generation != self.generation.load(Ordering::Acquire) {
                    return Ok(());
                }
                if next {
                    if self.state.following(false) != Some(index)
                        || self
                            .state
                            .queue
                            .get(index)
                            .is_none_or(|track| track.key != key)
                    {
                        return Ok(());
                    }
                    self.next_job = None;
                    if let Ok((resolved, resource, source)) = *result {
                        if resource
                            .as_ref()
                            .is_some_and(|r| r.check(generation).is_err())
                        {
                            return Ok(());
                        }

                        self.audio_engine.prepare(
                            &self.app,
                            resolved.clone(),
                            resource.clone(),
                            generation,
                        )?;

                        *self
                            .prepared
                            .lock()
                            .inspect_err(|error| {
                                crate::infrastructure::diagnostics::warn(
                                    "playback.preload.publish_lock",
                                    error,
                                );
                            })
                            .map_err(|_| "预加载状态不可用")? = Some(Prepared {
                            generation,
                            index,
                            resolved,
                            resource,
                            source,
                        });
                    }
                } else {
                    self.current_job = None;
                    let result = (*result).and_then(|(resolved, resource, source)| {
                        if let Some(resource) = &resource {
                            resource.check(generation).map_err(|e| e.to_string())?;
                        }
                        Ok((resolved, resource, source))
                    });
                    match result {
                        Ok((resolved, resource, source)) => {
                            let cache_track = resolved.track.clone();
                            let cache_quality = quality.clone();
                            let cache_ticket = resource.clone();
                            let cache_online =
                                matches!(resolved.track.source, TrackSource::Online { .. });
                            self.current_from_cache =
                                cache_online && resolved.uri.starts_with("file:");
                            self.current_cache_quality =
                                self.current_from_cache.then(|| quality.clone());
                            self.state.playback_mode = Some(
                                if matches!(resolved.track.source, TrackSource::Local { .. }) {
                                    PlaybackMode::Local
                                } else {
                                    PlaybackMode::Stream
                                },
                            );
                            self.state.actual_quality = resolved.quality.clone();
                            self.state.playback_source = source;
                            self.publish();

                            if let Err(error) = self.audio_engine.load(
                                &self.app,
                                resolved,
                                resource,
                                generation,
                                self.state.position_ms,
                                self.desired_playing,
                                self.state.volume,
                            ) {
                                self.stop_with_output_error(error)?;
                                return Ok(());
                            }
                            if cache_online {
                                if let Some(ticket) = cache_ticket {
                                    self.schedule_song_cache(
                                        cache_track,
                                        cache_quality,
                                        ticket,
                                        generation,
                                    );
                                }
                            }
                            return Ok(());
                        }
                        Err(error) => {
                            let attempts = self
                                .resource_retry
                                .as_ref()
                                .filter(|(retried, _)| retried == &key)
                                .map_or(0, |(_, attempts)| *attempts);
                            if attempts < MAX_RESOURCE_RETRIES {
                                let attempt = attempts.saturating_add(1);
                                self.resource_retry = Some((key.clone(), attempt));
                                log::warn!(
                                    target: "nons::playback",
                                    "operation=playback_resolve_retry stage=start attempt={attempt} key={} reason={}",
                                    crate::infrastructure::diagnostics::field(&key),
                                    crate::infrastructure::diagnostics::field(&error)
                                );
                                if let Err(error) = self.load_at_internal(
                                    index,
                                    self.desired_playing,
                                    self.state.position_ms,
                                    true,
                                ) {
                                    self.state.error = Some(error);
                                    self.publish();
                                }
                            } else {
                                self.skip_failed(error)?;
                            }
                        }
                    }
                }
            }
            Command::Toggle => unreachable!("toggle is resolved before command dispatch"),
            Command::Shutdown => {}
        }
        Ok(())
    }

    fn apply_options(&mut self, options: PlaybackOptions) -> AppResult<()> {
        if !(1000..=12000).contains(&options.crossfade_duration_ms) {
            return Err("交叉淡入淡出时长须在 1–12 秒之间".into());
        }
        self.store.set_setting(
            "playbackOptions",
            &serde_json::to_string(&options).map_err(|e| e.to_string())?,
        )?;
        self.state.playback_options = options;
        if self.audio_engine.configure(&self.state)? {
            self.reload_current_after_device_change()?;
        }
        self.audio_engine.emit(&self.app)?;
        self.publish();
        Ok(())
    }

    fn skip_failed(&mut self, error: String) -> AppResult<()> {
        let failed = self.state.current().cloned();
        if let Some(track) = &failed {
            self.failed_keys.insert(track.key.clone());
        }
        if self.desired_playing && self.state.private_fm_session.is_none() {
            if let Some(index) = next_available(&self.state, &self.failed_keys) {
                self.load(index, true)?;
                if let Some(track) = failed {
                    let _ = self
                        .app
                        .emit("playback-notice", skipped_notice(&track.title, &error));
                }
                return Ok(());
            }
        }
        self.desired_playing = false;
        self.state.status = PlaybackStatus::Stopped;
        self.state.error = Some(format!("没有后续可播放的歌曲：{error}"));
        self.publish();
        Ok(())
    }

    fn stop_with_output_error(&mut self, error: String) -> AppResult<()> {
        self.cancel_jobs();
        self.audio_engine.stop(&self.app)?;
        self.desired_playing = false;
        self.state.status = PlaybackStatus::Error;
        self.state.error = Some(error);
        self.publish();
        Ok(())
    }
    fn load(&mut self, index: usize, playing: bool) -> AppResult<()> {
        self.load_at(index, playing, 0)
    }

    fn load_at(&mut self, index: usize, playing: bool, position: u64) -> AppResult<()> {
        self.load_at_internal(index, playing, position, false)
    }

    fn load_at_internal(
        &mut self,
        index: usize,
        playing: bool,
        position: u64,
        retrying: bool,
    ) -> AppResult<()> {
        if !retrying {
            self.resource_retry = None;
        }
        let track = self
            .state
            .queue
            .get(index)
            .cloned()
            .ok_or("歌曲不在播放队列中")?;
        self.cancel_jobs();

        self.audio_engine.stop(&self.app)?;

        self.state.revision += 1;
        if !retrying {
            self.play_instance_id = uuid::Uuid::new_v4().to_string();
            self.recorded_instance_id = None;
        }
        self.state.index = Some(index);
        self.state.position_ms = if track.duration_ms > 0 {
            position.min(track.duration_ms)
        } else {
            position
        };
        self.state.duration_ms = track.duration_ms;
        self.state.actual_quality = None;
        self.state.playback_source = None;
        self.state.playback_mode = None;
        self.refresh_local_playback();
        self.state.error = None;
        self.state.status = PlaybackStatus::Loading;
        self.desired_playing = playing;
        self.current_from_cache = false;
        self.current_cache_quality = None;
        self.buffering_since = None;
        self.resolve(index, track, false);
        self.publish();
        Ok(())
    }

    fn resolve(&mut self, index: usize, track: Track, next: bool) {
        let generation = self.generation.load(Ordering::Acquire);
        let music = self.music.clone();
        let song_cache = self.song_cache.clone();
        let selection = self.selections.get(&track.key).cloned();
        let local = if prefers_local(
            &track,
            selection.as_ref(),
            self.stream_overrides.contains(&track.key),
        ) {
            self.download_mapping(&track)
        } else {
            None
        };
        let local_track = local
            .as_ref()
            .filter(|local| std::path::Path::new(&local.path).is_file())
            .map(|local| Self::local_track(&track, &local.path));
        let local_error = local
            .as_ref()
            .filter(|local| !std::path::Path::new(&local.path).is_file())
            .map(|_| "本地文件不存在或无法访问".to_owned());
        let retry = if next {
            0
        } else {
            self.resource_retry
                .as_ref()
                .map_or(0, |(_, attempt)| *attempt)
        };
        let attempt = if next { self.next_attempts } else { retry + 1 };
        let sender = self.sender.clone();
        let quality = self
            .store
            .setting("quality")
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("playback.resolve.quality_setting", error);
            })
            .ok()
            .flatten()
            .unwrap_or_else(|| "exhigh".into());
        let downgrade = self
            .store
            .setting("allowDowngrade")
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn(
                    "playback.resolve.downgrade_setting",
                    error,
                );
            })
            .ok()
            .flatten()
            .as_deref()
            != Some("false");
        let task = tauri::async_runtime::spawn(async move {
            if retry > 1 {
                tokio::time::sleep(Duration::from_millis(150 * u64::from(retry - 1))).await;
            }
            let started = Instant::now();
            let source_id = crate::infrastructure::diagnostics::field(track.source_id());
            let track_id = match &track.source {
                TrackSource::Online { track } => {
                    crate::infrastructure::diagnostics::field(track.reference.id.as_str())
                }
                TrackSource::Local { .. } => "local".into(),
            };
            let provider = crate::infrastructure::diagnostics::field(
                selection
                    .as_ref()
                    .and_then(|s| s.provider.as_deref())
                    .unwrap_or("automatic"),
            );
            log::info!(target: "nons::playback", "operation=playback_resolve stage=start generation={generation} index={index} next={next} attempt={attempt} source={source_id} provider={provider} track_id={track_id} quality={} allow_downgrade={downgrade}", crate::infrastructure::diagnostics::field(&quality));
            let key = track.key.clone();
            let progress_sender = sender.clone();
            let progress_key = key.clone();
            let notify = move |source| {
                if !next {
                    let _ = (progress_sender.try_send(Command::SourceAttempt {
                        generation,
                        index,
                        key: progress_key.clone(),
                        source,
                    }))
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn("progress_sender.try_send", error);
                    });
                }
            };
            let resolve = async {
                if let Some(local_track) = local_track {
                    match crate::playback_resource::resolve(local_track).await {
                        Ok(resolved) => Ok((resolved, None, None)),
                        Err(error) => {
                            log::warn!(target: "nons::playback", "operation=playback_resolve stage=local_failed generation={generation} index={index} next={next} source={source_id} track_id={track_id} reason={error}");
                            music
                                .resolve_selected_notifying(
                                    track, &quality, downgrade, generation, selection, &notify,
                                )
                                .await
                        }
                    }
                } else {
                    if let Some(error) = local_error {
                        log::warn!(target: "nons::playback", "operation=playback_resolve stage=local_unavailable generation={generation} index={index} next={next} source={source_id} track_id={track_id} reason={error}");
                    }
                    match song_cache.lookup(&track, &quality) {
                        Ok(Some(path)) => {
                            let uri = url::Url::from_file_path(&path)
                                .map_err(|_| "歌曲缓存路径无效".to_string())?;
                            Ok((
                                ResolvedTrack {
                                    decoded_audio: None,
                                    track,
                                    uri: uri.into(),
                                    quality: Some(quality.clone()),
                                },
                                None,
                                None,
                            ))
                        }
                        Ok(None) => {
                            music
                                .resolve_selected_notifying(
                                    track, &quality, downgrade, generation, selection, &notify,
                                )
                                .await
                        }
                        Err(error) => {
                            log::warn!(target: "nons::playback", "operation=playback_resolve stage=cache_lookup generation={generation} index={index} next={next} track_id={track_id} reason={error}");
                            music
                                .resolve_selected_notifying(
                                    track, &quality, downgrade, generation, selection, &notify,
                                )
                                .await
                        }
                    }
                }
            };
            let result = tokio::time::timeout(PLAYBACK_RESOLVE_TIMEOUT, resolve)
                .await
                .unwrap_or_else(|_| {
                    log::warn!(
                        target: "nons::playback",
                        "operation=playback_resolve stage=timeout generation={generation} index={index} next={next} attempt={attempt}"
                    );
                    Err("播放解析超时".into())
                });
            match &result {
                Ok(_) => {
                    log::info!(target: "nons::playback", "operation=playback_resolve stage=complete generation={generation} index={index} next={next} attempt={attempt} elapsed_ms={} source={source_id} provider={provider} track_id={track_id} code=ok", started.elapsed().as_millis())
                }
                Err(error) => {
                    log::warn!(target: "nons::playback", "operation=playback_resolve stage=failed generation={generation} index={index} next={next} attempt={attempt} elapsed_ms={} source={source_id} provider={provider} track_id={track_id} reason={error}", started.elapsed().as_millis())
                }
            }
            // Bounded channel delivery is performed off the audio thread.
            let _ = tauri::async_runtime::spawn_blocking(move || {
                let _ = (sender.send(Command::Resolved {
                    generation,
                    index,
                    key,
                    quality,
                    result: Box::new(result),
                    next,
                }))
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("sender.send", error);
                });
            })
            .await
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("playback.resolve.deliver.join", error);
            });
        });
        if next {
            self.next_job = Some(task);
        } else {
            self.current_job = Some(task);
        }
    }

    fn schedule_song_cache(
        &self,
        track: Track,
        quality: String,
        ticket: Arc<crate::music::manager::ResourceTicket>,
        generation: u64,
    ) {
        let cache = self.song_cache.clone();
        let current_generation = self.generation.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(20)).await;
            if current_generation.load(Ordering::Acquire) != generation {
                return;
            }
            match cache.cache_resource(&track, &quality, ticket).await {
                Ok(Some(path)) => log::info!(
                    target: "nons::playback",
                    "operation=playback_song_cache stage=complete key={} path={}",
                    crate::infrastructure::diagnostics::field(&track.key),
                    crate::infrastructure::diagnostics::field(&path.to_string_lossy())
                ),
                Ok(None) => {}
                Err(error) => log::warn!(
                    target: "nons::playback",
                    "operation=playback_song_cache stage=failed key={} reason={}",
                    crate::infrastructure::diagnostics::field(&track.key),
                    crate::infrastructure::diagnostics::field(&error)
                ),
            }
        });
    }

    fn cancel_jobs(&mut self) {
        self.cancel_collection();
        self.generation.fetch_add(1, Ordering::AcqRel);
        if let Some(job) = self.current_job.take() {
            job.abort();
        }
        if let Some(job) = self.next_job.take() {
            job.abort();
        }
        if let Some(job) = self.next_cache_job.take() {
            job.abort();
        }
        self.next_cache_key = None;
        if let Ok(mut slot) = (self.prepared.lock()).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("playback.cancel.prepared_lock", error);
        }) {
            *slot = None;
        }
        self.next_attempt = None;
        self.next_attempts = 0;
    }

    fn cancel_collection(&mut self) {
        self.collection_request.cancel();
        if let Some(job) = self.collection_job.take() {
            job.abort();
        }
    }

    fn seek(&mut self, ms: u64) -> AppResult<()> {
        if self.state.current().is_none() || self.state.duration_ms == 0 {
            return Err("当前歌曲尚不可定位".into());
        }
        let ms = ms.min(self.state.duration_ms);
        self.state.position_ms = ms;
        if !matches!(
            self.state.status,
            PlaybackStatus::Stopped | PlaybackStatus::Error
        ) && self.current_job.is_none()
        {
            self.audio_engine.intent(
                &self.app,
                self.desired_playing,
                self.state.volume,
                Some(ms),
            )?;
        }
        self.publish();
        Ok(())
    }

    fn record_playback_history(&mut self) {
        if self.recorded_instance_id.as_deref() == Some(self.play_instance_id.as_str()) {
            return;
        }
        if let Some(track) = self.state.current().cloned() {
            self.history.record(self.play_instance_id.clone(), track);
            self.recorded_instance_id = Some(self.play_instance_id.clone());
        }
    }

    fn accumulate_listening(&mut self) {
        let now = Instant::now();
        let elapsed = now.saturating_duration_since(self.listen_last);
        self.listen_last = now;
        if self.desired_playing && self.state.status == PlaybackStatus::Playing {
            // A suspended process reports a long gap; count at most the tick interval.
            self.listen_pending_ms += elapsed.min(Duration::from_secs(1)).as_millis() as u64;
            if self.listen_pending_ms >= 10_000 {
                self.flush_listening();
            }
        } else if self.listen_pending_ms >= 1_000 {
            self.flush_listening();
        }
    }

    fn flush_listening(&mut self) {
        let seconds = (self.listen_pending_ms / 1000) as i64;
        if seconds == 0 {
            return;
        }
        self.history.record_listening(seconds);
        self.listen_pending_ms -= seconds as u64 * 1000;
    }

    fn recover_stalled_buffering(&mut self) {
        if !self.desired_playing
            || self.state.status != PlaybackStatus::Buffering
            || self.current_job.is_some()
        {
            return;
        }
        let Some(since) = self.buffering_since else {
            return;
        };
        let timeout = if self.state.position_ms == 0 {
            INITIAL_BUFFERING_RETRY_TIMEOUT
        } else {
            BUFFERING_RETRY_TIMEOUT
        };
        if since.elapsed() < timeout {
            return;
        }
        self.buffering_since = None;
        let Some(track) = self.state.current().cloned() else {
            return;
        };
        let attempts = self
            .resource_retry
            .as_ref()
            .filter(|(key, _)| key == &track.key)
            .map_or(0, |(_, attempts)| *attempts);
        if attempts >= MAX_RESOURCE_RETRIES {
            log::warn!(
                target: "nons::playback",
                "operation=playback_buffering_recover stage=exhausted key={} position_ms={}",
                crate::infrastructure::diagnostics::field(&track.key),
                self.state.position_ms
            );
            if let Err(error) = self.skip_failed("播放缓冲超时".into()) {
                self.state.error = Some(error);
                self.publish();
            }
            return;
        }
        let Some(index) = self.state.index else {
            return;
        };
        let attempt = attempts.saturating_add(1);
        self.resource_retry = Some((track.key.clone(), attempt));
        log::warn!(
            target: "nons::playback",
            "operation=playback_buffering_recover stage=retry attempt={attempt} key={} position_ms={}",
            crate::infrastructure::diagnostics::field(&track.key),
            self.state.position_ms
        );
        if let Err(error) =
            self.load_at_internal(index, self.desired_playing, self.state.position_ms, true)
        {
            self.state.error = Some(error);
            self.publish();
        }
    }

    fn schedule_next_cache(&mut self) {
        if self.next_cache_running.load(Ordering::Acquire) {
            return;
        }
        self.next_cache_job = None;
        if !self.desired_playing
            || self.state.status != PlaybackStatus::Playing
            || self.state.position_ms < 5_000
        {
            return;
        }
        let Some(index) = self.state.following(false) else {
            return;
        };
        let track = self.state.queue[index].clone();
        if matches!(track.source, TrackSource::Local { .. })
            || self.next_cache_key.as_deref() == Some(track.key.as_str())
            || !self.song_cache.is_enabled().unwrap_or(false)
        {
            return;
        }
        let generation = self.generation.load(Ordering::Acquire);
        let quality = self
            .store
            .setting("quality")
            .ok()
            .flatten()
            .unwrap_or_else(|| "exhigh".into());
        let downgrade = self
            .store
            .setting("allowDowngrade")
            .ok()
            .flatten()
            .as_deref()
            != Some("false");
        let selection = self.selections.get(&track.key).cloned();
        let music = self.music.clone();
        let cache = self.song_cache.clone();
        let current_generation = self.generation.clone();
        let key = track.key.clone();
        let running = self.next_cache_running.clone();
        running.store(true, Ordering::Release);
        self.next_cache_key = Some(key.clone());
        self.next_cache_job = Some(tauri::async_runtime::spawn(async move {
            let _guard = CacheTaskGuard(running);
            let notify = |_: crate::music::manager::PlaybackSource| {};
            let resolve = music
                .resolve_selected_notifying(
                    track, &quality, downgrade, generation, selection, &notify,
                )
                .await;
            let result = tokio::time::timeout(PLAYBACK_RESOLVE_TIMEOUT, async { resolve })
                .await
                .unwrap_or_else(|_| Err("下一首缓存解析超时".into()));
            if current_generation.load(Ordering::Acquire) != generation {
                return;
            }
            match result {
                Ok((resolved, Some(ticket), _)) => {
                    if let Err(error) = cache
                        .cache_resource(&resolved.track, &quality, ticket)
                        .await
                    {
                        log::warn!(
                            target: "nons::playback",
                            "operation=playback_next_cache stage=failed key={} reason={}",
                            crate::infrastructure::diagnostics::field(&key),
                            crate::infrastructure::diagnostics::field(&error)
                        );
                    }
                }
                Ok(_) => {}
                Err(error) => log::warn!(
                    target: "nons::playback",
                    "operation=playback_next_cache stage=resolve_failed key={} reason={}",
                    crate::infrastructure::diagnostics::field(&key),
                    crate::infrastructure::diagnostics::field(&error)
                ),
            }
        }));
    }

    fn tick(&mut self) {
        self.accumulate_listening();
        self.recover_stalled_buffering();
        self.schedule_next_cache();
        if self.desired_playing
            && self.state.status == PlaybackStatus::Playing
            && !self.collection_request.is_pending()
            && self.state.duration_ms > 0
            && self
                .state
                .duration_ms
                .saturating_sub(self.state.position_ms)
                <= 30_000
            && self.next_job.is_none()
            && self.next_attempts < 3
            && self
                .next_attempt
                .is_none_or(|t| t.elapsed() > Duration::from_secs(5))
            && self.audio_engine.ready_to_prepare()
            && self.prepared.lock().map(|p| p.is_none()).unwrap_or(false)
        {
            if let Some(index) = self.state.following(false) {
                self.next_attempt = Some(Instant::now());
                self.next_attempts += 1;
                self.resolve(index, self.state.queue[index].clone(), true);
            }
        }
        self.update_media();
        if let Ok(mut shared) = self.shared.write() {
            let _ = self.app.emit("player-progress", shared.tick(&self.state));
        }
    }

    fn publish(&mut self) {
        self.update_media();
        if let Ok(mut shared) = (self.shared.write()).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("playback.publish.state_lock", error);
        }) {
            let (state, queue, progress) = shared.update(&self.state);
            if let Some(queue) = queue {
                let _ = (self.app.emit("player-queue", queue)).inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("playback.queue.emit", error);
                });
            }
            let _ = (self.app.emit("player-state", state)).inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("playback.state.emit", error);
            });
            if let Some(progress) = progress {
                let _ = (self.app.emit("player-progress", progress)).inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("playback.progress.emit", error);
                });
            }
        }
    }

    fn update_media(&mut self) {
        let mut failure = None;
        if let Some(media) = &mut self.media {
            if let Err(error) = media.update(&self.state) {
                failure = Some(format!("系统媒体信息同步失败：{error}"));
            }
        }
        if let Some(thumbar) = &mut self.thumbar {
            if let Err(error) = thumbar.update(&self.state) {
                failure.get_or_insert_with(|| format!("任务栏媒体控制同步失败：{error}"));
            }
        }
        match failure {
            Some(message) => {
                if self.state.media_error.as_ref() != Some(&message) {
                    log::error!(
                        target: "nons::media",
                        "operation=update revision={} status={:?} track_key={} reason={message}",
                        self.state.revision,
                        self.state.status,
                        self.state.current().map_or("-", |track| track.key.as_str()),
                    );
                }
                self.state.media_error = Some(message);
            }
            None => {
                let recovered = self.state.media_error.as_deref().is_some_and(|message| {
                    message.starts_with("系统媒体信息同步失败：")
                        || message.starts_with("任务栏媒体控制同步失败：")
                });
                if recovered {
                    self.state.media_error = None;
                    log::info!(target: "nons::media", "operation=update outcome=recovered");
                }
            }
        }
    }

    fn select_device(&mut self, id: Option<String>) -> AppResult<()> {
        let id = if cfg!(target_os = "android") {
            None
        } else {
            id
        };
        {
            if let Some(job) = self.next_job.take() {
                job.abort();
            }
            self.prepared.lock().map_err(|_| "预加载状态不可用")?.take();
            self.audio_engine.cancel_preload(&self.app)?;
            self.next_attempt = None;
            self.next_attempts = 0;
        }
        let previous = self.state.device_id.clone();
        self.store.set_setting(
            "webAudioDevice",
            &serde_json::to_string(&id).map_err(|e| e.to_string())?,
        )?;
        self.state.device_id = id;
        let changed = match self.audio_engine.configure(&self.state) {
            Ok(changed) => changed,
            Err(error) => {
                self.state.device_id = previous.clone();
                self.store.set_setting(
                    "webAudioDevice",
                    &serde_json::to_string(&previous).map_err(|e| e.to_string())?,
                )?;
                let _ = self.audio_engine.configure(&self.state);
                return Err(error);
            }
        };
        if changed {
            if let Err(error) = self.reload_current_after_device_change() {
                self.state.device_id = previous.clone();
                self.store.set_setting(
                    "webAudioDevice",
                    &serde_json::to_string(&previous).map_err(|e| e.to_string())?,
                )?;
                let _ = self.audio_engine.configure(&self.state);
                return Err(error);
            }
        }
        self.audio_engine.emit(&self.app)?;
        self.publish();
        return Ok(());
    }

    fn default_device_changed(&mut self) -> AppResult<()> {
        if self.state.device_id.is_some() {
            return Ok(());
        }
        let Some(index) = self.state.index else {
            return Ok(());
        };
        if self.state.current().is_none() {
            return Ok(());
        }
        if self.audio_engine.control().source.is_none() && self.current_job.is_none() {
            return Ok(());
        }
        log::info!(
            target: "nons::playback",
            "operation=playback_default_device_changed index={index} position_ms={} playing={}",
            self.state.position_ms,
            self.desired_playing
        );
        if let Err(error) = self.reload_current_after_device_change() {
            return self.stop_with_output_error(error);
        }
        Ok(())
    }

    fn reload_current_after_device_change(&mut self) -> AppResult<()> {
        if self.audio_engine.control().source.is_none() && self.current_job.is_none() {
            return Ok(());
        }
        let Some(index) = self.state.index else {
            return Ok(());
        };
        if self.state.current().is_none() {
            return Ok(());
        }
        let position = self.state.position_ms;
        let playing = self.desired_playing;
        log::info!(
            target: "nons::playback",
            "operation=playback_device_reload index={index} position_ms={position} playing={playing}"
        );
        self.load_at_internal(index, playing, position, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collection_start_index_respects_shuffle_and_empty_queues() {
        assert_eq!(collection_start_index(0, true), 0);
        assert_eq!(collection_start_index(1, true), 0);
        assert_eq!(collection_start_index(10000, false), 0);
        for _ in 0..100 {
            assert!(collection_start_index(10000, true) < 10000);
        }
    }

    #[test]
    fn assignment_commands_preserve_the_existing_shuffle_repeat_matrix() {
        let mut state = snapshot(0, 0, RepeatMode::Off);
        set_shuffle(&mut state, true);
        assert!(state.shuffle);
        assert_eq!(state.repeat_mode, RepeatMode::Off);

        set_repeat(&mut state, RepeatMode::Off);
        assert!(state.shuffle);
        assert_eq!(state.repeat_mode, RepeatMode::Off);

        set_repeat(&mut state, RepeatMode::All);
        assert!(!state.shuffle);
        assert!(state.shuffle_order.is_empty());
        assert_eq!(state.repeat_mode, RepeatMode::All);

        set_repeat(&mut state, RepeatMode::Off);
        assert_eq!(state.repeat_mode, RepeatMode::Off);
        assert!(!state.shuffle);
    }

    #[test]
    fn assignment_commands_are_noops_when_already_at_the_target() {
        let mut state = snapshot(0, 0, RepeatMode::One);
        state.shuffle = false;
        let order = state.shuffle_order.clone();
        set_repeat(&mut state, RepeatMode::One);
        assert!(Arc::ptr_eq(&order, &state.shuffle_order));
        set_shuffle(&mut state, false);
        assert!(!state.shuffle);
        assert_eq!(state.repeat_mode, RepeatMode::One);
    }

    #[test]
    fn local_preference_is_online_only_and_respects_explicit_streaming() {
        let state = snapshot(0, 0, RepeatMode::Off);
        let online = &state.queue[0];
        assert!(prefers_local(online, None, false));
        assert!(!prefers_local(online, None, true));
        assert!(!prefers_local(
            online,
            Some(&crate::music::service::PlaybackSelection {
                provider: Some("official".into()),
                track: None,
                streaming: true,
            }),
            false,
        ));
        let mut local = online.clone();
        local.source = TrackSource::Local {
            path: r"C:\music\song.flac".into(),
            netease_id: None,
            cue: None,
        };
        assert!(!prefers_local(&local, None, false));
    }

    #[test]
    fn resource_retry_is_limited_to_stream_playback_and_bounded_attempts() {
        assert!(resource_retry_allowed(
            true,
            Some(PlaybackMode::Stream),
            Some("track"),
            None,
        ));
        assert!(resource_retry_allowed(
            true,
            Some(PlaybackMode::Stream),
            Some("track"),
            Some(("track", MAX_RESOURCE_RETRIES - 1)),
        ));
        assert!(!resource_retry_allowed(
            true,
            Some(PlaybackMode::Local),
            Some("track"),
            None,
        ));
        assert!(!resource_retry_allowed(
            true,
            Some(PlaybackMode::Stream),
            Some("track"),
            Some(("track", MAX_RESOURCE_RETRIES)),
        ));
        assert!(!resource_retry_allowed(
            false,
            Some(PlaybackMode::Stream),
            Some("track"),
            None,
        ));
        assert!(!resource_retry_allowed(true, None, Some("track"), None));
    }

    #[test]
    fn downloaded_audio_keeps_online_track_identity() {
        let state = snapshot(0, 0, RepeatMode::Off);
        let online = &state.queue[0];
        let local = Actor::local_track(online, r"C:\music\song.flac");
        assert_eq!(local.key, online.key);
        assert_eq!(local.title, online.title);
        assert!(matches!(
            local.source,
            TrackSource::Local { ref path, .. } if path == r"C:\music\song.flac"
        ));
    }

    #[test]
    fn retry_is_bound_to_failed_revision_and_keeps_the_current_position() {
        let mut state = snapshot(0, 850, RepeatMode::Off);
        state.status = PlaybackStatus::Error;
        state.revision = 7;
        let key = state.queue[0].key.clone();
        assert_eq!(retry_position(&state, 7, &key), Some((0, 850)));
        assert_eq!(retry_position(&state, 6, &key), None);
        assert_eq!(retry_position(&state, 7, "another-song"), None);
        state.status = PlaybackStatus::Loading;
        assert_eq!(retry_position(&state, 7, &key), None);
        state.status = PlaybackStatus::Stopped;
        state.index = None;
        assert_eq!(retry_position(&state, 7, &key), None);
    }

    #[test]
    fn unavailable_tracks_stop_boundedly_with_repeat_and_shuffle() {
        let mut state = snapshot(0, 0, RepeatMode::One);
        let mut failed = std::collections::HashSet::new();
        failed.insert(state.queue[0].key.clone());
        assert_eq!(next_available(&state, &failed), Some(1));
        failed.extend(state.queue.iter().map(|t| t.key.clone()));
        assert_eq!(next_available(&state, &failed), None);
        state.shuffle = true;
        state.shuffle_order = vec![2, 0, 1].into();
        assert_eq!(next_available(&state, &failed), None);
        failed.remove(&state.queue[2].key);
        assert_eq!(next_available(&state, &failed), Some(2));
        state.shuffle = false;
        state.index = Some(2);
        state.repeat_mode = RepeatMode::Off;
        assert_eq!(next_available(&state, &failed), None);
    }

    #[test]
    fn skipped_notice_explains_the_reason_and_destination() {
        assert_eq!(
            skipped_notice("示例歌曲", "音乐请求失败，请检查网络后重试"),
            "「示例歌曲」无法播放：音乐请求失败，请检查网络后重试，已跳到下一首"
        );
    }

    #[test]
    fn command_backpressure_and_initialization_failure_have_distinct_errors() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let directory = tempfile::tempdir().unwrap();
        let player = Player {
            sender,
            snapshot: Arc::new(RwLock::new(Publication::new(PlayerSnapshot::default()))),
            thread: Mutex::new(None),
            device_monitor: Mutex::new(None),
            history: PlaybackHistory::start(Arc::new(
                Store::open(&directory.path().join("player.sqlite3")).unwrap(),
            )),
        };
        player.send(Command::Pause).unwrap();
        assert_eq!(
            player.send(Command::Pause).unwrap_err(),
            "播放核心忙碌，请稍后重试"
        );
        drop(receiver);
        assert_eq!(
            player.send(Command::Pause).unwrap_err(),
            "播放核心不可用，请重启应用"
        );
        player.snapshot.write().unwrap().snapshot.error =
            Some("无法监视音频设备：Failed to start".into());
        assert_eq!(
            player.send(Command::Pause).unwrap_err(),
            "无法监视音频设备：Failed to start"
        );
        player.shutdown();
    }

    #[test]
    fn playback_options_restore_defaults_and_persist_independently() {
        let directory = crate::test_support::TestDir::new();
        let path = directory.0.join("options.sqlite3");
        let store = Store::open(&path).unwrap();
        assert_eq!(
            stored_options(&store, PlaybackOptions::default()).unwrap(),
            PlaybackOptions {
                fades: false,
                crossfade: false,
                ..PlaybackOptions::default()
            }
        );
        assert_eq!(
            serde_json::from_str::<PlaybackOptions>("{}").unwrap(),
            PlaybackOptions::default()
        );
        for autoplay in [false, true] {
            for fades in [false, true] {
                for crossfade in [false, true] {
                    let options = PlaybackOptions {
                        fades,
                        crossfade,
                        autoplay,
                        ..PlaybackOptions::default()
                    };
                    store
                        .set_setting("playbackOptions", &serde_json::to_string(&options).unwrap())
                        .unwrap();
                    let reopened = Store::open(&path).unwrap();
                    assert_eq!(
                        stored_options(&reopened, PlaybackOptions::default()).unwrap(),
                        options
                    );
                }
            }
        }
    }

    #[test]
    fn invalid_saved_playback_options_fall_back_to_snapshot_options() {
        let directory = crate::test_support::TestDir::new();
        let store = Store::open(&directory.0.join("options.sqlite3")).unwrap();
        store.set_setting("playbackOptions", "{invalid").unwrap();
        let fallback = PlaybackOptions {
            fades: true,
            crossfade: true,
            crossfade_duration_ms: 5000,
            ..PlaybackOptions::default()
        };
        assert_eq!(stored_options(&store, fallback).unwrap(), fallback);
    }

    fn snapshot(index: usize, position_ms: u64, mode: RepeatMode) -> PlayerSnapshot {
        PlayerSnapshot {
            queue: (0..3)
                .map(|id| {
                    Track::from_music(nons_music_adapter_sdk::identity::MusicTrack {
                        title: id.to_string(),
                        aliases: vec![],
                        artist: String::new(),
                        artists: vec![],
                        album_reference: None,
                        album: String::new(),
                        duration_ms: 180_000,
                        cover: Default::default(),
                        reference: nons_music_adapter_sdk::identity::EntityRef {
                            source: "netease".to_string().try_into().unwrap(),
                            kind: nons_music_adapter_sdk::identity::EntityKind::Track,
                            id: (id).to_string().try_into().unwrap(),
                        },
                        associations: vec![],
                        lyric_identifiers: vec![],
                        unavailable_reason: None,
                    })
                    .unwrap()
                })
                .collect::<Vec<_>>()
                .into(),
            index: Some(index),
            position_ms,
            duration_ms: 180_000,
            repeat_mode: mode,
            status: PlaybackStatus::Playing,
            ..PlayerSnapshot::default()
        }
    }

    #[test]
    fn saved_progress_survives_reopening_the_player_store() {
        let directory = crate::test_support::TestDir::new();
        let path = directory.0.join("player.sqlite3");
        let mut saved = snapshot(1, 42_000, RepeatMode::Off);
        saved.error = Some("old playback error".into());
        saved.media_error = Some("old media error".into());
        saved.actual_quality = Some("lossless".into());
        saved.revision = 7;
        let store = Store::open(&path).unwrap();
        store.save_player(&saved).unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        let restored = restore_player(
            serde_json::from_str(&store.setting("player").unwrap().unwrap()).unwrap(),
        );
        assert_eq!(restored.index, Some(1));
        assert_eq!(restored.position_ms, 42_000);
        assert_eq!(restored.duration_ms, 180_000);
        assert_eq!(restored.status, PlaybackStatus::Stopped);
        assert_eq!(restored.revision, 0);
        assert!(restored.error.is_none());
        assert!(restored.media_error.is_none());
        assert!(restored.actual_quality.is_none());
    }

    #[test]
    fn restored_progress_is_bounded_and_invalid_selection_is_cleared() {
        let restored = restore_player(snapshot(1, 200_000, RepeatMode::Off));
        assert_eq!(restored.position_ms, 180_000);
        let restored = restore_player(snapshot(3, 42_000, RepeatMode::Off));
        assert_eq!(restored.index, None);
        assert_eq!(restored.position_ms, 0);
        assert_eq!(restored.duration_ms, 0);
        let mut saved = snapshot(1, 42_000, RepeatMode::Off);
        Arc::make_mut(&mut saved.queue)[1].duration_ms = 0;
        let restored = restore_player(saved);
        assert_eq!(restored.duration_ms, 180_000);
        assert_eq!(restored.position_ms, 42_000);
    }

    #[test]
    fn startup_autoplay_requires_enabled_setting_and_a_stopped_current_track() {
        let mut state = snapshot(1, 42_000, RepeatMode::Off);
        state.status = PlaybackStatus::Stopped;
        assert!(!should_autoplay_on_startup(&state));
        state.playback_options.autoplay = true;
        assert!(should_autoplay_on_startup(&state));
        state.index = None;
        assert!(!should_autoplay_on_startup(&state));
        state.index = Some(1);
        state.status = PlaybackStatus::Paused;
        assert!(!should_autoplay_on_startup(&state));
    }

    #[test]
    fn fm_edits_end_session_and_late_batches_are_rejected() {
        for insert in [false, true] {
            let mut state = snapshot(1, 0, RepeatMode::Off);
            state.private_fm_session = Some(7);
            let new_track = state.queue[0].clone();
            if insert {
                state.insert_next(vec![new_track.clone()]).unwrap();
            } else {
                state.remove_track(0, &new_track.key).unwrap();
            }
            assert_eq!(state.private_fm_session, None);
            let original_len = state.queue.len();
            assert_eq!(
                state
                    .append_private_fm(7, original_len, vec![new_track])
                    .unwrap(),
                None
            );
            assert_eq!(state.queue.len(), original_len);
        }
    }

    #[test]
    fn fm_append_preserves_playback_and_rejects_old_sessions() {
        let mut state = snapshot(1, 42_000, RepeatMode::Off);
        state.private_fm_session = Some(7);
        let mut track = state.queue[0].clone();
        track.key = "fresh".into();
        assert_eq!(
            state.append_private_fm(6, 3, vec![track.clone()]).unwrap(),
            None
        );
        assert_eq!(
            state.append_private_fm(7, 2, vec![track.clone()]).unwrap(),
            None
        );
        assert_eq!(
            state
                .append_private_fm(7, 3, vec![track.clone(), track])
                .unwrap(),
            Some(0)
        );
        assert_eq!(state.queue.len(), 4);
        assert_eq!(state.index, Some(1));
        assert_eq!(state.position_ms, 42_000);
        assert_eq!(state.private_fm_session, Some(7));
    }

    #[test]
    fn fm_keeps_a_bounded_queue_across_repeated_refills() {
        let mut state = snapshot(1, 42_000, RepeatMode::Off);
        state.private_fm_session = Some(7);
        for id in 3..2003 {
            state.index = Some(state.queue.len() - 2);
            let current_key = state.current().unwrap().key.clone();
            let mut track = state.queue[0].clone();
            track.key = id.to_string();
            let len = state.queue.len();
            state.append_private_fm(7, len, vec![track]).unwrap();
            assert!(state.queue.len() <= 1000);
            assert_eq!(state.current().unwrap().key, current_key);
            assert_eq!(state.position_ms, 42_000);
        }
    }

    #[test]
    fn previous_near_end_switches_track_instead_of_restarting_current() {
        let state = snapshot(1, 179_000, RepeatMode::Off);
        assert!(
            matches!(previous_command(&state), Some(Command::Jump(0))),
            "上一首必须选择队列中的前一首，不能 seek(0) 重播当前歌曲"
        );
    }

    #[test]
    fn previous_selection_is_independent_of_position_status_and_repeat() {
        for mode in [RepeatMode::Off, RepeatMode::All, RepeatMode::One] {
            for position_ms in [0, 3000, 3001, 90_000, 179_000, 180_000] {
                for status in [
                    PlaybackStatus::Loading,
                    PlaybackStatus::Playing,
                    PlaybackStatus::Paused,
                    PlaybackStatus::Buffering,
                ] {
                    let mut state = snapshot(2, position_ms, mode);
                    state.status = status;
                    assert!(matches!(previous_command(&state), Some(Command::Jump(1))));
                }
            }
        }
    }

    #[test]
    fn previous_wraps_only_when_repeating_and_requires_current_track() {
        assert!(previous_command(&snapshot(0, 179_000, RepeatMode::Off)).is_none());
        for mode in [RepeatMode::All, RepeatMode::One] {
            assert!(matches!(
                previous_command(&snapshot(0, 179_000, mode)),
                Some(Command::Jump(2))
            ));
        }
        assert!(previous_command(&PlayerSnapshot::default()).is_none());
        let mut state = snapshot(0, 179_000, RepeatMode::All);
        state.queue = Arc::default();
        assert!(previous_command(&state).is_none());
        state = snapshot(3, 179_000, RepeatMode::All);
        assert!(previous_command(&state).is_none());
    }
}
