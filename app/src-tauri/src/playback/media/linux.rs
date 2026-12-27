use super::MediaCover;
use crate::{
    model::{AppResult, PlaybackStatus, PlayerSnapshot, RepeatMode, Track, TrackSource},
    player::Command,
};
use mpris_server::{
    LoopStatus, Metadata, PlaybackStatus as MprisPlaybackStatus, Player, Time, TrackId,
};
use nons_music_adapter_sdk::cover::CoverSize;
use sha2::{Digest, Sha256};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::JoinHandle,
    time::Duration,
};
use tokio::sync::{
    mpsc::{error::TrySendError, Sender},
    Notify,
};

const BUS_NAME_SUFFIX: &str = "Nons";
const IDENTITY: &str = "Nons";
const DESKTOP_ENTRY: &str = "Nons";
const DISCONTINUITY_MS: u64 = 1500;

pub struct MediaControls {
    pending: Arc<Pending>,
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
    stopped: Arc<AtomicBool>,
}

impl MediaControls {
    pub fn new(
        _: isize,
        sender: Sender<Command>,
        cover: Option<super::MediaCover>,
    ) -> AppResult<Self> {
        let pending = Arc::new(Pending::default());
        let shared = Arc::new(Shared::default());
        let stopped = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
        let worker_pending = Arc::clone(&pending);
        let worker_shared = Arc::clone(&shared);
        let worker_stopped = Arc::clone(&stopped);
        let worker = std::thread::Builder::new()
            .name("nons-mpris".into())
            .spawn(move || {
                run(
                    worker_pending,
                    worker_shared,
                    worker_stopped,
                    sender,
                    ready_tx,
                    cover,
                );
            })
            .map_err(|error| format!("启动 MPRIS 线程失败：{error}"))?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                pending,
                shared,
                worker: Some(worker),
                stopped,
            }),
            Ok(Err(error)) => {
                stopped.store(true, Ordering::Release);
                pending.notify.notify_one();
                let _ = worker.join();
                Err(error)
            }
            Err(_) => {
                stopped.store(true, Ordering::Release);
                pending.notify.notify_one();
                let _ = worker.join();
                Err("MPRIS 线程意外退出".into())
            }
        }
    }

    pub fn update(&mut self, state: &PlayerSnapshot) -> AppResult<()> {
        let error = self.shared.error();
        let current = state.current();
        self.pending.publish(Snapshot {
            status: state.status,
            can_next: state.following(true).is_some(),
            can_previous: state.previous().is_some(),
            can_seek: current.is_some() && state.duration_ms > 0,
            position_ms: state.position_ms,
            volume: bounded_volume(state.volume),
            shuffle: state.shuffle,
            repeat: state.repeat_mode,
            track: current.map(TrackSnapshot::from_track),
        });
        if let Some(error) = error {
            return Err(error);
        }
        Ok(())
    }
    #[allow(dead_code)]
    pub fn clear_resolved_covers(&self) {}
}

impl Drop for MediaControls {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        self.pending.notify.notify_one();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[derive(Default)]
struct Pending {
    snapshot: Mutex<Option<Snapshot>>,
    notify: Notify,
}

impl Pending {
    fn publish(&self, snapshot: Snapshot) {
        match self.snapshot.lock() {
            Ok(mut current) => *current = Some(snapshot),
            Err(error) => {
                crate::infrastructure::diagnostics::warn("mpris.pending.lock", error);
                return;
            }
        }
        self.notify.notify_one();
    }

    fn take(&self) -> Option<Snapshot> {
        match self.snapshot.lock() {
            Ok(mut current) => current.take(),
            Err(error) => {
                crate::infrastructure::diagnostics::warn("mpris.pending.lock", error);
                None
            }
        }
    }
}

#[derive(Default)]
struct Shared {
    track_id: Mutex<Option<TrackId>>,
    error: Mutex<Option<String>>,
}

impl Shared {
    fn set_error(&self, error: String) {
        match self.error.lock() {
            Ok(mut current) => *current = Some(error),
            Err(lock_error) => {
                crate::infrastructure::diagnostics::warn("mpris.error.lock", lock_error);
            }
        }
    }

