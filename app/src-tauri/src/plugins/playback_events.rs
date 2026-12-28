//! Current-track lyrics bridge and re-exports of the shared playback tracker for functional plugins.
pub use crate::playback::tracking::{DispatchedEvent, PublicTrack};
use crate::{
    lyrics::{local_lyrics, LocalLyricSource, LyricService, LyricSkips},
    model::{AppResult, Lyrics, Track, TrackSource},
    playback::player::Player,
};
use serde::Serialize;
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricsSnapshotPayload {
    pub track: Option<PublicTrack>,
    pub loading: bool,
    pub lyrics: Option<Lyrics>,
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
