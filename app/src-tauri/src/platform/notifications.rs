//! Desktop system notifications for favorite actions.
use crate::{application::Backend, model::AppResult};
use tauri::State;

const ENABLED_KEY: &str = "favoriteNotifications";
const MAX_FIELD_CHARS: usize = 160;
const COVER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

fn enabled(store: &crate::storage::Store) -> bool {
    match store.setting(ENABLED_KEY) {
        Ok(None) => true,
        Ok(Some(value)) if value == "true" => true,
        Ok(Some(value)) if value == "false" => false,
        Ok(Some(value)) => {
            crate::infrastructure::diagnostics::warn(
                "notifications.favorite.enabled.read",
                format!("收藏通知配置无效，按开启处理：{value}"),
            );
            true
        }
        Err(error) => {
            crate::infrastructure::diagnostics::warn("notifications.favorite.enabled.read", error);
            true
        }
    }
}

#[tauri::command]
pub(crate) fn favorite_notifications_enabled(backend: State<'_, Backend>) -> AppResult<bool> {
    Ok(enabled(&backend.store))
}

#[tauri::command]
pub(crate) fn set_favorite_notifications_enabled(
    enabled: bool,
    backend: State<'_, Backend>,
) -> AppResult<bool> {
    backend
        .store
        .set_setting(ENABLED_KEY, if enabled { "true" } else { "false" })?;
    Ok(enabled)
}

fn bounded(value: &str, limit: usize) -> String {
    let trimmed = value.trim();
    if trimmed.chars().count() <= limit {
        return trimmed.to_string();
    }
    let mut text: String = trimmed.chars().take(limit).collect();
    text.push('…');
    text
}

fn song_detail(title: &str, artist: &str) -> String {
    let title = bounded(title, MAX_FIELD_CHARS);
    let artist = bounded(artist, MAX_FIELD_CHARS);
    match (title.is_empty(), artist.is_empty()) {
        (true, true) => "歌曲收藏状态已更新".to_string(),
        (true, false) => artist,
        (false, true) => format!("「{title}」"),
        (false, false) => format!("「{title}」— {artist}"),
    }
}

fn can_open_on_click() -> bool {
    #[cfg(windows)]
    {
        crate::infrastructure::directories::portable().is_none()
    }
    #[cfg(not(windows))]
    {
        true
    }
}

async fn resolve_cover(app: &tauri::AppHandle, backend: &Backend, url: &str) -> Option<String> {
    if url.len() > 4096 || !(url.starts_with("https://") || url.starts_with("http://")) {
        return None;
    }
    match tokio::time::timeout(
        COVER_TIMEOUT,
        crate::infrastructure::covers::fetch(url.to_string(), backend, app),
    )
    .await
    {
        Ok(Ok(path)) => Some(path),
        Ok(Err(error)) => {
            crate::infrastructure::diagnostics::warn("notifications.favorite.cover", error);
            None
        }
        Err(error) => {
            crate::infrastructure::diagnostics::warn("notifications.favorite.cover", error);
            None
        }
    }
}

struct FavoriteNotice {
    app: tauri::AppHandle,
    title: String,
    body: String,
    cover: Option<String>,
    open_on_click: bool,
}

fn deliver(notice: FavoriteNotice) -> AppResult<()> {
    let mut notification = notify_rust::Notification::new();
    notification.summary(&notice.title).body(&notice.body);
    #[cfg(windows)]
    notification.app_id(&notice.app.config().identifier);
    if let Some(cover) = notice.cover.as_deref() {
        notification.image_path(cover);
    }
    let handle = notification.show().map_err(|error| error.to_string())?;
    if !notice.open_on_click {
        return Ok(());
    }
    let app = notice.app;
    handle
        .wait_for_response(move |response: &notify_rust::NotificationResponse| {
            if response.is_default_action() {
                if let Err(error) = crate::platform::main_webview::open(&app, false) {
                    crate::infrastructure::diagnostics::warn("notifications.favorite.open", error);
                }
            }
        })
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) async fn favorite_notification(
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
    title: String,
    artist: String,
    cover: Option<String>,
    liked: bool,
) -> AppResult<()> {
    if !enabled(&backend.store) {
        return Ok(());
    }
    let cover = match cover
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
    {
        Some(url) => resolve_cover(&app, &backend, url).await,
        None => None,
    };
    let notice = FavoriteNotice {
        app,
        title: if liked {
            "已收藏"
        } else {
            "已取消收藏"
        }
        .to_string(),
        body: song_detail(&title, &artist),
        cover,
        open_on_click: can_open_on_click(),
    };
    std::thread::Builder::new()
        .name("nons-notification".into())
        .spawn(move || {
            if let Err(error) = deliver(notice) {
                crate::infrastructure::diagnostics::warn("notifications.favorite.deliver", error);
            }
        })
        .map_err(|error| error.to_string())?;
    Ok(())
}

pub(crate) fn setup(_app: &tauri::AppHandle) {
    #[cfg(target_os = "macos")]
    {
        let identifier = if tauri::is_dev() {
            "com.apple.Terminal".to_string()
        } else {
            _app.config().identifier.clone()
        };
        if let Err(error) = notify_rust::set_application(&identifier) {
            crate::infrastructure::diagnostics::warn("notifications.application", error);
        }
    }
    #[cfg(windows)]
    register_windows_app_id(_app);
}

#[cfg(windows)]
fn register_windows_app_id(app: &tauri::AppHandle) {
    use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
    use winreg::RegKey;

    if crate::infrastructure::directories::portable().is_none() && !cfg!(debug_assertions) {
        return;
    }
    let path = format!(
        r"Software\Classes\AppUserModelId\{}",
        app.config().identifier
    );
    let key = match RegKey::predef(HKEY_CURRENT_USER).create_subkey_with_flags(&path, KEY_SET_VALUE)
    {
        Ok((key, _)) => key,
        Err(error) => {
            crate::infrastructure::diagnostics::warn("notifications.aumid.register", error);
            return;
        }
    };
    if let Err(error) = key.set_value("DisplayName", &"NonsPlayer") {
        crate::infrastructure::diagnostics::warn("notifications.aumid.display_name", error);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Err(error) = key.set_value("IconUri", &exe.to_string_lossy().to_string()) {
            crate::infrastructure::diagnostics::warn("notifications.aumid.icon", error);
        }
    }
}
