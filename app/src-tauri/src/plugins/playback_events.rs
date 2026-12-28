//! Playback state change, listening report (now-playing / scrobble / play-ended),
//! and current-track lyrics bridge for functional plugins.
use crate::{
    lyrics::{local_lyrics, LocalLyricSource, LyricService, LyricSkips},
    model::{AppResult, Lyrics, PlaybackStatus, PlayerSnapshot, Track, TrackSource},
    playback::player::Player,
};
use serde::Serialize;
use std::{
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

const SEEK_THRESHOLD_MS: i64 = 2_000;
const MAX_PLAYING_DELTA_MS: i64 = 5_000;
const MIN_SCROBBLE_DURATION_MS: u64 = 30_000;
const MAX_SCROBBLE_THRESHOLD_MS: u64 = 240_000;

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
    pub reference: Option<crate::music::identity::EntityRef>,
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

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricsSnapshotPayload {
    pub track: Option<PublicTrack>,
    pub loading: bool,
    pub lyrics: Option<Lyrics>,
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

struct ActiveSession {
    key: String,
    revision: u64,
    track: PublicTrack,
    started_at: String,
    played_ms: u64,
    scrobbled: bool,
    last_playing_tick_ms: Option<i64>,
}

#[derive(Default)]
pub struct PlaybackTracker {
    last_key: Option<String>,
    last_revision: u64,
    last_status: Option<PlaybackStatus>,
    last_position_ms: u64,
    last_duration_ms: u64,
    last_observed_ms: i64,
    session: Option<ActiveSession>,
}

impl PlaybackTracker {
    /// Processes a new playback snapshot and emits coarse state changes plus listening reports.
    pub fn observe(&mut self, snapshot: &PlayerSnapshot, now_ms: i64) -> Vec<DispatchedEvent> {
        let mut events = Vec::new();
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

        // Detect coarse state changes (track/revision/status/duration/seek).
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

        // Finish previous active listening session if track/revision changed or stopped.
        let ending_previous = match (&self.session, &current_key) {
            (Some(active), Some(key)) => {
                active.key != *key
                    || active.revision != revision
                    || status == PlaybackStatus::Stopped
            }
            (Some(_), None) => true,
            (None, _) => false,
        };

        if ending_previous {
            if let Some(mut finished) = self.session.take() {
                if let Some(last_tick) = finished.last_playing_tick_ms.take() {
                    let delta = (now_ms - last_tick).clamp(0, MAX_PLAYING_DELTA_MS) as u64;
                    finished.played_ms = finished.played_ms.saturating_add(delta);
                }
                if !finished.scrobbled && Self::should_scrobble(&finished) {
                    finished.scrobbled = true;
                    events.push(DispatchedEvent::Scrobble(ListeningReportPayload {
                        track: finished.track.clone(),
                        started_at: finished.started_at.clone(),
                        played_ms: finished.played_ms,
                    }));
                }
                if finished.played_ms > 0 {
                    events.push(DispatchedEvent::PlayEnded(ListeningReportPayload {
                        track: finished.track,
                        started_at: finished.started_at,
                        played_ms: finished.played_ms,
                    }));
                }
            }
        }

        // Start or advance the active listening session.
        if let Some(track) = current_track.as_ref() {
            if status == PlaybackStatus::Playing {
                if self.session.is_none() {
                    let started_at = format_utc_iso(now_ms);
                    events.push(DispatchedEvent::NowPlaying(NowPlayingPayload {
                        track: track.clone(),
                        started_at: started_at.clone(),
                    }));
                    self.session = Some(ActiveSession {
                        key: track.key.clone(),
                        revision,
                        track: track.clone(),
                        started_at,
                        played_ms: 0,
                        scrobbled: false,
                        last_playing_tick_ms: Some(now_ms),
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
                    if !active.scrobbled && Self::should_scrobble(active) {
                        active.scrobbled = true;
                        events.push(DispatchedEvent::Scrobble(ListeningReportPayload {
                            track: active.track.clone(),
                            started_at: active.started_at.clone(),
                            played_ms: active.played_ms,
                        }));
                    }
                }
            } else if let Some(active) = self.session.as_mut() {
                // Paused / buffering / loading: flush delta up to now and pause timer.
                if let Some(last_tick) = active.last_playing_tick_ms.take() {
                    if !is_seek {
                        let delta = (now_ms - last_tick).clamp(0, MAX_PLAYING_DELTA_MS) as u64;
                        active.played_ms = active.played_ms.saturating_add(delta);
                    }
                }
            }
        }

        if coarse_changed {
            events.push(DispatchedEvent::PlayerChanged(PlayerChangedPayload {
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
        events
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

#[derive(Default)]
struct CachedLyrics {
    key: Option<String>,
    loading: bool,
    track: Option<PublicTrack>,
    lyrics: Option<Lyrics>,
}

#[derive(Default)]
pub struct LyricsState {
    inner: Mutex<CachedLyrics>,
}

impl LyricsState {
    pub fn clear(&self) -> LyricsSnapshotPayload {
        if let Ok(mut guard) = self.inner.lock() {
            guard.key = None;
            guard.loading = false;
            guard.track = None;
            guard.lyrics = None;
        }
        LyricsSnapshotPayload {
            track: None,
            loading: false,
            lyrics: None,
        }
    }

    pub fn update_for_track(&self, track: &Track, lyrics: Option<Lyrics>) -> LyricsSnapshotPayload {
        let public = PublicTrack::from_track(track);
        if let Ok(mut guard) = self.inner.lock() {
            guard.key = Some(track.key.clone());
            guard.loading = false;
            guard.track = Some(public.clone());
            guard.lyrics = lyrics.clone();
        }
        LyricsSnapshotPayload {
            track: Some(public),
            loading: false,
            lyrics,
        }
    }

    pub async fn fetch_for_track(
        &self,
        track: Track,
        lyrics_service: &Arc<LyricService>,
    ) -> AppResult<LyricsSnapshotPayload> {
        let public = PublicTrack::from_track(&track);
        if let Ok(mut guard) = self.inner.lock() {
            guard.key = Some(track.key.clone());
            guard.loading = true;
            guard.track = Some(public.clone());
            guard.lyrics = None;
        }
        let sources = lyrics_service
            .sources()
            .unwrap_or(crate::lyrics::LyricSources {
                local_source: LocalLyricSource::Online,
                amll: true,
                qq: true,
            });
        let lyrics = if matches!(track.source, TrackSource::Local { .. })
            && sources.local_source == LocalLyricSource::Local
        {
            local_lyrics::get(track.clone(), false, false).await?
        } else {
            lyrics_service
                .get(
                    track.clone(),
                    false,
                    LyricSkips {
                        amll: !sources.amll,
                        qq: !sources.qq,
                        qrc: false,
                        netease: false,
                    },
                    None,
                )
                .await?
        };
        Ok(self.update_for_track(&track, lyrics))
    }

    pub async fn read_current(
        &self,
        player: &Player,
        lyrics_service: &Arc<LyricService>,
    ) -> AppResult<LyricsSnapshotPayload> {
        let snapshot = player.snapshot()?;
        let Some(track) = snapshot.current().cloned() else {
            return Ok(self.clear());
        };
        if let Ok(guard) = self.inner.lock() {
            if guard.key.as_deref() == Some(track.key.as_str()) && !guard.loading {
                return Ok(LyricsSnapshotPayload {
                    track: guard.track.clone(),
                    loading: false,
                    lyrics: guard.lyrics.clone(),
                });
            }
        }
        self.fetch_for_track(track, lyrics_service).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_track(id: &str, duration_ms: u64) -> Track {
        Track {
            key: format!("netease:track:{id}"),
            title: format!("Song {id}"),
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
        let track = test_track("1", 120_000);
        let public = PublicTrack::from_track(&track);
        let serialized = serde_json::to_string(&public).unwrap();
        assert!(!serialized.contains("/secret/local/path.mp3"));
        assert_eq!(public.source, "local");
        assert!(public.reference.is_none());
    }

    #[test]
    fn tracker_emits_coarse_changes_scrobble_and_play_ended_without_counting_seeks() {
        let mut tracker = PlaybackTracker::default();
        let track = test_track("1", 60_000);

        // Start playing at t=10_000 -> emits NowPlaying + PlayerChanged
        let events = tracker.observe(
            &snapshot_of(Some(track.clone()), PlaybackStatus::Playing, 0, 1),
            10_000,
        );
        assert!(events
            .iter()
            .any(|e| matches!(e, DispatchedEvent::NowPlaying(_))));
        assert!(events
            .iter()
            .any(|e| matches!(e, DispatchedEvent::PlayerChanged(_))));

        // Normal ticks without seek do not emit PlayerChanged, accumulate playedMs up to scrobble (30s = 50% of 60s)
        let mut scrobbled = false;
        for step in 1..=10 {
            let now = 10_000 + step * 3_000;
            let pos = (step * 3_000) as u64;
            let ev = tracker.observe(
                &snapshot_of(Some(track.clone()), PlaybackStatus::Playing, pos, 1),
                now,
            );
            assert!(
                !ev.iter()
                    .any(|e| matches!(e, DispatchedEvent::PlayerChanged(_))),
                "normal tick should not emit player-changed"
            );
            if ev.iter().any(|e| matches!(e, DispatchedEvent::Scrobble(_))) {
                scrobbled = true;
            }
        }
        assert!(scrobbled, "track >= 30s should scrobble at 50%");

        // Seek jump > 2s emits PlayerChanged, does not scrobble a second time
        let ev = tracker.observe(
            &snapshot_of(Some(track.clone()), PlaybackStatus::Playing, 55_000, 1),
            41_000,
        );
        assert!(ev
            .iter()
            .any(|e| matches!(e, DispatchedEvent::PlayerChanged(_))));
        assert!(!ev.iter().any(|e| matches!(e, DispatchedEvent::Scrobble(_))));

        // Switch to another track emits PlayEnded for track 1 + NowPlaying/PlayerChanged for track 2
        let next = test_track("2", 20_000);
        let ev = tracker.observe(
            &snapshot_of(Some(next), PlaybackStatus::Playing, 0, 2),
            42_000,
        );
        assert!(ev.iter().any(|e| matches!(e, DispatchedEvent::PlayEnded(p) if p.track.key == track.key && p.played_ms >= 30_000)));
        assert!(ev.iter().any(
            |e| matches!(e, DispatchedEvent::NowPlaying(p) if p.track.key == "netease:track:2")
        ));
    }

    #[test]
    fn short_tracks_under_30s_never_scrobble_but_still_emit_play_ended() {
        let mut tracker = PlaybackTracker::default();
        let short = test_track("short", 25_000);
        tracker.observe(
            &snapshot_of(Some(short.clone()), PlaybackStatus::Playing, 0, 1),
            1_000,
        );
        for step in 1..=8 {
            let ev = tracker.observe(
                &snapshot_of(
                    Some(short.clone()),
                    PlaybackStatus::Playing,
                    (step * 3_000) as u64,
                    1,
                ),
                1_000 + step * 3_000,
            );
            assert!(!ev.iter().any(|e| matches!(e, DispatchedEvent::Scrobble(_))));
        }
        let ev = tracker.observe(
            &snapshot_of(Some(short), PlaybackStatus::Stopped, 25_000, 1),
            26_000,
        );
        assert!(!ev.iter().any(|e| matches!(e, DispatchedEvent::Scrobble(_))));
        assert!(ev
            .iter()
            .any(|e| matches!(e, DispatchedEvent::PlayEnded(_))));
    }
}
