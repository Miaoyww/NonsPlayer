//! Music collection snapshot repository.
use super::*;
use crate::music::{ErrorCode, MusicError, MusicResult};
use std::collections::HashSet;

fn storage_failure(error: impl std::fmt::Display) -> MusicError {
    crate::infrastructure::diagnostics::warn("collection.store", error);
    ErrorCode::Internal.into()
}

pub(crate) struct CollectionSnapshotRow {
    pub(crate) id: String,
    pub(crate) scope: String,
    pub(crate) run: String,
    pub(crate) total: Option<u64>,
    pub(crate) description: Option<String>,
    pub(crate) loaded: usize,
    pub(crate) pages: usize,
    pub(crate) complete: bool,
    pub(crate) cursor: Option<String>,
    pub(crate) updated: i64,
}

pub(crate) struct CollectionAppendParams<'a> {
    pub(crate) identity: &'a str,
    pub(crate) source: &'a str,
    pub(crate) account: &'a str,
    pub(crate) entity_id: &'a str,
    pub(crate) scope: &'a str,
    pub(crate) run: &'a str,
    pub(crate) previous: Option<CollectionSnapshotRow>,
    pub(crate) page: crate::music::business::TrackPage,
    pub(crate) publish: bool,
}

impl Store {
    pub(crate) fn collection_cache_status(
        &self,
    ) -> MusicResult<crate::infrastructure::other_cache::Usage> {
        self.read("storage.collections.status", |db| {
            db.query_row(
                "SELECT COUNT(*),COALESCE(SUM(bytes),0) FROM music_collection_snapshots",
                [],
                |row| {
                    Ok(crate::infrastructure::other_cache::Usage {
                        entries: row.get::<_, i64>(0)?.max(0) as u64,
                        used_bytes: row.get::<_, i64>(1)?.max(0) as u64,
                    })
                },
            )
            .map_err(|e| e.to_string())
        })
        .map_err(storage_failure)
    }

    pub(crate) fn clear_collection_cache(&self, before: impl FnOnce()) -> MusicResult<()> {
        self.write_typed("storage.collections.clear", |db| {
            before();
            let tx = db.transaction()?;
            tx.execute("DELETE FROM music_collection_tracks", [])?;
            tx.execute("DELETE FROM music_collection_snapshots", [])?;
            tx.commit()?;
            Ok(())
        })
        .map_err(storage_failure)
    }

