use crate::model::AppResult;
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

pub const PLUGIN_API_VERSION: &str = "3.5.0";
pub const UI_API_VERSION: &str = "3.5.0";
const FULLSCREEN_PLAYER_PANEL_SLOT: &str = "fullscreen.player.panel";
const FULLSCREEN_PLAYER_ACTION_SLOT: &str = "fullscreen.player.actions";
pub const SONG_MENU_HIDE_IDS: &[&str] = &[
    "locate",
    "play",
    "next",
    "download",
    "like",
    "add-to-playlist",
    "open-folder",
    "copy-path",
    "edit-tags",
    "details",
    "delete-local",
    "share",
    "remove",
];
pub const PERMISSIONS: &[&str] = &[
    "clipboard:read",
    "secrets",
    "account:credentials",
    "storage",
    "music:metadata",
    "music:library",
    "music:write",
    "player:read",
    "player:control",
    "audio:analyze",
    "lyrics:read",
    "ui",
    "config",
    "files:data",
    "files:selected",
    "process:spawn",
    "ipc:connect",
    "window:manage",
];

#[derive(Clone, Debug, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authors: Option<Vec<ManifestAuthor>>,
    pub repository: Option<String>,
    pub version: String,
    pub backend: Option<String>,
    pub frontend: Option<String>,
    pub configuration: Option<String>,
    pub permissions: Vec<String>,
    #[serde(default, rename = "fileRoots")]
    pub file_roots: Vec<String>,
    #[serde(default, rename = "ipcChannels")]
    pub ipc_channels: Vec<String>,
    #[serde(default, rename = "processPrograms")]
    pub process_programs: Vec<String>,
    pub engines: Engines,
    #[serde(default)]
    pub contributes: Contributions,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManifestAuthor {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Engines {
    pub app: String,
    pub plugin_api: String,
    pub ui_api: String,
}
#[derive(Clone, Debug, Default, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Contributions {
    #[serde(default)]
    pub windows: Vec<PluginWindow>,
    #[serde(default)]
    pub views: Vec<View>,
    #[serde(default)]
    pub pages: Vec<Page>,
    #[serde(default)]
    pub navigation: Vec<Navigation>,
    #[serde(default)]
    pub commands: Vec<serde_json::Value>,
    #[serde(default)]
    pub menus: Vec<serde_json::Value>,
    #[serde(default)]
    pub context_menus: Vec<ContextMenu>,
    #[serde(default, rename = "songMenuHides")]
    pub song_menu_hides: Vec<String>,
    #[serde(default)]
    pub settings: Vec<serde_json::Value>,
    #[serde(default)]
    pub shortcuts: Vec<serde_json::Value>,
}
#[derive(Clone, Debug, Deserialize, Serialize, specta::Type)]
#[serde(deny_unknown_fields)]
pub struct PluginWindow {
    pub id: String,
    pub export: String,
}
#[derive(Clone, Debug, Deserialize, Serialize, specta::Type)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub id: String,
    pub slot: String,
    #[serde(default)]
    pub label: Option<String>,
    pub export: String,
}
#[derive(Clone, Debug, Deserialize, Serialize, specta::Type)]
#[serde(rename = "PluginPage", deny_unknown_fields)]
pub struct Page {
    pub id: String,
    pub path: String,
    pub export: String,
}
#[derive(Clone, Debug, Deserialize, Serialize, specta::Type)]
#[serde(deny_unknown_fields)]
pub struct Navigation {
    #[serde(default)]
    pub category: Option<String>,
    pub id: String,
    pub label: String,
    pub page: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, specta::Type)]
