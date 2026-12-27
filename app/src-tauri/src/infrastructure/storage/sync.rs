//! Account sync state repository.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub(crate) struct ListeningDay {
    pub(crate) day: String,
    pub(crate) plays: i64,
    pub(crate) seconds: i64,
}

#[derive(Clone, Copy)]
pub(crate) struct LocalSyncState {
    pub(crate) playlists_modified_at: i64,
    pub(crate) listening_modified_at: i64,
    pub(crate) synced_playlists_at: i64,
}

impl Store {
    pub(crate) fn local_sync_state(&self) -> AppResult<LocalSyncState> {
        self.read("storage.sync.state", |db| {
            db.query_row(
                "SELECT playlists_modified_at,listening_modified_at,synced_playlists_at FROM account_sync_state WHERE id=1",
                [],
                |row| {
                    Ok(LocalSyncState {
                        playlists_modified_at: row.get(0)?,
                        listening_modified_at: row.get(1)?,
                        synced_playlists_at: row.get(2)?,
                    })
                },
            )
            .map_err(|e| e.to_string())
        })
    }

    pub(crate) fn mark_account_synced(
        &self,
        playlists_captured: i64,
        listening_captured: i64,
        playlists_updated_at: i64,
        listening_updated_at: i64,
        include_playlists: bool,
    ) -> AppResult<()> {
        self.write("storage.sync.mark", |db| {
            if include_playlists {
                db.execute(
                    "UPDATE account_sync_state SET
                       playlists_modified_at=CASE WHEN playlists_modified_at=?1 THEN ?3 ELSE playlists_modified_at END,
                       synced_playlists_at=MAX(synced_playlists_at,?3),
                       listening_modified_at=CASE WHEN listening_modified_at=?2 THEN ?4 ELSE listening_modified_at END,
                       synced_listening_at=MAX(synced_listening_at,?4)
                     WHERE id=1",
                    params![
                        playlists_captured,
                        listening_captured,
                        playlists_updated_at,
                        listening_updated_at
                    ],
                )
                .map_err(|e| e.to_string())?;
            } else {
                db.execute(
                    "UPDATE account_sync_state SET
                       listening_modified_at=CASE WHEN listening_modified_at=?1 THEN ?2 ELSE listening_modified_at END,
                       synced_listening_at=MAX(synced_listening_at,?2)
                     WHERE id=1",
                    params![listening_captured, listening_updated_at],
                )
                .map_err(|e| e.to_string())?;
            }
            Ok(())
        })
    }

    pub(crate) fn listening_days(&self) -> AppResult<Vec<ListeningDay>> {
        self.read("storage.sync.listening_days", |db| {
            let mut days: BTreeMap<String, (i64, i64)> = BTreeMap::new();
            let plays = db
                .prepare(
                    "SELECT date(started_at,'unixepoch','localtime') AS day,COUNT(*) FROM playback_history GROUP BY day ORDER BY day",
                )
                .map_err(|e| e.to_string())?
                .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            for (day, count) in plays {
                if !day.is_empty() {
                    days.entry(day).or_default().0 = count;
                }
            }
            let seconds = db
                .prepare("SELECT day,seconds FROM listening_days ORDER BY day")
                .map_err(|e| e.to_string())?
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                })
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            for (day, value) in seconds {
                days.entry(day).or_default().1 = value;
            }
            let mut values = days
                .into_iter()
                .map(|(day, (plays, seconds))| ListeningDay {
                    day,
                    plays: plays.clamp(0, 100_000),
                    seconds: seconds.clamp(0, 86_400),
                })
                .collect::<Vec<_>>();
            if values.len() > 5000 {
                values = values.split_off(values.len() - 5000);
            }
            Ok(values)
        })
    }
}