    pub(crate) fn invalidate_collection_snapshot(&self, snapshot: &str) -> MusicResult<()> {
        self.write("storage.collections.invalidate_snapshot", |db| {
            db.execute(
                "UPDATE music_collection_snapshots SET active=0 WHERE id=?1",
                [snapshot],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
        .map_err(storage_failure)
    }

    pub(crate) fn collection_snapshot(
        &self,
        identity: &str,
        id: Option<&str>,
    ) -> MusicResult<Option<CollectionSnapshotRow>> {
        let snapshot = self
            .read("storage.collections.snapshot", |db| {
                let sql = "SELECT id,scope,run,total,description,loaded,pages,complete,cursor,updated FROM music_collection_snapshots WHERE identity=?1 AND ((?2 IS NULL AND active=1) OR id=?2)";
                db.query_row(sql, params![identity, id], |r| {
                    Ok(CollectionSnapshotRow {
                        id: r.get(0)?,
                        scope: r.get(1)?,
                        run: r.get(2)?,
                        total: r.get::<_, Option<i64>>(3)?.map(|value| value as u64),
                        description: r.get(4)?,
                        loaded: r.get::<_, u32>(5)? as usize,
                        pages: r.get::<_, u32>(6)? as usize,
                        complete: r.get(7)?,
                        cursor: r.get(8)?,
                        updated: r.get(9)?,
                    })
                })
                .optional()
                .map_err(|e| e.to_string())
            })
            .map_err(storage_failure)?;
        if let Some(snapshot) = &snapshot {
            let snapshot_id = snapshot.id.clone();
            self.write("storage.collections.touch", |db| {
                db.execute(
                    "UPDATE music_collection_snapshots SET accessed=?1 WHERE id=?2",
                    params![now_seconds(), snapshot_id],
                )
                .map_err(|e| e.to_string())?;
                Ok(())
            })
            .map_err(storage_failure)?;
        }
        Ok(snapshot)
    }

    pub(crate) fn collection_tracks(
        &self,
        id: &str,
        offset: usize,
        limit: usize,
    ) -> MusicResult<Vec<Track>> {
        self.read("storage.collections.tracks", |db| {
            let mut query = db
                .prepare_cached(
                    "SELECT t.value FROM music_collection_tracks c JOIN tracks t ON t.key=c.key WHERE c.snapshot=?1 AND c.position>=?2 ORDER BY c.position LIMIT ?3",
                )
                .map_err(|e| e.to_string())?;
            let rows = query
                .query_map(params![id, offset as i64, limit as i64], |r| {
                    r.get::<_, String>(0)
                })
                .map_err(|e| e.to_string())?;
            rows.map(|row| {
                serde_json::from_str(&row.map_err(|e| e.to_string())?).map_err(|e| e.to_string())
            })
            .collect()
        })
        .map_err(storage_failure)
    }

    pub(crate) fn collection_membership(
        &self,
        snapshot: &str,
        keys: &[String],
    ) -> MusicResult<Vec<bool>> {
        self.read("storage.collections.membership", |db| {
            let mut found = HashSet::new();
            for chunk in keys.chunks(500) {
                let sql = format!(
                    "SELECT key FROM music_collection_tracks WHERE snapshot=?1 AND key IN ({})",
                    vec!["?"; chunk.len()].join(",")
                );
                let mut values = Vec::with_capacity(chunk.len() + 1);
                values.push(snapshot);
                values.extend(chunk.iter().map(String::as_str));
                let mut statement = db.prepare(&sql).map_err(|e| e.to_string())?;
                let rows = statement
                    .query_map(rusqlite::params_from_iter(values), |row| {
                        row.get::<_, String>(0)
                    })
                    .map_err(|e| e.to_string())?;
                for row in rows {
                    found.insert(row.map_err(|e| e.to_string())?);
                }
            }
            Ok(keys.iter().map(|key| found.contains(key)).collect())
        })
        .map_err(storage_failure)
    }

    pub(crate) fn append_collection_page(
        &self,
        params_in: CollectionAppendParams<'_>,
        check: impl Fn() -> MusicResult<()>,
    ) -> MusicResult<CollectionSnapshotRow> {
        let mut db = self
            .write
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.collections.append.lock", error);
            })
            .map_err(storage_failure)?;
        check()?;
        let tx = db.transaction().map_err(storage_failure)?;
        let mut snapshot = params_in.previous.unwrap_or_else(|| CollectionSnapshotRow {
            id: uuid::Uuid::new_v4().to_string(),
            scope: params_in.scope.to_owned(),
            run: params_in.run.to_owned(),
            total: None,
            description: None,
            loaded: 0,
            pages: 0,
            complete: false,
            cursor: None,
            updated: 0,
        });
        let old_bytes: i64 = tx
            .query_row(
                "SELECT bytes FROM music_collection_snapshots WHERE id=?1",
                [&snapshot.id],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage_failure)?
            .unwrap_or(0);
        let old_overhead = serde_json::to_vec(&(
            params_in.identity,
            params_in.scope,
            &snapshot.description,
            &snapshot.cursor,
        ))
        .map_err(storage_failure)?
        .len() as i64;
        let mut relation_bytes = old_bytes.saturating_sub(old_overhead).max(0);
        let tracks = params_in
            .page
            .page
            .items
            .into_iter()
            .map(Track::from_music)
            .collect::<MusicResult<Vec<_>>>()?;
        Store::save_tracks_in(&tx, &tracks).map_err(storage_failure)?;
        for track in tracks {
            let inserted = tx
                .execute(
                    "INSERT OR IGNORE INTO music_collection_tracks(snapshot,position,key) VALUES(?1,?2,?3)",
                    params![snapshot.id, snapshot.loaded as i64, track.key],
                )
                .map_err(storage_failure)?;
            if inserted != 0 {
                relation_bytes += serde_json::to_vec(&(&snapshot.id, snapshot.loaded, &track.key))
                    .map_err(storage_failure)?
                    .len() as i64;
            }
            snapshot.loaded += inserted;
        }
        snapshot.pages += 1;
        snapshot.complete = params_in.page.page.next_cursor.is_none();
        snapshot.cursor = params_in
            .page
            .page
            .next_cursor
            .map(|cursor| cursor.as_str().to_owned());
        snapshot.total = params_in.page.total.or(snapshot.total);
        snapshot.description = params_in.page.description.or(snapshot.description);
        snapshot.updated = now_seconds();
        if params_in.publish {
            tx.execute(
                "UPDATE music_collection_snapshots SET active=0 WHERE identity=?1",
                [params_in.identity],
            )
            .map_err(storage_failure)?;
        }
        let overhead = serde_json::to_vec(&(
            params_in.identity,
            params_in.scope,
            &snapshot.description,
            &snapshot.cursor,
        ))
        .map_err(storage_failure)?
        .len() as i64;
        let total = snapshot
            .total
            .map(i64::try_from)
            .transpose()
            .map_err(|_| MusicError::from(ErrorCode::InvalidData))?;
        tx.execute(
            "INSERT INTO music_collection_snapshots(id,identity,source,account,entity,scope,run,total,description,loaded,pages,complete,cursor,updated,accessed,active,bytes)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?14,?15,?16)
             ON CONFLICT(id) DO UPDATE SET total=excluded.total,description=excluded.description,loaded=excluded.loaded,pages=excluded.pages,complete=excluded.complete,cursor=excluded.cursor,updated=excluded.updated,accessed=excluded.accessed,active=MAX(music_collection_snapshots.active,excluded.active),bytes=excluded.bytes",
            params![
                snapshot.id,
                params_in.identity,
                params_in.source,
                params_in.account,
                params_in.entity_id,
                params_in.scope,
                params_in.run,
                total,
                snapshot.description,
                snapshot.loaded as i64,
                snapshot.pages as i64,
                snapshot.complete,
                snapshot.cursor,
                snapshot.updated,
                params_in.publish,
                relation_bytes + overhead
            ],
        )
        .map_err(storage_failure)?;
        prune_snapshots(&tx, &snapshot.id, params_in.identity)?;
        check()?;
        tx.commit().map_err(storage_failure)?;
        check()?;
        Ok(snapshot)
    }

    pub(crate) fn invalidate_collection_source(&self, source: &str) -> MusicResult<()> {
        self.write("storage.collections.invalidate_source", |db| {
            db.execute(
                "UPDATE music_collection_snapshots SET active=0 WHERE source=?1",
                [source],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
        .map_err(storage_failure)
    }

    pub(crate) fn invalidate_collection_entity(
        &self,
        source: &str,
        entity: &str,
    ) -> MusicResult<()> {
        self.write("storage.collections.invalidate_entity", |db| {
            db.execute(
                "UPDATE music_collection_snapshots SET active=0 WHERE source=?1 AND entity=?2",
                params![source, entity],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
        .map_err(storage_failure)
    }

    pub(crate) fn promote_collection_snapshot(
        &self,
        identity: &str,
        id: &str,
        check: impl Fn() -> MusicResult<()>,
    ) -> MusicResult<()> {
        let mut db = self
            .write
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.collections.promote.lock", error);
            })
            .map_err(storage_failure)?;
        check()?;
        let tx = db.transaction().map_err(storage_failure)?;
        tx.execute(
            "UPDATE music_collection_snapshots SET active=0 WHERE identity=?1",
            [identity],
        )
        .map_err(storage_failure)?;
        let changed = tx
            .execute(
                "UPDATE music_collection_snapshots SET active=1 WHERE id=?1 AND identity=?2",
                params![id, identity],
            )
            .map_err(storage_failure)?;
        if changed != 1 {
            return Err(ErrorCode::StaleContext.into());
        }
        check()?;
        tx.commit().map_err(storage_failure)?;
        check()
    }

    pub(crate) fn remove_collection_account(&self, source: &str, account: &str) -> MusicResult<()> {
        self.write("storage.collections.remove_account", |db| {
            let tx = db.transaction().map_err(|e| e.to_string())?;
            tx.execute(
                "DELETE FROM music_collection_tracks WHERE snapshot IN (SELECT id FROM music_collection_snapshots WHERE source=?1 AND account=?2)",
                params![source, account],
            )
            .map_err(|e| e.to_string())?;
            tx.execute(
                "DELETE FROM music_collection_snapshots WHERE source=?1 AND account=?2",
                params![source, account],
            )
            .map_err(|e| e.to_string())?;
            tx.commit().map_err(|e| e.to_string())?;
            Ok(())
        })
        .map_err(storage_failure)
    }
}

fn prune_snapshots(db: &Connection, keep: &str, identity: &str) -> MusicResult<()> {
    loop {
        let (count, bytes): (i64, i64) = db
            .query_row(
                "SELECT COUNT(*),COALESCE(SUM(bytes),0) FROM music_collection_snapshots",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(storage_failure)?;
        if count <= 128 && bytes <= 32 * 1024 * 1024 {
            return Ok(());
        }
        let oldest: Option<String> = db
            .query_row(
                "SELECT id FROM music_collection_snapshots WHERE id<>?1 AND NOT(identity=?2 AND active=1) ORDER BY accessed,id LIMIT 1",
                params![keep, identity],
                |r| r.get(0),
            )
            .optional()
            .map_err(storage_failure)?;
        let Some(oldest) = oldest else {
            return Err(ErrorCode::InvalidData.into());
        };
        db.execute(
            "DELETE FROM music_collection_tracks WHERE snapshot=?1",
            [&oldest],
        )
        .map_err(storage_failure)?;
        db.execute(
            "DELETE FROM music_collection_snapshots WHERE id=?1",
            [oldest],
        )
        .map_err(storage_failure)?;
    }
}
