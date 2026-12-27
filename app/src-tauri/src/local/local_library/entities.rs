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
#[derive(Serialize)]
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
#[derive(Serialize)]
pub struct EntityPage {
    pub items: Vec<LocalEntity>,
    pub more: bool,
}
#[derive(Serialize)]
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

    let db = store
        .write_conn()
        .lock()
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("local.entities.list.db_lock", error);
        })
        .map_err(|_| "曲库锁不可用")?;
    let sql = "SELECT e.id,e.kind,e.name,COALESCE(NULLIF(a.avatar_path,''),e.cover),e.subtitle,COUNT(t.key),a.status,a.source,a.error FROM local_entities e JOIN local_members m ON m.kind=e.kind AND m.id=e.id JOIN visible_local_tracks t ON t.key=m.key AND t.source='local' LEFT JOIN local_artist_avatars a ON a.artist_id=e.id AND e.kind='artist' WHERE e.kind=?1 AND instr(lower(e.name),lower(?2))>0 GROUP BY e.kind,e.id ORDER BY CASE WHEN ?1='artist' THEN lower(e.name) ELSE e.name END,e.id LIMIT 31 OFFSET ?3";
    let mut stmt = db.prepare(sql).map_err(|e| e.to_string())?;
    let mut items = stmt
        .query_map(params![kind, keyword, offset], |r| {
            let avatar_status: Option<String> = r.get(6)?;
            Ok(LocalEntity {
                id: r.get(0)?,
                kind: r.get(1)?,
                name: r.get(2)?,
                cover: r.get(3)?,
                subtitle: r.get(4)?,
                track_count: r.get(5)?,
                playlist_type: None,
                avatar_status: avatar_status
                    .as_deref()
                    .map(ArtistAvatarStatus::from_storage),
                avatar_source: r.get(7)?,
                avatar_error: r.get(8)?,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let more = items.len() > 30;
    items.truncate(30);
    Ok(EntityPage { items, more })
}

fn resolve_entity_id(db: &Connection, kind: &str, id: String) -> AppResult<String> {
    if kind == "album"
        && id.starts_with("local:")
        && !db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM local_entities WHERE kind='album' AND id=?1)",
                [&id],
                |row| row.get::<_, bool>(0),
            )
            .map_err(|e| e.to_string())?
    {
        db.query_row(
            "SELECT id FROM local_members WHERE key=?1 AND kind='album'",
            [&id],
            |r| r.get::<_, String>(0),
        )
        .map_err(|e| e.to_string())
    } else {
        Ok(id)
    }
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

    let db = store
        .write_conn()
        .lock()
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("local.entities.detail.db_lock", error);
        })
        .map_err(|_| "曲库锁不可用")?;
    let id = resolve_entity_id(&db, &kind, id)?;
    let row = |r: &rusqlite::Row<'_>| {
        let avatar_status: Option<String> = r.get(6)?;
        Ok(LocalEntity {
            id: r.get(0)?,
            kind: r.get(1)?,
            name: r.get(2)?,
            cover: r.get(3)?,
            subtitle: r.get(4)?,
            track_count: r.get(5)?,
            playlist_type: None,
            avatar_status: avatar_status
                .as_deref()
                .map(ArtistAvatarStatus::from_storage),
            avatar_source: r.get(7)?,
            avatar_error: r.get(8)?,
        })
    };
    db.query_row("SELECT e.id,e.kind,e.name,COALESCE(NULLIF(a.avatar_path,''),e.cover),e.subtitle,(SELECT COUNT(*) FROM local_members m JOIN visible_local_tracks t ON t.key=m.key WHERE m.kind=e.kind AND m.id=e.id AND t.source='local'),a.status,a.source,a.error FROM local_entities e LEFT JOIN local_artist_avatars a ON a.artist_id=e.id AND e.kind='artist' WHERE e.kind=?1 AND e.id=?2", params![kind,id], row).map_err(|e| e.to_string())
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

    let db = store
        .write_conn()
        .lock()
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("local.entities.tracks.db_lock", error);
        })
        .map_err(|_| "曲库锁不可用")?;
    let id = resolve_entity_id(&db, &kind, id)?;
    let options = options_from_db(&db)?;
    let sql = match kind.as_str() {
            "artist" | "album" => "SELECT t.value FROM visible_local_tracks t JOIN local_members m ON m.key=t.key WHERE t.source='local' AND m.kind=?1 AND m.id=?2 ORDER BY COALESCE(json_extract((SELECT value FROM local_metadata WHERE key=t.key),'$.discNumber'),0),COALESCE(json_extract((SELECT value FROM local_metadata WHERE key=t.key),'$.trackNumber'),0),t.title,t.key LIMIT 101 OFFSET ?4",
            _ => "SELECT value FROM visible_local_tracks WHERE source='local' AND (instr(lower(title),lower(?3))>0 OR instr(lower(artist),lower(?3))>0 OR instr(lower(json_extract(value,'$.album')),lower(?3))>0) ORDER BY title,key LIMIT 101 OFFSET ?4"
        };
    let mut stmt = db.prepare(sql).map_err(|e| e.to_string())?;
    let values = stmt
        .query_map(params![kind, id, keyword, offset], |r| {
            r.get::<_, String>(0)
        })
        .map_err(|e| e.to_string())?;
    let mut items = Vec::new();
    for value in values {
        let mut track: Track =
            serde_json::from_str(&value.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        track.artists = split_artists(&track.artist, &options.artist_separators)
            .into_iter()
            .map(|name| MusicCredit { name })
            .collect();
        items.push(track);
    }
    let more = items.len() > 100;
    items.truncate(100);
    Ok(TrackPage { items, more })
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
