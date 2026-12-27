use super::*;
use crate::infrastructure::error::{AppError, TypedResult};
use serde::{Deserialize, Serialize};

const MAX_FAVORITE_TRACKS: usize = 100_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteSyncState {
    pub source: String,
    pub synced_at: i64,
    pub complete: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FavoritesSnapshot {
    pub source: String,
    pub track_ids: Vec<String>,
    pub state: Option<FavoriteSyncState>,
}

#[derive(
    Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, tauri_specta::Event,
)]
#[serde(rename_all = "camelCase")]
pub struct FavoritesChangedEvent {
    pub source: String,
    pub track_id: Option<String>,
    pub liked: Option<bool>,
    pub replaced: bool,
}

fn validate_source(source: &str) -> TypedResult<()> {
    if source.is_empty() || source.len() > 64 {
        return Err(AppError::InvalidInput("音乐来源标识无效".into()));
    }
    Ok(())
}

fn validate_track_id(track_id: &str) -> TypedResult<()> {
    if track_id.is_empty() || track_id.len() > 1024 {
        return Err(AppError::InvalidInput("歌曲标识无效".into()));
    }
    Ok(())
}

#[allow(dead_code)]
impl Store {
    pub fn favorite_track_ids(&self, source: &str) -> TypedResult<Vec<String>> {
        self.read_typed("storage.favorite_track_ids", |db| {
            let mut stmt = db.prepare_cached(
                "SELECT track_id FROM favorite_tracks WHERE source=?1 ORDER BY added_at DESC, track_id ASC",
            )?;
            let rows = stmt.query_map([source], |row| row.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
        })
    }

    pub fn favorites_snapshot(&self, source: &str) -> TypedResult<FavoritesSnapshot> {
        validate_source(source)?;
        self.read_typed("storage.favorites_snapshot", |db| {
            let mut stmt = db.prepare_cached(
                "SELECT track_id FROM favorite_tracks WHERE source=?1 ORDER BY added_at DESC, track_id ASC",
            )?;
            let track_ids = stmt
                .query_map([source], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let state = db
                .query_row(
                    "SELECT source, synced_at, complete FROM favorite_sync_state WHERE source=?1",
                    [source],
                    |row| {
                        Ok(FavoriteSyncState {
                            source: row.get(0)?,
                            synced_at: row.get(1)?,
                            complete: row.get::<_, i64>(2)? != 0,
                        })
                    },
                )
                .optional()?;
            Ok(FavoritesSnapshot {
                source: source.to_owned(),
                track_ids,
                state,
            })
        })
    }

    pub fn is_favorite_track(&self, source: &str, track_id: &str) -> TypedResult<bool> {
        self.read_typed("storage.is_favorite_track", |db| {
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM favorite_tracks WHERE source=?1 AND track_id=?2)",
                params![source, track_id],
                |row| row.get(0),
            )
            .map_err(Into::into)
        })
    }

    pub fn replace_favorites(
        &self,
        source: &str,
        track_ids: &[String],
        synced_at: i64,
        complete: bool,
    ) -> TypedResult<()> {
        validate_source(source)?;
        if track_ids.len() > MAX_FAVORITE_TRACKS {
            return Err(AppError::InvalidInput("收藏歌曲数量超过上限".into()));
        }
        for track_id in track_ids {
            validate_track_id(track_id)?;
        }
        self.write_typed("storage.replace_favorites", |db| {
            let tx = db.transaction()?;
            tx.execute("DELETE FROM favorite_tracks WHERE source=?1", [source])?;
            {
                let mut insert = tx.prepare_cached(
                    "INSERT OR REPLACE INTO favorite_tracks(source,track_id,added_at) VALUES(?1,?2,?3)",
                )?;
                let total = track_ids.len() as i64;
                for (index, track_id) in track_ids.iter().enumerate() {
                    let order = total - index as i64;
                    insert.execute(params![source, track_id, order])?;
                }
            }
            tx.execute(
                "INSERT INTO favorite_sync_state(source,synced_at,complete) VALUES(?1,?2,?3)
                 ON CONFLICT(source) DO UPDATE SET synced_at=excluded.synced_at,complete=excluded.complete",
                params![source, synced_at, i64::from(complete)],
            )?;
            tx.commit()?;
            Ok(())
        })
    }

