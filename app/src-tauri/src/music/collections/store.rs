//! Persistent membership snapshots; song metadata remains in the shared tracks table.
use super::*;
use crate::infrastructure::storage::{CollectionAppendParams, CollectionSnapshotRow};
use rusqlite::Connection;

pub(crate) fn failure(error: impl std::fmt::Display) -> MusicError {
    crate::infrastructure::diagnostics::warn("collection.store", error);
    ErrorCode::Internal.into()
}

pub(crate) fn initialize(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch("BEGIN;
        CREATE TABLE IF NOT EXISTS music_collection_snapshots (
            id TEXT PRIMARY KEY, identity TEXT NOT NULL, source TEXT NOT NULL, account TEXT NOT NULL,
            entity TEXT NOT NULL, scope TEXT NOT NULL, run TEXT NOT NULL,
            total INTEGER CHECK(total>=0), description TEXT, loaded INTEGER NOT NULL CHECK(loaded BETWEEN 0 AND 100000), pages INTEGER NOT NULL CHECK(pages BETWEEN 0 AND 1000),
            complete INTEGER NOT NULL, cursor TEXT, updated INTEGER NOT NULL, accessed INTEGER NOT NULL,
            active INTEGER NOT NULL, bytes INTEGER NOT NULL);
        CREATE UNIQUE INDEX IF NOT EXISTS music_collection_active ON music_collection_snapshots(identity) WHERE active=1;
        CREATE TABLE IF NOT EXISTS music_collection_tracks (
            snapshot TEXT NOT NULL, position INTEGER NOT NULL, key TEXT NOT NULL,
            PRIMARY KEY(snapshot,position), UNIQUE(snapshot,key));
        ")?;
    db.execute_batch("COMMIT;")
}

impl From<CollectionSnapshotRow> for Snapshot {
    fn from(row: CollectionSnapshotRow) -> Self {
        Self {
            id: row.id,
            scope: row.scope,
            run: row.run,
            total: row.total,
            description: row.description,
            loaded: row.loaded,
            pages: row.pages,
            complete: row.complete,
            cursor: row.cursor,
            updated: row.updated,
        }
    }
}

impl From<Snapshot> for CollectionSnapshotRow {
    fn from(snapshot: Snapshot) -> Self {
        Self {
            id: snapshot.id,
            scope: snapshot.scope,
            run: snapshot.run,
            total: snapshot.total,
            description: snapshot.description,
            loaded: snapshot.loaded,
            pages: snapshot.pages,
            complete: snapshot.complete,
            cursor: snapshot.cursor,
            updated: snapshot.updated,
        }
    }
}

impl Collections {
    pub(crate) async fn cache_status(
        &self,
    ) -> MusicResult<crate::infrastructure::other_cache::Usage> {
        let store = self.store.clone();
        tauri::async_runtime::spawn_blocking(move || store.collection_cache_status())
            .await
            .map_err(failure)?
    }

    pub(crate) async fn clear_cache(self: &Arc<Self>) -> MusicResult<()> {
        let this = self.clone();
        let store = self.store.clone();
        tauri::async_runtime::spawn_blocking(move || {
            store.clear_collection_cache(|| {
                // Advance active coordinators so existing cursors cannot acquire a fresh identity.
                if let Ok(mut states) = this.states.lock() {
                    for state in states.values() {
                        let next = this.epochs.fetch_add(1, Ordering::AcqRel);
                        state.epoch.store(next, Ordering::Release);
                        state.notify_epoch(next);
                    }
                    states.retain(|_, state| Arc::strong_count(state) > 1);
                }
            })
        })
        .await
        .map_err(failure)?
    }

    pub(super) async fn invalidate_snapshot(&self, snapshot: String) -> MusicResult<()> {
        let store = self.store.clone();
        tauri::async_runtime::spawn_blocking(move || {
            store.invalidate_collection_snapshot(&snapshot)
        })
        .await
        .map_err(failure)?
    }

    pub(super) async fn snapshot(
        &self,
        identity: String,
        id: Option<String>,
    ) -> MusicResult<Option<Snapshot>> {
        let store = self.store.clone();
        tauri::async_runtime::spawn_blocking(move || {
            store
                .collection_snapshot(&identity, id.as_deref())
                .map(|row| row.map(Into::into))
        })
        .await
        .map_err(failure)?
    }

    pub(super) async fn tracks(
        &self,
        id: String,
        offset: usize,
        limit: usize,
    ) -> MusicResult<Vec<Track>> {
        let store = self.store.clone();
        tauri::async_runtime::spawn_blocking(move || store.collection_tracks(&id, offset, limit))
            .await
            .map_err(failure)?
    }

    pub(super) async fn membership(
        &self,
        snapshot: String,
        keys: Vec<String>,
    ) -> MusicResult<Vec<bool>> {
        let store = self.store.clone();
        tauri::async_runtime::spawn_blocking(move || store.collection_membership(&snapshot, &keys))
            .await
            .map_err(failure)?
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn append(
        &self,
        key: Key,
        scope: String,
        state: Arc<KeyState>,
        epoch: u64,
        previous: Option<Snapshot>,
        page: business::TrackPage,
        publish: bool,
    ) -> MusicResult<Snapshot> {
        let store = self.store.clone();
        let adapters = self.adapters.clone();
        let run = self.run.clone();
        tauri::async_runtime::spawn_blocking(move || {
            store
                .append_collection_page(
                    CollectionAppendParams {
                        identity: &key.identity,
                        source: key.entity.source.as_str(),
                        account: &key.account,
                        entity_id: key.entity.id.as_str(),
                        scope: &scope,
                        run: &run,
                        previous: previous.map(Into::into),
                        page,
                        publish,
                    },
                    || {
                        if state.epoch.load(Ordering::Acquire) != epoch
                            || adapters.cache_identity(&key.entity.source)? != scope
                        {
                            return Err(ErrorCode::StaleContext.into());
                        }
                        Ok(())
                    },
                )
                .map(Into::into)
        })
        .await
        .map_err(failure)?
    }

    pub async fn invalidate_source(&self, source: identity::SourceId) -> MusicResult<()> {
        let store = self.store.clone();
        tauri::async_runtime::spawn_blocking(move || {
            store.invalidate_collection_source(source.as_str())
        })
        .await
        .map_err(failure)?
    }

    pub async fn invalidate_entity(
        &self,
        source: identity::SourceId,
        entity: &str,
    ) -> MusicResult<()> {
        let store = self.store.clone();
        let entity = entity.to_owned();
        tauri::async_runtime::spawn_blocking(move || {
            store.invalidate_collection_entity(source.as_str(), &entity)
        })
        .await
        .map_err(failure)?
    }

    pub(super) async fn promote(
        &self,
        key: Key,
        scope: String,
        state: Arc<KeyState>,
        epoch: u64,
        id: String,
    ) -> MusicResult<()> {
        let store = self.store.clone();
        let adapters = self.adapters.clone();
        tauri::async_runtime::spawn_blocking(move || {
            store.promote_collection_snapshot(&key.identity, &id, || {
                if state.epoch.load(Ordering::Acquire) != epoch
                    || adapters.cache_identity(&key.entity.source)? != scope
                {
                    return Err(ErrorCode::StaleContext.into());
                }
                Ok(())
            })
        })
        .await
        .map_err(failure)?
    }

    pub async fn remove_account(&self, reference: account::AccountRef) -> MusicResult<()> {
        let store = self.store.clone();
        tauri::async_runtime::spawn_blocking(move || {
            store.remove_collection_account(reference.source.as_str(), reference.id.as_str())
        })
        .await
        .map_err(failure)?
    }
}
