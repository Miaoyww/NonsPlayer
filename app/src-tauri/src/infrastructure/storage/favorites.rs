use super::*;
use crate::infrastructure::error::TypedResult;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteSyncState {
    pub source: String,
    pub synced_at: i64,
    pub complete: bool,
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
