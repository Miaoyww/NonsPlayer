use super::*;

impl Store {
    pub fn save_tracks(&self, tracks: &[Track]) -> AppResult<()> {
        self.write("storage.save_tracks.lock", |db| {
            let tx = db.transaction().map_err(|e| e.to_string())?;
            Self::save_tracks_in(&tx, tracks)?;
            tx.commit().map_err(|e| e.to_string())
        })
    }

    pub(crate) fn save_tracks_in(
        tx: &rusqlite::Transaction<'_>,
        tracks: &[Track],
    ) -> AppResult<()> {
        let options = crate::local_library::options_from_db(tx)?;
        {
            let mut insert = tx.prepare_cached("INSERT INTO tracks(key,source,title,artist,value) VALUES(?1,?2,?3,?4,?5)
                ON CONFLICT(key) DO UPDATE SET title=excluded.title,artist=excluded.artist,value=excluded.value").map_err(|e| e.to_string())?;
            for (index, track) in tracks.iter().enumerate() {
                let source = track.source_id();
                if matches!(track.source, crate::model::TrackSource::Online { .. }) {
                    nons_music_adapter_sdk::metadata::validate_online_queue_track(track)
                        .map_err(|reason| format!("online_track_validation index={index} source={source} rule={reason}"))?;
                }
                insert
                    .execute(params![
                        track.key,
                        source,
                        track.title,
                        track.artist,
                        serde_json::to_string(track).map_err(|e| e.to_string())?
                    ])
                    .map_err(|e| e.to_string())?;
                if source == "local" {
                    crate::local_library::index_track(tx, track, &options)?;
                }
            }
        }
        Ok(())
    }

    pub fn refresh_local_albums(&self) -> AppResult<()> {
        self.write("storage.refresh_local_albums.lock", |db| {
            let tx = db.transaction().map_err(|e| e.to_string())?;
            crate::local_library::refresh_albums(&tx)?;
            tx.commit().map_err(|e| e.to_string())
        })
    }

    pub fn mark_origin(&self, tracks: &[Track], origin: &str) -> AppResult<()> {
        self.write("storage.mark_origin.lock", |db| {
            let tx = db.transaction().map_err(|e| e.to_string())?;
            for track in tracks {
                tx.execute(
                    "INSERT OR IGNORE INTO local_origins(key,origin) VALUES(?1,?2)",
                    params![track.key, origin],
                )
                .map_err(|e| e.to_string())?;
            }
            tx.commit().map_err(|e| e.to_string())
        })
    }
    pub fn origin_count(&self, origin: &str) -> AppResult<i64> {
        self.read("storage.origin_count.lock", |db| {
            db.query_row(
                "SELECT COUNT(*) FROM local_origins o JOIN visible_local_tracks t ON t.key=o.key WHERE o.origin=?1",
                [origin],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())
        })
    }
    pub fn file_unchanged(&self, key: &str, modified: &str, bytes: u64) -> AppResult<bool> {
        self.read("storage.file_unchanged.lock", |db| {
            db.query_row(
                "SELECT COUNT(*) FROM local_file_stats WHERE key=?1 AND modified=?2 AND bytes=?3",
                params![key, modified, bytes as i64],
                |r| r.get::<_, i64>(0),
            )
            .map(|count| count > 0)
            .map_err(|e| e.to_string())
        })
    }
    pub fn save_file_stat(&self, key: &str, modified: &str, bytes: u64) -> AppResult<()> {
        self.write("storage.save_file_stat.lock", |db| {
            db.execute(
                "INSERT INTO local_file_stats(key,modified,bytes) VALUES(?1,?2,?3) ON CONFLICT(key) DO UPDATE SET modified=excluded.modified,bytes=excluded.bytes",
                params![key, modified, bytes as i64],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
    }
    pub fn reconcile_origin(
        &self,
        origin: &str,
        seen: &std::collections::HashSet<String>,
    ) -> AppResult<()> {
        self.write("storage.reconcile_origin.lock", |db| {
            let tx = db.transaction().map_err(|e| e.to_string())?;
            let keys = tx
                .prepare("SELECT key FROM local_origins WHERE origin=?1")
                .map_err(|e| e.to_string())?
                .query_map([origin], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            for key in keys {
                if !seen.contains(&key) {
                    tx.execute(
                        "DELETE FROM local_origins WHERE key=?1 AND origin=?2",
                        params![key, origin],
                    )
                    .map_err(|e| e.to_string())?;
                }
            }
            tx.execute("UPDATE local_playlist_tracks SET value=(SELECT value FROM tracks WHERE tracks.key=local_playlist_tracks.key) WHERE key IN (SELECT key FROM tracks WHERE source='local')", []).map_err(|e|e.to_string())?;
            let removed = tx.execute("DELETE FROM tracks WHERE source='local' AND key NOT IN (SELECT key FROM local_origins)", []).map_err(|e| e.to_string())?;
            tx.execute(
                "DELETE FROM local_members WHERE key NOT IN (SELECT key FROM tracks)",
                [],
            )
            .map_err(|e| e.to_string())?;
            tx.execute(
                "DELETE FROM local_cover_state WHERE key NOT IN (SELECT key FROM tracks)",
                [],
            )
            .map_err(|e| e.to_string())?;
            if removed > 0 {
                crate::local_library::refresh_albums(&tx)?;
            }
            tx.execute(
                "DELETE FROM local_file_stats WHERE key NOT IN (SELECT key FROM tracks)",
                [],
            )
            .map_err(|e| e.to_string())?;
            tx.commit().map_err(|e| e.to_string())
        })
    }

    pub fn track(&self, key: &str) -> AppResult<Track> {
        let value: String = self.read("storage.track.lock", |db| {
            db.query_row("SELECT value FROM tracks WHERE key=?1", [key], |row| {
                row.get(0)
            })
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.track.query", error);
            })
            .map_err(|_| "歌曲不存在，请刷新曲库".into())
        })?;
        serde_json::from_str(&value).map_err(|e| e.to_string())
    }

    pub fn link_download(
        &self,
        track_key: &str,
        path: &str,
        quality: Option<&str>,
    ) -> AppResult<()> {
        self.write("storage.link_download.lock", |db| {
            db.execute(
                "INSERT INTO download_local_tracks(track_key,path,quality,updated_at) VALUES(?1,?2,?3,?4)
                 ON CONFLICT(track_key) DO UPDATE SET path=excluded.path,quality=excluded.quality,updated_at=excluded.updated_at",
                params![track_key, path, quality, now_millis()],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
    }

    pub fn download_local(&self, track_key: &str) -> AppResult<Option<DownloadedLocal>> {
        self.read("storage.download_local.lock", |db| {
            db.query_row(
                "SELECT path,quality FROM download_local_tracks WHERE track_key=?1",
                [track_key],
                |row| {
                    Ok(DownloadedLocal {
                        path: row.get(0)?,
                        quality: row.get(1)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())
        })
    }

    pub fn delete_local_track(&self, key: &str) -> AppResult<Option<String>> {
        self.write("storage.delete_local_track.lock", |db| {
            let tx = db.transaction().map_err(|e| e.to_string())?;
            let value: Option<String> = tx
                .query_row(
                    "SELECT value FROM tracks WHERE key=?1 AND source='local'",
                    [key],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            let path = value
                .as_deref()
                .and_then(|json| {
                    serde_json::from_str::<Track>(json)
                        .inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "storage.delete_local_track.decode_track",
                                error,
                            );
                        })
                        .ok()
                })
                .and_then(|track| match track.source {
                    crate::model::TrackSource::Local { path, .. } => Some(path),
                    _ => None,
                });
            for table in [
                "local_members",
                "local_origins",
                "local_file_stats",
                "local_metadata",
                "local_cover_state",
                "local_playlist_tracks",
            ] {
                tx.execute(&format!("DELETE FROM {table} WHERE key=?1"), [key])
                    .map_err(|e| e.to_string())?;
            }
            tx.execute("DELETE FROM tracks WHERE key=?1 AND source='local'", [key])
                .map_err(|e| e.to_string())?;
            if let Some(ref p) = path {
                let normalized = p.trim_start_matches(r"\\?\").replace('\\', "/");
                tx.execute(
                    "DELETE FROM download_local_tracks WHERE replace(path, '\\', '/')=?1 OR path=?2",
                    params![normalized, p],
                )
                .map_err(|e| e.to_string())?;
            }
            tx.execute(
                "DELETE FROM local_entities WHERE kind IN ('artist','album') AND NOT EXISTS (
                    SELECT 1 FROM local_members m WHERE m.kind=local_entities.kind AND m.id=local_entities.id
                )",
                [],
            )
            .map_err(|e| e.to_string())?;
            crate::local::local_library::refresh_albums(&tx)?;
            tx.commit().map_err(|e| e.to_string())?;
            Ok(path)
        })
    }

    pub fn delete_local_tracks_by_path(&self, target_path: &str) -> AppResult<usize> {
        let normalized_target = target_path.trim_start_matches(r"\\?\").replace('\\', "/");
        let keys: Vec<String> = self.read("storage.delete_local_tracks_by_path.lock", |db| {
            let mut stmt = db
                .prepare("SELECT key, value FROM tracks WHERE source='local'")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(|e| e.to_string())?;
            let mut matched = Vec::new();
            for row in rows {
                let (key, value) = row.map_err(|e| e.to_string())?;
                match serde_json::from_str::<Track>(&value) {
                    Ok(track) => {
                        if let crate::model::TrackSource::Local {
                            path, cue: None, ..
                        } = track.source
                        {
                            let normalized = path.trim_start_matches(r"\\?\").replace('\\', "/");
                            if normalized == normalized_target || path == target_path {
                                matched.push(key);
                            }
                        }
                    }
                    Err(error) => {
                        crate::infrastructure::diagnostics::warn(
                            "storage.delete_local_tracks_by_path.decode_track",
                            &error,
                        );
                    }
                }
            }
            Ok(matched)
        })?;
        let mut deleted = 0;
        for key in keys {
            if self.delete_local_track(&key)?.is_some() {
                deleted += 1;
            }
        }
        self.write("storage.delete_local_tracks_by_path.cleanup", |db| {
            db.execute(
                "DELETE FROM download_local_tracks WHERE replace(path, '\\', '/')=?1 OR path=?2",
                params![normalized_target, target_path],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })?;
        Ok(deleted)
    }

    pub fn local_paths_by_netease_id(&self, netease_id: u64) -> AppResult<Vec<String>> {
        self.read("storage.local_match.lock", |db| {
            let mut statement = db
                .prepare_cached(
                    "SELECT json_extract(value, '$.source.path') FROM visible_local_tracks
                     WHERE source='local'
                       AND json_extract(value, '$.source.kind')='local'
                       AND json_extract(value, '$.source.neteaseId')=?1
                     ORDER BY key
                     LIMIT 8",
                )
                .map_err(|e| e.to_string())?;
            let rows = statement
                .query_map([netease_id as i64], |row| row.get::<_, Option<String>>(0))
                .map_err(|e| e.to_string())?;
            let mut paths = Vec::new();
            for row in rows {
                if let Some(path) = row.map_err(|e| e.to_string())? {
                    if !path.is_empty() {
                        paths.push(path);
                    }
                }
            }
            Ok(paths)
        })
    }

    pub fn local_paths_by_title_artist(&self, title: &str, artist: &str) -> AppResult<Vec<String>> {
        let title = title.trim();
        if title.is_empty() {
            return Ok(Vec::new());
        }
        let artist = artist.trim();
        self.read("storage.local_match_title.lock", |db| {
            let mut statement = db
                .prepare_cached(
                    "SELECT json_extract(value, '$.source.path') FROM visible_local_tracks
                     WHERE source='local'
                       AND json_extract(value, '$.source.kind')='local'
                       AND lower(trim(title))=lower(trim(?1))
                       AND lower(trim(artist))=lower(trim(?2))
                     ORDER BY key
                     LIMIT 8",
                )
                .map_err(|e| e.to_string())?;
            let rows = statement
                .query_map(params![title, artist], |row| {
                    row.get::<_, Option<String>>(0)
                })
                .map_err(|e| e.to_string())?;
            let mut paths = Vec::new();
            for row in rows {
                if let Some(path) = row.map_err(|e| e.to_string())? {
                    if !path.is_empty() {
                        paths.push(path);
                    }
                }
            }
            Ok(paths)
        })
    }

    pub fn local_tracks_for_dedupe(&self) -> AppResult<Vec<(String, Track, bool)>> {
        self.read("storage.local_dedupe.lock", |db| {
            let mut linked_paths = std::collections::HashSet::<String>::new();
            match db.prepare("SELECT path FROM download_local_tracks") {
                Ok(mut stmt) => match stmt.query_map([], |row| row.get::<_, String>(0)) {
                    Ok(rows) => {
                        for row in rows {
                            match row {
                                Ok(path) => {
                                    linked_paths.insert(
                                        path.trim_start_matches(r"\\?\").replace('\\', "/"),
                                    );
                                }
                                Err(error) => {
                                    crate::infrastructure::diagnostics::warn(
                                        "storage.local_dedupe.linked_path_row",
                                        &error,
                                    );
                                }
                            }
                        }
                    }
                    Err(error) => {
                        crate::infrastructure::diagnostics::warn(
                            "storage.local_dedupe.linked_paths_query",
                            &error,
                        );
                    }
                },
                Err(error) => {
                    crate::infrastructure::diagnostics::warn(
                        "storage.local_dedupe.linked_paths_prepare",
                        &error,
                    );
                }
            }
            let mut stmt = db
                .prepare(
                    "SELECT key, value FROM visible_local_tracks
                     WHERE source='local' AND json_extract(value, '$.source.kind')='local'
                     ORDER BY key",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(|e| e.to_string())?;
            let mut items = Vec::new();
            for row in rows {
                let (key, value) = row.map_err(|e| e.to_string())?;
                match serde_json::from_str::<Track>(&value) {
                    Ok(track) => {
                        if let crate::model::TrackSource::Local {
                            ref path,
                            cue: None,
                            ..
                        } = track.source
                        {
                            let norm = path.trim_start_matches(r"\\?\").replace('\\', "/");
                            let linked = linked_paths.contains(&norm);
                            items.push((key, track, linked));
                        }
                    }
                    Err(error) => {
                        crate::infrastructure::diagnostics::warn(
                            "storage.local_dedupe.decode_track",
                            &error,
                        );
                    }
                }
            }
            Ok(items)
        })
    }

    pub fn local_tracks(&self, search: &str, offset: u32) -> AppResult<Vec<Track>> {
        self.read("storage.local_tracks.lock", |db| {
            let mut statement = db.prepare_cached("SELECT value FROM visible_local_tracks WHERE source='local' AND (instr(lower(title),lower(?1))>0 OR instr(lower(artist),lower(?1))>0) ORDER BY title,key LIMIT 100 OFFSET ?2").map_err(|e| e.to_string())?;
            let rows = statement
                .query_map(params![search, offset], |row| row.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            rows.map(|row| {
                serde_json::from_str(&row.map_err(|e| e.to_string())?).map_err(|e| e.to_string())
            })
            .collect()
        })
    }

    pub fn local_information(
        &self,
        key: &str,
    ) -> AppResult<crate::local_library::LocalInformation> {
        let value: String = self.read("storage.local_metadata.read", |db| {
            db.query_row(
                "SELECT value FROM local_metadata WHERE key=?1",
                [key],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())
        })?;
        serde_json::from_str(&value).map_err(|e| e.to_string())
    }

    pub fn has_local_information(&self, key: &str) -> AppResult<bool> {
        self.read("storage.local_metadata.exists", |db| {
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM local_metadata WHERE key=?1)",
                [key],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())
        })
    }

    pub fn save_local_information(
        &self,
        key: &str,
        value: &crate::local_library::LocalInformation,
    ) -> AppResult<()> {
        let encoded = serde_json::to_string(value).map_err(|e| e.to_string())?;
        self.write("storage.local_metadata.save", |db| {
            db.execute(
                "INSERT INTO local_metadata(key,value) VALUES(?1,?2)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![key, encoded],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
    }

    pub(crate) fn local_preferences(&self) -> AppResult<crate::local_library::LocalPreferences> {
        self.read("storage.local_preferences.read", |db| {
            crate::local_library::options_from_db(db)
        })
    }

    pub fn configure_local_preferences(
        &self,
        options: &crate::local_library::LocalPreferences,
    ) -> AppResult<()> {
        let encoded = serde_json::to_string(options).map_err(|e| e.to_string())?;
        self.write("storage.local_preferences.configure", |db| {
            let tx = db.transaction().map_err(|e| e.to_string())?;
            let previous = crate::local_library::options_from_db(&tx)?;
            tx.execute(
                "INSERT INTO settings(key,value) VALUES('localPreferences',?1)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [encoded],
            )
            .map_err(|e| e.to_string())?;
            if previous.artist_separators != options.artist_separators {
                crate::local_library::rebuild_local_index(&tx)?;
            }
            tx.commit().map_err(|e| e.to_string())
        })
    }

    pub(crate) fn local_cover_state_raw(&self, key: &str) -> AppResult<Option<(String, String)>> {
        self.read("storage.local_cover_state.read", |db| {
            db.query_row(
                "SELECT signature,embedded FROM local_cover_state WHERE key=?1",
                [key],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())
        })
    }

    pub(crate) fn save_local_cover_state_raw(
        &self,
        key: &str,
        signature: &str,
        embedded_json: &str,
    ) -> AppResult<()> {
        self.write("storage.local_cover_state.save", |db| {
            db.execute(
                "INSERT INTO local_cover_state(key,signature,embedded) VALUES(?1,?2,?3)
                 ON CONFLICT(key) DO UPDATE SET signature=excluded.signature,embedded=excluded.embedded",
                params![key, signature, embedded_json],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
    }

    pub(crate) fn local_track_count(&self) -> AppResult<i64> {
        self.read("storage.local_tracks.count", |db| {
            db.query_row(
                "SELECT COUNT(*) FROM tracks WHERE source='local'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .map_err(|e| e.to_string())
        })
    }

    pub(crate) fn local_tracks_page_after(
        &self,
        after: &str,
        limit: usize,
    ) -> AppResult<Vec<(String, String)>> {
        self.read("storage.local_tracks.page_after", |db| {
            let mut statement = db
                .prepare("SELECT key,value FROM tracks WHERE source='local' AND key>?1 ORDER BY key LIMIT ?2")
                .map_err(|e| e.to_string())?;
            let rows = statement
                .query_map(params![after, limit as i64], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())
        })
    }

    pub(crate) fn update_local_track_cover_and_state(
        &self,
        key: &str,
        cover_json: &str,
        signature: &str,
        embedded_json: &str,
    ) -> AppResult<()> {
        self.write("storage.local_tracks.update_cover", |db| {
            let tx = db.transaction().map_err(|e| e.to_string())?;
            // Only replace cover fields on the current row, preserving concurrent lyric bindings.
            let changed = tx
                .execute(
                    "UPDATE tracks SET value=json_set(value,'$.cover',json(?2)) WHERE key=?1 AND source='local'",
                    params![key, cover_json],
                )
                .map_err(|e| e.to_string())?;
            if changed > 0 {
                tx.execute(
                    "INSERT INTO local_cover_state(key,signature,embedded) VALUES(?1,?2,?3)
                     ON CONFLICT(key) DO UPDATE SET signature=excluded.signature,embedded=excluded.embedded",
                    params![key, signature, embedded_json],
                )
                .map_err(|e| e.to_string())?;
            }
            tx.commit().map_err(|e| e.to_string())
        })
    }

    pub(crate) fn local_tracks_referencing_cover(&self, url: &str) -> AppResult<Vec<Track>> {
        self.read("storage.local_tracks.referencing_cover", |db| {
            let values = db
                .prepare("SELECT DISTINCT t.value FROM tracks t WHERE t.source='local' AND (json_extract(t.value,'$.cover.original')=?1 OR EXISTS(SELECT 1 FROM local_cover_state s,json_each(s.embedded) e WHERE s.key=t.key AND e.value=?1) OR EXISTS(SELECT 1 FROM local_members m JOIN local_entities a ON a.kind=m.kind AND a.id=m.id WHERE m.key=t.key AND a.kind='album' AND a.cover=?1))")
                .map_err(|e| e.to_string())?
                .query_map([url], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            values
                .into_iter()
                .map(|v| serde_json::from_str::<Track>(&v).map_err(|e| e.to_string()))
                .collect::<AppResult<Vec<_>>>()
        })
    }
}
