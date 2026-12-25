use super::*;

impl Store {
    pub fn cover_handle_by_lookup(
        &self,
        key: &str,
    ) -> AppResult<Option<(String, CoverHandleRecord)>> {
        let db = self
            .0
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.cover_handle.lock", error);
            })
            .map_err(|_| "封面句柄存储不可用")?;
        let record = db
            .query_row(
                "SELECT token,lookup_key,source,account,session_generation,reference
                 FROM cover_handles WHERE lookup_key=?1",
                [key],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        CoverHandleRecord {
                            lookup_key: row.get(1)?,
                            source: row.get(2)?,
                            account: row.get(3)?,
                            session_generation: row.get(4)?,
                            reference: row.get(5)?,
                        },
                    ))
                },
            )
            .optional()
            .map_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.cover_handle.lookup", &error);
                error.to_string()
            })?;
        if record.is_some() {
            db.execute(
                "UPDATE cover_handles SET accessed=?2 WHERE lookup_key=?1",
                params![key, now_seconds()],
            )
            .map_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.cover_handle.touch", &error);
                error.to_string()
            })?;
        }
        Ok(record)
    }

    pub fn cover_handle_by_token(&self, token: &str) -> AppResult<Option<CoverHandleRecord>> {
        let db = self
            .0
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.cover_handle.lock", error);
            })
            .map_err(|_| "封面句柄存储不可用")?;
        let record = db
            .query_row(
                "SELECT lookup_key,source,account,session_generation,reference
                 FROM cover_handles WHERE token=?1",
                [token],
                |row| {
                    Ok(CoverHandleRecord {
                        lookup_key: row.get(0)?,
                        source: row.get(1)?,
                        account: row.get(2)?,
                        session_generation: row.get(3)?,
                        reference: row.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.cover_handle.resolve", &error);
                error.to_string()
            })?;
        if record.is_some() {
            db.execute(
                "UPDATE cover_handles SET accessed=?2 WHERE token=?1",
                params![token, now_seconds()],
            )
            .map_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.cover_handle.touch", &error);
                error.to_string()
            })?;
        }
        Ok(record)
    }

    pub fn store_cover_handle(&self, token: &str, record: &CoverHandleRecord) -> AppResult<()> {
        const MAX_COVER_HANDLES: i64 = 32_768;
        let db = self
            .0
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.cover_handle.lock", error);
            })
            .map_err(|_| "封面句柄存储不可用")?;
        db.execute(
            "INSERT OR IGNORE INTO cover_handles
             (token,lookup_key,source,account,session_generation,reference,accessed)
             VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![
                token,
                record.lookup_key,
                record.source,
                record.account,
                record.session_generation,
                record.reference,
                now_seconds()
            ],
        )
        .map_err(|error| {
            crate::infrastructure::diagnostics::warn("storage.cover_handle.insert", &error);
            error.to_string()
        })?;
        db.execute(
            "DELETE FROM cover_handles WHERE token IN (
                 SELECT token FROM cover_handles ORDER BY accessed ASC
                 LIMIT MAX(0,(SELECT COUNT(*) FROM cover_handles)-?1)
             )",
            [MAX_COVER_HANDLES],
        )
        .map_err(|error| {
            crate::infrastructure::diagnostics::warn("storage.cover_handle.trim", &error);
            error.to_string()
        })?;
        Ok(())
    }

    /// Temporary per-track MV path association; remove with the local-MV MVP.
    pub fn local_mv_link(&self, key: &str) -> AppResult<Option<LocalMvLink>> {
        self.0
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.local_mv_link.lock", error);
            })
            .map_err(|_| "本地 MV 关联锁不可用")?
            .query_row(
                "SELECT path,offset_ms FROM local_mv_links WHERE track_key=?1",
                [key],
                |row| {
                    Ok(LocalMvLink {
                        path: row.get(0)?,
                        offset_ms: row.get(1)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn link_local_mv(&self, key: &str, path: &str) -> AppResult<()> {
        let mut db = self
            .0
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.link_local_mv.lock", error);
            })
            .map_err(|_| "本地 MV 关联锁不可用")?;
        let tx = db.transaction().map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM mv_links WHERE track_key=?1", [key])
            .map_err(|e| e.to_string())?;
        tx.execute(
                "INSERT INTO local_mv_links(track_key,path,offset_ms,updated_at) VALUES(?1,?2,0,?3)
                 ON CONFLICT(track_key) DO UPDATE SET path=excluded.path,offset_ms=0,updated_at=excluded.updated_at",
                params![key, path, now_seconds()],
            )
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }

    pub fn set_local_mv_offset(&self, key: &str, offset_ms: i64) -> AppResult<()> {
        let updated = self
            .0
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.set_local_mv_offset.lock", error);
            })
            .map_err(|_| "本地 MV 关联锁不可用")?
            .execute(
                "UPDATE local_mv_links SET offset_ms=?2,updated_at=?3 WHERE track_key=?1",
                params![key, offset_ms, now_seconds()],
            )
            .map_err(|e| e.to_string())?;
        if updated == 0 {
            return Err("本地 MV 关联不存在".into());
        }
        Ok(())
    }

    pub fn mv_link(&self, key: &str) -> AppResult<Option<MvLink>> {
        self.0
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.mv_link.lock", error);
            })
            .map_err(|_| "MV 关联锁不可用")?
            .query_row(
                "SELECT source,mv_id,title,offset_ms FROM mv_links WHERE track_key=?1",
                [key],
                |row| {
                    Ok(MvLink {
                        source: row.get(0)?,
                        mv_id: row.get(1)?,
                        title: row.get(2)?,
                        offset_ms: row.get(3)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn link_mv(&self, key: &str, source: &str, mv_id: &str, title: &str) -> AppResult<()> {
        let mut db = self
            .0
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.link_mv.lock", error);
            })
            .map_err(|_| "MV 关联锁不可用")?;
        let tx = db.transaction().map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM local_mv_links WHERE track_key=?1", [key])
            .map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO mv_links(track_key,source,mv_id,title,offset_ms,updated_at) VALUES(?1,?2,?3,?4,0,?5)
             ON CONFLICT(track_key) DO UPDATE SET source=excluded.source,mv_id=excluded.mv_id,title=excluded.title,offset_ms=0,updated_at=excluded.updated_at",
            params![key, source, mv_id, title, now_seconds()],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }

    pub fn unlink_mv(&self, key: &str) -> AppResult<()> {
        let mut db = self
            .0
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.unlink_mv.lock", error);
            })
            .map_err(|_| "MV 关联锁不可用")?;
        let tx = db.transaction().map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM local_mv_links WHERE track_key=?1", [key])
            .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM mv_links WHERE track_key=?1", [key])
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }

    pub fn set_mv_offset(&self, key: &str, offset_ms: i64) -> AppResult<()> {
        let updated = self
            .0
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.set_mv_offset.lock", error);
            })
            .map_err(|_| "MV 关联锁不可用")?
            .execute(
                "UPDATE mv_links SET offset_ms=?2,updated_at=?3 WHERE track_key=?1",
                params![key, offset_ms, now_seconds()],
            )
            .map_err(|e| e.to_string())?;
        if updated == 0 {
            return Err("MV 关联不存在".into());
        }
        Ok(())
    }

    pub fn saved_mv(&self, source: &str, mv_id: &str) -> AppResult<Option<String>> {
        self.0
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.saved_mv.lock", error);
            })
            .map_err(|_| "MV 保存记录锁不可用")?
            .query_row(
                "SELECT path FROM saved_mvs WHERE source=?1 AND mv_id=?2",
                params![source, mv_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn save_mv(&self, source: &str, mv_id: &str, path: &str, bytes: u64) -> AppResult<()> {
        self.0
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.save_mv.lock", error);
            })
            .map_err(|_| "MV 保存记录锁不可用")?
            .execute(
                "INSERT INTO saved_mvs(source,mv_id,path,bytes,updated_at) VALUES(?1,?2,?3,?4,?5)
                 ON CONFLICT(source,mv_id) DO UPDATE SET path=excluded.path,bytes=excluded.bytes,updated_at=excluded.updated_at",
                params![source, mv_id, path, bytes as i64, now_seconds()],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn remove_saved_mv(&self, source: &str, mv_id: &str) -> AppResult<()> {
        self.0
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.remove_saved_mv.lock", error);
            })
            .map_err(|_| "MV 保存记录锁不可用")?
            .execute(
                "DELETE FROM saved_mvs WHERE source=?1 AND mv_id=?2",
                params![source, mv_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}
