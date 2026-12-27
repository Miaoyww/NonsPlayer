use super::*;

#[derive(Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default)]
pub struct LocalPreferences {
    pub artist_separators: Vec<String>,
}
impl Default for LocalPreferences {
    fn default() -> Self {
        Self {
            artist_separators: vec!["/".into(), "、".into(), ";".into()],
        }
    }
}
pub fn options_from_db(db: &Connection) -> AppResult<LocalPreferences> {
    let value: Option<String> = db
        .query_row(
            "SELECT value FROM settings WHERE key='localPreferences'",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(value
        .map(|v| {
            serde_json::from_str(&v)
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("local.preferences.decode", error);
                })
                .unwrap_or_default()
        })
        .unwrap_or_default())
}
pub fn preferences(store: &Store) -> AppResult<LocalPreferences> {
    store.local_preferences()
}
pub fn split_artists(value: &str, separators: &[String]) -> Vec<String> {
    let mut parts = vec![value.to_string()];
    for separator in separators.iter().filter(|s| !s.is_empty()) {
        parts = parts
            .into_iter()
            .flat_map(|s| s.split(separator).map(str::to_string).collect::<Vec<_>>())
            .collect();
    }
    let mut names = Vec::new();
    for name in parts {
        let name = name.trim();
        if !name.is_empty() && !names.iter().any(|v| v == name) {
            names.push(name.to_string());
        }
    }
    if names.is_empty() {
        names.push("未知艺术家".into());
    }
    names
}

pub(crate) fn rebuild_local_index(tx: &Connection) -> AppResult<()> {
    super::index::rebuild_index(tx)
}

#[tauri::command]
pub async fn local_preferences(backend: State<'_, Backend>) -> AppResult<LocalPreferences> {
    let store = backend.store.clone();
    tauri::async_runtime::spawn_blocking(move || preferences(&store))
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn set_local_preferences(
    options: LocalPreferences,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    if options.artist_separators.len() > 16
        || options
            .artist_separators
            .iter()
            .any(|s| s.is_empty() || s.len() > 32)
    {
        return Err("本地歌曲设置无效".into());
    }
    let store = backend.store.clone();
    let lyrics = backend.lyrics.clone();
    tauri::async_runtime::spawn_blocking(move || {
        store.configure_local_preferences(&options)?;
        lyrics.set_sources(lyrics.sources()?)
    })
    .await
    .map_err(|e| e.to_string())??;
    let _ = (app.emit(
        "local-library-updated",
        serde_json::json!({"scanning":false}),
    ))
    .inspect_err(|error| {
        crate::infrastructure::diagnostics::warn("local.preferences.changed.emit", error);
    });
    Ok(())
}
