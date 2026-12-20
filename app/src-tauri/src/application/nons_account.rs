use crate::{application::Backend, infrastructure::credentials as keyring, model::AppResult};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_opener::OpenerExt;
use url::Url;

const API_BASE_URL: &str = "https://nons-api.miaoyww.top";
const CALLBACK_URL: &str = "nons://auth/callback";
const TOKEN_SERVICE: &str = "NonsPlayer";
const TOKEN_KEY: &str = "nons-account-token-v1";
const USER_KEY: &str = "nonsAccountUserV1";
const PROVIDER_KEY: &str = "nonsAccountProviderV1";
const PENDING_PROVIDER_KEY: &str = "nonsAccountPendingProviderV1";

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum NonsAccountProvider {
    Google,
    Github,
}

impl NonsAccountProvider {
    fn as_str(self) -> &'static str {
        match self {
            Self::Google => "google",
            Self::Github => "github",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NonsAccountUser {
    display_name: String,
    avatar: Option<String>,
    provider: NonsAccountProvider,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NonsAccountSession {
    user: NonsAccountUser,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct AuthResult {
    session: Option<NonsAccountSession>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct CsrfResponse {
    #[serde(rename = "csrfToken")]
    csrf_token: String,
}

#[derive(Deserialize)]
struct SignInResponse {
    url: String,
}

#[derive(Deserialize)]
struct UserEnvelope {
    user: RemoteUser,
}

#[derive(Deserialize)]
struct RemoteUser {
    #[serde(default)]
    name: Option<String>,
    #[serde(default, alias = "displayName")]
    display_name: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    image: Option<String>,
    #[serde(default)]
    avatar: Option<String>,
}

#[derive(Deserialize)]
struct ApiError {
    #[serde(default)]
    error: String,
}

enum CallbackToken {
    Ignore,
    Invalid,
    Token(String),
}

fn emit_result(app: &AppHandle, result: AuthResult) {
    if let Err(error) = app.emit("nons-auth-result", result) {
        log::warn!(target: "nons::account", "auth_result_emit_failed reason={error}");
    }
}

fn emit_error(app: &AppHandle, message: impl Into<String>) {
    emit_result(
        app,
        AuthResult {
            session: None,
            error: Some(message.into()),
        },
    );
}

fn response_message(status: reqwest::StatusCode, body: &str) -> String {
    let message = serde_json::from_str::<ApiError>(body)
        .ok()
        .map(|value| value.error.trim().chars().take(240).collect::<String>())
        .filter(|value| !value.is_empty());
    message.unwrap_or_else(|| format!("Nons 账号服务请求失败（{}）", status.as_u16()))
}

fn csrf_cookie(response: &reqwest::Response) -> String {
    response
        .headers()
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .filter_map(|value| value.split(';').next())
        .map(str::trim)
        .filter(|value| value.contains('='))
        .collect::<Vec<_>>()
        .join("; ")
}

fn credential_entry() -> AppResult<keyring::Entry> {
    keyring::Entry::new(TOKEN_SERVICE, TOKEN_KEY).map_err(|error| {
        log::warn!(target: "nons::account", "credential_entry_failed reason={error}");
        "账号凭据存储不可用".to_owned()
    })
}

fn read_token() -> AppResult<Option<String>> {
    match credential_entry()?.get_password() {
        Ok(token) if !token.trim().is_empty() => Ok(Some(token)),
        Ok(_) | Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => {
            log::warn!(target: "nons::account", "credential_read_failed reason={error}");
            Err("读取账号凭据失败".into())
        }
    }
}

fn save_token(token: &str) -> AppResult<()> {
    credential_entry()?.set_password(token).map_err(|error| {
        log::warn!(target: "nons::account", "credential_write_failed reason={error}");
        "保存账号凭据失败".into()
    })
}

fn delete_token() {
    let result = credential_entry().and_then(|entry| match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => {
            log::warn!(target: "nons::account", "credential_delete_failed reason={error}");
            Err("删除账号凭据失败".to_owned())
        }
    });
    if let Err(error) = result {
        log::warn!(target: "nons::account", "credential_cleanup_failed reason={error}");
    }
}

fn pending_provider(store: &crate::storage::Store) -> Option<NonsAccountProvider> {
    match store.setting(PENDING_PROVIDER_KEY) {
        Ok(value) => provider_value(value.as_deref()),
        Err(error) => {
            log::warn!(target: "nons::account", "pending_provider_read_failed reason={error}");
            None
        }
    }
}

fn stored_provider(store: &crate::storage::Store) -> Option<NonsAccountProvider> {
    match store.setting(PROVIDER_KEY) {
        Ok(value) => provider_value(value.as_deref()),
        Err(error) => {
            log::warn!(target: "nons::account", "provider_read_failed reason={error}");
            None
        }
    }
}

fn provider_value(value: Option<&str>) -> Option<NonsAccountProvider> {
    match value {
        Some("google") => Some(NonsAccountProvider::Google),
        Some("github") => Some(NonsAccountProvider::Github),
        _ => None,
    }
}

fn cached_user(store: &crate::storage::Store) -> Option<NonsAccountUser> {
    let raw = store
        .setting(USER_KEY)
        .inspect_err(|error| {
            log::warn!(target: "nons::account", "cached_user_read_failed reason={error}");
        })
        .ok()
        .flatten()?;
    if raw.len() > 16 * 1024 {
        return None;
    }
    serde_json::from_str(&raw)
        .inspect_err(|error| {
            log::warn!(target: "nons::account", "cached_user_parse_failed reason={error}");
        })
        .ok()
}

fn store_user(store: &crate::storage::Store, user: &NonsAccountUser) -> AppResult<()> {
    let raw = serde_json::to_string(user).map_err(|error| {
        log::warn!(target: "nons::account", "user_serialize_failed reason={error}");
        "账号资料保存失败".to_owned()
    })?;
    store.set_setting(USER_KEY, &raw)?;
    store.set_setting(PROVIDER_KEY, user.provider.as_str())?;
    if let Err(error) = store.remove_setting(PENDING_PROVIDER_KEY) {
        log::warn!(target: "nons::account", "pending_provider_cleanup_failed reason={error}");
    }
    Ok(())
}

fn safe_avatar(remote: &RemoteUser) -> Option<String> {
    let value = remote.avatar.as_deref().or(remote.image.as_deref())?.trim();
    (value.len() <= 2048 && (value.starts_with("https://") || value.starts_with("http://")))
        .then(|| value.to_owned())
}

fn display_name(remote: &RemoteUser) -> String {
    let email_name = remote
        .email
        .as_deref()
        .and_then(|email| email.split('@').next())
        .map(str::trim)
        .filter(|value| !value.is_empty());
    [
        remote.name.as_deref(),
        remote.display_name.as_deref(),
        email_name,
    ]
    .into_iter()
    .flatten()
    .map(str::trim)
    .find(|value| !value.is_empty())
    .unwrap_or("Nons 用户")
    .chars()
    .take(80)
    .collect()
}

fn build_user(remote: RemoteUser, provider: NonsAccountProvider) -> NonsAccountUser {
    NonsAccountUser {
        display_name: display_name(&remote),
        avatar: safe_avatar(&remote),
        provider,
    }
}

async fn verify_user(client: &reqwest::Client, token: &str) -> AppResult<Option<RemoteUser>> {
    let response = client
        .get(format!("{API_BASE_URL}/v1/auth/me"))
        .bearer_auth(token)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|error| {
            crate::infrastructure::diagnostics::warn_error("nons_account.verify", &error);
            "无法连接 Nons 账号服务，请稍后重试".to_owned()
        })?;
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Ok(None);
    }
    let body = response.text().await.map_err(|error| {
        crate::infrastructure::diagnostics::warn_error("nons_account.verify_body", &error);
        "读取 Nons 账号验证结果失败".to_owned()
    })?;
    if !status.is_success() {
        log::warn!(target: "nons::account", "verify_rejected status={}", status.as_u16());
        return Err(response_message(status, &body));
    }
    let envelope: UserEnvelope = serde_json::from_str(&body).map_err(|error| {
        log::warn!(target: "nons::account", "verify_decode_failed reason={error}");
        "Nons 账号验证结果无效".to_owned()
    })?;
    Ok(Some(envelope.user))
}

async fn finish_sign_in(app: AppHandle, token: String) {
    let store = app.state::<Backend>().store.clone();
    let client = app.state::<Backend>().cover_client.clone();
    let Some(provider) = pending_provider(&store) else {
        log::warn!(target: "nons::account", "callback_without_pending_provider");
        emit_error(&app, "登录会话已失效，请重新发起登录");
        return;
    };
    match verify_user(&client, &token).await {
        Ok(Some(remote)) => {
            let user = build_user(remote, provider);
            if let Err(error) = save_token(&token) {
                emit_error(&app, error);
                return;
            }
            if let Err(error) = store_user(&store, &user) {
                delete_token();
                emit_error(&app, error);
                return;
            }
            emit_result(
                &app,
                AuthResult {
                    session: Some(NonsAccountSession { user }),
                    error: None,
                },
            );
        }
        Ok(None) => {
            delete_token();
            if let Err(error) = store.remove_setting(PENDING_PROVIDER_KEY) {
                log::warn!(target: "nons::account", "pending_provider_cleanup_failed reason={error}");
            }
            emit_error(&app, "登录凭证无效，请重新登录");
        }
        Err(error) => emit_error(&app, error),
    }
}

fn callback_token(url: &Url) -> CallbackToken {
    if url.scheme() != "nons" || url.host_str() != Some("auth") || url.path() != "/callback" {
        return CallbackToken::Ignore;
    }
    if url.query_pairs().any(|(key, _)| key == "error") {
        return CallbackToken::Invalid;
    }
    let token = url
        .query_pairs()
        .find_map(|(key, value)| (key == "token").then(|| value.into_owned()));
    match token {
        Some(token)
            if !token.is_empty()
                && token.len() <= 512
                && !token
                    .chars()
                    .any(|character| character.is_control() || character.is_whitespace()) =>
        {
            CallbackToken::Token(token)
        }
        _ => CallbackToken::Invalid,
    }
}

fn dispatch_url(app: &AppHandle, url: Url) {
    match callback_token(&url) {
        CallbackToken::Ignore => {}
        CallbackToken::Invalid => {
            log::warn!(target: "nons::account", "invalid_deep_link_callback");
            emit_error(app, "登录回调无效，请重新登录");
        }
        CallbackToken::Token(token) => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                finish_sign_in(app, token).await;
            });
        }
    }
}