    pub fn set_favorite(
        &self,
        source: &str,
        track_id: &str,
        liked: bool,
        added_at: i64,
    ) -> TypedResult<()> {
        validate_source(source)?;
        validate_track_id(track_id)?;
        self.write_typed("storage.set_favorite", |db| {
            if liked {
                db.execute(
                    "INSERT INTO favorite_tracks(source,track_id,added_at) VALUES(?1,?2,?3)
                     ON CONFLICT(source,track_id) DO UPDATE SET added_at=excluded.added_at",
                    params![source, track_id, added_at],
                )?;
            } else {
                db.execute(
                    "DELETE FROM favorite_tracks WHERE source=?1 AND track_id=?2",
                    params![source, track_id],
                )?;
            }
            Ok(())
        })
    }

    pub fn clear_favorites(&self, source: &str) -> TypedResult<()> {
        validate_source(source)?;
        self.write_typed("storage.clear_favorites", |db| {
            let tx = db.transaction()?;
            tx.execute("DELETE FROM favorite_tracks WHERE source=?1", [source])?;
            tx.execute("DELETE FROM favorite_sync_state WHERE source=?1", [source])?;
            tx.commit()?;
            Ok(())
        })
    }

    pub fn favorite_sync_state(&self, source: &str) -> TypedResult<Option<FavoriteSyncState>> {
        self.read_typed("storage.favorite_sync_state", |db| {
            db.query_row(
                "SELECT source, synced_at, complete FROM favorite_sync_state WHERE source=?1",
                [source],
                |row| {
                    Ok(FavoriteSyncState {
                        source: row.get(0)?,
                        synced_at: row.get(1)?,
                        complete: row.get::<_, i64>(2)? != 0,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
        })
    }
}

#[allow(dead_code)]
#[tauri::command]
pub(crate) async fn favorites_snapshot(
    source: String,
    backend: tauri::State<'_, crate::application::Backend>,
) -> TypedResult<FavoritesSnapshot> {
    let store = backend.store.clone();
    tauri::async_runtime::spawn_blocking(move || store.favorites_snapshot(&source))
        .await
        .map_err(|error| AppError::Internal(error.to_string()))?
}

#[allow(dead_code)]
#[tauri::command]
pub(crate) async fn favorites_replace(
    source: String,
    track_ids: Vec<String>,
    synced_at: i64,
    complete: bool,
    app: tauri::AppHandle,
    backend: tauri::State<'_, crate::application::Backend>,
) -> TypedResult<FavoritesSnapshot> {
    let store = backend.store.clone();
    let event_source = source.clone();
    let snapshot = tauri::async_runtime::spawn_blocking(move || {
        store.replace_favorites(&source, &track_ids, synced_at, complete)?;
        store.favorites_snapshot(&source)
    })
    .await
    .map_err(|error| AppError::Internal(error.to_string()))??;
    let event = FavoritesChangedEvent {
        source: event_source,
        track_id: None,
        liked: None,
        replaced: true,
    };
    if let Err(error) = tauri_specta::Event::emit(&event, &app) {
        crate::infrastructure::diagnostics::warn("favorites.replace.emit", error);
    }
    Ok(snapshot)
}

#[allow(dead_code)]
#[tauri::command]
pub(crate) async fn favorites_set_track(
    source: String,
    track_id: String,
    liked: bool,
    app: tauri::AppHandle,
    backend: tauri::State<'_, crate::application::Backend>,
) -> TypedResult<bool> {
    let store = backend.store.clone();
    let event_source = source.clone();
    let event_track_id = track_id.clone();
    tauri::async_runtime::spawn_blocking(move || {
        store.set_favorite(&source, &track_id, liked, now_millis())
    })
    .await
    .map_err(|error| AppError::Internal(error.to_string()))??;
    let event = FavoritesChangedEvent {
        source: event_source,
        track_id: Some(event_track_id),
        liked: Some(liked),
        replaced: false,
    };
    if let Err(error) = tauri_specta::Event::emit(&event, &app) {
        crate::infrastructure::diagnostics::warn("favorites.set.emit", error);
    }
    Ok(liked)
}
