use super::*;

fn aggregate_entity(p: crate::aggregate::Playlist) -> LocalEntity {
    LocalEntity {
        id: p.id,
        kind: "playlist".into(),
        name: p.name,
        cover: p.covers.first().cloned().unwrap_or_default(),
        subtitle: match p.playlist_type {
            crate::aggregate::PlaylistType::Local => "本地歌单",
            crate::aggregate::PlaylistType::Aggregate => "聚合歌单",
        }
        .into(),
        playlist_type: Some(p.playlist_type),
        track_count: p.track_count,
        avatar_status: None,
        avatar_source: None,
        avatar_error: None,
    }
}
#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LocalEntity {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub cover: String,
    pub subtitle: String,
    pub track_count: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playlist_type: Option<crate::aggregate::PlaylistType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_status: Option<ArtistAvatarStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_error: Option<String>,
}
#[derive(Serialize, specta::Type)]
pub struct EntityPage {
    pub items: Vec<LocalEntity>,
    pub more: bool,
}
#[derive(Serialize, specta::Type)]
#[serde(rename = "LocalTrackPage")]
pub struct TrackPage {
    pub items: Vec<Track>,
    pub more: bool,
}
#[tauri::command]
pub async fn local_entities(
    kind: String,
    keyword: String,
    offset: u32,
    backend: State<'_, Backend>,
) -> AppResult<EntityPage> {
    let store = backend.store.clone();
    tauri::async_runtime::spawn_blocking(move || entity_page(&store, kind, keyword, offset))
        .await
        .map_err(|e| e.to_string())?
}
pub(super) fn entity_page(
    store: &Store,
    kind: String,
    keyword: String,
    offset: u32,
) -> AppResult<EntityPage> {
    if kind == "playlist" {
        let mut items = crate::aggregate::playlists(store)?
            .into_iter()
            .filter(|p| p.name.to_lowercase().contains(&keyword.to_lowercase()))
            .skip(offset as usize)
            .take(31)
            .map(aggregate_entity)
            .collect::<Vec<_>>();
        let more = items.len() > 30;
        items.truncate(30);
        return Ok(EntityPage { items, more });
    }

    store.local_entity_page(&kind, &keyword, offset)
}

#[tauri::command]
pub async fn local_entity_detail(
    kind: String,
    id: String,
    backend: State<'_, Backend>,
) -> AppResult<LocalEntity> {
    let store = backend.store.clone();
    tauri::async_runtime::spawn_blocking(move || entity_detail(&store, kind, id))
        .await
        .map_err(|e| e.to_string())?
}
pub(super) fn entity_detail(store: &Store, kind: String, id: String) -> AppResult<LocalEntity> {
    if kind == "playlist" {
        return crate::aggregate::playlist(store, &id).map(aggregate_entity);
    }

    store.local_entity_detail(&kind, id)
}

#[tauri::command]
pub async fn local_entity_tracks(
    kind: String,
    id: String,
    keyword: String,
    offset: u32,
    backend: State<'_, Backend>,
) -> AppResult<TrackPage> {
    let store = backend.store.clone();
    tauri::async_runtime::spawn_blocking(move || entity_tracks(&store, kind, id, keyword, offset))
        .await
        .map_err(|e| e.to_string())?
}
pub(super) fn entity_tracks(
    store: &Store,
    kind: String,
    id: String,
    keyword: String,
    offset: u32,
) -> AppResult<TrackPage> {
    if kind == "playlist" {
        let page = match crate::aggregate::playlist_type(store, &id)? {
            crate::aggregate::PlaylistType::Local => {
                crate::aggregate::local_tracks(store, &id, offset)?
            }
            crate::aggregate::PlaylistType::Aggregate => {
                crate::aggregate::tracks(store, &id, offset, false)?
            }
        };
        return Ok(TrackPage {
            items: page.items.into_iter().map(|m| m.track).collect(),
            more: page.more,
        });
    }

    store.local_entity_tracks_page(&kind, id, &keyword, offset)
}

fn local_folder(track: Track) -> AppResult<PathBuf> {
    let TrackSource::Local { path, .. } = track.source else {
        return Err("这里没有本地文件。".into());
    };
    Path::new(&path)
        .parent()
        .filter(|folder| folder.is_dir())
        .map(Path::to_path_buf)
        .ok_or_else(|| "找不到音乐所在文件夹。".into())
}

fn entity_folder(store: &Store, kind: String, id: String) -> AppResult<PathBuf> {
    let track = entity_tracks(store, kind, id, String::new(), 0)?
        .items
        .into_iter()
        .next()
        .ok_or("这里还没有本地音乐。")?;
    local_folder(track)
}

fn open_folder(app: &tauri::AppHandle, folder: PathBuf) -> AppResult<()> {
    app.opener()
        .open_path(folder.to_string_lossy(), None::<&str>)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn open_local_entity_folder(
    kind: String,
    id: String,
    backend: State<'_, Backend>,
    app: tauri::AppHandle,
) -> AppResult<()> {
    if cfg!(target_os = "android") {
        return Err("Android 不支持打开本地文件夹".into());
    }
    let store = backend.store.clone();
    let folder = tauri::async_runtime::spawn_blocking(move || entity_folder(&store, kind, id))
        .await
        .map_err(|e| e.to_string())??;
    open_folder(&app, folder)
}

#[tauri::command]
pub async fn open_local_track_folder(
    key: String,
    backend: State<'_, Backend>,
    app: tauri::AppHandle,
) -> AppResult<()> {
    if cfg!(target_os = "android") {
        return Err("Android 不支持打开本地文件夹".into());
    }
    let store = backend.store.clone();
    let folder = tauri::async_runtime::spawn_blocking(move || local_folder(store.track(&key)?))
        .await
        .map_err(|e| e.to_string())??;
    open_folder(&app, folder)
}
