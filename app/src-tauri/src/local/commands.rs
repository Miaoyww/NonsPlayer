use crate::{
    application::Backend,
    library, local_folders,
    model::{AppResult, Track},
};
use tauri::State;

#[tauri::command]
pub(crate) async fn local_options(backend: State<'_, Backend>) -> AppResult<serde_json::Value> {
    let store = backend.store.clone();
    tauri::async_runtime::spawn_blocking(move || -> AppResult<_> {
        Ok(serde_json::json!({
            "showCovers": store.setting("showLocalCovers")?.as_deref() != Some("false")
        }))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn set_local_options(
    show_covers: bool,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    let store = backend.store.clone();
    tauri::async_runtime::spawn_blocking(move || {
        store.set_setting(
            "showLocalCovers",
            if show_covers { "true" } else { "false" },
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn music_folders(
    backend: State<'_, Backend>,
) -> AppResult<Vec<local_folders::MusicFolder>> {
    let folders = backend.folders.clone();
    tauri::async_runtime::spawn_blocking(move || folders.list())
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn add_music_folder(path: String, backend: State<'_, Backend>) -> AppResult<()> {
    let folders = backend.folders.clone();
    tauri::async_runtime::spawn_blocking(move || folders.add(path))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn remove_music_folder(
    path: String,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    let folders = backend.folders.clone();
    tauri::async_runtime::spawn_blocking(move || folders.remove(path))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn pick_music_folder(backend: State<'_, Backend>) -> AppResult<()> {
    #[cfg(target_os = "android")]
    {
        let folders = backend.folders.clone();
        tauri::async_runtime::spawn_blocking(move || {
            crate::local::source::android::pick(|path| folders.add(path))
        })
        .await
        .map_err(|e| e.to_string())?
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = backend;
        Err("请使用桌面目录选择器".into())
    }
}

#[tauri::command]
pub(crate) fn rescan_music_folders(backend: State<'_, Backend>) {
    backend.folders.rescan();
}

#[tauri::command]
pub(crate) async fn local_music(
    keyword: String,
    offset: u32,
    backend: State<'_, Backend>,
) -> AppResult<Vec<Track>> {
    let store = backend.store.clone();
    tauri::async_runtime::spawn_blocking(move || store.local_tracks(&keyword, offset))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn import_music(
    paths: Vec<String>,
    backend: State<'_, Backend>,
) -> AppResult<library::ImportReport> {
    let store = backend.store.clone();
    let covers = backend.covers.clone();
    let fallback = backend.fallback_cover.clone();
    tauri::async_runtime::spawn_blocking(move || {
        library::import(paths, store, covers, fallback, None)
    })
    .await
    .map_err(|e| e.to_string())?
}
