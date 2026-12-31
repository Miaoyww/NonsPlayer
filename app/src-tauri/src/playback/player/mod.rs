use super::history::PlaybackHistory;
use super::native_audio::{AudioEngine, OutputDevice};
use super::publication::{PlayerBootstrap, PlayerEvent, PlayerProgress, PlayerState, Publication};
use super::thumbar::ThumbarControls;
use crate::infrastructure::error::{AppError, TypedResult};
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
        Arc, Condvar, Mutex, RwLock,
    },
    time::{Duration, Instant},
};
use tauri::{Emitter, Manager};
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;

mod cache;
mod command;
mod device;
mod failure;
mod feedback;
mod load;
mod publish;
mod run;

const COMMAND_CAPACITY: usize = 64;
const EVENT_BROADCAST_CAPACITY: usize = 64;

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
        reply: oneshot::Sender<AppResult<()>>,
    },
    SetPlaybackMode {
        revision: u64,
        mode: PlaybackMode,
        reply: oneshot::Sender<AppResult<()>>,
    },
    #[cfg(target_os = "android")]
    Media {
        command: Box<Command>,
        reply: oneshot::Sender<AppResult<crate::platform::android::playback::Snapshot>>,
    },
    Collection {
        entity: crate::music::identity::EntityRef,
        track: Option<Box<Track>>,
        cached: Option<crate::music::collections::CachedCollection>,
        scope: String,
        fallback_cover: String,
        reply: oneshot::Sender<AppResult<bool>>,
    },
    CollectionReady {
        serial: u64,
        scope: String,
        prefix: Vec<String>,
        entity: crate::music::identity::EntityRef,
        fallback_cover: String,
        result: AppResult<(Vec<Track>, bool)>,
        reply: oneshot::Sender<AppResult<bool>>,
    },
    Queue(Vec<Track>, usize),
    QueueWithOrigin(
        Vec<Track>,
        usize,
        Option<nons_music_adapter_sdk::playback_report::PlaybackOrigin>,
    ),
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
        reply: oneshot::Sender<TypedResult<()>>,
    },
    Retry {
        revision: u64,
        key: String,
    },
    Pause,
    PauseAndRelease(oneshot::Sender<AppResult<()>>),
    Toggle,
    Resume,
    Stop,
    Clear,
    Remove(usize, String),
    MoveTrack {
        from: usize,
        to: usize,
        key: String,
    },
    Next,
    Previous,
    Repeat,
    Shuffle,
    Seek(u64),
    Volume(f64),
    Theme(tauri::Theme),
    Device(Option<String>, oneshot::Sender<AppResult<()>>),
    Options(PlaybackOptions, oneshot::Sender<AppResult<()>>),
    SetDspOptions(
        crate::playback::native_audio::dsp::AudioDspOptions,
        oneshot::Sender<AppResult<crate::playback::native_audio::dsp::AudioDspOptions>>,
    ),
    SetDspBypass(bool),
    SetTransitionPlan(
        crate::playback::native_audio::dsp::TransitionPlan,
        oneshot::Sender<AppResult<crate::playback::native_audio::dsp::TransitionPlan>>,
    ),
    ClearTransitionPlan(oneshot::Sender<AppResult<()>>),
    LoudnessReady {
        key: String,
        metadata: crate::playback::loudness::LoudnessMetadata,
    },
    SongCacheReady {
        key: String,
        quality: String,
    },
    Resolved {
        generation: u64,
        index: usize,
        key: String,
        quality: String,
        result: Box<AppResult<crate::music::service::ResolvedPlayback>>,
        pending: Option<crate::playback::native_audio::PendingDecoder>,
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

fn stored_dsp_options(
    store: &Store,
) -> AppResult<crate::playback::native_audio::dsp::AudioDspOptions> {
    Ok(match store.setting("audioDspOptions")? {
        Some(value) => serde_json::from_str(&value)
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn(
                    "playback.restore.decode_dsp_options",
                    error,
                );
            })
            .ok()
            .filter(
                |opts: &crate::playback::native_audio::dsp::AudioDspOptions| {
                    opts.validate().is_ok()
                },
            )
            .unwrap_or_default(),
        None => Default::default(),
    })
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

async fn store_blocking<T, F>(store: Arc<Store>, f: F) -> AppResult<T>
where
    T: Send + 'static,
    F: FnOnce(&Store) -> AppResult<T> + Send + 'static,
{
    tokio::task::spawn_blocking(move || f(&store))
        .await
        .map_err(|error| error.to_string())?
}

struct CompletionFlag {
    done: Mutex<bool>,
    cv: Condvar,
}

