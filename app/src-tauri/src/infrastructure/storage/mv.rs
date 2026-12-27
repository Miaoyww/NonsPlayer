use super::*;
use crate::infrastructure::error::{AppError, TypedResult};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TrackMvLink {
    Adapter {
        source: String,
        mv_id: String,
        title: String,
        offset_ms: i64,
    },
    Local {
        path: String,
        offset_ms: i64,
    },
}

impl Store {
    #[allow(dead_code)]
    pub fn track_mv_link(&self, key: &str) -> TypedResult<Option<TrackMvLink>> {
        self.read_typed("storage.track_mv_link", |db| {
            db.query_row(
                "SELECT kind, source, mv_id, local_path, title, offset_ms
                 FROM track_mv_links WHERE track_key=?1",
                [key],
                |row| {
                    let kind: String = row.get(0)?;
                    let source: Option<String> = row.get(1)?;
                    let mv_id: Option<String> = row.get(2)?;
                    let local_path: Option<String> = row.get(3)?;
                    let title: String = row.get(4)?;
                    let offset_ms: i64 = row.get(5)?;
                    Ok((kind, source, mv_id, local_path, title, offset_ms))
                },
            )
            .optional()?
            .map(
                |(kind, source, mv_id, local_path, title, offset_ms)| match kind.as_str() {
                    "adapter" => Ok(TrackMvLink::Adapter {
                        source: source.unwrap_or_default(),
                        mv_id: mv_id.unwrap_or_default(),
                        title,
                        offset_ms,
                    }),
                    "local" => Ok(TrackMvLink::Local {
                        path: local_path.unwrap_or_default(),
                        offset_ms,
                    }),
                    other => Err(AppError::Storage(format!("未知 MV 关联类型: {other}"))),
                },
            )
            .transpose()
        })
    }

    pub fn local_mv_link(&self, key: &str) -> AppResult<Option<LocalMvLink>> {
        self.read("storage.local_mv_link", |db| {
            db.query_row(
                "SELECT local_path, offset_ms FROM track_mv_links WHERE track_key=?1 AND kind='local'",
                [key],
                |row| {
                    Ok(LocalMvLink {
                        path: row.get::<_, Option<String>>(0)?.unwrap_or_default(),
                        offset_ms: row.get(1)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())
        })
    }

    pub fn link_local_mv(&self, key: &str, path: &str) -> AppResult<()> {
        self.write("storage.link_local_mv", |db| {
            db.execute(
                "INSERT INTO track_mv_links(track_key,kind,source,mv_id,local_path,title,offset_ms,updated_at)
                 VALUES(?1,'local',NULL,NULL,?2,'',0,?3)
                 ON CONFLICT(track_key) DO UPDATE SET
                   kind='local',
                   source=NULL,
                   mv_id=NULL,
                   local_path=excluded.local_path,
                   title='',
                   offset_ms=0,
                   updated_at=excluded.updated_at",
                params![key, path, now_seconds()],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
    }

    pub fn set_local_mv_offset(&self, key: &str, offset_ms: i64) -> AppResult<()> {
        let updated = self.write("storage.set_local_mv_offset", |db| {
            db.execute(
                "UPDATE track_mv_links SET offset_ms=?2,updated_at=?3 WHERE track_key=?1 AND kind='local'",
                params![key, offset_ms, now_seconds()],
            )
            .map_err(|e| e.to_string())
        })?;
        if updated == 0 {
            return Err("本地 MV 关联不存在".into());
        }
        Ok(())
    }

    pub fn mv_link(&self, key: &str) -> AppResult<Option<MvLink>> {
        self.read("storage.mv_link", |db| {
            db.query_row(
                "SELECT source, mv_id, title, offset_ms FROM track_mv_links WHERE track_key=?1 AND kind='adapter'",
                [key],
                |row| {
                    Ok(MvLink {
                        source: row.get::<_, Option<String>>(0)?.unwrap_or_default(),
                        mv_id: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                        title: row.get(2)?,
                        offset_ms: row.get(3)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())
        })
    }

    pub fn link_mv(&self, key: &str, source: &str, mv_id: &str, title: &str) -> AppResult<()> {
        self.write("storage.link_mv", |db| {
            db.execute(
                "INSERT INTO track_mv_links(track_key,kind,source,mv_id,local_path,title,offset_ms,updated_at)
                 VALUES(?1,'adapter',?2,?3,NULL,?4,0,?5)
                 ON CONFLICT(track_key) DO UPDATE SET
                   kind='adapter',
                   source=excluded.source,
                   mv_id=excluded.mv_id,
                   local_path=NULL,
                   title=excluded.title,
                   offset_ms=0,
                   updated_at=excluded.updated_at",
                params![key, source, mv_id, title, now_seconds()],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
    }

    pub fn unlink_mv(&self, key: &str) -> AppResult<()> {
        self.write("storage.unlink_mv", |db| {
            db.execute("DELETE FROM track_mv_links WHERE track_key=?1", [key])
                .map_err(|e| e.to_string())?;
            Ok(())
        })
    }

    pub fn set_mv_offset(&self, key: &str, offset_ms: i64) -> AppResult<()> {
        let updated = self.write("storage.set_mv_offset", |db| {
            db.execute(
                "UPDATE track_mv_links SET offset_ms=?2,updated_at=?3 WHERE track_key=?1 AND kind='adapter'",
                params![key, offset_ms, now_seconds()],
            )
            .map_err(|e| e.to_string())
        })?;
        if updated == 0 {
            return Err("MV 关联不存在".into());
        }
        Ok(())
    }

    pub fn saved_mv(&self, source: &str, mv_id: &str) -> AppResult<Option<String>> {
        self.read("storage.saved_mv", |db| {
            db.query_row(
                "SELECT path FROM saved_mvs WHERE source=?1 AND mv_id=?2",
                params![source, mv_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())
        })
    }

    pub fn save_mv(&self, source: &str, mv_id: &str, path: &str, bytes: u64) -> AppResult<()> {
        self.write("storage.save_mv", |db| {
            db.execute(
                "INSERT INTO saved_mvs(source,mv_id,path,bytes,updated_at) VALUES(?1,?2,?3,?4,?5)
                 ON CONFLICT(source,mv_id) DO UPDATE SET path=excluded.path,bytes=excluded.bytes,updated_at=excluded.updated_at",
                params![source, mv_id, path, bytes as i64, now_seconds()],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
    }

    pub fn remove_saved_mv(&self, source: &str, mv_id: &str) -> AppResult<()> {
        self.write("storage.remove_saved_mv", |db| {
            db.execute(
                "DELETE FROM saved_mvs WHERE source=?1 AND mv_id=?2",
                params![source, mv_id],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
    }
}
