use super::*;

impl Store {
    pub fn cached_lyrics(
        &self,
        scope: LyricCacheScope,
        key: &str,
    ) -> AppResult<Option<CachedLyrics>> {
        let table = scope.table();
        let db = self
            .write
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.cached_lyrics.lock", error);
            })
            .map_err(|_| "歌词缓存锁不可用")?;
        let row: Option<(Option<String>, i64)> = db
            .query_row(
                &format!("SELECT value,expires FROM {table} WHERE key=?1"),
                [key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some((value, expires)) = row {
            db.execute(
                &format!("UPDATE {table} SET accessed=?2 WHERE key=?1"),
                params![key, now_millis()],
            )
            .map_err(|e| e.to_string())?;
            Ok(Some(CachedLyrics {
                value: value
                    .map(|s| serde_json::from_str(&s))
                    .transpose()
                    .map_err(|e| e.to_string())?,
                fresh: expires > now_seconds(),
            }))
        } else {
            Ok(None)
        }
    }

    /// `expires: None` keeps a found lyric until capacity eviction or an
    /// explicit refresh. A miss passes its retry window explicitly.
    pub fn cache_lyrics(
        &self,
        scope: LyricCacheScope,
        key: &str,
        value: Option<&Lyrics>,
        expires: Option<i64>,
        max_bytes: i64,
    ) -> AppResult<()> {
        let value = value
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| e.to_string())?;
        let size = value.as_ref().map_or(0, |s| s.len());
        if size > MAX_LYRIC_BYTES {
            return Err("歌词文件过大".into());
        }
        let table = scope.table();
        let mut db = self
            .write
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.cache_lyrics.lock", error);
            })
            .map_err(|_| "歌词缓存锁不可用")?;
        let tx = db.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            &format!(
                "INSERT INTO {table}(key,value,expires,accessed,bytes) VALUES(?1,?2,?3,?4,?5)
            ON CONFLICT(key) DO UPDATE SET value=excluded.value,expires=excluded.expires,accessed=excluded.accessed,bytes=excluded.bytes"
            ),
            params![
                key,
                value,
                expires.unwrap_or(i64::MAX),
                now_millis(),
                size as i64
            ],
        )
        .map_err(|e| e.to_string())?;
        prune_lyrics(&tx, table, max_bytes)?;
        tx.commit().map_err(|e| e.to_string())?;
        if scope == LyricCacheScope::Persistent {
            db.execute_batch("PRAGMA incremental_vacuum(32)")
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn prune_lyric_cache(&self, max_bytes: i64) -> AppResult<()> {
        let mut db = self
            .write
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.prune_lyric_cache.lock", error);
            })
            .map_err(|_| "歌词缓存锁不可用")?;
        let tx = db.transaction().map_err(|e| e.to_string())?;
        prune_lyrics(&tx, LyricCacheScope::Persistent.table(), max_bytes)?;
        tx.commit().map_err(|e| e.to_string())?;
        db.execute_batch("PRAGMA incremental_vacuum(32)")
            .map_err(|e| e.to_string())
    }

    pub fn lyric_cache_usage(&self) -> AppResult<(i64, i64)> {
        self.read("storage.lyric_cache_usage.lock", |db| {
            db.query_row(
                "SELECT COALESCE(SUM(bytes),0),COUNT(*) FROM lyric_cache",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|e| e.to_string())
        })
    }

    pub fn invalidate_lyrics(&self, scope: LyricCacheScope, key: &str) -> AppResult<()> {
        self.write
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.invalidate_lyrics.lock", error);
            })
            .map_err(|_| "歌词缓存锁不可用")?
            .execute(
                &format!("DELETE FROM {} WHERE key=?1", scope.table()),
                [key],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn clear_lyric_cache(&self, scope: LyricCacheScope) -> AppResult<()> {
        let db = self
            .write
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.clear_lyric_cache.lock", error);
            })
            .map_err(|_| "歌词缓存锁不可用")?;
        db.execute(&format!("DELETE FROM {}", scope.table()), [])
            .map_err(|e| e.to_string())?;
        if scope == LyricCacheScope::Persistent {
            db.execute_batch("PRAGMA incremental_vacuum(32)")
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn song_cache_lookup(&self, key: &str) -> AppResult<Option<(String, i64)>> {
        self.read("storage.song_cache_lookup.lock", |db| {
            db.query_row(
                "SELECT path,bytes FROM song_cache WHERE key=?1",
                [key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|error| error.to_string())
        })
    }

    pub fn touch_song_cache(&self, key: &str) -> AppResult<()> {
        self.write
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.song_cache_touch.lock", error);
            })
            .map_err(|_| "歌曲缓存锁不可用")?
            .execute(
                "UPDATE song_cache SET accessed=?2 WHERE key=?1",
                params![key, now_millis()],
            )
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    pub fn upsert_song_cache(&self, key: &str, path: &str, bytes: i64) -> AppResult<()> {
        self.write
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.song_cache_upsert.lock", error);
            })
            .map_err(|_| "歌曲缓存锁不可用")?
            .execute(
                "INSERT INTO song_cache(key,path,bytes,accessed) VALUES(?1,?2,?3,?4)
                 ON CONFLICT(key) DO UPDATE SET path=excluded.path,bytes=excluded.bytes,accessed=excluded.accessed",
                params![key, path, bytes, now_millis()],
            )
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    pub fn song_cache_usage(&self) -> AppResult<(i64, i64)> {
        self.read("storage.song_cache_usage.lock", |db| {
            db.query_row(
                "SELECT COALESCE(SUM(bytes),0),COUNT(*) FROM song_cache",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|error| error.to_string())
        })
    }

    pub fn song_cache_lru(&self, limit: usize) -> AppResult<Vec<(String, String, i64)>> {
        self.read("storage.song_cache_lru.lock", |db| {
            let mut statement = db
                .prepare("SELECT key,path,bytes FROM song_cache ORDER BY accessed ASC LIMIT ?1")
                .map_err(|error| error.to_string())?;
            let rows = statement
                .query_map([limit as i64], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })
                .map_err(|error| error.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|error| error.to_string())
        })
    }

    pub fn delete_song_cache(&self, key: &str) -> AppResult<()> {
        self.write
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.song_cache_delete.lock", error);
            })
            .map_err(|_| "歌曲缓存锁不可用")?
            .execute("DELETE FROM song_cache WHERE key=?1", [key])
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    pub fn clear_song_cache(&self) -> AppResult<Vec<String>> {
        let db = self
            .write
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.song_cache_clear.lock", error);
            })
            .map_err(|_| "歌曲缓存锁不可用")?;
        let mut statement = db
            .prepare("SELECT path FROM song_cache")
            .map_err(|error| error.to_string())?;
        let paths = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        drop(statement);
        db.execute("DELETE FROM song_cache", [])
            .map_err(|error| error.to_string())?;
        Ok(paths)
    }

    pub fn waveform_cache_lookup(&self, key: &str) -> AppResult<Option<Vec<u8>>> {
        let db = self
            .write
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn(
                    "storage.waveform_cache_lookup.lock",
                    error,
                );
            })
            .map_err(|_| "波形缓存锁不可用")?;
        let peaks: Option<Vec<u8>> = db
            .query_row(
                "SELECT peaks FROM waveform_cache WHERE key=?1",
                [key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        if peaks.is_some() {
            db.execute(
                "UPDATE waveform_cache SET accessed=?2 WHERE key=?1",
                params![key, now_millis()],
            )
            .map_err(|error| error.to_string())?;
        }
        Ok(peaks)
    }

    pub fn waveform_cache_upsert(
        &self,
        key: &str,
        peaks: &[u8],
        max_entries: i64,
    ) -> AppResult<()> {
        let mut db = self
            .write
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn(
                    "storage.waveform_cache_upsert.lock",
                    error,
                );
            })
            .map_err(|_| "波形缓存锁不可用")?;
        let tx = db.transaction().map_err(|error| error.to_string())?;
        let bytes = i64::try_from(peaks.len()).unwrap_or(0);
        tx.execute(
            "INSERT INTO waveform_cache(key,peaks,bytes,accessed) VALUES(?1,?2,?3,?4)
             ON CONFLICT(key) DO UPDATE SET peaks=excluded.peaks,bytes=excluded.bytes,accessed=excluded.accessed",
            params![key, peaks, bytes, now_millis()],
        )
        .map_err(|error| error.to_string())?;
        let count: i64 = tx
            .query_row("SELECT COUNT(*) FROM waveform_cache", [], |row| row.get(0))
            .map_err(|error| error.to_string())?;
        if count > max_entries.max(0) {
            let excess = count - max_entries.max(0);
            tx.execute(
                "DELETE FROM waveform_cache WHERE key IN (
                     SELECT key FROM waveform_cache ORDER BY accessed ASC LIMIT ?1
                 )",
                [excess],
            )
            .map_err(|error| error.to_string())?;
        }
        tx.commit().map_err(|error| error.to_string())
    }

    pub fn waveform_cache_usage(&self) -> AppResult<(u64, u64)> {
        self.read("storage.waveform_cache_usage.lock", |db| {
            let (bytes, entries): (i64, i64) = db
                .query_row(
                    "SELECT COALESCE(SUM(bytes),0),COUNT(*) FROM waveform_cache",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(|error| error.to_string())?;
            Ok((
                u64::try_from(bytes.max(0)).unwrap_or(0),
                u64::try_from(entries.max(0)).unwrap_or(0),
            ))
        })
    }

    pub fn clear_waveform_cache(&self) -> AppResult<()> {
        let db = self
            .write
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn(
                    "storage.waveform_cache_clear.lock",
                    error,
                );
            })
            .map_err(|_| "波形缓存锁不可用")?;
        db.execute("DELETE FROM waveform_cache", [])
            .map_err(|error| error.to_string())?;
        db.execute_batch("PRAGMA incremental_vacuum(32)")
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    pub fn loudness_cache_lookup(&self, key: &str) -> AppResult<Option<String>> {
        let db = self
            .write
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn(
                    "storage.loudness_cache_lookup.lock",
                    error,
                );
            })
            .map_err(|_| "响度缓存锁不可用")?;
        let value: Option<String> = db
            .query_row(
                "SELECT value FROM loudness_cache WHERE key=?1",
                [key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        if value.is_some() {
            db.execute(
                "UPDATE loudness_cache SET accessed=?2 WHERE key=?1",
                params![key, now_millis()],
            )
            .map_err(|error| error.to_string())?;
        }
        Ok(value)
    }

    pub fn loudness_cache_upsert(&self, key: &str, value: &str, max_entries: i64) -> AppResult<()> {
        let mut db = self
            .write
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn(
                    "storage.loudness_cache_upsert.lock",
                    error,
                );
            })
            .map_err(|_| "响度缓存锁不可用")?;
        let tx = db.transaction().map_err(|error| error.to_string())?;
        let bytes = i64::try_from(value.len()).unwrap_or(0);
        tx.execute(
            "INSERT INTO loudness_cache(key,value,bytes,accessed) VALUES(?1,?2,?3,?4)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value,bytes=excluded.bytes,accessed=excluded.accessed",
            params![key, value, bytes, now_millis()],
        )
        .map_err(|error| error.to_string())?;
        let count: i64 = tx
            .query_row("SELECT COUNT(*) FROM loudness_cache", [], |row| row.get(0))
            .map_err(|error| error.to_string())?;
        if count > max_entries.max(0) {
            let excess = count - max_entries.max(0);
            tx.execute(
                "DELETE FROM loudness_cache WHERE key IN (
                     SELECT key FROM loudness_cache ORDER BY accessed ASC LIMIT ?1
                 )",
                [excess],
            )
            .map_err(|error| error.to_string())?;
        }
        tx.commit().map_err(|error| error.to_string())
    }

    pub fn loudness_cache_usage(&self) -> AppResult<(u64, u64)> {
        self.read("storage.loudness_cache_usage.lock", |db| {
            let (bytes, entries): (i64, i64) = db
                .query_row(
                    "SELECT COALESCE(SUM(bytes),0),COUNT(*) FROM loudness_cache",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(|error| error.to_string())?;
            Ok((
                u64::try_from(bytes.max(0)).unwrap_or(0),
                u64::try_from(entries.max(0)).unwrap_or(0),
            ))
        })
    }

    pub fn clear_loudness_cache(&self) -> AppResult<()> {
        let db = self
            .write
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn(
                    "storage.loudness_cache_clear.lock",
                    error,
                );
            })
            .map_err(|_| "响度缓存锁不可用")?;
        db.execute("DELETE FROM loudness_cache", [])
            .map_err(|error| error.to_string())?;
        db.execute_batch("PRAGMA incremental_vacuum(32)")
            .map_err(|error| error.to_string())?;
        Ok(())
    }
}

fn prune_lyrics(tx: &rusqlite::Transaction<'_>, table: &str, max_bytes: i64) -> AppResult<()> {
    loop {
        let (bytes, count): (i64, i64) = tx
            .query_row(
                &format!("SELECT COALESCE(SUM(bytes),0),COUNT(*) FROM {table}"),
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|e| e.to_string())?;
        if bytes <= max_bytes || count == 0 {
            return Ok(());
        }
        tx.execute(
            &format!(
                "DELETE FROM {table} WHERE key=(SELECT key FROM {table} ORDER BY accessed,key LIMIT 1)"
            ),
            [],
        )
        .map_err(|e| e.to_string())?;
    }
}