impl CompletionFlag {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            done: Mutex::new(false),
            cv: Condvar::new(),
        })
    }

    fn mark_done(&self) {
        if let Ok(mut done) = self.done.lock() {
            *done = true;
            self.cv.notify_all();
        }
    }

    fn wait_timeout(&self, timeout: Duration) {
        let Ok(mut done) = self.done.lock() else {
            return;
        };
        let deadline = Instant::now() + timeout;
        while !*done {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            done = match self.cv.wait_timeout(done, remaining) {
                Ok((next, result)) => {
                    if result.timed_out() {
                        break;
                    }
                    next
                }
                Err(_) => break,
            };
        }
    }
}

pub struct Player {
    sender: mpsc::Sender<Command>,
    snapshot: Arc<RwLock<Publication>>,
    dsp_options: Arc<RwLock<crate::playback::native_audio::dsp::AudioDspOptions>>,
    transition_plan: Arc<RwLock<Option<crate::playback::native_audio::dsp::TransitionPlan>>>,
    events: broadcast::Sender<PlayerEvent>,
    #[allow(dead_code)]
    state_watch: watch::Sender<Arc<PlayerState>>,
    #[allow(dead_code)]
    progress_watch: watch::Sender<PlayerProgress>,
    cancel: CancellationToken,
    done: Arc<CompletionFlag>,
    task: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    history: Arc<PlaybackHistory>,
}

