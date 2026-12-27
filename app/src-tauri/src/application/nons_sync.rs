use crate::{
    aggregate::{self, SyncPlaylist},
    application::{
        nons_account::{api_error, required_token},
        Backend,
    },
    model::AppResult,
    storage::Store,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, time::Duration};
use tauri::{AppHandle, Emitter, State};

const API_BASE_URL: &str = "https://nons-api.miaoyww.top";
const DEVICE_KEY: &str = "anonymousInstallationId";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ListeningDay {
    day: String,
    plays: i64,
    seconds: i64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccountSyncSnapshot {
    playlists_updated_at: i64,
    listening_days: Vec<ListeningDay>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SyncRequest {
    device_id: String,
    playlists_updated_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    playlists: Option<Vec<SyncPlaylist>>,
    days: Vec<ListeningDay>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncResponse {
    direction: String,
    playlists_updated_at: i64,
    listening_updated_at: i64,
    #[serde(default)]
    playlists: Option<Vec<SyncPlaylist>>,
    listening_days: Vec<ListeningDay>,
}

#[derive(Clone, Copy)]
struct LocalSyncState {
    playlists_modified_at: i64,
    listening_modified_at: i64,
    synced_playlists_at: i64,
}

fn device_id(store: &Store) -> AppResult<String> {
    if let Some(value) = store.setting(DEVICE_KEY)? {
        if uuid::Uuid::parse_str(&value).is_ok() {
            return Ok(value);
        }
    }
    let value = uuid::Uuid::new_v4().to_string();
    store.set_setting(DEVICE_KEY, &value)?;
    Ok(value)
}

fn local_sync_state(store: &Store) -> AppResult<LocalSyncState> {
    store
        .write_conn()
        .lock()
        .map_err(|_| "曲库锁不可用")?
        .query_row(
            "SELECT playlists_modified_at,listening_modified_at,synced_playlists_at FROM account_sync_state WHERE id=1",
            [],
            |row| {
                Ok(LocalSyncState {
                    playlists_modified_at: row.get(0)?,
                    listening_modified_at: row.get(1)?,
                    synced_playlists_at: row.get(2)?,
                })
            },
        )
        .map_err(|e| e.to_string())
}

fn mark_synced(
    store: &Store,
    playlists_captured: i64,
    listening_captured: i64,
    playlists_updated_at: i64,
    listening_updated_at: i64,
    include_playlists: bool,
) -> AppResult<()> {
    let db = store.write_conn().lock().map_err(|_| "曲库锁不可用")?;
    if include_playlists {
        db.execute(
            "UPDATE account_sync_state SET
               playlists_modified_at=CASE WHEN playlists_modified_at=?1 THEN ?3 ELSE playlists_modified_at END,
               synced_playlists_at=MAX(synced_playlists_at,?3),
               listening_modified_at=CASE WHEN listening_modified_at=?2 THEN ?4 ELSE listening_modified_at END,
               synced_listening_at=MAX(synced_listening_at,?4)
             WHERE id=1",
            rusqlite::params![
                playlists_captured,
                listening_captured,
                playlists_updated_at,
                listening_updated_at
            ],
        )
        .map_err(|e| e.to_string())?;
    } else {
        db.execute(
            "UPDATE account_sync_state SET
               listening_modified_at=CASE WHEN listening_modified_at=?1 THEN ?2 ELSE listening_modified_at END,
               synced_listening_at=MAX(synced_listening_at,?2)
             WHERE id=1",
            rusqlite::params![listening_captured, listening_updated_at],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn listening_days(store: &Store) -> AppResult<Vec<ListeningDay>> {
    let db = store.write_conn().lock().map_err(|_| "曲库锁不可用")?;
    let mut days: BTreeMap<String, (i64, i64)> = BTreeMap::new();
    let plays = db
        .prepare(
            "SELECT date(started_at,'unixepoch','localtime') AS day,COUNT(*) FROM playback_history GROUP BY day ORDER BY day",
        )
        .map_err(|e| e.to_string())?
        .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    for (day, count) in plays {
        if !day.is_empty() {
            days.entry(day).or_default().0 = count;
        }
    }
    let seconds = db
        .prepare("SELECT day,seconds FROM listening_days ORDER BY day")
        .map_err(|e| e.to_string())?
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    for (day, value) in seconds {
        days.entry(day).or_default().1 = value;
    }
    let mut values = days
        .into_iter()
        .map(|(day, (plays, seconds))| ListeningDay {
            day,
            plays: plays.clamp(0, 100_000),
            seconds: seconds.clamp(0, 86_400),
        })
        .collect::<Vec<_>>();
    if values.len() > 5000 {
        values = values.split_off(values.len() - 5000);
    }
    Ok(values)
}

fn emit_snapshot(app: &AppHandle, snapshot: &AccountSyncSnapshot) {
    if let Err(error) = app.emit("account-sync-updated", snapshot) {
        log::warn!(target: "nons::account", "sync_snapshot_emit_failed reason={error}");
    }
}

#[tauri::command]
pub(crate) async fn account_sync(
    app: AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<AccountSyncSnapshot> {
    let token = required_token()?;
    let store = backend.store.clone();
    let device = device_id(&store)?;
    let local = local_sync_state(&store)?;
    let include_playlists = local.playlists_modified_at > local.synced_playlists_at;
    let (playlists_modified_at, playlists) = if include_playlists {
        let (timestamp, playlists) = aggregate::sync_snapshot(&store)?;
        (timestamp, Some(playlists))
    } else {
        (local.playlists_modified_at, None)
    };
    let days = listening_days(&store)?;
    let request = SyncRequest {
        device_id: device,
        playlists_updated_at: playlists_modified_at,
        playlists,
        days,
    };
    let client = crate::infrastructure::http::client_builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| {
            crate::infrastructure::diagnostics::warn_error("nons_account.sync_client", &error);
            "无法初始化账号同步网络".to_owned()
        })?;
    let response = client
        .post(format!("{API_BASE_URL}/v1/account/sync"))
        .bearer_auth(token)
        .json(&request)
        .send()
        .await
        .map_err(|error| {
            crate::infrastructure::diagnostics::warn_error("nons_account.sync", &error);
            "无法连接 Nons 账号同步服务，请稍后重试".to_owned()
        })?;
    let status = response.status();
    let body = response.text().await.map_err(|error| {
        crate::infrastructure::diagnostics::warn_error("nons_account.sync_body", &error);
        "读取账号同步响应失败".to_owned()
    })?;
    if !status.is_success() {
        log::warn!(target: "nons::account", "sync_rejected status={}", status.as_u16());
        return Err(api_error(status, &body));
    }
    let result: SyncResponse = serde_json::from_str(&body).map_err(|error| {
        log::warn!(target: "nons::account", "sync_decode_failed reason={error}");
        "账号同步响应无效".to_owned()
    })?;
    if result.direction == "downloaded" {
        aggregate::apply_sync_snapshot(
            &store,
            result.playlists_updated_at,
            result.playlists.as_deref().unwrap_or(&[]),
        )?;
        mark_synced(
            &store,
            playlists_modified_at,
            local.listening_modified_at,
            result.playlists_updated_at,
            result.listening_updated_at,
            false,
        )?;
        if let Err(error) = app.emit("aggregate-playlist-updated", ()) {
            crate::infrastructure::diagnostics::warn("account_sync.aggregate_emit", error);
        }
    } else {
        mark_synced(
            &store,
            playlists_modified_at,
            local.listening_modified_at,
            result.playlists_updated_at,
            result.listening_updated_at,
            true,
        )?;
    }
    let snapshot = AccountSyncSnapshot {
        playlists_updated_at: result.playlists_updated_at,
        listening_days: result.listening_days,
    };
    emit_snapshot(&app, &snapshot);
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listening_days_merge_local_plays_and_seconds_with_bounds() {
        let store = Store::open(&tempfile::tempdir().unwrap().path().join("sync.db")).unwrap();
        {
            let db = store.write_conn().lock().unwrap();
            db.execute_batch(
                "INSERT INTO playback_history(instance_id,track_key,source,title,artist,album,started_at) VALUES
                 ('a','k','local','T','A','B',1700000000),
                 ('b','k','local','T','A','B',1700000001),
                 ('c','k','local','T','A','B',1700086400);
                 INSERT INTO listening_days(day,seconds) VALUES(date(1700000000,'unixepoch','localtime'),120000);",
            )
            .unwrap();
        }
        let days = listening_days(&store).unwrap();
        assert_eq!(days.len(), 2);
        let first = days.iter().find(|item| item.plays == 2).unwrap();
        assert_eq!(first.seconds, 86_400);
    }
}
