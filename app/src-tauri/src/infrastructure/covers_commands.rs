use crate::{application::Backend, model::AppResult};
use tauri::State;

#[tauri::command]
pub(crate) fn runtime_cover_access(url: String, backend: State<'_, Backend>) -> AppResult<String> {
    backend
        .music
        .adapters
        .cover_access(&url)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn runtime_cover(
    url: String,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<String> {
    crate::infrastructure::covers::fetch(url, &backend, &app).await
}

#[tauri::command]
pub(crate) async fn runtime_cover_invalidate(
    url: String,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    backend.online_covers.invalidate(url).await
}
