use crate::model::AppResult;
use rusqlite::{params, Connection};

pub const CURRENT_SCHEMA_VERSION: u32 = 5;

pub(super) fn run(connection: &mut Connection) -> AppResult<()> {
    connection
        .busy_timeout(std::time::Duration::from_secs(2))
        .map_err(|e| e.to_string())?;
    connection
        .execute_batch(
            "PRAGMA auto_vacuum=INCREMENTAL;
             PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA temp_store=MEMORY;
             CREATE TEMP TABLE IF NOT EXISTS runtime_lyrics (
                 key TEXT PRIMARY KEY,
                 value TEXT,
                 expires INTEGER NOT NULL,
                 accessed INTEGER NOT NULL,
                 bytes INTEGER NOT NULL
             );",
        )
        .map_err(|e| e.to_string())?;

    let version: u32 = connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    if version > CURRENT_SCHEMA_VERSION {
        return Err(format!(
            "数据库版本 ({version}) 高于当前程序支持的版本 ({CURRENT_SCHEMA_VERSION})"
        ));
    }

    if version < 1 {
        migrate_to_v1(connection)?;
    }
    if version < 2 {
        migrate_to_v2(connection)?;
    }
    if version < 3 {
        migrate_to_v3(connection)?;
    }
    if version < 4 {
        migrate_to_v4(connection)?;
    }
    if version < 5 {
        migrate_to_v5(connection)?;
    }

    crate::local_library::initialize_index(connection)?;
    crate::aggregate::initialize(connection).map_err(|e| e.to_string())?;
    crate::music::collections::store::initialize(connection).map_err(|e| e.to_string())?;

    Ok(())
}