    fn clear_error(&self) {
        match self.error.lock() {
            Ok(mut current) => {
                current.take();
            }
            Err(lock_error) => {
                crate::infrastructure::diagnostics::warn("mpris.error.lock", lock_error);
            }
        }
    }

    fn error(&self) -> Option<String> {
        match self.error.lock() {
            Ok(current) => current.clone(),
            Err(lock_error) => {
                crate::infrastructure::diagnostics::warn("mpris.error.lock", lock_error);
                None
            }
        }
    }

    fn set_track_id(&self, value: Option<TrackId>) {
        match self.track_id.lock() {
            Ok(mut current) => *current = value,
            Err(lock_error) => {
                crate::infrastructure::diagnostics::warn("mpris.track_id.lock", lock_error);
            }
        }
    }

    fn track_id(&self) -> Option<TrackId> {
        match self.track_id.lock() {
            Ok(current) => current.clone(),
            Err(lock_error) => {
                crate::infrastructure::diagnostics::warn("mpris.track_id.lock", lock_error);
                None
            }
        }
    }
}

struct Snapshot {
    status: PlaybackStatus,
    can_next: bool,
    can_previous: bool,
    can_seek: bool,
    position_ms: u64,
    volume: f64,
    shuffle: bool,
    repeat: RepeatMode,
    track: Option<TrackSnapshot>,
}

struct TrackSnapshot {
    id: TrackId,
    title: String,
    artists: Vec<String>,
    album: String,
    duration_ms: u64,
    cover: String,
    local_url: Option<String>,
}

impl TrackSnapshot {
    fn from_track(track: &Track) -> Self {
        let mut artists = track
            .artists
            .iter()
            .map(|credit| credit.name.clone())
            .filter(|name| !name.is_empty())
            .collect::<Vec<_>>();
        if artists.is_empty() && !track.artist.is_empty() {
            artists.push(track.artist.clone());
        }
        let local_url = match &track.source {
            TrackSource::Local { path, .. } => file_uri(path),
            TrackSource::Online { .. } => None,
        };
        Self {
            id: track_id(&track.key),
            title: track.title.clone(),
            artists,
            album: track.album.clone(),
            duration_ms: track.duration_ms,
            cover: track.cover.url(CoverSize::Exlarge).to_owned(),
            local_url,
        }
    }

    fn metadata(&self, art_url: Option<String>) -> Metadata {
        let mut builder = Metadata::builder()
            .trackid(self.id.clone())
            .title(self.title.clone())
            .length(Time::from_millis(
                self.duration_ms.min(i64::MAX as u64) as i64
            ));
        if !self.artists.is_empty() {
            builder = builder.artist(self.artists.clone());
        }
        if !self.album.is_empty() {
            builder = builder.album(self.album.clone());
        }
        if let Some(url) = &art_url {
            builder = builder.art_url(url.clone());
        }
        if let Some(url) = &self.local_url {
            builder = builder.url(url.clone());
        }
        builder.build()
    }
}

#[derive(Default)]
struct LastState {
    status: PlaybackStatus,
    track_id: Option<TrackId>,
    position_ms: u64,
    has_position: bool,
}

fn run(
    pending: Arc<Pending>,
    shared: Arc<Shared>,
    stopped: Arc<AtomicBool>,
    sender: Sender<Command>,
    ready: std::sync::mpsc::SyncSender<AppResult<()>>,
    cover: Option<MediaCover>,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = ready.send(Err(format!("初始化 MPRIS 运行时失败：{error}")));
            return;
        }
    };
    let local = tokio::task::LocalSet::new();
    runtime.block_on(local.run_until(async move {
        let player = match build_player(sender, Arc::clone(&shared)).await {
            Ok(player) => player,
            Err(error) => {
                let _ = ready.send(Err(error));
                return;
            }
        };
        let _ = ready.send(Ok(()));
        tokio::task::spawn_local(player.run());
        let mut last = LastState::default();
        let mut retry: Option<Snapshot> = None;
        loop {
            if stopped.load(Ordering::Acquire) {
                break;
            }
            let notified = pending.notify.notified();
            if let Some(snapshot) = pending.take().or_else(|| retry.take()) {
                retry = None;
                if let Err(error) =
                    apply(&player, &shared, &snapshot, &mut last, cover.as_ref()).await
                {
                    let message = format!("MPRIS 同步失败：{error}");
                    crate::infrastructure::diagnostics::warn("mpris.apply", &message);
                    shared.set_error(message);
                    retry = Some(snapshot);
                    tokio::time::sleep(Duration::from_millis(500)).await;
                } else {
                    shared.clear_error();
                }
                continue;
            }
            tokio::select! {
                _ = notified => {}
                _ = tokio::time::sleep(Duration::from_millis(500)) => {}
            }
        }
    }));
}