#[tauri::command]
pub(crate) async fn nons_account_session(
    backend: State<'_, Backend>,
) -> AppResult<Option<NonsAccountSession>> {
    let Some(token) = read_token()? else {
        return Ok(None);
    };
    let provider = pending_provider(&backend.store).or_else(|| stored_provider(&backend.store));
    match verify_user(&backend.cover_client, &token).await {
        Ok(Some(remote)) => {
            let Some(provider) = provider else {
                log::warn!(target: "nons::account", "session_without_provider");
                delete_token();
                return Ok(None);
            };
            let user = build_user(remote, provider);
            if let Err(error) = store_user(&backend.store, &user) {
                log::warn!(target: "nons::account", "session_store_failed reason={error}");
                return Ok(Some(NonsAccountSession {
                    user: cached_user(&backend.store).unwrap_or(user),
                }));
            }
            Ok(Some(NonsAccountSession { user }))
        }
        Ok(None) => {
            delete_token();
            if let Err(error) = backend.store.remove_setting(USER_KEY) {
                log::warn!(target: "nons::account", "cached_user_cleanup_failed reason={error}");
            }
            if let Err(error) = backend.store.remove_setting(PROVIDER_KEY) {
                log::warn!(target: "nons::account", "provider_cleanup_failed reason={error}");
            }
            Ok(None)
        }
        Err(error) => {
            log::warn!(target: "nons::account", "session_verify_unavailable reason={error}");
            Ok(cached_user(&backend.store).map(|user| NonsAccountSession { user }))
        }
    }
}

