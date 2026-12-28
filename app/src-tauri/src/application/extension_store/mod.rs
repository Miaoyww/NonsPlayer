use crate::{
    infrastructure::http::Http, model::AppResult, music::adapter_install::AdapterInstaller,
    plugins::PluginManager, storage::Store,
};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{Emitter, State};
use tokio::io::AsyncWriteExt;
use url::Url;

const CDN: &str = "https://nons-plugn.miaoyww.top/index.json";
const GITHUB: &str = "https://raw.githubusercontent.com/NonsPlayer/plugins/meta/index.json";
const SOURCE_KEY: &str = "extensionStoreSource";
const INDEX_BYTES: usize = 2 * 1024 * 1024;
const PACKAGE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ENTRIES: usize = 1024;
const MAX_PENDING: usize = 4;
const TOKEN_TTL: Duration = Duration::from_secs(10 * 60);
const INDEX_TIMEOUT: Duration = Duration::from_secs(20);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);
const UNFINISHED: &str = "作者尚未完成，暂不可安装";

fn token_expiry() -> Instant {
    Instant::now()
        .checked_add(TOKEN_TTL)
        .unwrap_or_else(Instant::now)
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq, specta::Type)]
#[serde(rename = "ExtensionStoreSource", rename_all = "lowercase")]
pub(crate) enum Source {
    #[default]
    Cdn,
    Github,
}
impl Source {
    fn url(self) -> &'static str {
        match self {
            Self::Cdn => CDN,
            Self::Github => GITHUB,
        }
    }
    fn setting(self) -> &'static str {
        match self {
            Self::Cdn => "cdn",
            Self::Github => "github",
        }
    }
}

#[derive(
    Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord, specta::Type,
)]
#[serde(rename = "ExtensionStoreKind", rename_all = "lowercase")]
pub(crate) enum Kind {
    Plugin,
    Adapter,
}
impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Plugin => "plugin",
            Self::Adapter => "adapter",
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct Artifact {
    url: String,
    size: Option<u64>,
    sha256: String,
    #[serde(default, skip)]
    fallbacks: Vec<String>,
}
impl Artifact {
    fn issue(&self) -> Option<&'static str> {
        if self.size.is_none() {
            Some("缺大小暂不可安装")
        } else if self.size == Some(0) || self.size.is_some_and(|size| size > PACKAGE_BYTES) {
            Some("安装包大小超过允许上限")
        } else if release_url(&self.url, false).is_err() {
            Some("安装包链接无效，暂不可安装")
        } else if self.sha256.len() != 64 || !self.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            Some("安装包 SHA256 无效，暂不可安装")
        } else {
            None
        }
    }
    fn validate(&self) -> AppResult<()> {
        if let Some(issue) = self.issue() {
            return Err(issue.into());
        }
        Ok(())
    }
    fn size(&self) -> AppResult<u64> {
        self.size.ok_or_else(|| "缺大小暂不可安装".into())
    }
}

mod auto_update;
mod catalog;
mod download;
mod review;
mod store;
pub(crate) use auto_update::AutoUpdateSummary;
use catalog::*;
use download::*;
use review::*;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug)]
struct Entry {
    kind: Kind,
    fields: Map<String, Value>,
    artifact: Option<Artifact>,
    artifact_error: Option<&'static str>,
}
impl Entry {
    fn text(&self, key: &str) -> &str {
        self.fields.get(key).and_then(Value::as_str).unwrap_or("")
    }
    fn flag(&self, key: &str) -> bool {
        self.fields.get(key).and_then(Value::as_bool) == Some(true)
    }
    fn compatible(&self) -> bool {
        if self.kind == Kind::Plugin {
            let engines = &self.fields["engines"];
            [
                ("app", env!("CARGO_PKG_VERSION")),
                ("pluginApi", crate::plugins::manifest::PLUGIN_API_VERSION),
                ("uiApi", crate::plugins::manifest::UI_API_VERSION),
            ]
            .iter()
            .all(|(key, current)| {
                engines[*key]
                    .as_str()
                    .and_then(|range| VersionReq::parse(range).ok())
                    .zip(Version::parse(current).ok())
                    .is_some_and(|(range, current)| range.matches(&current))
            })
        } else {
            self.text("distribution") == "source"
                || self.fields["contractVersion"]
                    .as_u64()
                    .and_then(|value| u32::try_from(value).ok())
                    .is_some_and(nons_music_adapter_sdk::supports_contract_version)
        }
    }
    fn reason(&self, bundled: bool) -> Option<&'static str> {
        if self.flag("blocked") {
            Some("此扩展已被禁止安装")
        } else if self.flag("unavailable") {
            Some("此扩展暂不可用")
        } else if !self.compatible() {
            Some("与当前应用版本或接口不兼容")
        } else if self.text("distribution") == "source" {
            Some(if bundled {
                "官方已随包安装"
            } else {
                UNFINISHED
            })
        } else if cfg!(target_os = "android") {
            Some("请在桌面应用中安装扩展")
        } else if bundled && self.kind == Kind::Adapter {
            Some("随包适配器暂不支持在运行时替换")
        } else if self.fields.get("installable").and_then(Value::as_bool) == Some(false) {
            Some("此扩展暂不可安装")
        } else if self.artifact_error.is_some() {
            self.artifact_error
        } else if let Some(artifact) = &self.artifact {
            artifact.issue()
        } else {
            Some("此扩展尚无可安装产物")
        }
    }
    fn review(
        &self,
        installed: Option<&str>,
        bundled: bool,
        version: &str,
    ) -> AppResult<&Artifact> {
        if self.text("version") != version {
            return Err("商店版本已变化，请刷新后重试".into());
        }
        if let Some(reason) = self.reason(bundled) {
            return Err(reason.into());
        }
        higher_version(version, installed)?;
        self.artifact.as_ref().ok_or_else(|| "缺少安装包".into())
    }
    fn decorated(&self, installed: Option<&str>, bundled: bool) -> Value {
        let mut fields = self.fields.clone();
        for key in ["unavailableReason", "installedVersion"] {
            fields.remove(key);
        }
        fields.insert("compatible".into(), self.compatible().into());
        fields.insert("bundled".into(), bundled.into());
        fields.insert(
            "updateAvailable".into(),
            (installed.is_some()
                && self.reason(bundled).is_none()
                && higher_version(self.text("version"), installed).is_ok())
            .into(),
        );
        if let Some(reason) = self.reason(bundled) {
            fields.insert("unavailableReason".into(), reason.into());
        }
        if let Some(version) = installed {
            fields.insert("installedVersion".into(), version.into());
        }
        Value::Object(fields)
    }
}

