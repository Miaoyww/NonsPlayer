use crate::music::{account::AccountRef, identity::EntityRef};
use crate::{
    model::{AppResult, Track, TrackSource},
    storage::{now_millis, now_seconds, Store},
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub(crate) const MAX_TRACKS: usize = 10000;
pub(crate) fn queue(store: &Store, id: &str) -> AppResult<(Vec<Track>, u32)> {
    let db = store.write_conn().lock().map_err(|_| "曲库锁不可用")?;
    exists(&db, id)?;
    let mut statement = db.prepare("SELECT COALESCE(t.value,p.value), CASE WHEN json_extract(COALESCE(t.value,p.value),'$.source.kind')='local' AND NOT EXISTS(SELECT 1 FROM local_origins o WHERE o.key=p.key) THEN 1 ELSE 0 END FROM local_playlist_tracks p LEFT JOIN tracks t ON t.key=p.key WHERE p.playlist_id=?1 AND p.excluded=0 ORDER BY p.position,p.key LIMIT 10001").map_err(|e|e.to_string())?;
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
    if tracks.len() + skipped as usize > MAX_TRACKS {
        return Err("歌单超过 10000 首".into());
    }
    Ok((tracks, skipped))
}
pub(crate) fn initialize(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch("CREATE INDEX IF NOT EXISTS aggregate_member_order ON local_playlist_tracks(playlist_id,position);
        CREATE TABLE IF NOT EXISTS aggregate_links(playlist_id INTEGER PRIMARY KEY, source TEXT NOT NULL, account TEXT NOT NULL, entity TEXT NOT NULL, reference TEXT NOT NULL, last_success INTEGER NOT NULL DEFAULT 0, last_attempt INTEGER NOT NULL DEFAULT 0, error TEXT, UNIQUE(source,account,entity));")?;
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
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    pub reference: EntityRef,
    pub account: AccountRef,
    pub last_success: i64,
    pub last_attempt: i64,
    pub error: Option<String>,
}
#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PlaylistType {
    Local,
    Aggregate,
}
impl PlaylistType {
    fn from_db(value: &str) -> AppResult<Self> {
        match value {
            "local" => Ok(Self::Local),
            "aggregate" => Ok(Self::Aggregate),
            _ => Err("歌单类型无效".into()),
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub playlist_type: PlaylistType,
    pub covers: Vec<String>,
    pub track_count: u32,
    pub link: Option<Link>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub track: Track,
    pub remote: bool,
    pub unavailable: Option<String>,
}
#[derive(Serialize)]
pub struct ReadPage {
    pub items: Vec<Member>,
    pub more: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncPlaylist {
    pub id: String,
    pub name: String,
    pub tracks: Vec<serde_json::Value>,
    #[serde(default, deserialize_with = "deserialize_sync_link")]
    pub link: Option<Option<Link>>,
}
fn deserialize_sync_link<'de, D>(deserializer: D) -> Result<Option<Option<Link>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<Link>::deserialize(deserializer).map(Some)
}
#[derive(Deserialize)]
#[serde(
    tag = "operation",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Write {
    Create {
        name: String,
        #[serde(default)]
        keys: Vec<String>,
    },
    Rename {
        id: String,
        name: String,
    },
    Delete {
        id: String,
    },
    Unlink {
        id: String,
    },
    Add {
        id: String,
        keys: Vec<String>,
    },
    Remove {
        id: String,
        keys: Vec<String>,
    },
    Reorder {
        id: String,
        keys: Vec<String>,
    },
}
fn name(value: &str) -> AppResult<&str> {
    let v = value.trim();
    if v.is_empty() || v.chars().count() > 100 {
        Err("歌单名称需要 1–100 个字符".into())
    } else {
        Ok(v)
    }
}
pub(crate) fn linked(db: &Connection, id: &str) -> AppResult<Option<Link>> {
    db.query_row("SELECT reference,source,account,last_success,last_attempt,error FROM aggregate_links WHERE playlist_id=?1", [id], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).optional().map_err(|e|e.to_string())?.map(|(reference,source,account,last_success,last_attempt,error)| Ok(Link {reference:serde_json::from_str(&reference).map_err(|e|e.to_string())?,account:AccountRef{source:source.try_into().map_err(|e:crate::music::MusicError|e.to_string())?,id:account.try_into().map_err(|e:crate::music::MusicError|e.to_string())?},last_success,last_attempt,error})).transpose()
}
fn summary(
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
            let covers=db.prepare("SELECT DISTINCT json_extract(COALESCE(t.value,p.value),'$.cover.original') FROM local_playlist_tracks p LEFT JOIN tracks t ON t.key=p.key WHERE p.playlist_id=?1 AND p.excluded=0 AND COALESCE(json_extract(COALESCE(t.value,p.value),'$.cover.original'),'')<>'' ORDER BY p.position LIMIT 4").map_err(|e|e.to_string())?.query_map([&id],|r|r.get(0)).map_err(|e|e.to_string())?.collect::<Result<Vec<_>,_>>().map_err(|e|e.to_string())?;
            (track_count, covers)
        }
    };
    Ok(Playlist {
        link: linked(db, &id)?,
        id,
        name,
        playlist_type,
        covers,
        track_count,
    })
}
pub(crate) fn playlists(store: &Store) -> AppResult<Vec<Playlist>> {
    let db = store.write_conn().lock().map_err(|_| "曲库锁不可用")?;
    let rows = db
        .prepare("SELECT CAST(id AS TEXT),name,playlist_type FROM local_playlists ORDER BY id DESC")
        .map_err(|e| e.to_string())?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<(String, String, String)>, _>>()
        .map_err(|e| e.to_string())?;
    rows.into_iter()
        .map(|(id, name, playlist_type)| {
            summary(&db, id, name, PlaylistType::from_db(&playlist_type)?)
        })
        .collect()
}
pub(crate) fn playlist(store: &Store, id: &str) -> AppResult<Playlist> {
    let db = store.write_conn().lock().map_err(|_| "曲库锁不可用")?;
    let (name, playlist_type) = db
        .query_row(
            "SELECT name,playlist_type FROM local_playlists WHERE id=?1",
            [id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .map_err(|e| e.to_string())?;
    summary(&db, id.into(), name, PlaylistType::from_db(&playlist_type)?)
}
pub(crate) fn contains(store: &Store, id: &str, keys: &[String]) -> AppResult<Vec<bool>> {
    let db = store.write_conn().lock().map_err(|_| "曲库锁不可用")?;
    exists(&db, id)?;
    let mut statement = db
        .prepare("SELECT key FROM local_playlist_tracks WHERE playlist_id=?1 AND excluded=0")
        .map_err(|e| e.to_string())?;
    let members = statement
        .query_map([id], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<HashSet<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(keys.iter().map(|key| members.contains(key)).collect())
}
pub(crate) fn tracks(store: &Store, id: &str, offset: u32, excluded: bool) -> AppResult<ReadPage> {
    let db = store.write_conn().lock().map_err(|_| "曲库锁不可用")?;
    let mut statement=db.prepare("SELECT COALESCE(t.value,p.value),p.manual,p.remote,CASE WHEN json_extract(COALESCE(t.value,p.value),'$.source.kind')='local' AND NOT EXISTS(SELECT 1 FROM local_origins o WHERE o.key=p.key) THEN '本地歌曲已退出曲库' END FROM local_playlist_tracks p LEFT JOIN tracks t ON t.key=p.key WHERE p.playlist_id=?1 AND p.excluded=?2 ORDER BY p.position,p.key LIMIT 101 OFFSET ?3").map_err(|e|e.to_string())?;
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
}
pub(crate) fn local_tracks(store: &Store, id: &str, offset: u32) -> AppResult<ReadPage> {
    let db = store.write_conn().lock().map_err(|_| "曲库锁不可用")?;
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
}
fn exists(db: &Connection, id: &str) -> AppResult<()> {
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
fn read_playlist_type(db: &Connection, id: &str) -> AppResult<PlaylistType> {
    let value: String = db
        .query_row(
            "SELECT playlist_type FROM local_playlists WHERE id=?1",
            [id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    PlaylistType::from_db(&value)
}
pub(crate) fn playlist_type(store: &Store, id: &str) -> AppResult<PlaylistType> {
    let db = store.write_conn().lock().map_err(|_| "曲库锁不可用")?;
    read_playlist_type(&db, id)
}
fn capacity(db: &Connection, id: &str) -> AppResult<()> {
    let count: u32 = db
        .query_row(
            "SELECT COUNT(*) FROM local_playlist_tracks WHERE playlist_id=?1 AND excluded=0",
            [id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if count as usize > MAX_TRACKS {
        Err("一个歌单最多保存 10000 首歌曲".into())
    } else {
        Ok(())
    }
}
fn create(db: &Connection, value: &str, playlist_type: PlaylistType) -> AppResult<String> {
    let count: u32 = db
        .query_row("SELECT COUNT(*) FROM local_playlists", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if count >= 200 {
        return Err("最多创建 200 个歌单".into());
    }
    db.execute(
        "INSERT INTO local_playlists(name,playlist_type,sync_id) VALUES(?1,?2,?3)",
        params![
            name(value)?,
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
pub(crate) fn create_local(store: &Store, value: String) -> AppResult<String> {
    let mut db = store.write_conn().lock().map_err(|_| "曲库锁不可用")?;
    let tx = db.transaction().map_err(|e| e.to_string())?;
    let id = create(&tx, &value, PlaylistType::Local)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(id)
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

pub(crate) fn write(store: &Store, request: &Write) -> AppResult<String> {
    let mut db = store.write_conn().lock().map_err(|_| "曲库锁不可用")?;
    let tx = db.transaction().map_err(|e| e.to_string())?;
    let keys = match request {
        Write::Create { keys, .. }
        | Write::Add { keys, .. }
        | Write::Remove { keys, .. }
        | Write::Reorder { keys, .. } => Some(keys),
        _ => None,
    };
    if keys.is_some_and(|keys| keys.len() > MAX_TRACKS) {
        return Err("一次最多处理 10000 首歌曲".into());
    }
    let id = match request {
        Write::Create { name, .. } => create(&tx, name, PlaylistType::Aggregate)?,
        Write::Rename { id, .. }
        | Write::Delete { id }
        | Write::Unlink { id }
        | Write::Add { id, .. }
        | Write::Remove { id, .. }
        | Write::Reorder { id, .. } => {
            exists(&tx, id)?;
            id.clone()
        }
    };
    match request {
        Write::Create { keys, .. } | Write::Add { keys, .. } => {
            let link = linked(&tx, &id)?;
            let playlist_type = read_playlist_type(&tx, &id)?;
            // Prepend new members as one ordered batch; conflicts retain their existing position.
            let first = prepend_position(&tx, &id, keys.len())?;
            for (index, key) in keys.iter().enumerate() {
                let value:String=tx.query_row("SELECT value FROM tracks WHERE key=?1",[key],|r|r.get(0)).optional().map_err(|e|e.to_string())?.or(tx.query_row("SELECT value FROM local_playlist_tracks WHERE playlist_id=?1 AND key=?2",params![id,key],|r|r.get(0)).optional().map_err(|e|e.to_string())?.flatten()).ok_or("歌曲不存在")?;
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
                tx.execute("INSERT INTO local_playlist_tracks(playlist_id,key,position,manual,remote,excluded,value) VALUES(?1,?2,?6,?4,?5,0,?3) ON CONFLICT(playlist_id,key) DO UPDATE SET manual=?4,remote=MAX(remote,?5),excluded=0,value=excluded.value",params![id,key,value,!remote,remote,first + index as i64]).map_err(|e|e.to_string())?;
            }
        }
        Write::Remove { keys, .. } => {
            for key in keys {
                let remote: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM local_playlist_tracks WHERE playlist_id=?1 AND key=?2 AND remote=1)",params![id,key],|row| row.get(0)).map_err(|e|e.to_string())?;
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
            if linked(&tx, &id)?.is_some() {
                return Err("派生歌单名称跟随原歌单，解除关联后可改名".into());
            }
            tx.execute(
                "UPDATE local_playlists SET name=?1 WHERE id=?2",
                params![name.trim(), id],
            )
            .map_err(|e| e.to_string())?;
            self::name(name)?;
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
    capacity(&tx, &id)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(id)
}
#[cfg(test)]
pub(crate) fn apply(
    store: &Store,
    id: Option<&str>,
    link: &Link,
    title: &str,
    tracks: &[Track],
) -> AppResult<String> {
    apply_checked(store, id, link, title, tracks, || Ok(()))
}
pub(crate) fn apply_checked(
    store: &Store,
    id: Option<&str>,
    link: &Link,
    title: &str,
    tracks: &[Track],
    validate: impl Fn() -> AppResult<()>,
) -> AppResult<String> {
    if tracks.len() > MAX_TRACKS {
        return Err("原歌单超过 10000 首，未应用同步".into());
    }
    let mut db = store.write_conn().lock().map_err(|_| "曲库锁不可用")?;
    let tx = db.transaction().map_err(|e| e.to_string())?;
    validate()?;
    let id = if let Some(id) = id {
        exists(&tx, id)?;
        if read_playlist_type(&tx, id)? != PlaylistType::Aggregate {
            return Err("本地歌单不能关联平台歌单".into());
        }
        let old = linked(&tx, id)?.ok_or("关联已解除")?;
        if old.reference != link.reference || old.account != link.account {
            return Err("同步关联已变化".into());
        }
        id.into()
    } else {
        create(&tx, title, PlaylistType::Aggregate)?
    };
    Store::save_tracks_in(&tx, tracks)?;
    tx.execute(
        "UPDATE local_playlist_tracks SET manual=0 WHERE playlist_id=?1 AND (remote=1 OR json_extract(value,'$.source.track.reference.source')=?2)",
        params![id,link.reference.source.as_str()],
    ).map_err(|e|e.to_string())?;
    tx.execute(
        "UPDATE local_playlist_tracks SET remote=0 WHERE playlist_id=?1",
        [&id],
    )
    .map_err(|e| e.to_string())?;
    // New members keep source order at the top; existing members keep their local positions.
    let first = prepend_position(&tx, &id, tracks.len())?;
    for (index, track) in tracks.iter().enumerate() {
        if index % 100 == 0 {
            validate()?;
        }
        tx.execute("INSERT INTO local_playlist_tracks(playlist_id,key,position,manual,remote,excluded,value) VALUES(?1,?2,?4,0,1,0,?3) ON CONFLICT(playlist_id,key) DO UPDATE SET manual=0,remote=1,excluded=local_playlist_tracks.excluded,value=excluded.value",params![id,track.key,serde_json::to_string(track).map_err(|e|e.to_string())?,first + index as i64]).map_err(|e|e.to_string())?;
    }
    tx.execute(
        "DELETE FROM local_playlist_tracks WHERE playlist_id=?1 AND remote=0 AND manual=0",
        [&id],
    )
    .map_err(|e| e.to_string())?;
    capacity(&tx, &id)?;
    tx.execute(
        "UPDATE local_playlists SET name=?1 WHERE id=?2",
        params![name(title)?, id],
    )
    .map_err(|e| e.to_string())?;
    tx.execute("INSERT INTO aggregate_links(playlist_id,source,account,entity,reference,last_success,last_attempt) VALUES(?1,?2,?3,?4,?5,?6,?6) ON CONFLICT(playlist_id) DO UPDATE SET last_success=excluded.last_success,last_attempt=excluded.last_attempt,error=NULL",params![id,link.reference.source.as_str(),link.account.id.as_str(),link.reference.id.as_str(),serde_json::to_string(&link.reference).map_err(|e|e.to_string())?,now_seconds()]).map_err(|e|e.to_string())?;
    validate()?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(id)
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

pub(crate) fn sync_snapshot(store: &Store) -> AppResult<(i64, Vec<SyncPlaylist>)> {
    let db = store.write_conn().lock().map_err(|_| "曲库锁不可用")?;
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
            link: Some(linked(&db, &local_id)?),
        });
    }
    Ok((modified_at, playlists))
}

pub(crate) fn apply_sync_snapshot(
    store: &Store,
    updated_at: i64,
    playlists: &[SyncPlaylist],
) -> AppResult<()> {
    let mut db = store.write_conn().lock().map_err(|_| "曲库锁不可用")?;
    let tx = db.transaction().map_err(|e| e.to_string())?;
    let mut retained = HashSet::new();
    let mut needs_upload = false;
    for playlist in playlists {
        if playlist.tracks.len() > MAX_TRACKS {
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
            if read_playlist_type(&tx, &id.to_string())? != PlaylistType::Aggregate {
                return Err("云歌单与本地歌单类型冲突".into());
            }
            tx.execute(
                "UPDATE local_playlists SET name=?1 WHERE id=?2",
                params![name(&playlist.name)?, id],
            )
            .map_err(|e| e.to_string())?;
            id.to_string()
        } else {
            tx.execute(
                "INSERT INTO local_playlists(name,playlist_type,sync_id) VALUES(?1,'aggregate',?2)",
                params![name(&playlist.name)?, playlist.id],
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
                if linked(&tx, &local_id)?.is_some() {
                    needs_upload = true;
                }
            }
        }
        let mut position = 0_i64;
        for value in &playlist.tracks {
            let track: Track = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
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
}