#[derive(Clone)]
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
        http: Arc<crate::infrastructure::http::Http>,
        music: Arc<MusicService>,
        song_cache: Arc<crate::playback::song_cache::SongCache>,
        loudness: Arc<crate::playback::loudness::LoudnessService>,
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
        let initial_dsp = stored_dsp_options(&store)?;
        let dsp_options = Arc::new(RwLock::new(initial_dsp.clone()));
        let transition_plan = Arc::new(RwLock::new(None));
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
        let publication = Publication::new(restored);
        let initial_bootstrap = publication.bootstrap();
        let snapshot = Arc::new(RwLock::new(publication));
        let (events, _) = broadcast::channel(EVENT_BROADCAST_CAPACITY);
        let (state_watch, _) = watch::channel(Arc::new(initial_bootstrap.state));
        let (progress_watch, _) = watch::channel(initial_bootstrap.progress);
        let cancel = CancellationToken::new();
        let done = CompletionFlag::new();

        let history = PlaybackHistory::start(Arc::clone(&store));
        let (sender, receiver) = mpsc::channel(COMMAND_CAPACITY);
        let media_cover_runtime = cover_runtime.clone();
        let thumbar = app
            .get_webview_window("main")
            .ok_or_else(|| "主窗口不可用".to_string())
            .and_then(|window| ThumbarControls::new(&window, sender.clone(), cover_runtime));

        let shared = Arc::clone(&snapshot);
        let actor_dsp = Arc::clone(&dsp_options);
        let actor_transition = Arc::clone(&transition_plan);
        let actor_loudness = Arc::clone(&loudness);
        let actor_sender = sender.clone();
        let actor_history = Arc::clone(&history);
        let actor_events = events.clone();
        let actor_state_watch = state_watch.clone();
        let actor_progress_watch = progress_watch.clone();
        let actor_cancel = cancel.clone();
        let actor_done = Arc::clone(&done);

        let task = tauri::async_runtime::spawn(async move {
            let init_app = app.clone();
            let init_store = store.clone();
            let init_shared = shared.clone();
            let init_sender = actor_sender.clone();
            let init_result = tokio::task::spawn_blocking(move || {
                #[cfg(windows)]
                let _com = super::native_audio::ComScope::initialize();
                Actor::new(
                    init_app,
                    init_store,
                    http,
                    music,
                    song_cache,
                    actor_loudness,
                    actor_dsp,
                    actor_transition,
                    initial_dsp,
                    actor_history,
                    init_shared,
                    init_sender,
                    actor_events,
                    actor_state_watch,
                    actor_progress_watch,
                    actor_cancel.clone(),
                    hwnd,
                    thumbar,
                    media_cover_runtime,
                )
            })
            .await;

            match init_result {
                Ok(Ok(actor)) => {
                    actor.run(receiver).await;
                }
                Ok(Err(error)) => {
                    publish_init_error(&app, &shared, error);
                }
                Err(error) => {
                    publish_init_error(&app, &shared, error.to_string());
                }
            }
            actor_done.mark_done();
        });

        Ok(Self {
            sender,
            snapshot,
            dsp_options,
            transition_plan,
            events,
            state_watch,
            progress_watch,
            cancel,
            done,
            task: Mutex::new(Some(task)),
            history,
        })
    }

    pub fn send(&self, command: Command) -> AppResult<()> {
        self.send_typed(command).map_err(String::from)
    }

    pub fn send_typed(&self, command: Command) -> TypedResult<()> {
        self.sender.try_send(command).map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => AppError::Busy("播放核心忙碌，请稍后重试".into()),
            mpsc::error::TrySendError::Closed(_) => {
                let message = self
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
                    .unwrap_or_else(|| "播放核心不可用，请重启应用".into());
                AppError::Unavailable(message)
            }
        })
    }

    pub async fn send_external_typed(&self, command: Command) -> TypedResult<()> {
        let (reply, receiver) = oneshot::channel();
        self.send_typed(Command::External {
            command: Box::new(command),
            reply,
        })?;
        tokio::time::timeout(Duration::from_secs(5), receiver)
            .await
            .map_err(|_| AppError::Busy("播放核心命令处理超时".into()))?
            .map_err(|_| AppError::Unavailable("播放核心未返回命令结果".into()))?
    }

    #[allow(dead_code)]
    pub(crate) fn subscribe_events(&self) -> broadcast::Receiver<PlayerEvent> {
        self.events.subscribe()
    }

    pub(in crate::playback) fn shared_snapshot(&self) -> Arc<RwLock<Publication>> {
        Arc::clone(&self.snapshot)
    }

    #[allow(dead_code)]
    pub(crate) fn subscribe_state(&self) -> watch::Receiver<Arc<PlayerState>> {
        self.state_watch.subscribe()
    }

    #[allow(dead_code)]
    pub(crate) fn subscribe_progress(&self) -> watch::Receiver<PlayerProgress> {
        self.progress_watch.subscribe()
    }

    pub fn theme_changed(&self, theme: tauri::Theme) {
        let _ = self
            .sender
            .try_send(Command::Theme(theme))
            .inspect_err(|error| {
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

    pub async fn pause_and_release_async(&self) -> AppResult<()> {
        let (sender, receiver) = oneshot::channel();
        self.send(Command::PauseAndRelease(sender))?;
        tokio::time::timeout(Duration::from_secs(3), receiver)
            .await
            .map_err(|_| "释放音频设备超时".to_string())?
            .map_err(|_| "释放音频设备失败".to_string())?
    }

    pub async fn set_device_async(&self, id: Option<String>) -> AppResult<()> {
        let (sender, receiver) = oneshot::channel();
        self.send(Command::Device(id, sender))?;
        tokio::time::timeout(Duration::from_secs(5), receiver)
            .await
            .map_err(|_| "切换音频设备超时".to_string())?
            .map_err(|_| "切换音频设备失败".to_string())?
    }

    pub async fn set_options_async(&self, options: PlaybackOptions) -> AppResult<()> {
        let (sender, receiver) = oneshot::channel();
        self.send(Command::Options(options, sender))?;
        tokio::time::timeout(Duration::from_secs(3), receiver)
            .await
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("playback.options.reply_timeout", error);
            })
            .map_err(|_| "保存播放设置超时".to_string())?
            .map_err(|_| "保存播放设置失败".to_string())?
    }

    pub fn dsp_options(&self) -> AppResult<crate::playback::native_audio::dsp::AudioDspOptions> {
        self.dsp_options
            .read()
            .map(|guard| guard.clone())
            .map_err(|_| "音频 DSP 设置不可用".into())
    }

    pub async fn set_dsp_options_async(
        &self,
        options: crate::playback::native_audio::dsp::AudioDspOptions,
    ) -> AppResult<crate::playback::native_audio::dsp::AudioDspOptions> {
        options.validate()?;
        let (sender, receiver) = oneshot::channel();
        self.send(Command::SetDspOptions(options, sender))?;
        tokio::time::timeout(Duration::from_secs(3), receiver)
            .await
            .map_err(|_| "更新音频 DSP 设置超时".to_string())?
            .map_err(|_| "更新音频 DSP 设置失败".to_string())?
    }

    pub fn set_dsp_bypass(&self, bypass: bool) -> AppResult<()> {
        self.send(Command::SetDspBypass(bypass))
    }

    pub fn transition_plan(
        &self,
    ) -> AppResult<Option<crate::playback::native_audio::dsp::TransitionPlan>> {
        self.transition_plan
            .read()
            .map(|guard| guard.clone())
            .map_err(|_| "过渡计划状态不可用".into())
    }

    pub async fn set_transition_plan_async(
        &self,
        plan: crate::playback::native_audio::dsp::TransitionPlan,
    ) -> AppResult<crate::playback::native_audio::dsp::TransitionPlan> {
        plan.validate()?;
        let (sender, receiver) = oneshot::channel();
        self.send(Command::SetTransitionPlan(plan, sender))?;
        tokio::time::timeout(Duration::from_secs(3), receiver)
            .await
            .map_err(|_| "设置过渡计划超时".to_string())?
            .map_err(|_| "设置过渡计划失败".to_string())?
    }

    pub async fn clear_transition_plan_async(&self) -> AppResult<()> {
        let (sender, receiver) = oneshot::channel();
        self.send(Command::ClearTransitionPlan(sender))?;
        tokio::time::timeout(Duration::from_secs(3), receiver)
            .await
            .map_err(|_| "清除过渡计划超时".to_string())?
            .map_err(|_| "清除过渡计划失败".to_string())?
    }

    pub async fn output_devices_async(&self) -> AppResult<Vec<OutputDevice>> {
        // Output device enumeration is stateless and must never wait behind the playback actor
        // command queue or SQLite writes.
        tokio::time::timeout(
            Duration::from_secs(5),
            tokio::task::spawn_blocking(|| {
                #[cfg(windows)]
                let _com = super::native_audio::ComScope::initialize();
                super::native_audio::output_devices()
            }),
        )
        .await
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("playback.devices.reply_timeout", error);
        })
        .map_err(|_| "读取音频设备超时".to_string())?
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("playback.devices.join", error);
        })
        .map_err(|_| "读取音频设备失败".to_string())?
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("playback.audio.devices", error);
        })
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
        self.cancel.cancel();
        let _ = self.sender.try_send(Command::Shutdown);
        self.done.wait_timeout(Duration::from_secs(3));
        if let Ok(mut task) = self.task.lock().inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("playback.shutdown.task_lock", error);
        }) {
            if let Some(task) = task.take() {
                task.abort();
            }
        }
        self.history.shutdown();
    }
}

