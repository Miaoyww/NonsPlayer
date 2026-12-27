use super::*;
use crate::infrastructure::error::{AppError, TypedResult};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const FRONTEND_SETTING_PREFIX: &str = "nons-";

#[cfg(any(desktop, test))]
const PLUGIN_WINDOW_SETTING_KEYS: &[&str] = &["nons-theme", "nons-font-settings"];

#[cfg(any(desktop, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettingsInjectionScope {
    App,
    PluginWindow,
}

#[derive(
    Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, tauri_specta::Event,
)]
#[serde(rename_all = "camelCase")]
pub struct SettingsChangedEvent {
    pub patch: BTreeMap<String, Option<String>>,
}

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

    #[cfg_attr(not(test), allow(dead_code))]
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

    pub fn frontend_settings_snapshot(&self) -> TypedResult<BTreeMap<String, String>> {
        self.read_typed("storage.frontend_settings_snapshot", |db| {
            let pattern = format!("{FRONTEND_SETTING_PREFIX}%");
            let mut stmt =
                db.prepare("SELECT key, value FROM settings WHERE key LIKE ?1 ORDER BY key")?;
            let rows = stmt.query_map([pattern], |row| {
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

    #[cfg(any(desktop, test))]
    pub fn settings_subset(&self, keys: &[&str]) -> TypedResult<BTreeMap<String, String>> {
        self.read_typed("storage.settings_subset", |db| {
            let mut stmt = db.prepare_cached("SELECT value FROM settings WHERE key=?1")?;
            let mut snapshot = BTreeMap::new();
            for &key in keys {
                if let Some(value) = stmt
                    .query_row([key], |row| row.get::<_, String>(0))
                    .optional()?
                {
                    snapshot.insert(key.to_string(), value);
                }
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
    /// keys that already exist in SQLite. Returns the newly inserted key/value pairs.
    pub fn settings_import_legacy_entries(
        &self,
        entries: &BTreeMap<String, String>,
    ) -> TypedResult<BTreeMap<String, String>> {
        if entries.len() > 512 {
            return Err(AppError::InvalidInput("导入的设置数量超过上限".into()));
        }
        self.write_typed("storage.settings_import_legacy", |db| {
            let tx = db.transaction()?;
            let mut imported = BTreeMap::new();
            {
                let mut insert =
                    tx.prepare_cached("INSERT OR IGNORE INTO settings(key,value) VALUES(?1,?2)")?;
                for (key, value) in entries {
                    if key.is_empty() || key.len() > 256 {
                        return Err(AppError::InvalidInput("设置键名无效".into()));
                    }
                    if insert.execute(params![key, value])? > 0 {
                        imported.insert(key.clone(), value.clone());
                    }
                }
            }
            tx.commit()?;
            Ok(imported)
        })
    }

    /// One-time migration helper for legacy frontend settings: never overwrites
    /// keys that already exist in SQLite.
    #[allow(dead_code)]
    pub fn settings_import_legacy(&self, entries: &BTreeMap<String, String>) -> TypedResult<usize> {
        Ok(self.settings_import_legacy_entries(entries)?.len())
    }
}

#[cfg(any(desktop, test))]
pub(crate) fn initial_settings_script(
    store: &Store,
    scope: SettingsInjectionScope,
    performance_probe: bool,
) -> String {
    let mut script = String::new();
    if performance_probe {
        script.push_str("window.__NONS_PERFORMANCE__ = true;\n");
    }
    let snapshot = match scope {
        SettingsInjectionScope::App => store.frontend_settings_snapshot(),
        SettingsInjectionScope::PluginWindow => store.settings_subset(PLUGIN_WINDOW_SETTING_KEYS),
    };
    match snapshot {
        Ok(map) => match serde_json::to_string(&map) {
            Ok(json) => {
                let safe = json
                    .replace('\u{2028}', "\\u2028")
                    .replace('\u{2029}', "\\u2029")
                    .replace("</", "<\\/");
                script.push_str("window.__NONS_INITIAL_SETTINGS__ = ");
                script.push_str(&safe);
                script.push_str(";\n");
            }
            Err(error) => {
                crate::infrastructure::diagnostics::warn("settings.initial_script.encode", error);
            }
        },
        Err(error) => {
            crate::infrastructure::diagnostics::warn("settings.initial_script.read", error);
        }
    }
    script
}

#[tauri::command]
pub(crate) async fn settings_snapshot(
    backend: tauri::State<'_, crate::application::Backend>,
) -> TypedResult<BTreeMap<String, String>> {
    let store = backend.store.clone();
    tauri::async_runtime::spawn_blocking(move || store.frontend_settings_snapshot())
        .await
        .map_err(|error| AppError::Internal(error.to_string()))?
}

#[tauri::command]
pub(crate) async fn settings_patch(
    patch: BTreeMap<String, Option<String>>,
    app: tauri::AppHandle,
    backend: tauri::State<'_, crate::application::Backend>,
) -> TypedResult<BTreeMap<String, Option<String>>> {
    let store = backend.store.clone();
    let applied = tauri::async_runtime::spawn_blocking(move || store.settings_patch(&patch))
        .await
        .map_err(|error| AppError::Internal(error.to_string()))??;
    if !applied.is_empty() {
        let event = SettingsChangedEvent {
            patch: applied.clone(),
        };
        if let Err(error) = tauri_specta::Event::emit(&event, &app) {
            crate::infrastructure::diagnostics::warn("settings.emit", error);
        }
    }
    Ok(applied)
}

#[tauri::command]
pub(crate) async fn settings_import_legacy(
    entries: BTreeMap<String, String>,
    app: tauri::AppHandle,
    backend: tauri::State<'_, crate::application::Backend>,
) -> TypedResult<usize> {
    let store = backend.store.clone();
    let imported = tauri::async_runtime::spawn_blocking(move || {
        store.settings_import_legacy_entries(&entries)
    })
    .await
    .map_err(|error| AppError::Internal(error.to_string()))??;
    let count = imported.len();
    if count > 0 {
        let event = SettingsChangedEvent {
            patch: imported
                .into_iter()
                .map(|(key, value)| (key, Some(value)))
                .collect(),
        };
        if let Err(error) = tauri_specta::Event::emit(&event, &app) {
            crate::infrastructure::diagnostics::warn("settings.import.emit", error);
        }
    }
    Ok(count)
}
