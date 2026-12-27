use super::*;
use crate::infrastructure::error::{AppError, TypedResult};
use std::collections::BTreeMap;

impl Store {
    pub fn setting(&self, key: &str) -> AppResult<Option<String>> {
        self.read("storage.setting", |db| {
            db.query_row("SELECT value FROM settings WHERE key=?1", [key], |row| {
                row.get(0)
            })
            .optional()
            .map_err(|e| e.to_string())
        })
    }

    pub fn set_setting(&self, key: &str, value: &str) -> AppResult<()> {
        self.write("storage.set_setting", |db| {
            db.execute(
                "INSERT INTO settings(key,value) VALUES(?1,?2)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![key, value],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
    }

    pub fn remove_setting(&self, key: &str) -> AppResult<()> {
        self.write("storage.remove_setting", |db| {
            db.execute("DELETE FROM settings WHERE key=?1", [key])
                .map_err(|e| e.to_string())?;
            Ok(())
        })
    }

    pub fn settings_snapshot(&self) -> TypedResult<BTreeMap<String, String>> {
        self.read_typed("storage.settings_snapshot", |db| {
            let mut stmt = db.prepare("SELECT key, value FROM settings ORDER BY key")?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            let mut snapshot = BTreeMap::new();
            for row in rows {
                let (key, value) = row?;
                snapshot.insert(key, value);
            }
            Ok(snapshot)
        })
    }

    pub fn settings_patch(
        &self,
        patch: &BTreeMap<String, Option<String>>,
    ) -> TypedResult<BTreeMap<String, Option<String>>> {
        if patch.len() > 256 {
            return Err(AppError::InvalidInput("单次设置更新键过多".into()));
        }
        self.write_typed("storage.settings_patch", |db| {
            let tx = db.transaction()?;
            {
                let mut upsert = tx.prepare_cached(
                    "INSERT INTO settings(key,value) VALUES(?1,?2)
                     ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                )?;
                let mut remove = tx.prepare_cached("DELETE FROM settings WHERE key=?1")?;
                for (key, value) in patch {
                    if key.is_empty() || key.len() > 256 {
                        return Err(AppError::InvalidInput("设置键名无效".into()));
                    }
                    match value {
                        Some(value) => {
                            upsert.execute(params![key, value])?;
                        }
                        None => {
                            remove.execute([key])?;
                        }
                    }
                }
            }
            tx.commit()?;
            Ok(patch.clone())
        })
    }

    /// One-time migration helper for legacy frontend settings: never overwrites
    /// keys that already exist in SQLite.
    pub fn settings_import_legacy(&self, entries: &BTreeMap<String, String>) -> TypedResult<usize> {
        if entries.len() > 512 {
            return Err(AppError::InvalidInput("导入的设置数量超过上限".into()));
        }
        self.write_typed("storage.settings_import_legacy", |db| {
            let tx = db.transaction()?;
            let mut imported = 0usize;
            {
                let mut insert =
                    tx.prepare_cached("INSERT OR IGNORE INTO settings(key,value) VALUES(?1,?2)")?;
                for (key, value) in entries {
                    if key.is_empty() || key.len() > 256 {
                        return Err(AppError::InvalidInput("设置键名无效".into()));
                    }
                    imported += insert.execute(params![key, value])?;
                }
            }
            tx.commit()?;
            Ok(imported)
        })
    }
}
