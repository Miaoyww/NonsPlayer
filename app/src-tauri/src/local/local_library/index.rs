use super::*;

const LOCAL_INDEX_VERSION: &str = "2";

pub fn initialize_index(db: &Connection) -> AppResult<()> {
    let version: Option<String> = db
        .query_row(
            "SELECT value FROM settings WHERE key='localIndexVersion'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if version.as_deref() == Some(LOCAL_INDEX_VERSION) {
        return Ok(());
    }
    let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "DELETE FROM local_entities WHERE kind IN ('artist','album')",
        [],
    )
    .map_err(|e| e.to_string())?;
    rebuild_index(&tx)?;
    tx.execute("INSERT INTO settings(key,value) VALUES('localIndexVersion',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [LOCAL_INDEX_VERSION]).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

pub(super) fn rebuild_index(tx: &Connection) -> AppResult<()> {
    let options = options_from_db(tx)?;
    let mut invalid_keys = Vec::new();
    tx.execute(
        "DELETE FROM local_members WHERE kind IN ('artist','album')",
        [],
    )
    .map_err(|e| e.to_string())?;
    {
        let mut stmt = tx
            .prepare("SELECT key,value FROM tracks WHERE source='local' ORDER BY rowid")
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let key = row.get::<_, String>(0).map_err(|e| e.to_string())?;
            let value = row.get::<_, String>(1).map_err(|e| e.to_string())?;
            match serde_json::from_str::<Track>(&value)
                .with_context(|| format!("本地曲目索引解码失败 key={key}"))
            {
                Ok(track) => index_track(tx, &track, &options)?,
                Err(error) => {
                    crate::infrastructure::diagnostics::report_error(
                        "local.index.drop_invalid_track",
                        &error,
                    );
                    invalid_keys.push(key);
                }
            }
        }
    }
    for key in invalid_keys {
        discard_invalid_local_track(tx, &key)?;
    }
    refresh_albums(tx)
}

fn discard_invalid_local_track(tx: &Connection, key: &str) -> AppResult<()> {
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
    Ok(())
}

pub fn index_track(db: &Connection, track: &Track, options: &LocalPreferences) -> AppResult<()> {
    db.execute(
        "DELETE FROM local_members WHERE key=?1 AND kind IN ('artist','album')",
        [&track.key],
    )
    .map_err(|e| e.to_string())?;
    for name in split_artists(&track.artist, &options.artist_separators) {
        // The first known cover remains the artist's avatar across scans and restarts.
        db.execute("INSERT OR IGNORE INTO local_entities(kind,id,name,cover,subtitle) VALUES('artist',?1,?1,?2,'')", params![name,track.cover.to_string()]).map_err(|e| e.to_string())?;
        db.execute(
            "INSERT INTO local_members(key,kind,id) VALUES(?1,'artist',?2)",
            params![track.key, name],
        )
        .map_err(|e| e.to_string())?;
    }
    db.execute(
        "INSERT INTO local_members(key,kind,id) VALUES(?1,'album',?2)",
        params![track.key, track.album],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn normalized_path(track: &Track) -> String {
    match &track.source {
        TrackSource::Local { path, .. } => path.trim_start_matches(r"\\?\").replace('\\', "/"),
        _ => track.key.clone(),
    }
}

pub fn refresh_albums(db: &Connection) -> AppResult<()> {
    let options = options_from_db(db)?;
    let mut albums = std::collections::BTreeMap::<String, Vec<(Track, LocalInformation)>>::new();
    {
        let mut stmt = db.prepare("SELECT t.value,m.value FROM visible_local_tracks t LEFT JOIN local_metadata m ON m.key=t.key WHERE t.source='local'").map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let track: Track =
                serde_json::from_str(&row.get::<_, String>(0).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?;
            let metadata = row
                .get::<_, Option<String>>(1)
                .map_err(|e| e.to_string())?
                .and_then(|value| {
                    serde_json::from_str::<LocalInformation>(&value)
                        .inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn_error(
                                "local.index.decode_metadata",
                                error,
                            )
                        })
                        .ok()
                })
                .unwrap_or_default();
            albums
                .entry(track.album.clone())
                .or_default()
                .push((track, metadata));
        }
    }
    db.execute("DELETE FROM local_entities WHERE kind='album'", [])
        .map_err(|e| e.to_string())?;
    for (id, mut members) in albums {
        members.sort_by_cached_key(|(track, metadata)| {
            (
                metadata.disc_number.unwrap_or(0),
                metadata.track_number.unwrap_or(0),
                normalized_path(track),
                track.key.clone(),
            )
        });
        let has_album_artists = members.iter().any(|(_, metadata)| {
            metadata
                .album_artist
                .as_ref()
                .is_some_and(|name| !name.trim().is_empty())
        });
        let mut artists = Vec::new();
        for (track, metadata) in &members {
            let value = if has_album_artists {
                let Some(value) = metadata
                    .album_artist
                    .as_deref()
                    .filter(|name| !name.trim().is_empty())
                else {
                    continue;
                };
                value
            } else {
                &track.artist
            };
            for artist in split_artists(value, &options.artist_separators) {
                if !artists.contains(&artist) {
                    artists.push(artist);
                }
            }
        }
        let tracks = members
            .into_iter()
            .map(|(track, _)| track)
            .collect::<Vec<_>>();
        let cover = super::super::cover_art::album_cover(db, &tracks)?.unwrap_or_default();
        db.execute(
            "INSERT INTO local_entities(kind,id,name,cover,subtitle) VALUES('album',?1,?1,?2,?3)",
            params![id, cover, artists.join(" / ")],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}
