use crate::infrastructure::error::{AppError, TypedResult};
use crate::model::{AppResult, ListeningStatistics, Lyrics, PlayerSnapshot, Track};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::{
    path::Path,
    sync::{Condvar, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub use crate::model::MAX_LYRIC_BYTES;
#[allow(unused_imports)]
pub(crate) use collections::{CollectionAppendParams, CollectionSnapshotRow};
#[allow(unused_imports)]
pub use favorites::FavoriteSyncState;
#[allow(unused_imports)]
pub(crate) use favorites::{
    favorites_replace, favorites_set_track, favorites_snapshot, FavoritesChangedEvent,
    FavoritesSnapshot,
};
#[allow(unused_imports)]
pub use migrations::CURRENT_SCHEMA_VERSION;
#[allow(unused_imports)]
pub use mv::TrackMvLink;
pub(crate) use playlists::{initialize_playlists_in, MAX_PLAYLIST_TRACKS};
#[allow(unused_imports)]
pub(crate) use settings::{
    settings_import_legacy, settings_patch, settings_snapshot, SettingsChangedEvent,
};
#[allow(unused_imports)]
pub(crate) use sync::{ListeningDay, LocalSyncState};

const READ_POOL_SIZE: usize = 4;

struct ReadPool {
    idle: Mutex<Vec<Connection>>,
    available: Condvar,
}

struct ReadGuard<'a> {
    pool: &'a ReadPool,
    connection: Option<Connection>,
}

impl std::ops::Deref for ReadGuard<'_> {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        self.connection
            .as_ref()
            .expect("read pool connection present while guard is alive")
    }
}

impl Drop for ReadGuard<'_> {
    fn drop(&mut self) {
        if let Some(connection) = self.connection.take() {
            if let Ok(mut idle) = self.pool.idle.lock() {
                idle.push(connection);
                self.pool.available.notify_one();
            }
        }
    }
}

impl ReadPool {
    fn open(path: &Path, size: usize) -> AppResult<Self> {
        let mut connections = Vec::with_capacity(size);
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        for _ in 0..size {
            let connection = Connection::open_with_flags(path, flags).map_err(|e| e.to_string())?;
            connection
                .busy_timeout(Duration::from_secs(2))
                .map_err(|e| e.to_string())?;
            connection
                .execute_batch("PRAGMA query_only=ON; PRAGMA temp_store=MEMORY;")
                .map_err(|e| e.to_string())?;
            connections.push(connection);
        }
        Ok(Self {
            idle: Mutex::new(connections),
            available: Condvar::new(),
        })
    }

    fn checkout(&self, operation: &str) -> Result<ReadGuard<'_>, AppError> {
        let mut idle = self
            .idle
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn(operation, error);
            })
            .map_err(|_| AppError::Storage("数据库读连接池锁不可用".into()))?;
        loop {
            if let Some(connection) = idle.pop() {
                return Ok(ReadGuard {
                    pool: self,
                    connection: Some(connection),
                });
            }
            idle = self
                .available
                .wait(idle)
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(operation, error);
                })
                .map_err(|_| AppError::Storage("数据库读连接池锁不可用".into()))?;
        }
    }
}

pub struct Store {
    write: Mutex<Connection>,
    reads: Option<ReadPool>,
}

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
mod artist_avatars;
mod cache;
mod collections;
mod favorites;
mod history;
mod library;
mod media;
mod migrations;
mod mv;
mod playlists;
mod settings;
mod sync;
#[cfg(test)]
mod tests;
mod tracks;

impl Store {
    pub fn open(path: &Path) -> AppResult<Self> {
        let mut connection = Connection::open(path).map_err(|e| e.to_string())?;
        migrations::run(&mut connection)?;
        let reads = ReadPool::open(path, READ_POOL_SIZE)?;
        Ok(Self {
            write: Mutex::new(connection),
            reads: Some(reads),
        })
    }

    #[cfg(test)]
    pub(crate) fn initialize(mut connection: Connection) -> AppResult<Self> {
        migrations::run(&mut connection)?;
        Ok(Self {
            write: Mutex::new(connection),
            reads: None,
        })
    }

    /// Temporary write-connection accessor retained only for out-of-scope raw-SQL callers
    /// (`open_api/mod.rs`, `local_library/entities.rs`, and tests) pending repository consolidation.
    pub(crate) fn write_conn(&self) -> &Mutex<Connection> {
        &self.write
    }

    pub(crate) fn read<T>(
        &self,
        operation: &str,
        f: impl FnOnce(&Connection) -> AppResult<T>,
    ) -> AppResult<T> {
        if let Some(pool) = &self.reads {
            let connection = pool.checkout(operation).map_err(String::from)?;
            return f(&connection);
        }
        let db = self
            .write
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn(operation, error);
            })
            .map_err(|_| "曲库锁不可用")?;
        f(&db)
    }

    pub(crate) fn read_typed<T>(
        &self,
        operation: &str,
        f: impl FnOnce(&Connection) -> TypedResult<T>,
    ) -> TypedResult<T> {
        if let Some(pool) = &self.reads {
            let connection = pool.checkout(operation)?;
            return f(&connection);
        }
        let db = self
            .write
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn(operation, error);
            })
            .map_err(|_| AppError::Storage("曲库锁不可用".into()))?;
        f(&db)
    }

    pub(crate) fn write<T>(
        &self,
        operation: &str,
        f: impl FnOnce(&mut Connection) -> AppResult<T>,
    ) -> AppResult<T> {
        let mut db = self
            .write
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn(operation, error);
            })
            .map_err(|_| "曲库锁不可用")?;
        f(&mut db)
    }

    pub(crate) fn write_typed<T>(
        &self,
        operation: &str,
        f: impl FnOnce(&mut Connection) -> TypedResult<T>,
    ) -> TypedResult<T> {
        let mut db = self
            .write
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn(operation, error);
            })
            .map_err(|_| AppError::Storage("曲库锁不可用".into()))?;
        f(&mut db)
    }

    #[allow(dead_code)]
    pub fn schema_version(&self) -> AppResult<u32> {
        self.read("storage.schema_version", |db| {
            db.query_row("PRAGMA user_version", [], |row| row.get(0))
                .map_err(|e| e.to_string())
        })
    }
}
