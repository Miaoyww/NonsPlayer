//! Decoupled playback session tracker and non-blocking event fan-out.
//!
//! Runs completely off the playback Actor and audio output thread: subscribes to
//! `PlayerEvent` broadcasts, maintains active session timing without counting seeks,
//! and fans out via independent bounded `try_send` channels to functional plugins
//! (desktop only) and music adapters (desktop + Android).
use crate::{
    model::{PlaybackMode, PlaybackStatus, PlayerSnapshot, RepeatMode, Track, TrackSource},
    music::{
        identity::EntityRef,
        manager::AdapterManager,
        playback_report::{
            PlaybackDelivery, PlaybackEndReason, PlaybackEventKind, PlaybackOrigin,
            PlaybackPlayMode, PlaybackReportRequest,
        },
    },
    playback::publication::PlayerEvent,
};
use serde::Serialize;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{broadcast, mpsc};

const SEEK_THRESHOLD_MS: i64 = 2_000;
const MAX_PLAYING_DELTA_MS: i64 = 5_000;
const MIN_SCROBBLE_DURATION_MS: u64 = 30_000;
const MAX_SCROBBLE_THRESHOLD_MS: u64 = 240_000;
const FANOUT_CHANNEL_CAPACITY: usize = 64;
const SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_millis(1_500);

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicTrack {
    pub key: String,
    pub title: String,
    pub artist: String,
    pub artists: Vec<String>,
    pub album: String,
    pub duration_ms: u64,
    pub cover: String,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference: Option<EntityRef>,
}