#[serde(deny_unknown_fields)]
pub struct ContextMenu {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub icon: Option<String>,
    pub target: String,
    pub source: String,
    pub export: String,
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.as_bytes()[0].is_ascii_lowercase()
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !matches!(
            id,
            "con"
                | "prn"
                | "aux"
                | "nul"
                | "com1"
                | "com2"
                | "com3"
                | "com4"
                | "com5"
                | "com6"
                | "com7"
                | "com8"
                | "com9"
                | "lpt1"
                | "lpt2"
                | "lpt3"
                | "lpt4"
                | "lpt5"
                | "lpt6"
                | "lpt7"
                | "lpt8"
                | "lpt9"
        )
}
pub fn safe_relative(path: &str) -> AppResult<PathBuf> {
    crate::infrastructure::package_archive::safe_relative(path)
}
pub fn checked_file(root: &Path, relative: &str) -> AppResult<PathBuf> {
    if is_link(&std::fs::symlink_metadata(root).map_err(|e| e.to_string())?) {
        return Err("插件根目录不允许链接".into());
    }
    let relative = safe_relative(relative)?;
    let mut current = root.to_path_buf();
    for part in relative.components() {
        current.push(part);
        let meta = std::fs::symlink_metadata(&current)
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn(
                    "plugins.manifest.resolve_asset.symlink_metadata",
                    error,
                );
            })
            .map_err(|_| "插件文件不存在")?;
        if is_link(&meta) {
            return Err("插件目录不允许链接".into());
        }
    }
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let file = current.canonicalize().map_err(|e| e.to_string())?;
    if !file.starts_with(root) || !file.is_file() {
        return Err("插件资源越界".into());
    }
    Ok(file)
}
pub fn is_link(meta: &std::fs::Metadata) -> bool {
    crate::infrastructure::package_archive::is_link(meta)
}
impl Manifest {
    pub fn authorization_permissions(&self) -> Vec<String> {
        let mut permissions = self.permissions.clone();
        permissions.sort();
        permissions
    }
    pub fn authorization(&self) -> String {
        let mut authorization = serde_json::json!({
            "version": self.version,
            "permissions": self.authorization_permissions(),
        });
        if !self.file_roots.is_empty() {
            authorization["fileRoots"] = serde_json::json!(self.file_roots);
        }
        if !self.ipc_channels.is_empty() {
            let mut channels = self.ipc_channels.clone();
            channels.sort();
            authorization["ipcChannels"] = serde_json::json!(channels);
        }
        if !self.process_programs.is_empty() {
            let mut programs = self.process_programs.clone();
            programs.sort();
            authorization["processPrograms"] = serde_json::json!(programs);
        }
        if !self.contributes.windows.is_empty() {
            authorization["windows"] = serde_json::json!(self.contributes.windows);
        }
        if !self.contributes.song_menu_hides.is_empty() {
            let mut hides = self.contributes.song_menu_hides.clone();
            hides.sort();
            authorization["songMenuHides"] = serde_json::json!(hides);
        }
        authorization.to_string()
    }
    pub fn read(root: &Path) -> AppResult<Self> {
        Self::read_configured(root).map(|(manifest, _)| manifest)
    }
    pub fn read_configured(
        root: &Path,
    ) -> AppResult<(Self, Option<std::sync::Arc<super::configuration::Compiled>>)> {
        let manifest = Self::read_metadata(root)?;
        manifest.validate()?;
        let configuration = super::configuration::Compiled::read(root, &manifest)?;
        if let Some(entry) = &manifest.backend {
            // Backend entries (.wasm or .js) are bounded only by the 64 MiB package cap.
            checked_file(root, entry)?;
        }
        if let Some(entry) = &manifest.frontend {
            let file = checked_file(root, entry)?;
            if file.metadata().map_err(|e| e.to_string())?.len() > 8 * 1024 * 1024 {
                return Err("插件入口过大".into());
            }
        }
        Ok((manifest, configuration))
    }
    /// Package identity for inventory/replacement; this does not authorize loading.
    pub(super) fn read_metadata(root: &Path) -> AppResult<Self> {
        let path = checked_file(root, "manifest.json")?;
        if path.metadata().map_err(|e| e.to_string())?.len() > 64 * 1024 {
            return Err("Manifest 过大".into());
        }
        let manifest: Self =
            serde_json::from_slice(&std::fs::read(path).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        if !valid_id(&manifest.id) {
            return Err("插件 ID 无效".into());
        }
        semver::Version::parse(&manifest.version).map_err(|error| error.to_string())?;
        Ok(manifest)
    }
    pub fn validate(&self) -> AppResult<()> {
        if !self.file_roots.is_empty()
            && (self.file_roots != ["*"] || !self.permissions.iter().any(|p| p == "files:selected"))
        {
            return Err("fileRoots 当前仅支持 [\"*\"]，且须声明 files:selected".into());
        }
        let has_ipc = self.permissions.iter().any(|p| p == "ipc:connect");
        if has_ipc && self.ipc_channels.is_empty() {
            return Err("声明 ipc:connect 权限时必须在 ipcChannels 中显式列出通道白名单".into());
        }
        if !self.ipc_channels.is_empty() && !has_ipc {
            return Err("ipcChannels 须同时声明 ipc:connect 权限".into());
        }
        if self.ipc_channels.len() > 32 {
            return Err("ipcChannels 最多声明 32 项".into());
        }
        let mut seen_channels = HashSet::new();
        for channel in &self.ipc_channels {
            if !super::ipc::valid_channel_pattern(channel) || !seen_channels.insert(channel) {
                return Err("ipcChannels 包含无效或重复的通道模式".into());
            }
        }
        let has_spawn = self.permissions.iter().any(|p| p == "process:spawn");
        if has_spawn && self.process_programs.is_empty() {
            return Err(
                "声明 process:spawn 权限时必须在 processPrograms 中显式列出程序白名单".into(),
            );
        }
        if !self.process_programs.is_empty() && !has_spawn {
            return Err("processPrograms 须同时声明 process:spawn 权限".into());
        }
        if self.process_programs.len() > 32 {
            return Err("processPrograms 最多声明 32 项".into());
        }
        let mut seen_programs = HashSet::new();
        for program in &self.process_programs {
            if !super::processes::valid_program_pattern(program) || !seen_programs.insert(program) {
                return Err("processPrograms 包含无效或重复的程序白名单模式".into());
            }
        }
        if !valid_id(&self.id) || self.name.trim().is_empty() || self.name.len() > 128 {
            return Err("插件标识或名称无效".into());
        }
        if self.description.as_ref().is_some_and(|description| {
            description.trim().is_empty() || description.chars().count() > 1024
        }) {
            return Err("插件描述必须是 1 至 1024 个字符的非空文本".into());
        }
        Version::parse(&self.version)
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn(
                    "plugins.manifest.validate.version",
                    error,
                );
            })
            .map_err(|_| "插件版本必须是 SemVer")?;
        for (range, version) in [
            (&self.engines.app, env!("CARGO_PKG_VERSION")),
            (&self.engines.plugin_api, PLUGIN_API_VERSION),
            (&self.engines.ui_api, UI_API_VERSION),
        ] {
            if !VersionReq::parse(range)
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "plugins.manifest.validate.engine_range",
                        error,
                    );
                })
                .map_err(|_| "版本范围无效")?
                .matches(&Version::parse(version).map_err(|e| e.to_string())?)
            {
                return Err("插件 API 或应用版本不兼容".into());
            }
        }
        if self.backend.is_none() && self.frontend.is_none() {
            return Err("插件缺少入口".into());
        }
        if let Some(entry) = &self.backend {
            safe_relative(entry)?;
            if !entry.ends_with(".wasm") && !entry.ends_with(".js") {
                return Err("插件后端入口仅支持 .wasm 或 .js".into());
            }
        }
        if let Some(entry) = &self.frontend {
            safe_relative(entry)?;
            if !entry.ends_with(".mjs") {
                return Err("插件前端入口必须为 .mjs".into());
            }
        }
        let mut permissions = HashSet::new();
        if self.permissions.iter().any(|permission| {
            !PERMISSIONS.contains(&permission.as_str()) || !permissions.insert(permission)
        }) {
            return Err("未知或重复的插件权限".into());
        }
        let c = &self.contributes;
        if let Some(path) = &self.configuration {
            safe_relative(path)?;
            if !path.ends_with(".json") {
                return Err("配置声明必须是 JSON 文件".into());
            }
        }
        if !c.song_menu_hides.is_empty() {
            if !self.permissions.iter().any(|p| p == "ui") {
                return Err("songMenuHides 须声明 ui 权限".into());
            }
            if c.song_menu_hides.len() > SONG_MENU_HIDE_IDS.len() {
                return Err("songMenuHides 数量超过上限".into());
            }
            let mut seen_hides = HashSet::new();
            for item in &c.song_menu_hides {
                if !SONG_MENU_HIDE_IDS.contains(&item.as_str()) || !seen_hides.insert(item) {
                    return Err("songMenuHides 包含未知或重复的菜单项标识".into());
                }
            }
        }
        if (!c.views.is_empty()
            || !c.pages.is_empty()
            || !c.navigation.is_empty()
            || !c.context_menus.is_empty()
            || !c.windows.is_empty())
            && (self.frontend.is_none() || !self.permissions.iter().any(|p| p == "ui"))
        {
            return Err("UI 扩展缺少 frontend 或 ui 权限".into());
        }
        if c.windows.len() > 4
            || (!c.windows.is_empty() && !self.permissions.iter().any(|p| p == "window:manage"))
        {
            return Err("插件窗口最多 4 个，且须声明 window:manage".into());
        }
        let mut ids = HashSet::new();
        for (id, export) in c
            .views
            .iter()
            .map(|v| (&v.id, &v.export))
            .chain(c.pages.iter().map(|p| (&p.id, &p.export)))
            .chain(c.windows.iter().map(|p| (&p.id, &p.export)))
            .chain(c.context_menus.iter().map(|m| (&m.id, &m.export)))
        {
            if !valid_id(id)
                || !ids.insert(id)
                || export.is_empty()
                || export.len() > 128
                || !export
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return Err("扩展标识或导出名称无效".into());
            }
        }
        if c.context_menus.len() > 16
            || c.context_menus.iter().any(|m| {
                m.target != "song"
                    || !valid_id(&m.source)
                    || m.label.trim().is_empty()
                    || m.label.len() > 128
                    || m.icon.as_deref().is_some_and(|icon| !valid_id(icon))
            })
        {
            return Err("歌曲菜单贡献无效".into());
        }
        if c.views.iter().any(|v| {
            !matches!(
                v.slot.as_str(),
                "main.overlay" | FULLSCREEN_PLAYER_PANEL_SLOT | FULLSCREEN_PLAYER_ACTION_SLOT
            )
        }) {
            return Err("未知 UI Slot".into());
        }
        if c.views.len() > 16
            || c.views
                .iter()
                .filter(|view| view.slot == FULLSCREEN_PLAYER_PANEL_SLOT)
                .count()
                > 8
            || c.views
                .iter()
                .filter(|view| view.slot == FULLSCREEN_PLAYER_ACTION_SLOT)
                .count()
                > 8
        {
            return Err("全屏播放器扩展数量超过上限".into());
        }
        for view in &c.views {
            if view.slot == FULLSCREEN_PLAYER_PANEL_SLOT {
                if view
                    .label
                    .as_ref()
                    .is_none_or(|label| label.trim().is_empty() || label.len() > 128)
                {
                    return Err("全屏播放器面板页缺少有效名称".into());
                }
            } else if view.label.is_some() {
                return Err("仅全屏播放器面板页可声明名称".into());
            }
        }
        let mut paths = HashSet::new();
        for page in &c.pages {
            if !page.path.starts_with('/')
                || page.path.contains(['?', '#', '\\', '%', ':'])
                || page.path.split('/').any(|p| p == ".." || p == ".")
                || !paths.insert(&page.path)
            {
                return Err("插件页面路径无效".into());
            }
        }
        for nav in &c.navigation {
            if nav.category.as_deref().is_some_and(|c| c != "tool")
                || !valid_id(&nav.id)
                || !ids.insert(&nav.id)
                || nav.label.trim().is_empty()
                || nav.label.len() > 128
                || !c.pages.iter().any(|p| p.id == nav.page)
            {
                return Err("导航扩展无效".into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ipc_and_process_permissions_require_explicit_allowlists_and_enter_authorization() {
        let mut manifest: Manifest =
            serde_json::from_str(include_str!("../../../../plugins/ui-fixture/manifest.json"))
                .unwrap();
        let base = manifest.authorization();

        // ipc:connect requires non-empty valid ipcChannels.
        manifest.permissions.push("ipc:connect".into());
        assert!(manifest.validate().is_err());
        manifest.ipc_channels = vec!["../escape".into()];
        assert!(manifest.validate().is_err());
        manifest.ipc_channels = vec!["discord-ipc-*".into(), "snap.discord/discord-ipc-*".into()];
        manifest.validate().unwrap();
        let with_ipc = manifest.authorization();
        assert_ne!(base, with_ipc);
        manifest.ipc_channels.push("example-lyrics".into());
        assert_ne!(with_ipc, manifest.authorization());

        // ipcChannels without ipc:connect fails.
        manifest.permissions.retain(|p| p != "ipc:connect");
        assert!(manifest.validate().is_err());
        manifest.ipc_channels.clear();

        // process:spawn requires explicit processPrograms.
        manifest.permissions.push("process:spawn".into());
        assert!(manifest.validate().is_err());
        manifest.process_programs = vec!["   ".into()];
        assert!(manifest.validate().is_err());
        manifest.process_programs = vec!["yt-dlp".into(), "bin/helper-*".into()];
        manifest.validate().unwrap();
        let with_spawn = manifest.authorization();
        assert_ne!(base, with_spawn);
        manifest.process_programs = vec!["*".into()];
        assert_ne!(with_spawn, manifest.authorization());

        // processPrograms without process:spawn fails.
        manifest.permissions.retain(|p| p != "process:spawn");
        assert!(manifest.validate().is_err());
        manifest.process_programs.clear();

        // songMenuHides requires ui permission, valid IDs, and enters authorization.
        manifest.contributes.song_menu_hides = vec!["download".into(), "share".into()];
        manifest.validate().unwrap();
        assert_ne!(base, manifest.authorization());
        manifest
            .contributes
            .song_menu_hides
            .push("unknown-item".into());
        assert!(manifest.validate().is_err());
    }
    #[test]
    fn windows_require_explicit_permission_and_authorization_covers_exports() {
        let mut manifest: Manifest =
            serde_json::from_str(include_str!("../../../../plugins/ui-fixture/manifest.json"))
                .unwrap();
        let old = manifest.authorization();
        manifest.contributes.windows.push(PluginWindow {
            id: "desktop-lyrics".into(),
            export: "DesktopLyrics".into(),
        });
        assert!(manifest.validate().is_err());
        manifest.permissions.push("window:manage".into());
        manifest.validate().unwrap();
        assert_ne!(old, manifest.authorization());
        let authorized = manifest.authorization();
        manifest.contributes.windows[0].export = "OtherWindow".into();
        assert_ne!(authorized, manifest.authorization());
        manifest
            .contributes
            .windows
            .push(manifest.contributes.windows[0].clone());
        assert!(manifest.validate().is_err());
    }
    #[test]
    fn validates_tool_and_rejects_unsupported_file_scope() {
        let mut manifest: Manifest = serde_json::from_str(
            r#"{
                "id": "ncm-converter",
                "name": "NCM 格式转换",
                "version": "1.0.0",
                "frontend": "ui.mjs",
                "permissions": ["ui", "files:selected"],
                "fileRoots": ["*"],
                "engines": { "app": "^1.0.0", "pluginApi": "^3.0.0", "uiApi": "^3.0.0" },
                "contributes": {
                    "pages": [{ "id": "convert", "path": "/", "export": "ConverterPage" }],
                    "navigation": [{
                        "id": "convert-entry",
                        "label": "NCM 格式转换",
                        "page": "convert",
                        "category": "tool"
                    }]
                }
            }"#,
        )
        .unwrap();
        manifest.validate().unwrap();
        manifest.file_roots = vec!["C:/".into()];
        assert!(manifest.validate().is_err());
        manifest.file_roots = vec!["*".into()];
        manifest.permissions.retain(|p| p != "files:selected");
        assert!(manifest.validate().is_err());
    }
    #[test]
    fn validates_fullscreen_player_views_and_limits() {
        let mut manifest: Manifest =
            serde_json::from_str(include_str!("../../../../plugins/ui-fixture/manifest.json"))
                .unwrap();
        manifest.validate().unwrap();
        manifest.contributes.views[1].label = None;
        assert!(manifest.validate().is_err());
        manifest.contributes.views[1].label = Some("测试面板".into());
        manifest.contributes.views[2].label = Some("错误位置".into());
        assert!(manifest.validate().is_err());
        manifest.contributes.views[2].label = None;
        for index in 0..9 {
            manifest.contributes.views.push(View {
                id: format!("panel-{index}"),
                slot: FULLSCREEN_PLAYER_PANEL_SLOT.into(),
                label: Some(format!("面板 {index}")),
                export: format!("Panel{index}"),
            });
        }
        assert!(manifest.validate().is_err());
    }
    #[test]
    fn validates_download_plugin_and_rejects_unknown_menu_targets() {
        let value: serde_json::Value = serde_json::from_str(
            r#"{
                "id": "netease-download",
                "name": "网易云下载",
                "version": "1.1.0",
                "frontend": "ui.mjs",
                "configuration": "configuration.json",
                "permissions": ["ui", "config", "storage", "account:credentials", "player:control", "files:selected"],
                "engines": { "app": "^1.0.0", "pluginApi": "^3.0.0", "uiApi": "^3.0.0" },
                "contributes": {
                    "contextMenus": [{
                        "id": "download",
                        "target": "song",
                        "source": "netease",
                        "label": "下载",
                        "icon": "download",
                        "export": "downloadSong"
                    }],
                    "pages": [{ "id": "downloads", "path": "/", "export": "DownloadsPage" }],
                    "navigation": [{ "id": "downloads-entry", "label": "下载管理", "page": "downloads" }]
                }
            }"#,
        )
        .unwrap();
        serde_json::from_value::<Manifest>(value.clone())
            .unwrap()
            .validate()
            .unwrap();
        for (key, invalid) in [
            ("target", "album"),
            ("source", "../any"),
            ("export", "../run"),
            ("icon", "../icon"),
        ] {
            let mut candidate = value.clone();
            candidate["contributes"]["contextMenus"][0][key] = serde_json::json!(invalid);
            assert!(serde_json::from_value::<Manifest>(candidate)
                .unwrap()
                .validate()
                .is_err());
        }
    }
    #[test]
    fn validates_optional_metadata_and_preserves_authorization() {
        let value: serde_json::Value =
            serde_json::from_str(include_str!("../../../../plugins/ui-fixture/manifest.json"))
                .unwrap();
        let valid: Manifest = serde_json::from_value(value.clone()).unwrap();
        assert!(valid.validate().is_ok());
        let roundtrip = serde_json::to_value(&valid).unwrap();
        assert_eq!(roundtrip["description"], value["description"]);
        assert_eq!(roundtrip["repository"], value["repository"]);
        let mut attributed_value = value.clone();
        attributed_value["authors"] =
            serde_json::json!([{ "name": "Owner", "link": "https://github.com/owner" }]);
        let attributed: Manifest = serde_json::from_value(attributed_value.clone()).unwrap();
        assert!(attributed.validate().is_ok());
        assert_eq!(
            serde_json::to_value(&attributed).unwrap()["authors"],
            attributed_value["authors"]
        );
        assert_eq!(valid.authorization(), attributed.authorization());
        let mut arbitrary_authors = attributed.clone();
        arbitrary_authors.authors = Some(vec![]);
        assert!(arbitrary_authors.validate().is_ok());
        arbitrary_authors.authors = Some(vec![ManifestAuthor {
            name: "Owner".into(),
            link: Some("git@github.com:owner".into()),
        }]);
        assert!(arbitrary_authors.validate().is_ok());
        let mut legacy = value.clone();
        legacy.as_object_mut().unwrap().remove("description");
        legacy.as_object_mut().unwrap().remove("repository");
        let legacy: Manifest = serde_json::from_value(legacy).unwrap();
        assert!(legacy.validate().is_ok());
        assert_eq!(valid.authorization(), legacy.authorization());
        for invalid in ["".to_string(), "  ".to_string(), "文".repeat(1025)] {
            let mut candidate = value.clone();
            candidate["description"] = serde_json::json!(invalid);
            assert!(
                serde_json::from_value::<Manifest>(candidate)
                    .unwrap()
                    .validate()
                    .is_err(),
                "description: {invalid}"
            );
        }
        let mut candidate = valid;
        candidate.description = Some("文".repeat(1024));
        candidate.repository = Some("not a link".into());
        assert!(candidate.validate().is_ok());
    }
    #[test]
    fn rejects_paths_and_reserved_ids() {
        for path in ["../a", "/a", "a\\b", "C:/a", "a/%2e", "a//b", "a./b"] {
            assert!(safe_relative(path).is_err(), "{path}");
        }
        assert!(safe_relative("assets/cover.png").is_ok());
        for id in ["../bad", "con", "A", "com1", ""] {
            assert!(!valid_id(id));
        }
        assert!(valid_id("netease-island"));
    }
    #[test]
    fn manifest_ignores_unknown_fields_and_checks_contribution_references() {
        let value: serde_json::Value =
            serde_json::from_str(include_str!("../../../../plugins/ui-fixture/manifest.json"))
                .unwrap();
        let valid: Manifest = serde_json::from_value(value.clone()).unwrap();
        assert!(valid.validate().is_ok());
        for field in ["httpHosts", "websocketHosts", "coverHosts"] {
            let mut candidate = value.clone();
            candidate[field] = serde_json::json!(["example.org"]);
            let parsed = serde_json::from_value::<Manifest>(candidate).unwrap();
            assert_eq!(parsed.authorization(), valid.authorization(), "{field}");
        }
        let mut legacy_permissions = value.clone();
        legacy_permissions["permissions"]
            .as_array_mut()
            .unwrap()
            .extend([
                serde_json::json!("http:request"),
                serde_json::json!("http:transfer"),
                serde_json::json!("websocket"),
            ]);
        let legacy_permissions = serde_json::from_value::<Manifest>(legacy_permissions).unwrap();
        assert_eq!(
            legacy_permissions.permissions.len(),
            valid.permissions.len() + 3
        );
        assert_ne!(legacy_permissions.authorization(), valid.authorization());
        for (pointer, invalid) in [
            ("/id", serde_json::json!("../bad")),
            ("/version", serde_json::json!("latest")),
            ("/engines/pluginApi", serde_json::json!("^1.0.0")),
            ("/permissions", serde_json::json!(["http:any"])),
            ("/contributes/views/0/slot", serde_json::json!("unknown")),
            ("/frontend", serde_json::Value::Null),
        ] {
            let mut candidate = value.clone();
            *candidate.pointer_mut(pointer).unwrap() = invalid;
            assert!(
                serde_json::from_value::<Manifest>(candidate)
                    .unwrap()
                    .validate()
                    .is_err(),
                "{pointer}"
            );
        }
        let mut unknown = value.clone();
        unknown["network"] = serde_json::json!(true);
        serde_json::from_value::<Manifest>(unknown)
            .unwrap()
            .validate()
            .unwrap();

        let mut js_backend = value;
        js_backend["backend"] = serde_json::json!("backend.js");
        js_backend["engines"]["pluginApi"] = serde_json::json!("^3.5.0");
        js_backend["engines"]["uiApi"] = serde_json::json!("^3.5.0");
        serde_json::from_value::<Manifest>(js_backend.clone())
            .unwrap()
            .validate()
            .unwrap();
        js_backend["backend"] = serde_json::json!("backend.ts");
        assert!(serde_json::from_value::<Manifest>(js_backend)
            .unwrap()
            .validate()
            .is_err());
    }
}