struct Catalog {
    generated_at: String,
    entries: Vec<Entry>,
}

#[derive(Default)]
struct Inventory {
    installed: BTreeMap<(Kind, String), String>,
    bundled: BTreeMap<String, String>,
}
impl Inventory {
    fn installed(&self, entry: &Entry) -> Option<&str> {
        self.installed
            .get(&(entry.kind, entry.text("id").to_owned()))
            .map(String::as_str)
    }
    fn bundled(&self, entry: &Entry) -> bool {
        entry.kind == Kind::Adapter && self.bundled.contains_key(entry.text("id"))
    }
}

#[derive(Serialize, specta::Type)]
#[serde(rename = "ExtensionStoreIndex", rename_all = "camelCase")]
pub(crate) struct Index {
    source: Source,
    url: &'static str,
    generated_at: String,
    auto_update: bool,
    plugins: Vec<Value>,
    adapters: Vec<Value>,
}
#[derive(Clone, Debug, Serialize, PartialEq, Eq, specta::Type)]
#[serde(rename = "ExtensionStoreReview", rename_all = "camelCase")]
pub(crate) struct Review {
    token: String,
    kind: Kind,
    id: String,
    name: String,
    version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    installed_version: Option<String>,
    permissions: Vec<String>,
    warnings: Vec<String>,
}
struct Pending {
    expires: Instant,
    source: Source,
    artifact: Artifact,
    file: tempfile::TempPath,
    review: Review,
}
#[derive(Default)]
struct Tickets(BTreeMap<String, Pending>);
impl Tickets {
    fn prune(&mut self) {
        let now = Instant::now();
        self.0.retain(|_, p| now < p.expires);
    }
    fn take(&mut self, token: &str) -> AppResult<Pending> {
        self.prune();
        self.0
            .remove(token)
            .ok_or_else(|| "安装确认已过期或已取消，请重新准备".into())
    }
}

pub(crate) struct ExtensionStore {
    store: Arc<Store>,
    plugins: Arc<PluginManager>,
    adapters: Arc<AdapterInstaller>,
    player: Arc<crate::playback::player::Player>,
    http: Arc<Http>,
    bundled_directory: Option<PathBuf>,
    tickets: Mutex<Tickets>,
    prepare_slots: tokio::sync::Semaphore,
    requests: tokio::sync::Semaphore,
    install: tokio::sync::Mutex<()>,
    auto_update_wake: Arc<tokio::sync::Notify>,
}

#[tauri::command]
pub(crate) async fn extension_store_index(
    source: Option<Source>,
    refresh: Option<bool>,
    store: State<'_, Arc<ExtensionStore>>,
) -> AppResult<Index> {
    let source = store.source(source)?;
    let _ = refresh; // Indexes are never cached by the backend.
    store.inner().clone().index(source).await
}
#[tauri::command]
pub(crate) async fn extension_store_prepare(
    source: Source,
    kind: Kind,
    id: String,
    version: String,
    store: State<'_, Arc<ExtensionStore>>,
) -> AppResult<Review> {
    require_desktop_installation()?;
    store
        .inner()
        .clone()
        .prepare(source, kind, id, version)
        .await
}
#[tauri::command]
pub(crate) async fn extension_store_install(
    token: String,
    confirmed: bool,
    store: State<'_, Arc<ExtensionStore>>,
    app: tauri::AppHandle,
) -> AppResult<()> {
    require_desktop_installation()?;
    let store = store.inner().clone();
    finish_installation(async move { store.install(&token, confirmed, &app).await }).await
}
#[tauri::command]
pub(crate) fn extension_store_cancel(
    token: String,
    store: State<'_, Arc<ExtensionStore>>,
) -> AppResult<()> {
    let mut tickets = store.tickets.lock().map_err(|_| "安装确认状态不可用")?;
    tickets.prune();
    tickets.0.remove(&token);
    Ok(())
}
#[tauri::command]
pub(crate) fn extension_store_auto_update_get(
    store: State<'_, Arc<ExtensionStore>>,
) -> AppResult<bool> {
    store.auto_update_enabled()
}
#[tauri::command]
pub(crate) fn extension_store_auto_update_set(
    enabled: bool,
    store: State<'_, Arc<ExtensionStore>>,
) -> AppResult<bool> {
    require_desktop_installation()?;
    store.set_auto_update(enabled)
}
#[tauri::command]
pub(crate) async fn extension_store_auto_update_run(
    store: State<'_, Arc<ExtensionStore>>,
    app: tauri::AppHandle,
) -> AppResult<AutoUpdateSummary> {
    store.inner().clone().run_auto_update(&app).await
}
