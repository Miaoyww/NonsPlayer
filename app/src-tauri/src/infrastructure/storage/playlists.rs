//! Aggregate & local playlist repository backed by the WAL read pool and write connection.
use super::*;
use crate::aggregate::{Link, Member, Playlist, PlaylistType, ReadPage, SyncPlaylist, Write};
use crate::model::TrackSource;
use crate::music::account::AccountRef;
use std::collections::{HashMap, HashSet};

pub(crate) const MAX_PLAYLIST_TRACKS: usize = 10_000;

fn valid_playlist_name(value: &str) -> AppResult<&str> {
    let v = value.trim();
    if v.is_empty() || v.chars().count() > 100 {
        Err("歌单名称需要 1–100 个字符".into())
    } else {
        Ok(v)
    }
}

fn playlist_type_from_db(value: &str) -> AppResult<PlaylistType> {
    match value {
        "local" => Ok(PlaylistType::Local),
        "aggregate" => Ok(PlaylistType::Aggregate),
        _ => Err("歌单类型无效".into()),
    }
}

fn read_playlist_type_in(db: &Connection, id: &str) -> AppResult<PlaylistType> {
    let value: String = db
        .query_row(
            "SELECT playlist_type FROM local_playlists WHERE id=?1",
            [id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    playlist_type_from_db(&value)
}

fn playlist_exists(db: &Connection, id: &str) -> AppResult<()> {
    let found: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM local_playlists WHERE id=?1)",
            [id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if found {
        Ok(())
    } else {
        Err("歌单不存在".into())
    }
}

pub(crate) fn linked_in(db: &Connection, id: &str) -> AppResult<Option<Link>> {
    db.query_row(
        "SELECT reference,source,account,last_success,last_attempt,error FROM aggregate_links WHERE playlist_id=?1",
        [id],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        },
    )
    .optional()
    .map_err(|e| e.to_string())?
    .map(
        |(reference, source, account, last_success, last_attempt, error)| {
            Ok(Link {
                reference: serde_json::from_str(&reference).map_err(|e| e.to_string())?,
                account: AccountRef {
                    source: source
                        .try_into()
                        .map_err(|e: crate::music::MusicError| e.to_string())?,
                    id: account
                        .try_into()
                        .map_err(|e: crate::music::MusicError| e.to_string())?,
                },
                last_success,
                last_attempt,
                error,
            })
        },
    )
    .transpose()
}

fn playlist_summary(
    db: &Connection,
    id: String,
    name: String,
    playlist_type: PlaylistType,
) -> AppResult<Playlist> {
    let (track_count, covers) = match playlist_type {
        PlaylistType::Local => {
            let track_count = db
                .query_row(
                    "SELECT COUNT(*) FROM local_playlist_tracks p JOIN visible_local_tracks t ON t.key=p.key WHERE p.playlist_id=?1 AND p.excluded=0",
                    [&id],
                    |r| r.get(0),
                )
                .map_err(|e| e.to_string())?;
            let covers = db
                .prepare("SELECT DISTINCT json_extract(t.value,'$.cover.original') FROM local_playlist_tracks p JOIN visible_local_tracks t ON t.key=p.key WHERE p.playlist_id=?1 AND p.excluded=0 AND COALESCE(json_extract(t.value,'$.cover.original'),'')<>'' ORDER BY p.position LIMIT 4")
                .map_err(|e| e.to_string())?
                .query_map([&id], |r| r.get(0))
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            (track_count, covers)
        }
        PlaylistType::Aggregate => {
            let track_count = db
                .query_row(
                    "SELECT COUNT(*) FROM local_playlist_tracks WHERE playlist_id=?1 AND excluded=0",
                    [&id],
                    |r| r.get(0),
                )
                .map_err(|e| e.to_string())?;
            let covers = db
                .prepare("SELECT DISTINCT json_extract(COALESCE(t.value,p.value),'$.cover.original') FROM local_playlist_tracks p LEFT JOIN tracks t ON t.key=p.key WHERE p.playlist_id=?1 AND p.excluded=0 AND COALESCE(json_extract(COALESCE(t.value,p.value),'$.cover.original'),'')<>'' ORDER BY p.position LIMIT 4")
                .map_err(|e| e.to_string())?
                .query_map([&id], |r| r.get(0))
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            (track_count, covers)
        }
    };
    Ok(Playlist {
        link: linked_in(db, &id)?,
        id,
        name,
        playlist_type,
        covers,
        track_count,
    })
}

fn check_capacity(db: &Connection, id: &str) -> AppResult<()> {
    let count: u32 = db
        .query_row(
            "SELECT COUNT(*) FROM local_playlist_tracks WHERE playlist_id=?1 AND excluded=0",
            [id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if count as usize > MAX_PLAYLIST_TRACKS {
        Err("一个歌单最多保存 10000 首歌曲".into())
    } else {
        Ok(())
    }
}

fn create_playlist_row(
    db: &Connection,
    value: &str,
    playlist_type: PlaylistType,
) -> AppResult<String> {
    let count: u32 = db
        .query_row("SELECT COUNT(*) FROM local_playlists", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if count >= 200 {
        return Err("最多创建 200 个歌单".into());
    }
    db.execute(
        "INSERT INTO local_playlists(name,playlist_type,sync_id) VALUES(?1,?2,?3)",
        params![
            valid_playlist_name(value)?,
            match playlist_type {
                PlaylistType::Local => "local",
                PlaylistType::Aggregate => "aggregate",
            },
            uuid::Uuid::new_v4().to_string(),
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(db.last_insert_rowid().to_string())
}

fn prepend_position(db: &Connection, id: &str, count: usize) -> AppResult<i64> {
    let first: i64 = db
        .query_row(
            "SELECT COALESCE(MIN(position),0) FROM local_playlist_tracks WHERE playlist_id=?1",
            [id],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    first
        .checked_sub(count as i64)
        .ok_or_else(|| "歌单位置超出范围".into())
}

fn clean_cover_url(value: &str) -> String {
    if value.starts_with("https://") || value.starts_with("http://") {
        value.to_string()
    } else {
        String::new()
    }
}

fn sanitize_cover(value: &mut serde_json::Value) {
    let Some(cover) = value.as_object_mut() else {
        return;
    };
    if cover.contains_key("reference") {
        *value = serde_json::json!({
            "original": "",
            "small": "",
            "normal": "",
            "large": "",
            "exlarge": ""
        });
        return;
    }
    for key in ["original", "small", "normal", "large", "exlarge"] {
        if let Some(url) = cover
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
        {
            cover.insert(key.to_string(), clean_cover_url(&url).into());
        }
    }
}

fn sanitize_cloud_value(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(object) => {
            for (key, child) in object.iter_mut() {
                if key == "cover" {
                    sanitize_cover(child);
                } else {
                    sanitize_cloud_value(child);
                }
            }
            if let Some(source) = object
                .get_mut("source")
                .and_then(serde_json::Value::as_object_mut)
            {
                if source.get("kind").and_then(serde_json::Value::as_str) == Some("local") {
                    source.insert("path".into(), "".into());
                    source.remove("cue");
                }
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                sanitize_cloud_value(item);
            }
        }
        _ => {}
    }
}

impl Store {
    pub(crate) fn aggregate_queue(&self, id: &str) -> AppResult<(Vec<Track>, u32)> {
        self.read("storage.playlists.queue", |db| {
            playlist_exists(db, id)?;
            let mut statement = db
                .prepare(
                    "SELECT COALESCE(t.value,p.value), CASE WHEN json_extract(COALESCE(t.value,p.value),'$.source.kind')='local' AND NOT EXISTS(SELECT 1 FROM local_origins o WHERE o.key=p.key) THEN 1 ELSE 0 END FROM local_playlist_tracks p LEFT JOIN tracks t ON t.key=p.key WHERE p.playlist_id=?1 AND p.excluded=0 ORDER BY p.position,p.key LIMIT 10001",
                )
                .map_err(|e| e.to_string())?;
            let rows = statement
                .query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))
                .map_err(|e| e.to_string())?;
            let mut tracks = Vec::new();
            let mut skipped = 0;
            for row in rows {
                let (value, unavailable) = row.map_err(|e| e.to_string())?;
                if unavailable {
                    skipped += 1
                } else {
                    tracks.push(serde_json::from_str(&value).map_err(|e| e.to_string())?);
                }
            }
            if tracks.len() + skipped as usize > MAX_PLAYLIST_TRACKS {
                return Err("歌单超过 10000 首".into());
            }
            Ok((tracks, skipped))
        })
    }

    pub(crate) fn aggregate_playlist_covers(
        &self,
        id: &str,
    ) -> AppResult<Vec<(Option<String>, nons_music_adapter_sdk::cover::CoverImage)>> {
        self.read("storage.playlists.covers", |db| {
            let mut statement = db
                .prepare(
                    "SELECT json_extract(COALESCE(t.value,p.value),'$.source.track.reference.source'),
                            json_extract(COALESCE(t.value,p.value),'$.cover')
                     FROM local_playlist_tracks p
                     LEFT JOIN tracks t ON t.key=p.key
                     WHERE p.playlist_id=?1 AND p.excluded=0
                       AND (COALESCE(json_extract(COALESCE(t.value,p.value),'$.cover.original'),'')<>''
                            OR COALESCE(json_extract(COALESCE(t.value,p.value),'$.cover.reference'),'')<>'')
                     ORDER BY p.position",
                )
                .map_err(|e| e.to_string())?;
            let rows = statement
                .query_map([id], |row| {
                    Ok((row.get::<_, Option<String>>(0)?, row.get::<_, Option<String>>(1)?))
                })
                .map_err(|e| e.to_string())?;
            let mut seen = HashSet::new();
            let mut result = Vec::new();
            for row in rows {
                let (source, Some(raw_cover)) = row.map_err(|e| e.to_string())? else {
                    continue;
                };
                if !seen.insert(raw_cover.clone()) {
                    continue;
                }
                let cover = match serde_json::from_str(&raw_cover) {
                    Ok(cover) => cover,
                    Err(error) => {
                        crate::infrastructure::diagnostics::warn(
                            "storage.playlists.cover_decode",
                            error,
                        );
                        continue;
                    }
                };
                result.push((source, cover));
                if result.len() >= 4 {
                    break;
                }
            }
            Ok(result)
        })
    }

    pub(crate) fn aggregate_playlists(&self) -> AppResult<Vec<Playlist>> {
        self.read("storage.playlists.list", |db| {
            let rows = db
                .prepare(
                    "SELECT CAST(id AS TEXT),name,playlist_type FROM local_playlists ORDER BY id DESC",
                )
                .map_err(|e| e.to_string())?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<(String, String, String)>, _>>()
                .map_err(|e| e.to_string())?;
            rows.into_iter()
                .map(|(id, name, playlist_type)| {
                    playlist_summary(db, id, name, playlist_type_from_db(&playlist_type)?)
                })
                .collect()
        })
    }

    pub(crate) fn aggregate_playlist(&self, id: &str) -> AppResult<Playlist> {
        self.read("storage.playlists.get", |db| {
            let (name, playlist_type) = db
                .query_row(
                    "SELECT name,playlist_type FROM local_playlists WHERE id=?1",
                    [id],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .map_err(|e| e.to_string())?;
            playlist_summary(db, id.into(), name, playlist_type_from_db(&playlist_type)?)
        })
    }

    pub(crate) fn aggregate_contains(&self, id: &str, keys: &[String]) -> AppResult<Vec<bool>> {
        self.read("storage.playlists.contains", |db| {
            playlist_exists(db, id)?;
            let mut statement = db
                .prepare(
                    "SELECT key FROM local_playlist_tracks WHERE playlist_id=?1 AND excluded=0",
                )
                .map_err(|e| e.to_string())?;
            let members = statement
                .query_map([id], |row| row.get::<_, String>(0))
                .map_err(|e| e.to_string())?
                .collect::<Result<HashSet<_>, _>>()
                .map_err(|e| e.to_string())?;
            Ok(keys.iter().map(|key| members.contains(key)).collect())
        })
    }

    pub(crate) fn aggregate_tracks(
        &self,
        id: &str,
        offset: u32,
        excluded: bool,
    ) -> AppResult<ReadPage> {
        self.read("storage.playlists.tracks", |db| {
            let mut statement = db
                .prepare("SELECT COALESCE(t.value,p.value),p.manual,p.remote,CASE WHEN json_extract(COALESCE(t.value,p.value),'$.source.kind')='local' AND NOT EXISTS(SELECT 1 FROM local_origins o WHERE o.key=p.key) THEN '本地歌曲已退出曲库' END FROM local_playlist_tracks p LEFT JOIN tracks t ON t.key=p.key WHERE p.playlist_id=?1 AND p.excluded=?2 ORDER BY p.position,p.key LIMIT 101 OFFSET ?3")
                .map_err(|e| e.to_string())?;
            let rows = statement
                .query_map(params![id, excluded, offset], |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, bool>(1)?,
                        r.get::<_, bool>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            let mut items = Vec::new();
            for row in rows {
                let (value, _manual, remote, unavailable) = row.map_err(|e| e.to_string())?;
                if let Some(value) = value {
                    items.push(Member {
                        track: serde_json::from_str(&value).map_err(|e| e.to_string())?,
                        remote,
                        unavailable,
                    });
                }
            }
            let more = items.len() > 100;
            items.truncate(100);
            Ok(ReadPage { items, more })
        })
    }

    pub(crate) fn aggregate_local_tracks(&self, id: &str, offset: u32) -> AppResult<ReadPage> {
        self.read("storage.playlists.local_tracks", |db| {
            let mut statement = db
                .prepare("SELECT t.value FROM local_playlist_tracks p JOIN visible_local_tracks t ON t.key=p.key WHERE p.playlist_id=?1 AND p.excluded=0 ORDER BY p.position,p.key LIMIT 101 OFFSET ?2")
                .map_err(|e| e.to_string())?;
            let values = statement
                .query_map(params![id, offset], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            let mut items = Vec::new();
            for value in values {
                items.push(Member {
                    track: serde_json::from_str(&value.map_err(|e| e.to_string())?)
                        .map_err(|e| e.to_string())?,
                    remote: false,
                    unavailable: None,
                });
            }
            let more = items.len() > 100;
            items.truncate(100);
            Ok(ReadPage { items, more })
        })
    }

    pub(crate) fn aggregate_playlist_type(&self, id: &str) -> AppResult<PlaylistType> {
        self.read("storage.playlists.type", |db| read_playlist_type_in(db, id))
    }

    pub(crate) fn aggregate_create_local(&self, value: String) -> AppResult<String> {
        self.write("storage.playlists.create_local", |db| {
            let tx = db.transaction().map_err(|e| e.to_string())?;
            let id = create_playlist_row(&tx, &value, PlaylistType::Local)?;
            tx.commit().map_err(|e| e.to_string())?;
            Ok(id)
        })
    }

    pub(crate) fn aggregate_write(&self, request: &Write) -> AppResult<String> {
        self.write("storage.playlists.write", |db| {
            let tx = db.transaction().map_err(|e| e.to_string())?;
            let keys = match request {
                Write::Create { keys, .. }
                | Write::Add { keys, .. }
                | Write::Remove { keys, .. }
                | Write::Reorder { keys, .. } => Some(keys),
                _ => None,
            };
            if keys.is_some_and(|keys| keys.len() > MAX_PLAYLIST_TRACKS) {
                return Err("一次最多处理 10000 首歌曲".into());
            }
            let id = match request {
                Write::Create { name, .. } => create_playlist_row(&tx, name, PlaylistType::Aggregate)?,
                Write::Rename { id, .. }
                | Write::Delete { id }
                | Write::Unlink { id }
                | Write::Add { id, .. }
                | Write::Remove { id, .. }
                | Write::Reorder { id, .. } => {
                    playlist_exists(&tx, id)?;
                    id.clone()
                }
            };
            match request {
                Write::Create { keys, .. } | Write::Add { keys, .. } => {
                    let link = linked_in(&tx, &id)?;
                    let playlist_type = read_playlist_type_in(&tx, &id)?;
                    let first = prepend_position(&tx, &id, keys.len())?;
                    for (index, key) in keys.iter().enumerate() {
                        let value: String = tx
                            .query_row("SELECT value FROM tracks WHERE key=?1", [key], |r| r.get(0))
                            .optional()
                            .map_err(|e| e.to_string())?
                            .or(tx
                                .query_row(
                                    "SELECT value FROM local_playlist_tracks WHERE playlist_id=?1 AND key=?2",
                                    params![id, key],
                                    |r| r.get(0),
                                )
                                .optional()
                                .map_err(|e| e.to_string())?
                                .flatten())
                            .ok_or("歌曲不存在")?;
                        let track: Track = serde_json::from_str(&value).map_err(|e| e.to_string())?;
                        if playlist_type == PlaylistType::Local {
                            if !matches!(&track.source, TrackSource::Local { .. }) {
                                return Err("本地歌单仅支持本地歌曲".into());
                            }
                            let visible: bool = tx
                                .query_row(
                                    "SELECT EXISTS(SELECT 1 FROM visible_local_tracks WHERE key=?1)",
                                    [&track.key],
                                    |r| r.get(0),
                                )
                                .map_err(|e| e.to_string())?;
                            if !visible {
                                return Err("歌曲已退出本地曲库".into());
                            }
                        }
                        let remote = link
                            .as_ref()
                            .is_some_and(|link| link.reference.source.as_str() == track.source_id());
                        tx.execute(
                            "INSERT INTO local_playlist_tracks(playlist_id,key,position,manual,remote,excluded,value) VALUES(?1,?2,?6,?4,?5,0,?3) ON CONFLICT(playlist_id,key) DO UPDATE SET manual=?4,remote=MAX(remote,?5),excluded=0,value=excluded.value",
                            params![id, key, value, !remote, remote, first + index as i64],
                        )
                        .map_err(|e| e.to_string())?;
                    }
                }
                Write::Remove { keys, .. } => {
                    for key in keys {
                        let remote: bool = tx
                            .query_row(
                                "SELECT EXISTS(SELECT 1 FROM local_playlist_tracks WHERE playlist_id=?1 AND key=?2 AND remote=1)",
                                params![id, key],
                                |row| row.get(0),
                            )
                            .map_err(|e| e.to_string())?;
                        if remote {
                            tx.execute(
                                "UPDATE local_playlist_tracks SET excluded=1 WHERE playlist_id=?1 AND key=?2",
                                params![id, key],
                            )
                            .map_err(|e| e.to_string())?;
                        } else {
                            tx.execute(
                                "DELETE FROM local_playlist_tracks WHERE playlist_id=?1 AND key=?2",
                                params![id, key],
                            )
                            .map_err(|e| e.to_string())?;
                        }
                    }
                }
                Write::Rename { name, .. } => {
                    if linked_in(&tx, &id)?.is_some() {
                        return Err("派生歌单名称跟随原歌单，解除关联后可改名".into());
                    }
                    valid_playlist_name(name)?;
                    tx.execute(
                        "UPDATE local_playlists SET name=?1 WHERE id=?2",
                        params![name.trim(), id],
                    )
                    .map_err(|e| e.to_string())?;
                }
                Write::Delete { .. } => {
                    tx.execute(
                        "DELETE FROM local_playlist_tracks WHERE playlist_id=?1",
                        [&id],
                    )
                    .map_err(|e| e.to_string())?;
                    tx.execute("DELETE FROM aggregate_links WHERE playlist_id=?1", [&id])
                        .map_err(|e| e.to_string())?;
                    tx.execute("DELETE FROM local_playlists WHERE id=?1", [&id])
                        .map_err(|e| e.to_string())?;
                }
                Write::Unlink { .. } => {
                    tx.execute("DELETE FROM aggregate_links WHERE playlist_id=?1", [&id])
                        .map_err(|e| e.to_string())?;
                    tx.execute(
                        "DELETE FROM local_playlist_tracks WHERE playlist_id=?1 AND excluded=1",
                        [&id],
                    )
                    .map_err(|e| e.to_string())?;
                    tx.execute(
                        "UPDATE local_playlist_tracks SET manual=1,remote=0 WHERE playlist_id=?1",
                        [&id],
                    )
                    .map_err(|e| e.to_string())?;
                }
                Write::Reorder { keys, .. } => {
                    let current = tx
                        .prepare(
                            "SELECT key FROM local_playlist_tracks WHERE playlist_id=?1 AND excluded=0",
                        )
                        .map_err(|e| e.to_string())?
                        .query_map([&id], |r| r.get::<_, String>(0))
                        .map_err(|e| e.to_string())?
                        .collect::<Result<HashSet<_>, _>>()
                        .map_err(|e| e.to_string())?;
                    let wanted = keys.iter().cloned().collect::<HashSet<_>>();
                    if wanted.len() != keys.len() || wanted != current {
                        return Err("歌单已变化，请重新读取后排序".into());
                    }
                    for (position, key) in keys.iter().enumerate() {
                        tx.execute(
                            "UPDATE local_playlist_tracks SET position=?1 WHERE playlist_id=?2 AND key=?3",
                            params![position as u32, id, key],
                        )
                        .map_err(|e| e.to_string())?;
                    }
                }
            }
            check_capacity(&tx, &id)?;
            tx.commit().map_err(|e| e.to_string())?;
            Ok(id)
        })
    }

    pub(crate) fn aggregate_apply_checked(
        &self,
        id: Option<&str>,
        link: &Link,
        title: &str,
        tracks: &[Track],
        validate: impl Fn() -> AppResult<()>,
    ) -> AppResult<String> {
        if tracks.len() > MAX_PLAYLIST_TRACKS {
            return Err("原歌单超过 10000 首，未应用同步".into());
        }
        self.write("storage.playlists.apply_checked", |db| {
            let tx = db.transaction().map_err(|e| e.to_string())?;
            validate()?;
            let id = if let Some(id) = id {
                playlist_exists(&tx, id)?;
                if read_playlist_type_in(&tx, id)? != PlaylistType::Aggregate {
                    return Err("本地歌单不能关联平台歌单".into());
                }
                let old = linked_in(&tx, id)?.ok_or("关联已解除")?;
                if old.reference != link.reference || old.account != link.account {
                    return Err("同步关联已变化".into());
                }
                id.into()
            } else {
                create_playlist_row(&tx, title, PlaylistType::Aggregate)?
            };
            Store::save_tracks_in(&tx, tracks)?;
            tx.execute(
                "UPDATE local_playlist_tracks SET manual=0 WHERE playlist_id=?1 AND (remote=1 OR json_extract(value,'$.source.track.reference.source')=?2)",
                params![id, link.reference.source.as_str()],
            )
            .map_err(|e| e.to_string())?;
            tx.execute(
                "UPDATE local_playlist_tracks SET remote=0 WHERE playlist_id=?1",
                [&id],
            )
            .map_err(|e| e.to_string())?;
            let first = prepend_position(&tx, &id, tracks.len())?;
            for (index, track) in tracks.iter().enumerate() {
                if index % 100 == 0 {
                    validate()?;
                }
                tx.execute(
                    "INSERT INTO local_playlist_tracks(playlist_id,key,position,manual,remote,excluded,value) VALUES(?1,?2,?4,0,1,0,?3) ON CONFLICT(playlist_id,key) DO UPDATE SET manual=0,remote=1,excluded=local_playlist_tracks.excluded,value=excluded.value",
                    params![
                        id,
                        track.key,
                        serde_json::to_string(track).map_err(|e| e.to_string())?,
                        first + index as i64
                    ],
                )
                .map_err(|e| e.to_string())?;
            }
            tx.execute(
                "DELETE FROM local_playlist_tracks WHERE playlist_id=?1 AND remote=0 AND manual=0",
                [&id],
            )
            .map_err(|e| e.to_string())?;
            check_capacity(&tx, &id)?;
            tx.execute(
                "UPDATE local_playlists SET name=?1 WHERE id=?2",
                params![valid_playlist_name(title)?, id],
            )
            .map_err(|e| e.to_string())?;
            tx.execute(
                "INSERT INTO aggregate_links(playlist_id,source,account,entity,reference,last_success,last_attempt) VALUES(?1,?2,?3,?4,?5,?6,?6) ON CONFLICT(playlist_id) DO UPDATE SET last_success=excluded.last_success,last_attempt=excluded.last_attempt,error=NULL",
                params![
                    id,
                    link.reference.source.as_str(),
                    link.account.id.as_str(),
                    link.reference.id.as_str(),
                    serde_json::to_string(&link.reference).map_err(|e| e.to_string())?,
                    now_seconds()
                ],
            )
            .map_err(|e| e.to_string())?;
            validate()?;
            tx.commit().map_err(|e| e.to_string())?;
            Ok(id)
        })
    }

    pub(crate) fn aggregate_sync_snapshot(&self) -> AppResult<(i64, Vec<SyncPlaylist>)> {
        self.read("storage.playlists.sync_snapshot", |db| {
            let modified_at: i64 = db
                .query_row(
                    "SELECT playlists_modified_at FROM account_sync_state WHERE id=1",
                    [],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?;
            let rows = db
                .prepare(
                    "SELECT CAST(id AS TEXT),name,sync_id FROM local_playlists WHERE playlist_type='aggregate' ORDER BY id",
                )
                .map_err(|e| e.to_string())?
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                })
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            let mut playlists = Vec::with_capacity(rows.len());
            for (local_id, name, sync_id) in rows {
                let Some(sync_id) = sync_id.filter(|value| !value.is_empty()) else {
                    continue;
                };
                let tracks = db
                    .prepare(
                        "SELECT value,remote FROM local_playlist_tracks WHERE playlist_id=?1 AND excluded=0 ORDER BY position,key",
                    )
                    .map_err(|e| e.to_string())?
                    .query_map([&local_id], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
                    })
                    .map_err(|e| e.to_string())?
                    .collect::<Result<Vec<(String, bool)>, _>>()
                    .map_err(|e| e.to_string())?;
                let mut values = Vec::with_capacity(tracks.len());
                for (raw, remote) in tracks {
                    let track: Track = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
                    let mut value = serde_json::to_value(&track).map_err(|e| e.to_string())?;
                    sanitize_cloud_value(&mut value);
                    if remote {
                        if let Some(object) = value.as_object_mut() {
                            object.insert("remote".into(), true.into());
                        }
                    }
                    values.push(value);
                }
                playlists.push(SyncPlaylist {
                    id: sync_id,
                    name,
                    tracks: values,
                    link: Some(linked_in(db, &local_id)?),
                });
            }
            Ok((modified_at, playlists))
        })
    }

    pub(crate) fn aggregate_apply_sync_snapshot(
        &self,
        updated_at: i64,
        playlists: &[SyncPlaylist],
    ) -> AppResult<()> {
        self.write("storage.playlists.apply_sync_snapshot", |db| {
            let tx = db.transaction().map_err(|e| e.to_string())?;
            let mut retained = HashSet::new();
            let mut needs_upload = false;
            for playlist in playlists {
                if playlist.tracks.len() > MAX_PLAYLIST_TRACKS {
                    return Err("云歌单超过 10000 首，未应用同步".into());
                }
                retained.insert(playlist.id.as_str());
                let existing = tx
                    .query_row(
                        "SELECT id FROM local_playlists WHERE sync_id=?1 LIMIT 1",
                        [&playlist.id],
                        |row| row.get::<_, i64>(0),
                    )
                    .optional()
                    .map_err(|e| e.to_string())?;
                let local_id = if let Some(id) = existing {
                    if read_playlist_type_in(&tx, &id.to_string())? != PlaylistType::Aggregate {
                        return Err("云歌单与本地歌单类型冲突".into());
                    }
                    tx.execute(
                        "UPDATE local_playlists SET name=?1 WHERE id=?2",
                        params![valid_playlist_name(&playlist.name)?, id],
                    )
                    .map_err(|e| e.to_string())?;
                    id.to_string()
                } else {
                    tx.execute(
                        "INSERT INTO local_playlists(name,playlist_type,sync_id) VALUES(?1,'aggregate',?2)",
                        params![valid_playlist_name(&playlist.name)?, playlist.id],
                    )
                    .map_err(|e| e.to_string())?;
                    tx.last_insert_rowid().to_string()
                };
                let legacy_remote = if playlist.link.is_none() {
                    tx.prepare("SELECT key,remote FROM local_playlist_tracks WHERE playlist_id=?1")
                        .map_err(|e| e.to_string())?
                        .query_map([&local_id], |row| {
                            Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
                        })
                        .map_err(|e| e.to_string())?
                        .collect::<Result<HashMap<String, bool>, _>>()
                        .map_err(|e| e.to_string())?
                } else {
                    HashMap::new()
                };
                tx.execute(
                    "DELETE FROM local_playlist_tracks WHERE playlist_id=?1",
                    [&local_id],
                )
                .map_err(|e| e.to_string())?;
                match &playlist.link {
                    Some(link) => {
                        tx.execute(
                            "DELETE FROM aggregate_links WHERE playlist_id=?1",
                            [&local_id],
                        )
                        .map_err(|e| e.to_string())?;
                        if let Some(link) = link {
                            tx.execute(
                                "INSERT OR REPLACE INTO aggregate_links(playlist_id,source,account,entity,reference,last_success,last_attempt,error) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                                params![
                                    local_id,
                                    link.reference.source.as_str(),
                                    link.account.id.as_str(),
                                    link.reference.id.as_str(),
                                    serde_json::to_string(&link.reference).map_err(|e| e.to_string())?,
                                    link.last_success,
                                    link.last_attempt,
                                    link.error
                                ],
                            )
                            .map_err(|e| e.to_string())?;
                        }
                    }
                    None => {
                        if linked_in(&tx, &local_id)?.is_some() {
                            needs_upload = true;
                        }
                    }
                }
                let mut position = 0_i64;
                for value in &playlist.tracks {
                    let track: Track =
                        serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
                    let remote = match value.get("remote").and_then(serde_json::Value::as_bool) {
                        Some(remote) => remote,
                        None => {
                            let remote = legacy_remote.get(&track.key).copied().unwrap_or(false);
                            if remote {
                                needs_upload = true;
                            }
                            remote
                        }
                    };
                    let stored_value = match &track.source {
                        TrackSource::Local { .. } => {
                            let Some(existing) = tx
                                .query_row(
                                    "SELECT value FROM tracks WHERE key=?1 AND source='local'",
                                    [&track.key],
                                    |row| row.get::<_, String>(0),
                                )
                                .optional()
                                .map_err(|e| e.to_string())?
                            else {
                                continue;
                            };
                            existing
                        }
                        TrackSource::Online { .. } => {
                            Store::save_tracks_in(&tx, std::slice::from_ref(&track))?;
                            serde_json::to_string(&track).map_err(|e| e.to_string())?
                        }
                    };
                    tx.execute(
                        "INSERT INTO local_playlist_tracks(playlist_id,key,position,manual,remote,excluded,value) VALUES(?1,?2,?3,?4,?5,0,?6)",
                        params![local_id, track.key, position, !remote, remote, stored_value],
                    )
                    .map_err(|e| e.to_string())?;
                    position += 1;
                }
            }
            let aggregate_rows = tx
                .prepare("SELECT id,sync_id FROM local_playlists WHERE playlist_type='aggregate'")
                .map_err(|e| e.to_string())?
                .query_map([], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?))
                })
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            for (id, sync_id) in aggregate_rows {
                if sync_id
                    .as_deref()
                    .is_some_and(|value| retained.contains(value))
                {
                    continue;
                }
                tx.execute(
                    "DELETE FROM local_playlist_tracks WHERE playlist_id=?1",
                    [id],
                )
                .map_err(|e| e.to_string())?;
                tx.execute("DELETE FROM aggregate_links WHERE playlist_id=?1", [id])
                    .map_err(|e| e.to_string())?;
                tx.execute("DELETE FROM local_playlists WHERE id=?1", [id])
                    .map_err(|e| e.to_string())?;
            }
            tx.execute(
                "UPDATE account_sync_state SET playlists_modified_at=?1,synced_playlists_at=?1 WHERE id=1",
                [updated_at],
            )
            .map_err(|e| e.to_string())?;
            if needs_upload {
                tx.execute(
                    "UPDATE account_sync_state SET playlists_modified_at=MAX(playlists_modified_at,?1) WHERE id=1",
                    [now_millis()],
                )
                .map_err(|e| e.to_string())?;
            }
            tx.commit().map_err(|e| e.to_string())
        })
    }

    pub(crate) fn mark_aggregate_sync_attempt(&self, id: &str) -> AppResult<()> {
        self.write("storage.playlists.sync_attempt", |db| {
            db.execute(
                "UPDATE aggregate_links SET last_attempt=?1 WHERE playlist_id=?2",
                params![now_seconds(), id],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
    }

    pub(crate) fn mark_aggregate_sync_result(
        &self,
        id: &str,
        error: Option<&str>,
    ) -> AppResult<()> {
        self.write("storage.playlists.sync_result", |db| {
            db.execute(
                "UPDATE aggregate_links SET last_attempt=?1,error=?2 WHERE playlist_id=?3",
                params![now_seconds(), error, id],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
    }
}

pub(crate) fn initialize_playlists_in(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE INDEX IF NOT EXISTS aggregate_member_order ON local_playlist_tracks(playlist_id,position);
         CREATE TABLE IF NOT EXISTS aggregate_links(playlist_id INTEGER PRIMARY KEY, source TEXT NOT NULL, account TEXT NOT NULL, entity TEXT NOT NULL, reference TEXT NOT NULL, last_success INTEGER NOT NULL DEFAULT 0, last_attempt INTEGER NOT NULL DEFAULT 0, error TEXT, UNIQUE(source,account,entity));",
    )?;
    let format: Option<String> = db
        .query_row(
            "SELECT value FROM settings WHERE key='aggregateSyncSnapshotFormat'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if format.as_deref() != Some("2") {
        db.execute_batch(
            "INSERT INTO settings(key,value) VALUES('aggregateSyncSnapshotFormat','2')
               ON CONFLICT(key) DO UPDATE SET value=excluded.value;
             UPDATE account_sync_state SET playlists_modified_at=MAX(playlists_modified_at,CAST((julianday('now')-2440587.5)*86400000 AS INTEGER))
               WHERE id=1 AND EXISTS(SELECT 1 FROM aggregate_links);",
        )?;
    }
    Ok(())
}
