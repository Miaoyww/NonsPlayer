use super::*;

#[tauri::command]
pub fn create_local_playlist(
    name: String,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<String> {
    let result = create_playlist(&backend.store, name)?;
    emit_library_change(&app);
    Ok(result)
}
pub(super) fn create_playlist(store: &Store, name: String) -> AppResult<String> {
    crate::aggregate::create_local(store, name)
}

#[tauri::command]
pub fn rename_local_playlist(
    id: String,
    name: String,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    rename_playlist(&backend.store, id, name)?;
    emit_library_change(&app);
    Ok(())
}
pub(super) fn rename_playlist(store: &Store, id: String, name: String) -> AppResult<()> {
    crate::aggregate::write(store, &crate::aggregate::Write::Rename { id, name }).map(|_| ())
}

#[tauri::command]
pub fn delete_local_playlist(
    id: String,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    delete_playlist(&backend.store, id)?;
    emit_library_change(&app);
    Ok(())
}
pub(super) fn delete_playlist(store: &Store, id: String) -> AppResult<()> {
    crate::aggregate::write(store, &crate::aggregate::Write::Delete { id }).map(|_| ())
}

#[tauri::command]
pub fn add_local_playlist_track(
    id: String,
    key: String,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    add_playlist_track(&backend.store, id, key)?;
    emit_library_change(&app);
    Ok(())
}
pub(super) fn add_playlist_track(store: &Store, id: String, key: String) -> AppResult<()> {
    crate::aggregate::write(
        store,
        &crate::aggregate::Write::Add {
            id,
            keys: vec![key],
        },
    )
    .map(|_| ())
}

#[tauri::command]
pub fn remove_local_playlist_track(
    id: String,
    key: String,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    remove_playlist_track(&backend.store, id, key)?;
    emit_library_change(&app);
    Ok(())
}
pub(super) fn remove_playlist_track(store: &Store, id: String, key: String) -> AppResult<()> {
    crate::aggregate::write(
        store,
        &crate::aggregate::Write::Remove {
            id,
            keys: vec![key],
        },
    )
    .map(|_| ())
}

#[tauri::command]
pub fn reorder_local_playlist(
    id: String,
    keys: Vec<String>,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    reorder_playlist(&backend.store, id, keys)?;
    emit_library_change(&app);
    Ok(())
}
pub(super) fn reorder_playlist(store: &Store, id: String, keys: Vec<String>) -> AppResult<()> {
    crate::aggregate::write(store, &crate::aggregate::Write::Reorder { id, keys }).map(|_| ())
}
