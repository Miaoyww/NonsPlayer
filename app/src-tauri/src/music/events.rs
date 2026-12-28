use super::{
    business::BusinessRequest,
    identity::{EntityRef, SourceId},
};
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
#[serde(
    tag = "operation",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum MusicChange {
    SetFavorite {
        source: SourceId,
        track: EntityRef,
        liked: bool,
    },
    PlaylistTrack {
        source: SourceId,
        playlist: EntityRef,
        track: EntityRef,
        add: bool,
    },
    CreatePlaylist {
        source: SourceId,
    },
    UpdatePlaylist {
        source: SourceId,
        playlist: EntityRef,
    },
    DeletePlaylist {
        source: SourceId,
        playlist: EntityRef,
    },
    Dislike {
        source: SourceId,
        track: EntityRef,
    },
}

impl MusicChange {
    pub fn from_request(source: &SourceId, request: &BusinessRequest) -> Option<Self> {
        Some(match request {
            BusinessRequest::SetFavorite { track, liked } => Self::SetFavorite {
                source: source.clone(),
                track: track.clone(),
                liked: *liked,
            },
            BusinessRequest::PlaylistTrack {
                playlist,
                track,
                add,
            } => Self::PlaylistTrack {
                source: source.clone(),
                playlist: playlist.clone(),
                track: track.clone(),
                add: *add,
            },
            BusinessRequest::CreatePlaylist { .. } => Self::CreatePlaylist {
                source: source.clone(),
            },
            BusinessRequest::UpdatePlaylist { playlist, .. } => Self::UpdatePlaylist {
                source: source.clone(),
                playlist: playlist.clone(),
            },
            BusinessRequest::DeletePlaylist { playlist } => Self::DeletePlaylist {
                source: source.clone(),
                playlist: playlist.clone(),
            },
            BusinessRequest::Dislike { track } => Self::Dislike {
                source: source.clone(),
                track: track.clone(),
            },
            _ => return None,
        })
    }
}

const MAX_INVALIDATION_PATHS: usize = 32;
const MAX_INVALIDATION_PATH_BYTES: usize = 256;
const ROOT_ONLY_PATHS: &[&str] = &["home", "discover", "library", "favorites", "search"];
const ENTITY_ROOT_PATHS: &[&str] = &["playlist", "album", "artist", "track"];

pub fn valid_cache_invalidation_path(path: &str) -> bool {
    if path.is_empty()
        || path.len() > MAX_INVALIDATION_PATH_BYTES
        || path.chars().any(|c| c.is_control() || c == '\\')
    {
        return false;
    }
    if let Some((root, rest)) = path.split_once('/') {
        if !ENTITY_ROOT_PATHS.contains(&root) {
            return false;
        }
        !rest.is_empty()
            && !rest.contains('/')
            && rest != "."
            && rest != ".."
            && !rest.trim().is_empty()
    } else {
        ROOT_ONLY_PATHS.contains(&path) || ENTITY_ROOT_PATHS.contains(&path)
    }
}

/// Parses optional `paths` argument for `cache.invalidate`.
/// - `None` / `Null`: full source invalidation -> `Ok(Some(vec![]))`
/// - `[]`: explicit empty array -> `Ok(None)` (no-op)
/// - string or non-empty string array (<= 32 items): targeted logical paths -> `Ok(Some(paths))`
pub fn parse_cache_invalidation_paths(
    value: Option<&serde_json::Value>,
) -> Result<Option<Vec<String>>, &'static str> {
    let Some(value) = value else {
        return Ok(Some(Vec::new()));
    };
    if value.is_null() {
        return Ok(Some(Vec::new()));
    }
    if let Some(single) = value.as_str() {
        if !valid_cache_invalidation_path(single) {
            return Err("invalidData");
        }
        return Ok(Some(vec![single.to_owned()]));
    }
    let Some(items) = value.as_array() else {
        return Err("invalidData");
    };
    if items.is_empty() {
        return Ok(None);
    }
    if items.len() > MAX_INVALIDATION_PATHS {
        return Err("invalidData");
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(path) = item.as_str() else {
            return Err("invalidData");
        };
        if !valid_cache_invalidation_path(path) {
            return Err("invalidData");
        }
        if !out.iter().any(|existing| existing == path) {
            out.push(path.to_owned());
        }
    }
    Ok(Some(out))
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheInvalidation {
    pub source: SourceId,
    pub paths: Vec<String>,
}

