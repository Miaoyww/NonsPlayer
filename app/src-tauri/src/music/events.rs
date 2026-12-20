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