async fn build_player(sender: Sender<Command>, shared: Arc<Shared>) -> AppResult<Player> {
    let player = Player::builder(BUS_NAME_SUFFIX)
        .identity(IDENTITY)
        .desktop_entry(DESKTOP_ENTRY)
        .can_quit(false)
        .can_raise(false)
        .can_set_fullscreen(false)
        .has_track_list(false)
        .can_play(true)
        .can_pause(true)
        .can_seek(true)
        .can_control(true)
        .rate(1.0)
        .minimum_rate(1.0)
        .maximum_rate(1.0)
        .build()
        .await
        .map_err(|error| format!("启动 MPRIS 服务失败：{error}"))?;

    let play_sender = sender.clone();
    player.connect_play(move |_| send(&play_sender, Command::Resume));
    let pause_sender = sender.clone();
    player.connect_pause(move |_| send(&pause_sender, Command::Pause));
    let toggle_sender = sender.clone();
    player.connect_play_pause(move |_| send(&toggle_sender, Command::Toggle));
    let stop_sender = sender.clone();
    player.connect_stop(move |_| send(&stop_sender, Command::Stop));
    let next_sender = sender.clone();
    player.connect_next(move |_| send(&next_sender, Command::Next));
    let previous_sender = sender.clone();
    player.connect_previous(move |_| send(&previous_sender, Command::Previous));

    let seek_sender = sender.clone();
    player.connect_seek(move |player, offset| {
        let target = player
            .position()
            .as_millis()
            .saturating_add(offset.as_millis())
            .max(0) as u64;
        send(&seek_sender, Command::Seek(target));
    });

    let position_sender = sender.clone();
    let position_shared = Arc::clone(&shared);
    player.connect_set_position(move |_, track_id, position| {
        if position_shared.track_id().as_ref() == Some(track_id) {
            send(
                &position_sender,
                Command::Seek(position.as_millis().max(0) as u64),
            );
        }
    });

    let shuffle_sender = sender.clone();
    player.connect_set_shuffle(move |_, shuffle| {
        send(&shuffle_sender, Command::SetShuffleNow(shuffle));
    });

    let repeat_sender = sender.clone();
    player.connect_set_loop_status(move |_, status| {
        send(&repeat_sender, Command::SetRepeatNow(repeat_mode(status)));
    });

    player.connect_set_volume(move |_, volume| {
        if volume.is_finite() {
            send(&sender, Command::Volume(volume.clamp(0.0, 1.0)));
        }
    });

    Ok(player)
}

