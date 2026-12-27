use super::*;

#[tauri::command]
pub async fn create_local_playlist(
    name: String,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<String> {
    let store = backend.store.clone();
    let id = tauri::async_runtime::spawn_blocking(move || create_playlist(&store, name))
        .await
        .map_err(|e| e.to_string())??;
    crate::aggregate::changed(&app, &id);
    emit_library_change(&app);
    Ok(id)
}
pub(super) fn create_playlist(store: &Store, name: String) -> AppResult<String> {
    crate::aggregate::create_local(store, name)
}

#[tauri::command]
pub async fn rename_local_playlist(
    id: String,
    name: String,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    crate::aggregate::execute_write(
        backend.store.clone(),
        backend.aggregate.clone(),
        &app,
        crate::aggregate::Write::Rename { id, name },
    )
    .await?;
    emit_library_change(&app);
    Ok(())
}
#[cfg(test)]
pub(super) fn rename_playlist(store: &Store, id: String, name: String) -> AppResult<()> {
    crate::aggregate::write(store, &crate::aggregate::Write::Rename { id, name }).map(|_| ())
}

#[tauri::command]
pub async fn delete_local_playlist(
    id: String,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    crate::aggregate::execute_write(
        backend.store.clone(),
        backend.aggregate.clone(),
        &app,
        crate::aggregate::Write::Delete { id },
    )
    .await?;
    emit_library_change(&app);
    Ok(())
}
#[cfg(test)]
pub(super) fn delete_playlist(store: &Store, id: String) -> AppResult<()> {
    crate::aggregate::write(store, &crate::aggregate::Write::Delete { id }).map(|_| ())
}

#[tauri::command]
pub async fn add_local_playlist_track(
    id: String,
    key: String,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    crate::aggregate::execute_write(
        backend.store.clone(),
        backend.aggregate.clone(),
        &app,
        crate::aggregate::Write::Add {
            id,
            keys: vec![key],
        },
    )
    .await?;
    emit_library_change(&app);
    Ok(())
}
#[cfg(test)]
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
pub async fn remove_local_playlist_track(
    id: String,
    key: String,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    crate::aggregate::execute_write(
        backend.store.clone(),
        backend.aggregate.clone(),
        &app,
        crate::aggregate::Write::Remove {
            id,
            keys: vec![key],
        },
    )
    .await?;
    emit_library_change(&app);
    Ok(())
}
#[cfg(test)]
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
pub async fn reorder_local_playlist(
    id: String,
    keys: Vec<String>,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    crate::aggregate::execute_write(
        backend.store.clone(),
        backend.aggregate.clone(),
        &app,
        crate::aggregate::Write::Reorder { id, keys },
    )
    .await?;
    emit_library_change(&app);
    Ok(())
}
#[cfg(test)]
pub(super) fn reorder_playlist(store: &Store, id: String, keys: Vec<String>) -> AppResult<()> {
    crate::aggregate::write(store, &crate::aggregate::Write::Reorder { id, keys }).map(|_| ())
}
