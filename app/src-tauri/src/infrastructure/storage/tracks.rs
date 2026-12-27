//! Batch track lookup helpers complementing `library.rs`.
use super::*;
use crate::infrastructure::error::TypedResult;
use std::collections::HashMap;

const SQLITE_BIND_CHUNK: usize = 500;

#[allow(dead_code)]
impl Store {
    /// Batch-fetch tracks by key using chunked `WHERE key IN (...)` queries on the WAL read pool.
    pub fn tracks_by_keys(&self, keys: &[String]) -> TypedResult<HashMap<String, Track>> {
        if keys.is_empty() {
            return Ok(HashMap::new());
        }
        self.read_typed("storage.tracks_by_keys", |db| {
            let mut result = HashMap::with_capacity(keys.len());
            for chunk in keys.chunks(SQLITE_BIND_CHUNK) {
                let placeholders = std::iter::repeat_n("?", chunk.len())
                    .collect::<Vec<_>>()
                    .join(",");
                let sql = format!("SELECT key, value FROM tracks WHERE key IN ({placeholders})");
                let mut stmt = db.prepare(&sql)?;
                let rows = stmt.query_map(rusqlite::params_from_iter(chunk.iter()), |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?;
                for row in rows {
                    let (key, value) = row?;
                    let track: Track = serde_json::from_str(&value)?;
                    result.insert(key, track);
                }
            }
            Ok(result)
        })
    }
}