async fn apply(
    player: &Player,
    shared: &Shared,
    snapshot: &Snapshot,
    last: &mut LastState,
    cover: Option<&MediaCover>,
) -> AppResult<()> {
    player
        .set_playback_status(map_status(snapshot.status, last.status))
        .await
        .map_err(|error| format!("同步播放状态失败：{error}"))?;
    player
        .set_can_go_next(snapshot.can_next)
        .await
        .map_err(|error| format!("同步下一首状态失败：{error}"))?;
    player
        .set_can_go_previous(snapshot.can_previous)
        .await
        .map_err(|error| format!("同步上一首状态失败：{error}"))?;
    player
        .set_can_seek(snapshot.can_seek)
        .await
        .map_err(|error| format!("同步定位状态失败：{error}"))?;
    player
        .set_volume(snapshot.volume)
        .await
        .map_err(|error| format!("同步音量失败：{error}"))?;
    player
        .set_shuffle(snapshot.shuffle)
        .await
        .map_err(|error| format!("同步随机播放失败：{error}"))?;
    player
        .set_loop_status(map_repeat(snapshot.repeat))
        .await
        .map_err(|error| format!("同步循环模式失败：{error}"))?;

    if let Some(track) = &snapshot.track {
        if last.track_id.as_ref() != Some(&track.id) {
            let id = track.id.clone();
            let art_url = if nons_music_adapter_sdk::cover::is_host_cover_url(&track.cover) {
                match cover {
                    Some(cover) => cover
                        .runtime
                        .fetch(track.cover.clone(), &cover.app)
                        .await
                        .ok()
                        .and_then(|path| file_uri(&path)),
                    None => None,
                }
            } else {
                uri(&track.cover)
            };
            player
                .set_metadata(track.metadata(art_url))
                .await
                .map_err(|error| format!("同步歌曲信息失败：{error}"))?;
            shared.set_track_id(Some(id.clone()));
            last.track_id = Some(id);
            last.has_position = false;
        }
    } else if last.track_id.is_some() {
        player
            .set_metadata(Metadata::new())
            .await
            .map_err(|error| format!("清除歌曲信息失败：{error}"))?;
        shared.set_track_id(None);
        last.track_id = None;
        last.has_position = false;
    }

    let position = Time::from_millis(snapshot.position_ms.min(i64::MAX as u64) as i64);
    player.set_position(position);
    if last.has_position && snapshot.position_ms.abs_diff(last.position_ms) > DISCONTINUITY_MS {
        player
            .seeked(position)
            .await
            .map_err(|error| format!("发送播放位置跳变失败：{error}"))?;
    }
    last.status = snapshot.status;
    last.position_ms = snapshot.position_ms;
    last.has_position = true;
    Ok(())
}

fn send(sender: &Sender<Command>, command: Command) {
    match sender.try_send(command) {
        Ok(()) => {}
        Err(TrySendError::Full(_)) => {
            crate::infrastructure::diagnostics::warn("mpris.command", "播放命令队列已满");
        }
        Err(TrySendError::Closed(_)) => {
            crate::infrastructure::diagnostics::warn("mpris.command", "播放命令队列已关闭");
        }
    }
}

fn track_id(key: &str) -> TrackId {
    let digest = Sha256::digest(key.as_bytes());
    let hash = hex::encode(&digest[..16]);
    TrackId::try_from(format!("/org/nons/Nons/track/{hash}")).unwrap_or(TrackId::NO_TRACK)
}

fn uri(value: &str) -> Option<String> {
    if value.is_empty() {
        return None;
    }
    if value.starts_with("http://") || value.starts_with("https://") || value.starts_with("file://")
    {
        return Some(value.to_owned());
    }
    url::Url::from_file_path(value)
        .ok()
        .map(|url| url.to_string())
}

fn file_uri(path: &str) -> Option<String> {
    url::Url::from_file_path(path)
        .ok()
        .map(|url| url.to_string())
}

fn map_status(status: PlaybackStatus, last: PlaybackStatus) -> MprisPlaybackStatus {
    match status {
        PlaybackStatus::Playing => MprisPlaybackStatus::Playing,
        PlaybackStatus::Paused => MprisPlaybackStatus::Paused,
        PlaybackStatus::Loading | PlaybackStatus::Buffering => match last {
            PlaybackStatus::Paused => MprisPlaybackStatus::Paused,
            _ => MprisPlaybackStatus::Playing,
        },
        PlaybackStatus::Stopped | PlaybackStatus::Error => MprisPlaybackStatus::Stopped,
    }
}

fn map_repeat(mode: RepeatMode) -> LoopStatus {
    match mode {
        RepeatMode::Off => LoopStatus::None,
        RepeatMode::All => LoopStatus::Playlist,
        RepeatMode::One => LoopStatus::Track,
    }
}

fn repeat_mode(status: LoopStatus) -> RepeatMode {
    match status {
        LoopStatus::None => RepeatMode::Off,
        LoopStatus::Track => RepeatMode::One,
        LoopStatus::Playlist => RepeatMode::All,
    }
}

fn bounded_volume(volume: f64) -> f64 {
    if volume.is_finite() {
        volume.clamp(0.0, 1.0)
    } else {
        0.0
    }
}