#[tauri::command]
pub(crate) async fn nons_auth_start(
    provider: NonsAccountProvider,
    app: AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    let csrf_response = backend
        .cover_client
        .get(format!("{API_BASE_URL}/v1/auth/oauth/csrf"))
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|error| {
            crate::infrastructure::diagnostics::warn_error("nons_account.csrf", &error);
            "无法连接 Nons 账号服务，请稍后重试".to_owned()
        })?;
    let csrf_status = csrf_response.status();
    let cookie = csrf_cookie(&csrf_response);
    let csrf_body = csrf_response.text().await.map_err(|error| {
        crate::infrastructure::diagnostics::warn_error("nons_account.csrf_body", &error);
        "读取登录服务响应失败".to_owned()
    })?;
    if !csrf_status.is_success() {
        log::warn!(target: "nons::account", "csrf_rejected status={}", csrf_status.as_u16());
        return Err(response_message(csrf_status, &csrf_body));
    }
    let csrf: CsrfResponse = serde_json::from_str(&csrf_body).map_err(|error| {
        log::warn!(target: "nons::account", "csrf_decode_failed reason={error}");
        "登录服务响应无效".to_owned()
    })?;
    if csrf.csrf_token.is_empty() || csrf.csrf_token.len() > 2048 {
        return Err("登录服务返回的校验令牌无效".into());
    }

    let mut request = backend
        .cover_client
        .post(format!(
            "{API_BASE_URL}/v1/auth/oauth/signin/{}",
            provider.as_str()
        ))
        .header("X-Auth-Return-Redirect", "1")
        .header(reqwest::header::ACCEPT, "application/json");
    if !cookie.is_empty() {
        request = request.header(reqwest::header::COOKIE, cookie);
    }
    let sign_in_response = request
        .form(&[
            ("csrfToken", csrf.csrf_token.as_str()),
            ("callbackUrl", CALLBACK_URL),
        ])
        .send()
        .await
        .map_err(|error| {
            crate::infrastructure::diagnostics::warn_error("nons_account.signin", &error);
            "无法发起第三方登录，请稍后重试".to_owned()
        })?;
    let sign_in_status = sign_in_response.status();
    let sign_in_body = sign_in_response.text().await.map_err(|error| {
        crate::infrastructure::diagnostics::warn_error("nons_account.signin_body", &error);
        "读取第三方登录响应失败".to_owned()
    })?;
    if !sign_in_status.is_success() {
        log::warn!(target: "nons::account", "signin_rejected status={}", sign_in_status.as_u16());
        return Err(response_message(sign_in_status, &sign_in_body));
    }
    let sign_in: SignInResponse = serde_json::from_str(&sign_in_body).map_err(|error| {
        log::warn!(target: "nons::account", "signin_decode_failed reason={error}");
        "第三方登录响应无效".to_owned()
    })?;
    let url = Url::parse(&sign_in.url).map_err(|error| {
        log::warn!(target: "nons::account", "signin_url_invalid reason={error}");
        "第三方登录地址无效".to_owned()
    })?;
    if url.scheme() != "https" || url.host_str().is_none() {
        return Err("第三方登录地址不是安全的 HTTPS 地址".into());
    }
    backend
        .store
        .set_setting(PENDING_PROVIDER_KEY, provider.as_str())?;
    app.opener()
        .open_url(url.as_str(), None::<&str>)
        .map_err(|error| {
            log::warn!(target: "nons::account", "browser_open_failed reason={error}");
            "无法打开系统浏览器".to_owned()
        })
}

