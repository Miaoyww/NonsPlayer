//! Source-neutral playback lifecycle reporting contract.
use super::{
    identity::{EntityKind, EntityRef, SourceId},
    ErrorCode, MusicResult,
};
use serde::{Deserialize, Serialize};

pub const MAX_REPORT_BYTES: usize = 16 * 1024;
pub const MAX_SESSION_ID_BYTES: usize = 64;
pub const MAX_QUALITY_BYTES: usize = 128;
pub const MAX_ERROR_CODE_BYTES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum PlaybackEventKind {
    Started,
    Ended,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum PlaybackEndReason {
    Natural,
    UserStop,
    TrackSwitch,
    Error,
    Interrupted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum PlaybackPlayMode {
    Sequence,
    RepeatAll,
    RepeatOne,
    Shuffle,
    PrivateFm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum PlaybackDelivery {
    Stream,
    Cache,
    LocalDownload,
    AlternateProvider,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum PlaybackOriginKind {
    Playlist,
    Album,
    Artist,
    Liked,
    DailyRecommendation,
    PrivateFm,
    Search,
    History,
    Direct,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct PlaybackOrigin {
    pub kind: PlaybackOriginKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity: Option<EntityRef>,
}

impl PlaybackOrigin {
    pub fn validate(&self) -> MusicResult<()> {
        if let Some(entity) = &self.entity {
            if entity.id.as_str().is_empty() {
                return Err(ErrorCode::InvalidData.into());
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaybackReportRequest {
    pub event: PlaybackEventKind,
    pub play_session_id: String,
    pub track: EntityRef,
    pub duration_ms: u64,
    pub played_ms: u64,
    pub wall_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_reason: Option<PlaybackEndReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_quality: Option<String>,
    pub play_mode: PlaybackPlayMode,
    pub delivery: PlaybackDelivery,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_focused: Option<bool>,
    #[serde(default)]
    pub is_preview: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<PlaybackOrigin>,
    pub occurred_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
}

fn is_valid_ascii_token(value: &str, max_len: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_len
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

impl PlaybackReportRequest {
    pub fn validate(&self, source: &SourceId) -> MusicResult<()> {
        if self.track.source != *source || self.track.kind != EntityKind::Track {
            return Err(ErrorCode::InvalidData.into());
        }
        if !is_valid_ascii_token(&self.play_session_id, MAX_SESSION_ID_BYTES) {
            return Err(ErrorCode::InvalidData.into());
        }
        match (self.event, self.end_reason) {
            (PlaybackEventKind::Started, None) => {
                if self.played_ms != 0 || self.wall_ms != 0 || self.error_code.is_some() {
                    return Err(ErrorCode::InvalidData.into());
                }
            }
            (PlaybackEventKind::Ended, Some(reason)) => {
                if self.error_code.is_some() && reason != PlaybackEndReason::Error {
                    return Err(ErrorCode::InvalidData.into());
                }
            }
            _ => return Err(ErrorCode::InvalidData.into()),
        }
        if self
            .actual_quality
            .as_deref()
            .is_some_and(|quality| quality.is_empty() || quality.len() > MAX_QUALITY_BYTES)
        {
            return Err(ErrorCode::InvalidData.into());
        }
        if self
            .error_code
            .as_deref()
            .is_some_and(|code| !is_valid_ascii_token(code, MAX_ERROR_CODE_BYTES))
        {
            return Err(ErrorCode::InvalidData.into());
        }
        if let Some(origin) = &self.origin {
            origin.validate()?;
        }
        if serde_json::to_vec(self)
            .map_err(|_| ErrorCode::InvalidData)?
            .len()
            > MAX_REPORT_BYTES
        {
            return Err(ErrorCode::InvalidData.into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::OpaqueId;

    fn source() -> SourceId {
        SourceId::try_from("netease".to_owned()).unwrap()
    }

    fn track(source: SourceId, kind: EntityKind, id: &str) -> EntityRef {
        EntityRef {
            source,
            kind,
            id: OpaqueId::try_from(id.to_owned()).unwrap(),
        }
    }

    fn started() -> PlaybackReportRequest {
        PlaybackReportRequest {
            event: PlaybackEventKind::Started,
            play_session_id: "session-1".into(),
            track: track(source(), EntityKind::Track, "12345"),
            duration_ms: 180_000,
            played_ms: 0,
            wall_ms: 0,
            end_reason: None,
            actual_quality: Some("exhigh".into()),
            play_mode: PlaybackPlayMode::Sequence,
            delivery: PlaybackDelivery::Stream,
            window_focused: Some(true),
            is_preview: false,
            origin: Some(PlaybackOrigin {
                kind: PlaybackOriginKind::Playlist,
                entity: Some(track(source(), EntityKind::Playlist, "99")),
            }),
            occurred_at_ms: 1_700_000_000_000,
            error_code: None,
        }
    }

    #[test]
    fn validates_started_and_ended_lifecycle_invariants() {
        let s = source();
        let req = started();
        assert!(req.validate(&s).is_ok());

        let mut bad_start = started();
        bad_start.end_reason = Some(PlaybackEndReason::Natural);
        assert_eq!(
            bad_start.validate(&s).unwrap_err().code,
            ErrorCode::InvalidData
        );

        let mut bad_start_played = started();
        bad_start_played.played_ms = 1000;
        assert_eq!(
            bad_start_played.validate(&s).unwrap_err().code,
            ErrorCode::InvalidData
        );

        let mut ended = started();
        ended.event = PlaybackEventKind::Ended;
        ended.played_ms = 120_000;
        ended.wall_ms = 120_000;
        assert_eq!(ended.validate(&s).unwrap_err().code, ErrorCode::InvalidData);

        ended.end_reason = Some(PlaybackEndReason::Natural);
        assert!(ended.validate(&s).is_ok());

        ended.error_code = Some("decode_failed".into());
        assert_eq!(ended.validate(&s).unwrap_err().code, ErrorCode::InvalidData);

        ended.end_reason = Some(PlaybackEndReason::Error);
        assert!(ended.validate(&s).is_ok());
    }

    #[test]
    fn rejects_cross_source_non_track_and_invalid_tokens() {
        let s = source();
        let other = SourceId::try_from("qqmusic".to_owned()).unwrap();

        let mut cross = started();
        cross.track = track(other, EntityKind::Track, "123");
        assert_eq!(cross.validate(&s).unwrap_err().code, ErrorCode::InvalidData);

        let mut album = started();
        album.track = track(s.clone(), EntityKind::Album, "123");
        assert_eq!(album.validate(&s).unwrap_err().code, ErrorCode::InvalidData);

        let mut bad_session = started();
        bad_session.play_session_id = "has space".into();
        assert_eq!(
            bad_session.validate(&s).unwrap_err().code,
            ErrorCode::InvalidData
        );

        let mut long_quality = started();
        long_quality.actual_quality = Some("q".repeat(MAX_QUALITY_BYTES + 1));
        assert_eq!(
            long_quality.validate(&s).unwrap_err().code,
            ErrorCode::InvalidData
        );
    }
}