pub fn emit_cache_invalidation(app: &tauri::AppHandle, source: &SourceId, paths: Vec<String>) {
    use tauri::Emitter;

    let _ = app
        .emit(
            "music-cache-invalidated",
            CacheInvalidation {
                source: source.clone(),
                paths,
            },
        )
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("music.events.emit_cache_invalidation", error);
        });
}

pub fn emit_write(app: &tauri::AppHandle, source: &SourceId, request: &BusinessRequest) {
    use tauri::Emitter;

    let Some(change) = MusicChange::from_request(source, request) else {
        return;
    };
    let _ = app.emit("music-write", change).inspect_err(|error| {
        crate::infrastructure::diagnostics::warn("music.events.emit_write", error);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::music::{
        business::BusinessRequest,
        identity::{EntityKind, OpaqueId},
    };

    fn source() -> SourceId {
        SourceId::try_from("netease".to_owned()).unwrap()
    }

    fn entity(kind: EntityKind, id: &str) -> EntityRef {
        EntityRef {
            source: source(),
            kind,
            id: OpaqueId::try_from(id.to_owned()).unwrap(),
        }
    }

    #[test]
    fn favorite_change_serializes_only_the_affected_track() {
        let track = entity(EntityKind::Track, "42");
        let change = MusicChange::from_request(
            &source(),
            &BusinessRequest::SetFavorite {
                track: track.clone(),
                liked: true,
            },
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(change).unwrap(),
            serde_json::json!({
                "operation": "setFavorite",
                "source": "netease",
                "track": track,
                "liked": true
            })
        );
    }

    #[test]
    fn validates_cache_invalidation_paths_strictly() {
        assert_eq!(parse_cache_invalidation_paths(None).unwrap(), Some(vec![]));
        assert_eq!(
            parse_cache_invalidation_paths(Some(&serde_json::Value::Null)).unwrap(),
            Some(vec![])
        );
        assert_eq!(
            parse_cache_invalidation_paths(Some(&serde_json::json!([]))).unwrap(),
            None
        );
        assert_eq!(
            parse_cache_invalidation_paths(Some(&serde_json::json!("playlist/123"))).unwrap(),
            Some(vec!["playlist/123".into()])
        );
        assert_eq!(
            parse_cache_invalidation_paths(Some(&serde_json::json!([
                "home",
                "playlist/123",
                "playlist/123",
                "artist/42"
            ])))
            .unwrap(),
            Some(vec![
                "home".into(),
                "playlist/123".into(),
                "artist/42".into()
            ])
        );
        for invalid in [
            serde_json::json!("unknown"),
            serde_json::json!("home/sub"),
            serde_json::json!("favorites/1"),
            serde_json::json!("playlist/"),
            serde_json::json!("playlist/a/b"),
            serde_json::json!("playlist/.."),
            serde_json::json!(123),
        ] {
            assert!(
                parse_cache_invalidation_paths(Some(&invalid)).is_err(),
                "should reject: {invalid}"
            );
        }
    }

    #[test]
    fn playlist_change_identifies_the_playlist_and_track() {
        let playlist = entity(EntityKind::Playlist, "7");
        let track = entity(EntityKind::Track, "42");
        let change = MusicChange::from_request(
            &source(),
            &BusinessRequest::PlaylistTrack {
                playlist: playlist.clone(),
                track: track.clone(),
                add: false,
            },
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(change).unwrap(),
            serde_json::json!({
                "operation": "playlistTrack",
                "source": "netease",
                "playlist": playlist,
                "track": track,
                "add": false
            })
        );
    }
}
