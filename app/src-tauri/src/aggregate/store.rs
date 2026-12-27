use crate::music::{account::AccountRef, identity::EntityRef};
use crate::{
    model::{AppResult, Track},
    storage::Store,
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

pub(crate) const MAX_TRACKS: usize = crate::infrastructure::storage::MAX_PLAYLIST_TRACKS;

pub(crate) fn queue(store: &Store, id: &str) -> AppResult<(Vec<Track>, u32)> {
    store.aggregate_queue(id)
}

pub(crate) fn playlist_covers(
    store: &Store,
    id: &str,
) -> AppResult<Vec<(Option<String>, nons_music_adapter_sdk::cover::CoverImage)>> {
    store.aggregate_playlist_covers(id)
}

pub(crate) fn initialize(db: &Connection) -> rusqlite::Result<()> {
    crate::infrastructure::storage::initialize_playlists_in(db)
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    pub reference: EntityRef,
    pub account: AccountRef,
    pub last_success: i64,
    pub last_attempt: i64,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum PlaylistType {
    Local,
    Aggregate,
}

#[derive(Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub playlist_type: PlaylistType,
    pub covers: Vec<String>,
    pub track_count: u32,
    pub link: Option<Link>,
}

#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub track: Track,
    pub remote: bool,
    pub unavailable: Option<String>,
}

#[derive(Serialize, specta::Type)]
pub struct ReadPage {
    pub items: Vec<Member>,
    pub more: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncPlaylist {
    pub id: String,
    pub name: String,
    pub tracks: Vec<serde_json::Value>,
    #[serde(default, deserialize_with = "deserialize_sync_link")]
    pub link: Option<Option<Link>>,
}

fn deserialize_sync_link<'de, D>(deserializer: D) -> Result<Option<Option<Link>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<Link>::deserialize(deserializer).map(Some)
}

#[derive(Deserialize, specta::Type)]
#[serde(
    tag = "operation",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Write {
    Create {
        name: String,
        #[serde(default)]
        keys: Vec<String>,
    },
    Rename {
        id: String,
        name: String,
    },
    Delete {
        id: String,
    },
    Unlink {
        id: String,
    },
    Add {
        id: String,
        keys: Vec<String>,
    },
    Remove {
        id: String,
        keys: Vec<String>,
    },
    Reorder {
        id: String,
        keys: Vec<String>,
    },
}

pub(crate) fn playlists(store: &Store) -> AppResult<Vec<Playlist>> {
    store.aggregate_playlists()
}

pub(crate) fn playlist(store: &Store, id: &str) -> AppResult<Playlist> {
    store.aggregate_playlist(id)
}

pub(crate) fn contains(store: &Store, id: &str, keys: &[String]) -> AppResult<Vec<bool>> {
    store.aggregate_contains(id, keys)
}

pub(crate) fn tracks(store: &Store, id: &str, offset: u32, excluded: bool) -> AppResult<ReadPage> {
    store.aggregate_tracks(id, offset, excluded)
}

pub(crate) fn local_tracks(store: &Store, id: &str, offset: u32) -> AppResult<ReadPage> {
    store.aggregate_local_tracks(id, offset)
}

pub(crate) fn playlist_type(store: &Store, id: &str) -> AppResult<PlaylistType> {
    store.aggregate_playlist_type(id)
}

pub(crate) fn create_local(store: &Store, value: String) -> AppResult<String> {
    store.aggregate_create_local(value)
}

pub(crate) fn write(store: &Store, request: &Write) -> AppResult<String> {
    store.aggregate_write(request)
}

#[cfg(test)]
pub(crate) fn apply(
    store: &Store,
    id: Option<&str>,
    link: &Link,
    title: &str,
    tracks: &[Track],
) -> AppResult<String> {
    apply_checked(store, id, link, title, tracks, || Ok(()))
}

pub(crate) fn apply_checked(
    store: &Store,
    id: Option<&str>,
    link: &Link,
    title: &str,
    tracks: &[Track],
    validate: impl Fn() -> AppResult<()>,
) -> AppResult<String> {
    store.aggregate_apply_checked(id, link, title, tracks, validate)
}

pub(crate) fn sync_snapshot(store: &Store) -> AppResult<(i64, Vec<SyncPlaylist>)> {
    store.aggregate_sync_snapshot()
}

pub(crate) fn apply_sync_snapshot(
    store: &Store,
    updated_at: i64,
    playlists: &[SyncPlaylist],
) -> AppResult<()> {
    store.aggregate_apply_sync_snapshot(updated_at, playlists)
}
