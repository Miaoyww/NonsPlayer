//! Platform-derived metadata used only to search lyrics; it does not replace track identity.
use serde::{Deserialize, Serialize};

use crate::identity::{MusicTrack, SourceId};
use crate::ErrorCode;
use std::collections::BTreeSet;

pub const LYRIC_FORMATS: &[&str] = &["ttml", "yrc", "qrc", "lrc", "eslrc", "lys", "lqe"];
pub const MAX_LYRIC_PLATFORMS: usize = 16;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct LyricMatchRequest {
    pub track: MusicTrack,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct LyricRequest {
    pub track: Option<MusicTrack>,
    pub subject: LyricMatchSubject,
}

impl LyricRequest {
    pub fn validate(&self) -> crate::MusicResult<()> {
        self.subject.validate()?;
        if let Some(track) = &self.track {
            track.validate(&track.reference)?;
        }
        Ok(())
    }
}

pub fn validate_lyric_platforms(platforms: &BTreeSet<String>) -> crate::MusicResult<()> {
    if platforms.len() > MAX_LYRIC_PLATFORMS {
        return Err(ErrorCode::InvalidData.into());
    }
    for platform in platforms {
        if platform == "*" {
            continue;
        }
        let parsed = SourceId::try_from(platform.clone())?;
        if parsed.as_str() == "local" {
            return Err(ErrorCode::InvalidData.into());
        }
    }
    Ok(())
}

pub fn supports_lyric_platform(
    source: &SourceId,
    capabilities: &BTreeSet<crate::adapter::Capability>,
    lyric_platforms: &BTreeSet<String>,
    platform: Option<&str>,
) -> bool {
    if !capabilities.contains(&crate::adapter::Capability::Lyrics) {
        return false;
    }
    if lyric_platforms.is_empty() {
        return platform == Some(source.as_str());
    }
    if lyric_platforms.contains("*") {
        return true;
    }
    platform.is_some_and(|p| p == source.as_str() || lyric_platforms.contains(p))
}

pub fn validate_adapter_lyrics(
    lyrics: &mut crate::queue::Lyrics,
    source: &SourceId,
) -> crate::MusicResult<()> {
    if !LYRIC_FORMATS.contains(&lyrics.format.as_str()) || lyrics.content.trim().is_empty() {
        return Err(ErrorCode::InvalidData.into());
    }
    let total_bytes = lyrics.content.len()
        + lyrics.translation.as_ref().map_or(0, String::len)
        + lyrics.romanization.as_ref().map_or(0, String::len);
    if total_bytes > crate::queue::MAX_LYRIC_BYTES {
        return Err(ErrorCode::InvalidData.into());
    }
    // Always bind source to the responding adapter; never let guests spoof built-in sources.
    lyrics.source = source.as_str().to_owned();
    Ok(())
}

impl LyricMatchRequest {
    pub fn validate(&self, requested: &crate::identity::EntityRef) -> crate::MusicResult<()> {
        self.track.validate(requested)
    }
}

/// Never an identity: only query/scoring input for the independent lyric service.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct LyricMatchSubject {
    pub title: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artists: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

impl LyricMatchSubject {
    pub fn validate(&self) -> crate::MusicResult<()> {
        if self.title.trim().is_empty()
            || self.title.chars().count() > 256
            || self.artists.len() > 8
            || self
                .artists
                .iter()
                .any(|artist| artist.trim().is_empty() || artist.chars().count() > 128)
            || self
                .album
                .as_ref()
                .is_some_and(|album| album.chars().count() > 256)
            || self.duration_ms == Some(0)
        {
            return Err(ErrorCode::InvalidData.into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subject() -> LyricMatchSubject {
        LyricMatchSubject {
            title: "Song".into(),
            artists: vec!["Artist".into()],
            album: Some("Album".into()),
            duration_ms: Some(1000),
        }
    }

    #[test]
    fn subjects_are_bounded_and_round_trip() {
        subject().validate().unwrap();
        let decoded: LyricMatchSubject =
            serde_json::from_slice(&serde_json::to_vec(&subject()).unwrap()).unwrap();
        assert_eq!(decoded, subject());
        for invalid in [
            LyricMatchSubject {
                title: " ".into(),
                ..subject()
            },
            LyricMatchSubject {
                title: "文".repeat(257),
                ..subject()
            },
            LyricMatchSubject {
                artists: vec!["".into()],
                ..subject()
            },
            LyricMatchSubject {
                artists: vec!["文".repeat(129)],
                ..subject()
            },
            LyricMatchSubject {
                duration_ms: Some(0),
                ..subject()
            },
        ] {
            assert!(invalid.validate().is_err());
        }
        subject().validate().unwrap();
        assert_eq!(
            serde_json::to_value(LyricMatchSubject {
                artists: vec![],
                album: None,
                duration_ms: None,
                ..subject()
            })
            .unwrap(),
            serde_json::json!({"title":"Song"})
        );
    }

    #[test]
    fn lyric_platforms_and_adapter_lyrics_are_validated_and_source_bound() {
        use crate::adapter::Capability;
        use crate::queue::{Lyrics, MAX_LYRIC_BYTES};

        let own = SourceId::try_from("custom".to_owned()).unwrap();
        let caps = BTreeSet::from([Capability::Lyrics]);
        assert!(supports_lyric_platform(
            &own,
            &caps,
            &BTreeSet::new(),
            Some("custom")
        ));
        assert!(!supports_lyric_platform(
            &own,
            &caps,
            &BTreeSet::new(),
            Some("qqmusic")
        ));
        assert!(!supports_lyric_platform(
            &own,
            &caps,
            &BTreeSet::new(),
            None
        ));

        let specific = BTreeSet::from(["qqmusic".to_owned()]);
        validate_lyric_platforms(&specific).unwrap();
        assert!(supports_lyric_platform(
            &own,
            &caps,
            &specific,
            Some("qqmusic")
        ));
        assert!(supports_lyric_platform(
            &own,
            &caps,
            &specific,
            Some("custom")
        ));
        assert!(!supports_lyric_platform(&own, &caps, &specific, None));

        let wildcard = BTreeSet::from(["*".to_owned()]);
        validate_lyric_platforms(&wildcard).unwrap();
        assert!(supports_lyric_platform(&own, &caps, &wildcard, None));
        assert!(supports_lyric_platform(
            &own,
            &caps,
            &wildcard,
            Some("spotify")
        ));
        assert!(validate_lyric_platforms(&BTreeSet::from(["local".to_owned()])).is_err());

        assert!(!supports_lyric_platform(
            &own,
            &BTreeSet::new(),
            &wildcard,
            Some("custom")
        ));

        let mut lyrics = Lyrics {
            match_score: Some(90),
            source: "netease".into(),
            format: "eslrc".into(),
            content: "[00:01.00]hello".into(),
            translation: None,
            romanization: None,
        };
        validate_adapter_lyrics(&mut lyrics, &own).unwrap();
        assert_eq!(lyrics.source, "custom");

        let mut bad_format = Lyrics {
            format: "srt".into(),
            ..lyrics.clone()
        };
        assert!(validate_adapter_lyrics(&mut bad_format, &own).is_err());

        let mut empty = Lyrics {
            content: "   ".into(),
            ..lyrics.clone()
        };
        assert!(validate_adapter_lyrics(&mut empty, &own).is_err());

        let mut oversized = Lyrics {
            content: "a".repeat(MAX_LYRIC_BYTES),
            translation: Some("b".into()),
            ..lyrics
        };
        assert!(validate_adapter_lyrics(&mut oversized, &own).is_err());
    }
}