impl PublicTrack {
    pub fn from_track(track: &Track) -> Self {
        let cover_url = track
            .cover
            .url(nons_music_adapter_sdk::cover::CoverSize::Original);
        let cover = if cover_url.starts_with("http://") || cover_url.starts_with("https://") {
            cover_url.to_owned()
        } else {
            String::new()
        };
        let artists = if track.artists.is_empty() {
            if track.artist.trim().is_empty() {
                Vec::new()
            } else {
                vec![track.artist.clone()]
            }
        } else {
            track.artists.iter().map(|a| a.name.clone()).collect()
        };
        let reference = match &track.source {
            TrackSource::Online { track } => Some(track.reference.clone()),
            TrackSource::Local { .. } => None,
        };
        Self {
            key: track.key.clone(),
            title: track.title.clone(),
            artist: track.artist.clone(),
            artists,
            album: track.album.clone(),
            duration_ms: track.duration_ms,
            cover,
            source: track.source_id().to_owned(),
            reference,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerChangedPayload {
    pub status: PlaybackStatus,
    pub playing: bool,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub updated_at: i64,
    pub revision: u64,
    pub track: Option<PublicTrack>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NowPlayingPayload {
    pub track: PublicTrack,
    pub started_at: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListeningReportPayload {
    pub track: PublicTrack,
    pub started_at: String,
    pub played_ms: u64,
}

#[derive(Clone, Debug)]
pub enum DispatchedEvent {
    PlayerChanged(PlayerChangedPayload),
    NowPlaying(NowPlayingPayload),
    Scrobble(ListeningReportPayload),
    PlayEnded(ListeningReportPayload),
}

impl DispatchedEvent {
    pub fn backend_method(&self) -> &'static str {
        match self {
            Self::PlayerChanged(_) => "event:player-changed",
            Self::NowPlaying(_) => "event:now-playing",
            Self::Scrobble(_) => "event:scrobble",
            Self::PlayEnded(_) => "event:play-ended",
        }
    }

    pub fn frontend_event(&self) -> &'static str {
        match self {
            Self::PlayerChanged(_) => "plugin-player-changed",
            Self::NowPlaying(_) => "plugin-now-playing",
            Self::Scrobble(_) => "plugin-scrobble",
            Self::PlayEnded(_) => "plugin-play-ended",
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Self::PlayerChanged(v) => serde_json::to_value(v).unwrap_or(serde_json::Value::Null),
            Self::NowPlaying(v) => serde_json::to_value(v).unwrap_or(serde_json::Value::Null),
            Self::Scrobble(v) => serde_json::to_value(v).unwrap_or(serde_json::Value::Null),
            Self::PlayEnded(v) => serde_json::to_value(v).unwrap_or(serde_json::Value::Null),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct TrackedOutput {
    pub plugin_events: Vec<DispatchedEvent>,
    pub adapter_reports: Vec<PlaybackReportRequest>,
}

pub fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn format_utc_iso(epoch_ms: i64) -> String {
    let nanos = i128::from(epoch_ms) * 1_000_000;
    time::OffsetDateTime::from_unix_timestamp_nanos(nanos)
        .ok()
        .and_then(|dt| {
            dt.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_else(|| "1970-01-01T00:00:00Z".into())
}

fn play_mode_from(snapshot: &PlayerSnapshot) -> PlaybackPlayMode {
    if snapshot.private_fm_session.is_some() {
        PlaybackPlayMode::PrivateFm
    } else if snapshot.shuffle {
        PlaybackPlayMode::Shuffle
    } else {
        match snapshot.repeat_mode {
            RepeatMode::One => PlaybackPlayMode::RepeatOne,
            RepeatMode::All => PlaybackPlayMode::RepeatAll,
            RepeatMode::Off => PlaybackPlayMode::Sequence,
        }
    }
}

fn delivery_from(snapshot: &PlayerSnapshot) -> PlaybackDelivery {
    if snapshot
        .playback_source
        .as_ref()
        .is_some_and(|source| source.changed)
    {
        PlaybackDelivery::AlternateProvider
    } else if snapshot.playback_mode == Some(PlaybackMode::Local) {
        PlaybackDelivery::LocalDownload
    } else if snapshot.current_from_cache {
        PlaybackDelivery::Cache
    } else {
        PlaybackDelivery::Stream
    }
}

struct ActiveSession {
    session_id: String,
    key: String,
    revision: u64,
    track: PublicTrack,
    started_at: String,
    played_ms: u64,
    scrobbled: bool,
    last_playing_tick_ms: Option<i64>,
    actual_quality: Option<String>,
    play_mode: PlaybackPlayMode,
    delivery: PlaybackDelivery,
    is_preview: bool,
    origin: Option<PlaybackOrigin>,
    window_focused: Option<bool>,
}

#[derive(Default)]
pub struct PlaybackTracker {
    last_key: Option<String>,
    last_revision: u64,
    last_status: Option<PlaybackStatus>,
    last_position_ms: u64,
    last_duration_ms: u64,
    last_observed_ms: i64,
    session_seq: u64,
    session: Option<ActiveSession>,
}

impl PlaybackTracker {
    fn next_session_id(&mut self, now_ms: i64) -> String {
        self.session_seq = self.session_seq.wrapping_add(1);
        format!("ps-{}-{}", now_ms.max(0), self.session_seq)
    }

    /// Processes a new playback snapshot and emits coarse plugin events plus adapter lifecycle reports.
    pub fn observe(
        &mut self,
        snapshot: &PlayerSnapshot,
        now_ms: i64,
        window_focused: Option<bool>,
    ) -> TrackedOutput {
        let mut output = TrackedOutput::default();
        let current_track = snapshot.current().map(PublicTrack::from_track);
        let current_key = current_track.as_ref().map(|t| t.key.clone());
        let duration_ms = if snapshot.duration_ms > 0 {
            snapshot.duration_ms
        } else {
            current_track.as_ref().map_or(0, |t| t.duration_ms)
        };
        let status = snapshot.status;
        let position_ms = snapshot.position_ms;
        let revision = snapshot.revision;

        let same_instance =
            current_key == self.last_key && revision == self.last_revision && current_key.is_some();

        let is_seek = if same_instance && self.last_status.is_some() {
            let elapsed = (now_ms - self.last_observed_ms).max(0);
            if self.last_status == Some(PlaybackStatus::Playing)
                && status == PlaybackStatus::Playing
            {
                let expected = self.last_position_ms as i64 + elapsed;
                (position_ms as i64 - expected).abs() > SEEK_THRESHOLD_MS
            } else {
                (position_ms as i64 - self.last_position_ms as i64).abs() > SEEK_THRESHOLD_MS
            }
        } else {
            false
        };

        let coarse_changed = self.last_status.is_none()
            || !same_instance
            || self.last_status != Some(status)
            || self.last_duration_ms != duration_ms
            || is_seek;

        let ending_previous = match (&self.session, &current_key) {
            (Some(active), Some(key)) => {
                active.key != *key
                    || active.revision != revision
                    || matches!(status, PlaybackStatus::Stopped | PlaybackStatus::Error)
            }
            (Some(_), None) => true,
            (None, _) => false,
        };

        if ending_previous {
            let end_reason = self.resolve_end_reason(snapshot);
            let error_code = if end_reason == PlaybackEndReason::Error {
                snapshot.last_error_code.clone()
            } else {
                None
            };
            self.finish_active_session(now_ms, end_reason, error_code, window_focused, &mut output);
        }

        if let Some(track) = current_track.as_ref() {
            if status == PlaybackStatus::Playing {
                if self.session.is_none() {
                    let started_at = format_utc_iso(now_ms);
                    let session_id = self.next_session_id(now_ms);
                    let play_mode = play_mode_from(snapshot);
                    let delivery = delivery_from(snapshot);
                    let actual_quality = snapshot.actual_quality.clone();
                    let is_preview = snapshot.is_preview;
                    let origin = snapshot.playback_origin.clone();

                    output
                        .plugin_events
                        .push(DispatchedEvent::NowPlaying(NowPlayingPayload {
                            track: track.clone(),
                            started_at: started_at.clone(),
                        }));
                    if let Some(reference) = track.reference.clone() {
                        output.adapter_reports.push(PlaybackReportRequest {
                            event: PlaybackEventKind::Started,
                            play_session_id: session_id.clone(),
                            track: reference,
                            duration_ms,
                            played_ms: 0,
                            wall_ms: 0,
                            end_reason: None,
                            actual_quality: actual_quality.clone(),
                            play_mode,
                            delivery,
                            window_focused,
                            is_preview,
                            origin: origin.clone(),
                            occurred_at_ms: now_ms.max(0) as u64,
                            error_code: None,
                        });
                    }
                    self.session = Some(ActiveSession {
                        session_id,
                        key: track.key.clone(),
                        revision,
                        track: track.clone(),
                        started_at,
                        played_ms: 0,
                        scrobbled: false,
                        last_playing_tick_ms: Some(now_ms),
                        actual_quality,
                        play_mode,
                        delivery,
                        is_preview,
                        origin,
                        window_focused,
                    });
                } else if let Some(active) = self.session.as_mut() {
                    if let Some(last_tick) = active.last_playing_tick_ms {
                        if !is_seek {
                            let delta = (now_ms - last_tick).clamp(0, MAX_PLAYING_DELTA_MS) as u64;
                            active.played_ms = active.played_ms.saturating_add(delta);
                        }
                    }
                    active.last_playing_tick_ms = Some(now_ms);
                    if duration_ms > 0 && active.track.duration_ms == 0 {
                        active.track.duration_ms = duration_ms;
                    }
                    if active.actual_quality.is_none() && snapshot.actual_quality.is_some() {
                        active.actual_quality = snapshot.actual_quality.clone();
                    }
                    active.window_focused = window_focused;
                    if !active.scrobbled && Self::should_scrobble(active) {
                        active.scrobbled = true;
                        output.plugin_events.push(DispatchedEvent::Scrobble(
                            ListeningReportPayload {
                                track: active.track.clone(),
                                started_at: active.started_at.clone(),
                                played_ms: active.played_ms,
                            },
                        ));
                    }
                }
            } else if let Some(active) = self.session.as_mut() {
                if let Some(last_tick) = active.last_playing_tick_ms.take() {
                    if !is_seek {
                        let delta = (now_ms - last_tick).clamp(0, MAX_PLAYING_DELTA_MS) as u64;
                        active.played_ms = active.played_ms.saturating_add(delta);
                    }
                }
            }
        }

        if coarse_changed {
            output
                .plugin_events
                .push(DispatchedEvent::PlayerChanged(PlayerChangedPayload {
                    status,
                    playing: status == PlaybackStatus::Playing,
                    position_ms,
                    duration_ms,
                    updated_at: now_ms,
                    revision,
                    track: current_track,
                }));
        }

        self.last_key = current_key;
        self.last_revision = revision;
        self.last_status = Some(status);
        self.last_position_ms = position_ms;
        self.last_duration_ms = duration_ms;
        self.last_observed_ms = now_ms;
        output
    }

    pub fn flush_on_shutdown(
        &mut self,
        now_ms: i64,
        window_focused: Option<bool>,
    ) -> TrackedOutput {
        let mut output = TrackedOutput::default();
        self.finish_active_session(
            now_ms,
            PlaybackEndReason::Interrupted,
            None,
            window_focused,
            &mut output,
        );
        output
    }

    fn resolve_end_reason(&self, snapshot: &PlayerSnapshot) -> PlaybackEndReason {
        if let Some(active) = &self.session {
            if snapshot.last_end_revision == active.revision {
                if let Some(reason) = snapshot.last_end_reason {
                    return reason;
                }
            }
        }
        if snapshot.status == PlaybackStatus::Error {
            PlaybackEndReason::Error
        } else if snapshot.status == PlaybackStatus::Stopped {
            PlaybackEndReason::UserStop
        } else {
            PlaybackEndReason::TrackSwitch
        }
    }

    fn finish_active_session(
        &mut self,
        now_ms: i64,
        end_reason: PlaybackEndReason,
        error_code: Option<String>,
        window_focused: Option<bool>,
        output: &mut TrackedOutput,
    ) {
        let Some(mut finished) = self.session.take() else {
            return;
        };
        if let Some(last_tick) = finished.last_playing_tick_ms.take() {
            let delta = (now_ms - last_tick).clamp(0, MAX_PLAYING_DELTA_MS) as u64;
            finished.played_ms = finished.played_ms.saturating_add(delta);
        }
        if !finished.scrobbled && Self::should_scrobble(&finished) {
            finished.scrobbled = true;
            output
                .plugin_events
                .push(DispatchedEvent::Scrobble(ListeningReportPayload {
                    track: finished.track.clone(),
                    started_at: finished.started_at.clone(),
                    played_ms: finished.played_ms,
                }));
        }
        if finished.played_ms > 0 {
            output
                .plugin_events
                .push(DispatchedEvent::PlayEnded(ListeningReportPayload {
                    track: finished.track.clone(),
                    started_at: finished.started_at,
                    played_ms: finished.played_ms,
                }));
        }
        if let Some(reference) = finished.track.reference {
            output.adapter_reports.push(PlaybackReportRequest {
                event: PlaybackEventKind::Ended,
                play_session_id: finished.session_id,
                track: reference,
                duration_ms: finished.track.duration_ms,
                played_ms: finished.played_ms,
                wall_ms: finished.played_ms,
                end_reason: Some(end_reason),
                actual_quality: finished.actual_quality,
                play_mode: finished.play_mode,
                delivery: finished.delivery,
                window_focused: window_focused.or(finished.window_focused),
                is_preview: finished.is_preview,
                origin: finished.origin,
                occurred_at_ms: now_ms.max(0) as u64,
                error_code,
            });
        }
    }

    fn should_scrobble(session: &ActiveSession) -> bool {
        let duration = session.track.duration_ms;
        if duration < MIN_SCROBBLE_DURATION_MS {
            return false;
        }
        let threshold = (duration / 2).min(MAX_SCROBBLE_THRESHOLD_MS);
        session.played_ms >= threshold
    }
}

/// Shared non-blocking playback tracker wired once at bootstrap.
pub struct PlaybackTracking {
    shutdown_tx: tokio::sync::watch::Sender<bool>,
    adapter_task: std::sync::Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    tracker_task: std::sync::Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
}

pub struct PluginEventStream {
    pub receiver: mpsc::Receiver<DispatchedEvent>,
}

impl PlaybackTracking {
    pub fn start(
        player: &crate::playback::player::Player,
        adapters: Arc<AdapterManager>,
        window_focused: Arc<AtomicBool>,
        with_plugins: bool,
    ) -> (Arc<Self>, Option<PluginEventStream>) {
        let mut events = player.subscribe_events();
        let snapshot_source = player.shared_snapshot();
        let (plugin_tx, plugin_rx) = if with_plugins {
            let (tx, rx) = mpsc::channel(FANOUT_CHANNEL_CAPACITY);
            (Some(tx), Some(PluginEventStream { receiver: rx }))
        } else {
            (None, None)
        };
        let (adapter_tx, mut adapter_rx) =
            mpsc::channel::<PlaybackReportRequest>(FANOUT_CHANNEL_CAPACITY);
        let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);

        let adapter_task = tauri::async_runtime::spawn(async move {
            while let Some(report) = adapter_rx.recv().await {
                if let Err(error) = adapters.report_playback(&report).await {
                    if !matches!(
                        error.code,
                        nons_music_adapter_sdk::ErrorCode::Unsupported
                            | nons_music_adapter_sdk::ErrorCode::Unauthenticated
                            | nons_music_adapter_sdk::ErrorCode::SourceUnavailable
                    ) {
                        log::warn!(
                            target: "nons::playback",
                            "operation=adapter_playback_report source={} event={:?} code={:?}",
                            crate::infrastructure::diagnostics::field(report.track.source.as_str()),
                            report.event,
                            error.code
                        );
                    }
                }
            }
        });

        let tracker_task = tauri::async_runtime::spawn(async move {
            let mut tracker = PlaybackTracker::default();
            loop {
                tokio::select! {
                    biased;
                    changed = shutdown_rx.changed() => {
                        if changed.is_err() || *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    event = events.recv() => {
                        match event {
                            Ok(PlayerEvent::Queue(_)) => continue,
                            Ok(PlayerEvent::State(_) | PlayerEvent::Progress(_))
                            | Err(broadcast::error::RecvError::Lagged(_)) => {}
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                        let Some(snapshot) = snapshot_source.read().ok().map(|p| p.snapshot.clone()) else {
                            continue;
                        };
                        let focused = Some(window_focused.load(Ordering::Acquire));
                        let tracked = tracker.observe(&snapshot, now_epoch_ms(), focused);
                        fan_out(tracked, plugin_tx.as_ref(), &adapter_tx);
                    }
                }
            }
            let focused = Some(window_focused.load(Ordering::Acquire));
            let flushed = tracker.flush_on_shutdown(now_epoch_ms(), focused);
            fan_out(flushed, plugin_tx.as_ref(), &adapter_tx);
            drop(adapter_tx);
        });

        (
            Arc::new(Self {
                shutdown_tx,
                adapter_task: std::sync::Mutex::new(Some(adapter_task)),
                tracker_task: std::sync::Mutex::new(Some(tracker_task)),
            }),
            plugin_rx,
        )
    }

    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
        let tracker = self.tracker_task.lock().ok().and_then(|mut g| g.take());
        let adapter = self.adapter_task.lock().ok().and_then(|mut g| g.take());
        if let Some(handle) = tracker {
            let _ = tauri::async_runtime::block_on(async {
                tokio::time::timeout(Duration::from_millis(500), handle).await
            });
        }
        if let Some(handle) = adapter {
            let _ = tauri::async_runtime::block_on(async {
                tokio::time::timeout(SHUTDOWN_DRAIN_TIMEOUT, handle).await
            });
        }
    }
}

fn fan_out(
    tracked: TrackedOutput,
    plugin_tx: Option<&mpsc::Sender<DispatchedEvent>>,
    adapter_tx: &mpsc::Sender<PlaybackReportRequest>,
) {
    if let Some(tx) = plugin_tx {
        for event in tracked.plugin_events {
            if let Err(error) = tx.try_send(event) {
                if matches!(error, mpsc::error::TrySendError::Full(_)) {
                    log::warn!(
                        target: "nons::playback",
                        "operation=playback_tracking_fanout target=plugin dropped=queue_full"
                    );
                }
            }
        }
    }
    for report in tracked.adapter_reports {
        if let Err(error) = adapter_tx.try_send(report) {
            if matches!(error, mpsc::error::TrySendError::Full(_)) {
                log::warn!(
                    target: "nons::playback",
                    "operation=playback_tracking_fanout target=adapter dropped=queue_full"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nons_music_adapter_sdk::identity::{EntityKind, MusicTrack, OpaqueId, SourceId};

    fn local_track(id: &str, duration_ms: u64) -> Track {
        Track {
            key: format!("local:track:{id}"),
            title: format!("Local {id}"),
            aliases: vec![],
            artist: "Artist".into(),
            artists: vec![crate::model::MusicCredit {
                name: "Artist".into(),
            }],
            album: "Album".into(),
            duration_ms,
            cover: "https://example.com/cover.jpg".into(),
            source: TrackSource::Local {
                path: "/secret/local/path.mp3".into(),
                netease_id: None,
                cue: None,
            },
        }
    }

    fn online_track(id: &str, duration_ms: u64) -> Track {
        Track::from_music(MusicTrack {
            reference: EntityRef {
                source: SourceId::try_from("netease".to_owned()).unwrap(),
                kind: EntityKind::Track,
                id: OpaqueId::try_from(id.to_owned()).unwrap(),
            },
            title: format!("Online {id}"),
            aliases: vec![],
            artist: "Artist".into(),
            artists: vec![],
            album: "Album".into(),
            album_reference: None,
            duration_ms,
            cover: "https://example.com/cover.jpg".into(),
            associations: vec![],
            lyric_identifiers: vec![],
            unavailable_reason: None,
        })
        .unwrap()
    }

    fn snapshot_of(
        track: Option<Track>,
        status: PlaybackStatus,
        position_ms: u64,
        revision: u64,
    ) -> PlayerSnapshot {
        let duration_ms = track.as_ref().map_or(0, |t| t.duration_ms);
        PlayerSnapshot {
            queue: track.into_iter().collect::<Vec<_>>().into(),
            index: if duration_ms > 0 { Some(0) } else { None },
            status,
            position_ms,
            duration_ms,
            revision,
            ..Default::default()
        }
    }

    #[test]
    fn public_track_never_exposes_local_paths() {
        let track = local_track("1", 120_000);
        let public = PublicTrack::from_track(&track);
        let serialized = serde_json::to_string(&public).unwrap();
        assert!(!serialized.contains("/secret/local/path.mp3"));
        assert_eq!(public.source, "local");
        assert!(public.reference.is_none());
    }

    #[test]
    fn emits_paired_adapter_events_and_distinguishes_repeat_one_rounds() {
        let mut tracker = PlaybackTracker::default();
        let track = online_track("100", 60_000);
        let mut s1 = snapshot_of(Some(track.clone()), PlaybackStatus::Playing, 0, 1);
        s1.repeat_mode = RepeatMode::One;
        s1.actual_quality = Some("lossless".into());
        s1.playback_mode = Some(PlaybackMode::Local);

        let out = tracker.observe(&s1, 10_000, Some(true));
        assert_eq!(out.adapter_reports.len(), 1);
        let start1 = &out.adapter_reports[0];
        assert_eq!(start1.event, PlaybackEventKind::Started);
        assert_eq!(start1.delivery, PlaybackDelivery::LocalDownload);
        assert_eq!(start1.play_mode, PlaybackPlayMode::RepeatOne);
        assert_eq!(start1.window_focused, Some(true));

        let mut s2 = snapshot_of(Some(track), PlaybackStatus::Playing, 0, 2);
        s2.repeat_mode = RepeatMode::One;
        s2.last_end_reason = Some(PlaybackEndReason::Natural);
        s2.last_end_revision = 1;
        let out2 = tracker.observe(&s2, 20_000, Some(false));
        assert_eq!(out2.adapter_reports.len(), 2);
        assert_eq!(out2.adapter_reports[0].event, PlaybackEventKind::Ended);
        assert_eq!(
            out2.adapter_reports[0].play_session_id,
            start1.play_session_id
        );
        assert_eq!(
            out2.adapter_reports[0].end_reason,
            Some(PlaybackEndReason::Natural)
        );
        assert_eq!(out2.adapter_reports[1].event, PlaybackEventKind::Started);
        assert_ne!(
            out2.adapter_reports[1].play_session_id,
            start1.play_session_id
        );
    }

    #[test]
    fn emits_zero_second_error_end_and_flushes_on_shutdown() {
        let mut tracker = PlaybackTracker::default();
        let track = online_track("200", 120_000);
        let s1 = snapshot_of(Some(track.clone()), PlaybackStatus::Playing, 0, 1);
        tracker.observe(&s1, 1_000, Some(true));

        let mut err_snap = snapshot_of(Some(track.clone()), PlaybackStatus::Error, 0, 1);
        err_snap.last_end_reason = Some(PlaybackEndReason::Error);
        err_snap.last_end_revision = 1;
        err_snap.last_error_code = Some("device_error".into());
        let out = tracker.observe(&err_snap, 1_000, Some(true));
        assert_eq!(out.adapter_reports.len(), 1);
        assert_eq!(out.adapter_reports[0].event, PlaybackEventKind::Ended);
        assert_eq!(out.adapter_reports[0].played_ms, 0);
        assert_eq!(
            out.adapter_reports[0].end_reason,
            Some(PlaybackEndReason::Error)
        );
        assert_eq!(
            out.adapter_reports[0].error_code.as_deref(),
            Some("device_error")
        );
        assert!(out
            .plugin_events
            .iter()
            .all(|e| !matches!(e, DispatchedEvent::PlayEnded(_))));

        tracker.observe(
            &snapshot_of(Some(track), PlaybackStatus::Playing, 0, 2),
            5_000,
            None,
        );
        let flushed = tracker.flush_on_shutdown(8_000, Some(false));
        assert_eq!(flushed.adapter_reports.len(), 1);
        assert_eq!(
            flushed.adapter_reports[0].end_reason,
            Some(PlaybackEndReason::Interrupted)
        );
        assert_eq!(flushed.adapter_reports[0].played_ms, 3_000);
    }

    #[test]
    fn full_fanout_channel_never_blocks_and_drops_cleanly() {
        let (tx, _rx) = mpsc::channel(1);
        let track = online_track("300", 60_000);
        let report = PlaybackReportRequest {
            event: PlaybackEventKind::Started,
            play_session_id: "s1".into(),
            track: match &track.source {
                TrackSource::Online { track } => track.reference.clone(),
                _ => unreachable!(),
            },
            duration_ms: 60_000,
            played_ms: 0,
            wall_ms: 0,
            end_reason: None,
            actual_quality: None,
            play_mode: PlaybackPlayMode::Sequence,
            delivery: PlaybackDelivery::Stream,
            window_focused: None,
            is_preview: false,
            origin: None,
            occurred_at_ms: 1000,
            error_code: None,
        };
        let tracked = TrackedOutput {
            plugin_events: vec![],
            adapter_reports: vec![report.clone(), report],
        };
        fan_out(tracked, None, &tx);
    }
}
