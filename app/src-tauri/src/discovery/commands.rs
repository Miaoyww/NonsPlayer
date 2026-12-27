use crate::{application::Backend, hitokoto, model::AppResult};
use tauri::State;

#[tauri::command]
pub(crate) async fn discovery_hitokoto(backend: State<'_, Backend>) -> AppResult<String> {
    hitokoto::fetch(&backend.cover_client).await
}
