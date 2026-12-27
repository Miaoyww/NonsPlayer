use crate::{
    aggregate::{self, SyncPlaylist},
    application::{
        nons_account::{api_error, required_token},
        Backend,
    },
    infrastructure::storage::{ListeningDay, LocalSyncState},
    model::AppResult,
    storage::Store,
};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};

const API_BASE_URL: &str = "https://nons-api.miaoyww.top";
const DEVICE_KEY: &str = "anonymousInstallationId";

#[derive(Clone, Debug, Serialize, specta::Type)]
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
    store.local_sync_state()
}

fn mark_synced(
    store: &Store,
    playlists_captured: i64,
    listening_captured: i64,
    playlists_updated_at: i64,
    listening_updated_at: i64,
    include_playlists: bool,
) -> AppResult<()> {
    store.mark_account_synced(
        playlists_captured,
        listening_captured,
        playlists_updated_at,
        listening_updated_at,
        include_playlists,
    )
}

fn listening_days(store: &Store) -> AppResult<Vec<ListeningDay>> {
    store.listening_days()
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
    let prep_store = store.clone();
    let (local, playlists_modified_at, request) =
        tauri::async_runtime::spawn_blocking(move || -> AppResult<_> {
            let device = device_id(&prep_store)?;
            let local = local_sync_state(&prep_store)?;
            let include_playlists = local.playlists_modified_at > local.synced_playlists_at;
            let (playlists_modified_at, playlists) = if include_playlists {
                let (timestamp, playlists) = aggregate::sync_snapshot(&prep_store)?;
                (timestamp, Some(playlists))
            } else {
                (local.playlists_modified_at, None)
            };
            let days = listening_days(&prep_store)?;
            Ok((
                local,
                playlists_modified_at,
                SyncRequest {
                    device_id: device,
                    playlists_updated_at: playlists_modified_at,
                    playlists,
                    days,
                },
            ))
        })
        .await
        .map_err(|error| error.to_string())??;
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
    let downloaded = result.direction == "downloaded";
    let playlists_updated_at = result.playlists_updated_at;
    let listening_updated_at = result.listening_updated_at;
    let listening_modified_at = local.listening_modified_at;
    let remote_playlists = result.playlists;
    let apply_store = store.clone();
    tauri::async_runtime::spawn_blocking(move || -> AppResult<()> {
        if downloaded {
            aggregate::apply_sync_snapshot(
                &apply_store,
                playlists_updated_at,
                remote_playlists.as_deref().unwrap_or(&[]),
            )?;
            mark_synced(
                &apply_store,
                playlists_modified_at,
                listening_modified_at,
                playlists_updated_at,
                listening_updated_at,
                false,
            )?;
        } else {
            mark_synced(
                &apply_store,
                playlists_modified_at,
                listening_modified_at,
                playlists_updated_at,
                listening_updated_at,
                true,
            )?;
        }
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())??;
    if downloaded {
        if let Err(error) = app.emit("aggregate-playlist-updated", ()) {
            crate::infrastructure::diagnostics::warn("account_sync.aggregate_emit", error);
        }
    }
    let snapshot = AccountSyncSnapshot {
        playlists_updated_at,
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
        let track = crate::model::Track {
            key: "k".into(),
            title: "T".into(),
            aliases: vec![],
            artist: "A".into(),
            artists: vec![],
            album: "B".into(),
            duration_ms: 1000,
            cover: "".into(),
            source: crate::model::TrackSource::Local {
                path: "a.mp3".into(),
                netease_id: None,
                cue: None,
            },
        };
        store.record_playback("a", &track, 1_700_000_000).unwrap();
        store.record_playback("b", &track, 1_700_000_001).unwrap();
        store.record_playback("c", &track, 1_700_086_400).unwrap();
        store.add_listening_seconds(1_700_000_000, 120_000).unwrap();
        let days = listening_days(&store).unwrap();
        assert_eq!(days.len(), 2);
        let first = days.iter().find(|item| item.plays == 2).unwrap();
        assert_eq!(first.seconds, 86_400);
    }
}