fn publish_init_error(app: &tauri::AppHandle, shared: &Arc<RwLock<Publication>>, error: String) {
    if let Ok(mut state) = shared.write().inspect_err(|error| {
        crate::infrastructure::diagnostics::warn("playback.start.failure_state_lock", error);
    }) {
        let mut failed = state.snapshot.clone();
        failed.status = PlaybackStatus::Error;
        failed.error = Some(error);
        let (event, _, progress) = state.update(&failed);
        let _ = app.emit("player-state", event).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("app.emit", error);
        });
        if let Some(progress) = progress {
            let _ = app.emit("player-progress", progress).inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("app.emit", error);
            });
        }
    }
}

struct Actor {
    audio_engine: AudioEngine,
    selections: std::collections::BTreeMap<String, crate::music::service::PlaybackSelection>,
    stream_overrides: std::collections::BTreeSet<String>,
    app: tauri::AppHandle,
    store: Arc<Store>,
    history: Arc<PlaybackHistory>,
    music: Arc<MusicService>,
    song_cache: Arc<crate::playback::song_cache::SongCache>,
    loudness: Arc<crate::playback::loudness::LoudnessService>,
    dsp_options: Arc<RwLock<crate::playback::native_audio::dsp::AudioDspOptions>>,
    transition_plan: Arc<RwLock<Option<crate::playback::native_audio::dsp::TransitionPlan>>>,
    current_dsp: crate::playback::native_audio::dsp::AudioDspOptions,
    shared: Arc<RwLock<Publication>>,
    sender: mpsc::Sender<Command>,
    events: broadcast::Sender<PlayerEvent>,
    state_watch: watch::Sender<Arc<PlayerState>>,
    progress_watch: watch::Sender<PlayerProgress>,
    cancel: CancellationToken,
    job_cancel: CancellationToken,
    state: PlayerSnapshot,
    media: Option<MediaControls>,
    thumbar: Option<ThumbarControls>,
    desired_playing: bool,
    failed_keys: std::collections::HashSet<String>,
    resource_retry: Option<(String, u8)>,
    current_from_cache: bool,
    current_cache_quality: Option<String>,
    current_provider_loudness: Option<crate::playback::loudness::LoudnessMetadata>,
    next_provider_loudness: Option<crate::playback::loudness::LoudnessMetadata>,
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
    listen_last: Instant,
    listen_pending_ms: u64,
    play_instance_id: String,
    recorded_instance_id: Option<String>,
}

impl Actor {
    async fn download_mapping(&self, track: &Track) -> Option<DownloadedLocal> {
        if matches!(track.source, TrackSource::Local { .. }) {
            return None;
        }
        let key = track.key.clone();
        store_blocking(self.store.clone(), move |store| store.download_local(&key))
            .await
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("playback.local_download", error);
            })
            .ok()
            .flatten()
    }

    async fn local_playback(&self, track: &Track) -> Option<DownloadedLocal> {
        self.download_mapping(track)
            .await
            .filter(|local| std::path::Path::new(&local.path).is_file())
    }

    async fn refresh_local_playback(&mut self) {
        let local = match self.state.current().cloned() {
            Some(track) => self.local_playback(&track).await,
            None => None,
        };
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