#[cfg(desktop)]
pub(crate) fn setup(app: &tauri::App) -> AppResult<()> {
    use tauri_plugin_deep_link::DeepLinkExt;

    let handle = app.handle().clone();
    app.deep_link().on_open_url(move |event| {
        for url in event.urls() {
            dispatch_url(&handle, url);
        }
    });
    #[cfg(any(windows, target_os = "linux"))]
    if let Err(error) = app.deep_link().register_all() {
        log::warn!(target: "nons::account", "deep_link_register_failed reason={error}");
    }
    match app.deep_link().get_current() {
        Ok(Some(urls)) => {
            for url in urls {
                dispatch_url(app.handle(), url);
            }
        }
        Ok(None) => {}
        Err(error) => {
            log::warn!(target: "nons::account", "deep_link_initial_read_failed reason={error}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_accepts_only_the_nons_auth_callback_shape() {
        let token = "a".repeat(64);
        assert!(matches!(
            callback_token(&Url::parse(&format!("nons://auth/callback?token={token}")).unwrap()),
            CallbackToken::Token(value) if value == token
        ));
        assert!(matches!(
            callback_token(&Url::parse("nons://auth/callback?error=denied").unwrap()),
            CallbackToken::Invalid
        ));
        assert!(matches!(
            callback_token(&Url::parse("nons://auth/other?token=value").unwrap()),
            CallbackToken::Ignore
        ));
        assert!(matches!(
            callback_token(&Url::parse("https://auth/callback?token=value").unwrap()),
            CallbackToken::Ignore
        ));
        assert!(matches!(
            callback_token(&Url::parse("nons://auth/callback?token=").unwrap()),
            CallbackToken::Invalid
        ));
    }

    #[test]
    fn remote_user_metadata_is_sanitized_for_display() {
        let remote = RemoteUser {
            name: Some("  猫猫  ".into()),
            display_name: None,
            email: Some("owner@example.com".into()),
            image: Some("https://example.com/avatar.png".into()),
            avatar: None,
        };
        let user = build_user(remote, NonsAccountProvider::Github);
        assert_eq!(user.display_name, "猫猫");
        assert_eq!(
            user.avatar.as_deref(),
            Some("https://example.com/avatar.png")
        );
        assert_eq!(user.provider, NonsAccountProvider::Github);

        let unsafe_avatar = RemoteUser {
            name: None,
            display_name: Some("Fallback".into()),
            email: None,
            image: Some("javascript:alert(1)".into()),
            avatar: None,
        };
        assert_eq!(safe_avatar(&unsafe_avatar), None);
        assert_eq!(display_name(&unsafe_avatar), "Fallback");
    }
}