fn ensure_v1_schema(tx: &rusqlite::Transaction<'_>) -> AppResult<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS tracks (key TEXT PRIMARY KEY, source TEXT NOT NULL, title TEXT NOT NULL, artist TEXT NOT NULL, value TEXT NOT NULL);
         CREATE INDEX IF NOT EXISTS tracks_source ON tracks(source);
         CREATE TABLE IF NOT EXISTS local_origins (key TEXT NOT NULL, origin TEXT NOT NULL, PRIMARY KEY(key,origin));
         CREATE TABLE IF NOT EXISTS local_file_stats (key TEXT PRIMARY KEY, modified TEXT NOT NULL, bytes INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS lyric_cache (key TEXT PRIMARY KEY, value TEXT, expires INTEGER NOT NULL, accessed INTEGER NOT NULL, bytes INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS playback_history (
             instance_id TEXT PRIMARY KEY,
             track_key TEXT NOT NULL,
             source TEXT NOT NULL,
             title TEXT NOT NULL,
             artist TEXT NOT NULL,
             album TEXT NOT NULL,
             started_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS playback_totals (id INTEGER PRIMARY KEY CHECK(id=1), play_count INTEGER NOT NULL);
         INSERT OR IGNORE INTO playback_totals(id, play_count) VALUES(1, 0);
         CREATE TABLE IF NOT EXISTS listening_days (day TEXT PRIMARY KEY, seconds INTEGER NOT NULL DEFAULT 0);
         CREATE TABLE IF NOT EXISTS local_metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS local_entities (kind TEXT NOT NULL, id TEXT NOT NULL, name TEXT NOT NULL, cover TEXT NOT NULL, subtitle TEXT NOT NULL, PRIMARY KEY(kind,id));
         CREATE TABLE IF NOT EXISTS local_members (key TEXT NOT NULL, kind TEXT NOT NULL, id TEXT NOT NULL, PRIMARY KEY(key,kind,id));
         CREATE INDEX IF NOT EXISTS local_members_entity ON local_members(kind,id);
         CREATE TABLE IF NOT EXISTS local_artist_avatars (
             artist_id TEXT PRIMARY KEY,
             status TEXT NOT NULL,
             source TEXT,
             platform_id TEXT,
             platform_name TEXT,
             cover_variants TEXT,
             cover_size TEXT,
             avatar_path TEXT,
             width INTEGER,
             height INTEGER,
             error TEXT,
             updated_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS local_playlists (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, playlist_type TEXT NOT NULL DEFAULT 'aggregate');
         CREATE TABLE IF NOT EXISTS local_playlist_tracks (playlist_id INTEGER NOT NULL, key TEXT NOT NULL, position INTEGER NOT NULL, manual INTEGER NOT NULL DEFAULT 1, remote INTEGER NOT NULL DEFAULT 0, excluded INTEGER NOT NULL DEFAULT 0, value TEXT NOT NULL, PRIMARY KEY(playlist_id,key));
         CREATE TABLE IF NOT EXISTS account_sync_state (
             id INTEGER PRIMARY KEY CHECK(id=1),
             playlists_modified_at INTEGER NOT NULL DEFAULT 0,
             listening_modified_at INTEGER NOT NULL DEFAULT 0,
             synced_playlists_at INTEGER NOT NULL DEFAULT 0,
             synced_listening_at INTEGER NOT NULL DEFAULT 0
         );
         INSERT OR IGNORE INTO account_sync_state(id) VALUES(1);
         CREATE TABLE IF NOT EXISTS local_mv_links (track_key TEXT PRIMARY KEY, path TEXT NOT NULL, offset_ms INTEGER NOT NULL DEFAULT 0, updated_at INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS mv_links (track_key TEXT PRIMARY KEY, source TEXT NOT NULL, mv_id TEXT NOT NULL, title TEXT NOT NULL, offset_ms INTEGER NOT NULL DEFAULT 0, updated_at INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS saved_mvs (source TEXT NOT NULL, mv_id TEXT NOT NULL, path TEXT NOT NULL, bytes INTEGER NOT NULL, updated_at INTEGER NOT NULL, PRIMARY KEY(source,mv_id));
         CREATE TABLE IF NOT EXISTS download_local_tracks (track_key TEXT PRIMARY KEY, path TEXT NOT NULL, quality TEXT, updated_at INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS song_cache (key TEXT PRIMARY KEY, path TEXT NOT NULL, bytes INTEGER NOT NULL, accessed INTEGER NOT NULL);
         CREATE INDEX IF NOT EXISTS song_cache_accessed ON song_cache(accessed);
         CREATE TABLE IF NOT EXISTS cover_handles (
             token TEXT PRIMARY KEY,
             lookup_key TEXT NOT NULL UNIQUE,
             source TEXT NOT NULL,
             account TEXT,
             session_generation INTEGER NOT NULL,
             reference TEXT NOT NULL,
             accessed INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS cover_handles_accessed ON cover_handles(accessed);
         CREATE INDEX IF NOT EXISTS local_audio_path ON tracks(json_extract(value,'$.source.path')) WHERE source='local';
         CREATE VIEW IF NOT EXISTS visible_local_tracks AS
             SELECT t.* FROM tracks t WHERE t.source='local' AND (
                 json_extract(t.value,'$.source.cue') IS NOT NULL OR NOT EXISTS (
                     SELECT 1 FROM tracks c WHERE c.source='local'
                     AND json_extract(c.value,'$.source.path')=json_extract(t.value,'$.source.path')
                     AND json_extract(c.value,'$.source.cue') IS NOT NULL));
         CREATE TABLE IF NOT EXISTS local_cover_state (key TEXT PRIMARY KEY, signature TEXT NOT NULL, embedded TEXT NOT NULL);",
    )
    .map_err(|e| e.to_string())?;

    if !has_column(tx, "local_playlists", "playlist_type").map_err(|e| e.to_string())? {
        tx.execute(
            "ALTER TABLE local_playlists ADD COLUMN playlist_type TEXT NOT NULL DEFAULT 'aggregate'",
            [],
        )
        .map_err(|e| e.to_string())?;
    }
    if !has_column(tx, "local_playlists", "sync_id").map_err(|e| e.to_string())? {
        tx.execute("ALTER TABLE local_playlists ADD COLUMN sync_id TEXT", [])
            .map_err(|e| e.to_string())?;
    }
    {
        let missing = tx
            .prepare("SELECT id FROM local_playlists WHERE sync_id IS NULL OR sync_id=''")
            .map_err(|e| e.to_string())?
            .query_map([], |row| row.get::<_, i64>(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        for id in missing {
            tx.execute(
                "UPDATE local_playlists SET sync_id=?1 WHERE id=?2",
                params![uuid::Uuid::new_v4().to_string(), id],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    tx.execute_batch(
        "CREATE UNIQUE INDEX IF NOT EXISTS local_playlists_sync_id ON local_playlists(sync_id);
         CREATE TRIGGER IF NOT EXISTS account_sync_playlists_insert AFTER INSERT ON local_playlists
         WHEN NEW.playlist_type='aggregate'
         BEGIN UPDATE account_sync_state SET playlists_modified_at=MAX(playlists_modified_at,CAST((julianday('now')-2440587.5)*86400000 AS INTEGER)) WHERE id=1; END;
         CREATE TRIGGER IF NOT EXISTS account_sync_playlists_update AFTER UPDATE ON local_playlists
         WHEN NEW.playlist_type='aggregate' OR OLD.playlist_type='aggregate'
         BEGIN UPDATE account_sync_state SET playlists_modified_at=MAX(playlists_modified_at,CAST((julianday('now')-2440587.5)*86400000 AS INTEGER)) WHERE id=1; END;
         CREATE TRIGGER IF NOT EXISTS account_sync_playlists_delete AFTER DELETE ON local_playlists
         WHEN OLD.playlist_type='aggregate'
         BEGIN UPDATE account_sync_state SET playlists_modified_at=MAX(playlists_modified_at,CAST((julianday('now')-2440587.5)*86400000 AS INTEGER)) WHERE id=1; END;
         CREATE TRIGGER IF NOT EXISTS account_sync_playlist_tracks_insert AFTER INSERT ON local_playlist_tracks
         WHEN EXISTS(SELECT 1 FROM local_playlists WHERE id=NEW.playlist_id AND playlist_type='aggregate')
         BEGIN UPDATE account_sync_state SET playlists_modified_at=MAX(playlists_modified_at,CAST((julianday('now')-2440587.5)*86400000 AS INTEGER)) WHERE id=1; END;
         CREATE TRIGGER IF NOT EXISTS account_sync_playlist_tracks_update AFTER UPDATE ON local_playlist_tracks
         WHEN EXISTS(SELECT 1 FROM local_playlists WHERE id=NEW.playlist_id AND playlist_type='aggregate')
         BEGIN UPDATE account_sync_state SET playlists_modified_at=MAX(playlists_modified_at,CAST((julianday('now')-2440587.5)*86400000 AS INTEGER)) WHERE id=1; END;
         CREATE TRIGGER IF NOT EXISTS account_sync_playlist_tracks_delete AFTER DELETE ON local_playlist_tracks
         WHEN EXISTS(SELECT 1 FROM local_playlists WHERE id=OLD.playlist_id AND playlist_type='aggregate')
         BEGIN UPDATE account_sync_state SET playlists_modified_at=MAX(playlists_modified_at,CAST((julianday('now')-2440587.5)*86400000 AS INTEGER)) WHERE id=1; END;
         CREATE TRIGGER IF NOT EXISTS account_sync_playback_insert AFTER INSERT ON playback_history
         BEGIN UPDATE account_sync_state SET listening_modified_at=MAX(listening_modified_at,CAST((julianday('now')-2440587.5)*86400000 AS INTEGER)) WHERE id=1; END;
         CREATE TRIGGER IF NOT EXISTS account_sync_listening_insert AFTER INSERT ON listening_days
         BEGIN UPDATE account_sync_state SET listening_modified_at=MAX(listening_modified_at,CAST((julianday('now')-2440587.5)*86400000 AS INTEGER)) WHERE id=1; END;
         CREATE TRIGGER IF NOT EXISTS account_sync_listening_update AFTER UPDATE ON listening_days
         BEGIN UPDATE account_sync_state SET listening_modified_at=MAX(listening_modified_at,CAST((julianday('now')-2440587.5)*86400000 AS INTEGER)) WHERE id=1; END;
         UPDATE account_sync_state SET
           playlists_modified_at=CASE WHEN playlists_modified_at=0 AND EXISTS(SELECT 1 FROM local_playlists WHERE playlist_type='aggregate') THEN CAST((julianday('now')-2440587.5)*86400000 AS INTEGER) ELSE playlists_modified_at END,
           listening_modified_at=CASE WHEN listening_modified_at=0 AND (EXISTS(SELECT 1 FROM playback_history) OR EXISTS(SELECT 1 FROM listening_days WHERE seconds>0)) THEN CAST((julianday('now')-2440587.5)*86400000 AS INTEGER) ELSE listening_modified_at END
         WHERE id=1;",
    )
    .map_err(|e| e.to_string())?;

    if !has_column(tx, "local_mv_links", "offset_ms").map_err(|e| e.to_string())? {
        tx.execute(
            "ALTER TABLE local_mv_links ADD COLUMN offset_ms INTEGER NOT NULL DEFAULT 0",
            [],
        )
        .map_err(|e| e.to_string())?;
    }

    let legacy_playlist_members =
        !has_column(tx, "local_playlist_tracks", "value").map_err(|e| e.to_string())?;
    for (column, declaration) in [
        ("manual", "INTEGER NOT NULL DEFAULT 1"),
        ("remote", "INTEGER NOT NULL DEFAULT 0"),
        ("excluded", "INTEGER NOT NULL DEFAULT 0"),
        ("value", "TEXT NOT NULL DEFAULT ''"),
    ] {
        if !has_column(tx, "local_playlist_tracks", column).map_err(|e| e.to_string())? {
            tx.execute(
                &format!("ALTER TABLE local_playlist_tracks ADD COLUMN {column} {declaration}"),
                [],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    if legacy_playlist_members {
        tx.execute_batch(
            "UPDATE local_playlist_tracks SET value=COALESCE((SELECT value FROM tracks WHERE tracks.key=local_playlist_tracks.key), '') WHERE value='';
             DELETE FROM local_playlist_tracks WHERE value='';",
        )
        .map_err(|e| e.to_string())?;
    }

    let recorded_days: i64 = tx
        .query_row("SELECT COUNT(*) FROM listening_days", [], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    if recorded_days == 0 {
        tx.execute_batch(
            "INSERT OR IGNORE INTO listening_days(day, seconds)
             SELECT date(started_at,'unixepoch','localtime'), 0 FROM playback_history GROUP BY 1",
        )
        .map_err(|e| e.to_string())?;
    }

    Ok(())
}

fn migrate_to_v1(connection: &mut Connection) -> AppResult<()> {
    let tx = connection.transaction().map_err(|e| e.to_string())?;
    ensure_v1_schema(&tx)?;
    tx.pragma_update(None, "user_version", 1u32)
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

fn ensure_favorites_and_track_mv_links(tx: &rusqlite::Transaction<'_>) -> AppResult<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS favorite_tracks (
             source TEXT NOT NULL,
             track_id TEXT NOT NULL,
             added_at INTEGER NOT NULL,
             PRIMARY KEY(source, track_id)
         );
         CREATE INDEX IF NOT EXISTS favorite_tracks_source_added
             ON favorite_tracks(source, added_at DESC);
         CREATE TABLE IF NOT EXISTS favorite_sync_state (
             source TEXT PRIMARY KEY,
             synced_at INTEGER NOT NULL,
             complete INTEGER NOT NULL DEFAULT 0
         );
         CREATE TABLE IF NOT EXISTS track_mv_links (
             track_key TEXT PRIMARY KEY,
             kind TEXT NOT NULL CHECK(kind IN ('adapter', 'local')),
             source TEXT,
             mv_id TEXT,
             local_path TEXT,
             title TEXT NOT NULL DEFAULT '',
             offset_ms INTEGER NOT NULL DEFAULT 0,
             updated_at INTEGER NOT NULL
         );",
    )
    .map_err(|e| e.to_string())?;

    if has_table(tx, "mv_links").map_err(|e| e.to_string())? {
        tx.execute_batch(
            "INSERT OR IGNORE INTO track_mv_links(track_key, kind, source, mv_id, local_path, title, offset_ms, updated_at)
             SELECT track_key, 'adapter', source, mv_id, NULL, title, offset_ms, updated_at FROM mv_links;
             DROP TABLE mv_links;",
        )
        .map_err(|e| e.to_string())?;
    }

    if has_table(tx, "local_mv_links").map_err(|e| e.to_string())? {
        tx.execute_batch(
            "INSERT OR IGNORE INTO track_mv_links(track_key, kind, source, mv_id, local_path, title, offset_ms, updated_at)
             SELECT track_key, 'local', NULL, NULL, path, '', offset_ms, updated_at FROM local_mv_links;
             DROP TABLE local_mv_links;",
        )
        .map_err(|e| e.to_string())?;
    }

    Ok(())
}

fn migrate_to_v2(connection: &mut Connection) -> AppResult<()> {
    let tx = connection.transaction().map_err(|e| e.to_string())?;
    ensure_favorites_and_track_mv_links(&tx)?;
    tx.pragma_update(None, "user_version", 2u32)
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

fn migrate_to_v3(connection: &mut Connection) -> AppResult<()> {
    let tx = connection.transaction().map_err(|e| e.to_string())?;
    // Earlier releases already stamped `user_version = 2` before favorites and unified MV tables
    // existed, so v3 ensures base tables, favorites, and MV link migrations run idempotently.
    ensure_v1_schema(&tx)?;
    ensure_favorites_and_track_mv_links(&tx)?;
    tx.pragma_update(None, "user_version", 3u32)
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

fn ensure_waveform_cache(tx: &rusqlite::Transaction<'_>) -> AppResult<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS waveform_cache (
             key TEXT PRIMARY KEY,
             peaks BLOB NOT NULL,
             bytes INTEGER NOT NULL,
             accessed INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS waveform_cache_accessed
             ON waveform_cache(accessed);",
    )
    .map_err(|e| e.to_string())
}

fn migrate_to_v4(connection: &mut Connection) -> AppResult<()> {
    let tx = connection.transaction().map_err(|e| e.to_string())?;
    ensure_waveform_cache(&tx)?;
    tx.pragma_update(None, "user_version", 4u32)
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

fn ensure_loudness_cache(tx: &rusqlite::Transaction<'_>) -> AppResult<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS loudness_cache (
             key TEXT PRIMARY KEY,
             value TEXT NOT NULL,
             bytes INTEGER NOT NULL,
             accessed INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS loudness_cache_accessed
             ON loudness_cache(accessed);",
    )
    .map_err(|e| e.to_string())
}

fn migrate_to_v5(connection: &mut Connection) -> AppResult<()> {
    let tx = connection.transaction().map_err(|e| e.to_string())?;
    ensure_loudness_cache(&tx)?;
    tx.pragma_update(None, "user_version", 5u32)
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

fn has_table(connection: &Connection, table: &str) -> rusqlite::Result<bool> {
    connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [table],
        |row| row.get(0),
    )
}

fn has_column(connection: &Connection, table: &str, column: &str) -> rusqlite::Result<bool> {
    let mut statement = connection.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        if row.get::<_, String>(1)? == column {
            return Ok(true);
        }
    }
    Ok(false)
}
