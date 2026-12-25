use crate::model::{AppResult, ListeningStatistics, Lyrics, PlayerSnapshot, Track};
use rusqlite::{params, Connection, OptionalExtension};
use std::{
    path::Path,
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub use crate::model::MAX_LYRIC_BYTES;

pub struct Store(pub(crate) Mutex<Connection>);

pub struct CachedLyrics {
    pub value: Option<Lyrics>,
    pub fresh: bool,
}

pub struct DownloadedLocal {
    pub path: String,
    pub quality: Option<String>,
}

pub struct LocalMvLink {
    pub path: String,
    pub offset_ms: i64,
}

pub struct MvLink {
    pub source: String,
    pub mv_id: String,
    pub title: String,
    pub offset_ms: i64,
}

pub struct CoverHandleRecord {
    pub lookup_key: String,
    pub source: String,
    pub account: Option<String>,
    pub session_generation: i64,
    pub reference: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LyricCacheScope {
    Persistent,
    Session,
}

impl LyricCacheScope {
    fn table(self) -> &'static str {
        match self {
            Self::Persistent => "lyric_cache",
            Self::Session => "runtime_lyrics",
        }
    }
}

pub fn now_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub(crate) fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

mod accounts;
mod cache;
mod history;
mod library;
mod media;
#[cfg(test)]
mod tests;

impl Store {
    pub fn open(path: &Path) -> AppResult<Self> {
        let connection = Connection::open(path).map_err(|e| e.to_string())?;
        Self::initialize(connection)
    }

    fn initialize(connection: Connection) -> AppResult<Self> {
        connection
            .busy_timeout(Duration::from_secs(2))
            .map_err(|e| e.to_string())?;
        connection.execute_batch("PRAGMA auto_vacuum=INCREMENTAL;
            PRAGMA journal_mode=WAL;
            PRAGMA synchronous=NORMAL;
            CREATE TABLE IF NOT EXISTS tracks (key TEXT PRIMARY KEY, source TEXT NOT NULL, title TEXT NOT NULL, artist TEXT NOT NULL, value TEXT NOT NULL);
            CREATE INDEX IF NOT EXISTS tracks_source ON tracks(source);
            CREATE TABLE IF NOT EXISTS local_origins (key TEXT NOT NULL, origin TEXT NOT NULL, PRIMARY KEY(key,origin));
            CREATE TABLE IF NOT EXISTS local_file_stats (key TEXT PRIMARY KEY, modified TEXT NOT NULL, bytes INTEGER NOT NULL);
            PRAGMA temp_store=MEMORY;
            CREATE TEMP TABLE runtime_lyrics (key TEXT PRIMARY KEY, value TEXT, expires INTEGER NOT NULL, accessed INTEGER NOT NULL, bytes INTEGER NOT NULL);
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
            ").map_err(|e| e.to_string())?;
        connection.execute_batch("CREATE TABLE IF NOT EXISTS local_cover_state (key TEXT PRIMARY KEY, signature TEXT NOT NULL, embedded TEXT NOT NULL)").map_err(|e| e.to_string())?;
        if !has_column(&connection, "local_playlists", "playlist_type")
            .map_err(|e| e.to_string())?
        {
            connection
                .execute(
                    "ALTER TABLE local_playlists ADD COLUMN playlist_type TEXT NOT NULL DEFAULT 'aggregate'",
                    [],
                )
                .map_err(|e| e.to_string())?;
        }
        if !has_column(&connection, "local_playlists", "sync_id").map_err(|e| e.to_string())? {
            connection
                .execute("ALTER TABLE local_playlists ADD COLUMN sync_id TEXT", [])
                .map_err(|e| e.to_string())?;
        }
        {
            let missing = connection
                .prepare("SELECT id FROM local_playlists WHERE sync_id IS NULL OR sync_id=''")
                .map_err(|e| e.to_string())?
                .query_map([], |row| row.get::<_, i64>(0))
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            for id in missing {
                connection
                    .execute(
                        "UPDATE local_playlists SET sync_id=?1 WHERE id=?2",
                        params![uuid::Uuid::new_v4().to_string(), id],
                    )
                    .map_err(|e| e.to_string())?;
            }
        }
        connection
            .execute_batch(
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
        if !has_column(&connection, "local_mv_links", "offset_ms").map_err(|e| e.to_string())? {
            connection
                .execute(
                    "ALTER TABLE local_mv_links ADD COLUMN offset_ms INTEGER NOT NULL DEFAULT 0",
                    [],
                )
                .map_err(|e| e.to_string())?;
        }
        let legacy_playlist_members = !has_column(&connection, "local_playlist_tracks", "value")
            .map_err(|e| e.to_string())?;
        for (column, declaration) in [
            ("manual", "INTEGER NOT NULL DEFAULT 1"),
            ("remote", "INTEGER NOT NULL DEFAULT 0"),
            ("excluded", "INTEGER NOT NULL DEFAULT 0"),
            ("value", "TEXT NOT NULL DEFAULT ''"),
        ] {
            if !has_column(&connection, "local_playlist_tracks", column)
                .map_err(|e| e.to_string())?
            {
                connection
                    .execute(
                        &format!(
                            "ALTER TABLE local_playlist_tracks ADD COLUMN {column} {declaration}"
                        ),
                        [],
                    )
                    .map_err(|e| e.to_string())?;
            }
        }
        if legacy_playlist_members {
            // Rows written before playlist snapshots existed cannot be read back once their
            // track leaves the library, so the unusable ones are dropped instead of kept empty.
            connection
                .execute_batch(
                    "UPDATE local_playlist_tracks SET value=COALESCE((SELECT value FROM tracks WHERE tracks.key=local_playlist_tracks.key), '') WHERE value='';
                     DELETE FROM local_playlist_tracks WHERE value='';",
                )
                .map_err(|e| e.to_string())?;
        }
        let recorded_days: i64 = connection
            .query_row("SELECT COUNT(*) FROM listening_days", [], |row| row.get(0))
            .map_err(|e| e.to_string())?;
        if recorded_days == 0 {
            connection
                .execute_batch(
                    "INSERT OR IGNORE INTO listening_days(day, seconds)
                     SELECT date(started_at,'unixepoch','localtime'), 0 FROM playback_history GROUP BY 1",
                )
                .map_err(|e| e.to_string())?;
        }
        crate::local_library::initialize_index(&connection)?;
        crate::aggregate::initialize(&connection).map_err(|e| e.to_string())?;
        crate::music::collections::store::initialize(&connection).map_err(|e| e.to_string())?;
        Ok(Self(Mutex::new(connection)))
    }
}

impl Store {
    pub fn setting(&self, key: &str) -> AppResult<Option<String>> {
        self.0
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.setting.lock", error);
            })
            .map_err(|_| "配置锁不可用")?
            .query_row("SELECT value FROM settings WHERE key=?1", [key], |row| {
                row.get(0)
            })
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn set_setting(&self, key: &str, value: &str) -> AppResult<()> {
        self.0.lock().inspect_err(|error| { crate::infrastructure::diagnostics::warn("storage.set_setting.lock", error); }).map_err(|_| "配置锁不可用")?.execute("INSERT INTO settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![key, value]).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn remove_setting(&self, key: &str) -> AppResult<()> {
        self.0
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("storage.remove_setting.lock", error);
            })
            .map_err(|_| "配置锁不可用")?
            .execute("DELETE FROM settings WHERE key=?1", [key])
            .map_err(|e| e.to_string())?;
        Ok(())
    }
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
