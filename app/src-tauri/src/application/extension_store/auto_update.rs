//! Background automatic update checks for installed plugins and music adapters.
//! Enabled by default (opt-out); refuses silent installation whenever permissions expand,
//! trust boundaries widen, or an adapter is currently playing audio.
use super::*;
use crate::{
    model::PlaybackStatus, music::adapter_install::AdapterPackageInfo, plugins::manifest::Manifest,
};

pub(super) const AUTO_UPDATE_KEY: &str = "extensionStoreAutoUpdate";
const STARTUP_DELAY: Duration = Duration::from_secs(15);
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AutoUpdateSkip {
    pub kind: Kind,
    pub id: String,
    pub version: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AutoUpdateSummary {
    pub checked: usize,
    pub updated: Vec<String>,
    pub skipped: Vec<AutoUpdateSkip>,
}

pub(super) fn plugin_auto_update_allowed(
    old: &Manifest,
    new: &Manifest,
) -> Result<(), &'static str> {
    if old.id != new.id {
        return Err("插件 ID 发生变化，需要手动确认");
    }
    let old_version = Version::parse(&old.version).map_err(|_| "已安装插件版本无效")?;
    let new_version = Version::parse(&new.version).map_err(|_| "新版本无效")?;
    if !new_version.cmp_precedence(&old_version).is_gt() {
        return Err("仅允许自动升级至更高版本");
    }
    if old.frontend.is_none() && new.frontend.is_some() {
        return Err("新版本引入了前端代码，需要手动确认");
    }
    if new
        .permissions
        .iter()
        .any(|p| !old.permissions.iter().any(|o| o == p))
    {
        return Err("新版本申请了额外权限，需要手动确认");
    }
    if new
        .file_roots
        .iter()
        .any(|r| !old.file_roots.iter().any(|o| o == r))
    {
        return Err("新版本扩大了文件访问范围，需要手动确认");
    }
    if new
        .ipc_channels
        .iter()
        .any(|c| !old.ipc_channels.iter().any(|o| o == c))
    {
        return Err("新版本扩大了本地通道白名单，需要手动确认");
    }
    if new
        .process_programs
        .iter()
        .any(|p| !old.process_programs.iter().any(|o| o == p))
    {
        return Err("新版本扩大了程序执行白名单，需要手动确认");
    }
    if new.contributes.windows.iter().any(|w| {
        !old.contributes
            .windows
            .iter()
            .any(|o| o.id == w.id && o.export == w.export)
    }) {
        return Err("新版本新增或更改了独立窗口声明，需要手动确认");
    }
    if new
        .contributes
        .song_menu_hides
        .iter()
        .any(|h| !old.contributes.song_menu_hides.iter().any(|o| o == h))
    {
        return Err("新版本新增了隐藏歌曲菜单项声明，需要手动确认");
    }
    Ok(())
}

pub(super) fn adapter_auto_update_allowed(
    preview: &AdapterPackageInfo,
    playing_source: Option<&str>,
) -> Result<(), &'static str> {
    if playing_source == Some(preview.id.as_str()) {
        return Err("正在播放此适配器的曲目，跳过自动更新");
    }
    if !preview.permission_changes.is_empty() {
        return Err("新版本权限发生变化，需要手动确认");
    }
    Ok(())
}

fn parse_auto_update_setting(value: Option<&str>) -> bool {
    value != Some("false")
}

impl ExtensionStore {
    pub(crate) fn auto_update_enabled(&self) -> AppResult<bool> {
        Ok(parse_auto_update_setting(
            self.store.setting(AUTO_UPDATE_KEY)?.as_deref(),
        ))
    }

    pub(crate) fn set_auto_update(&self, enabled: bool) -> AppResult<bool> {
        self.store
            .set_setting(AUTO_UPDATE_KEY, if enabled { "true" } else { "false" })?;
        if enabled {
            self.auto_update_wake.notify_one();
        }
        Ok(enabled)
    }

    fn playing_source(&self) -> Option<String> {
        let snapshot = self.player.snapshot().ok()?;
        if !matches!(
            snapshot.status,
            PlaybackStatus::Playing | PlaybackStatus::Loading | PlaybackStatus::Buffering
        ) {
            return None;
        }
        snapshot.current().map(|t| t.source_id().to_owned())
    }

    pub(crate) fn start_auto_update(self: &Arc<Self>, app: tauri::AppHandle) {
        if cfg!(target_os = "android") {
            return;
        }
        let weak = Arc::downgrade(self);
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(STARTUP_DELAY).await;
            loop {
                let Some(store) = weak.upgrade() else { break };
                match store.auto_update_enabled() {
                    Ok(true) => {
                        if let Err(error) = store.run_auto_update(&app).await {
                            crate::infrastructure::diagnostics::warn(
                                "extension_store.auto_update.run",
                                error,
                            );
                        }
                    }
                    Ok(false) => {}
                    Err(error) => {
                        crate::infrastructure::diagnostics::warn(
                            "extension_store.auto_update.setting",
                            error,
                        );
                    }
                }
                let wake = store.auto_update_wake.clone();
                drop(store);
                tokio::select! {
                    _ = tokio::time::sleep(CHECK_INTERVAL) => {}
                    _ = wake.notified() => {}
                }
            }
        });
    }

    pub(crate) async fn run_auto_update(
        self: &Arc<Self>,
        app: &tauri::AppHandle,
    ) -> AppResult<AutoUpdateSummary> {
        require_desktop_installation()?;
        let _operation = self
            .install
            .try_lock()
            .map_err(|_| "正在安装其他扩展，跳过本次自动更新")?;
        let source = self.source(None)?;
        let catalog = self.catalog(source).await?;
        let inventory = self.inventory().await?;
        let installed_plugins: BTreeMap<String, Manifest> = self
            .plugins
            .list()
            .unwrap_or_default()
            .into_iter()
            .map(|d| (d.manifest.id.clone(), d.manifest))
            .collect();

        let mut summary = AutoUpdateSummary::default();
        let mut adapters_updated = false;

        for entry in catalog.entries {
            let id = entry.text("id").to_owned();
            let version = entry.text("version").to_owned();
            let Some(installed_version) = inventory.installed(&entry) else {
                continue;
            };
            let bundled = inventory.bundled(&entry);
            if bundled || entry.reason(bundled).is_some() {
                continue;
            }
            if higher_version(&version, Some(installed_version)).is_err() {
                continue;
            }
            summary.checked += 1;
            if entry.flag("deprecated") {
                summary.skipped.push(AutoUpdateSkip {
                    kind: entry.kind,
                    id,
                    version,
                    reason: "此扩展已弃用，需要手动确认".into(),
                });
                continue;
            }
            let Some(artifact) = entry.artifact.clone() else {
                continue;
            };
            let file = match self.download(&artifact).await {
                Ok(file) => file,
                Err(error) => {
                    crate::infrastructure::diagnostics::warn(
                        "extension_store.auto_update.download",
                        &error,
                    );
                    summary.skipped.push(AutoUpdateSkip {
                        kind: entry.kind,
                        id,
                        version,
                        reason: error,
                    });
                    continue;
                }
            };
            let path = file.to_path_buf();
            let verify_path = path.clone();
            let verify_artifact = artifact.clone();
            if let Err(error) = blocking(move || verify_file(&verify_path, &verify_artifact)).await
            {
                summary.skipped.push(AutoUpdateSkip {
                    kind: entry.kind,
                    id,
                    version,
                    reason: error,
                });
                continue;
            }

            match entry.kind {
                Kind::Plugin => {
                    let Some(old_manifest) = installed_plugins.get(&id) else {
                        summary.skipped.push(AutoUpdateSkip {
                            kind: Kind::Plugin,
                            id,
                            version,
                            reason: "已安装插件清单不可用，需要手动确认".into(),
                        });
                        continue;
                    };
                    let preview_plugins = self.plugins.clone();
                    let preview_path = path.clone();
                    let new_manifest =
                        match blocking(move || preview_plugins.preview(&preview_path)).await {
                            Ok(manifest) => manifest,
                            Err(error) => {
                                summary.skipped.push(AutoUpdateSkip {
                                    kind: Kind::Plugin,
                                    id,
                                    version,
                                    reason: error,
                                });
                                continue;
                            }
                        };
                    if let Err(reason) = plugin_auto_update_allowed(old_manifest, &new_manifest) {
                        summary.skipped.push(AutoUpdateSkip {
                            kind: Kind::Plugin,
                            id,
                            version,
                            reason: reason.into(),
                        });
                        continue;
                    }
                    if let Err(error) = self
                        .plugins
                        .install_reviewed_expected(path, true, Some(new_manifest))
                        .await
                    {
                        crate::infrastructure::diagnostics::warn(
                            "extension_store.auto_update.install_plugin",
                            &error,
                        );
                        summary.skipped.push(AutoUpdateSkip {
                            kind: Kind::Plugin,
                            id,
                            version,
                            reason: error,
                        });
                        continue;
                    }
                    summary.updated.push(format!("plugin:{id}@{version}"));
                }
                Kind::Adapter => {
                    let preview_adapters = self.adapters.clone();
                    let preview_path = path.clone();
                    let preview =
                        match blocking(move || preview_adapters.preview(&preview_path)).await {
                            Ok(preview) => preview,
                            Err(error) => {
                                summary.skipped.push(AutoUpdateSkip {
                                    kind: Kind::Adapter,
                                    id,
                                    version,
                                    reason: error,
                                });
                                continue;
                            }
                        };
                    let playing = self.playing_source();
                    if let Err(reason) = adapter_auto_update_allowed(&preview, playing.as_deref()) {
                        summary.skipped.push(AutoUpdateSkip {
                            kind: Kind::Adapter,
                            id,
                            version,
                            reason: reason.into(),
                        });
                        continue;
                    }
                    if let Err(error) = self.adapters.install(path, true).await {
                        crate::infrastructure::diagnostics::warn(
                            "extension_store.auto_update.install_adapter",
                            &error,
                        );
                        summary.skipped.push(AutoUpdateSkip {
                            kind: Kind::Adapter,
                            id,
                            version,
                            reason: error,
                        });
                        continue;
                    }
                    adapters_updated = true;
                    summary.updated.push(format!("adapter:{id}@{version}"));
                }
            }
        }

        if adapters_updated {
            let _ = app.emit("adapters-changed", ()).inspect_err(|error| {
                crate::infrastructure::diagnostics::warn(
                    "extension_store.auto_update.adapters_changed",
                    error,
                );
            });
        }
        if !summary.updated.is_empty() {
            let _ = app
                .emit("extension-store-changed", ())
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "extension_store.auto_update.changed",
                        error,
                    );
                });
            let _ = app.emit(
                "playback-notice",
                format!("已自动更新 {} 项扩展。", summary.updated.len()),
            );
        }
        Ok(summary)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_manifest(version: &str) -> Manifest {
        serde_json::from_value(serde_json::json!({
            "id": "demo",
            "name": "Demo",
            "version": version,
            "frontend": "ui.mjs",
            "permissions": ["ui", "player:read"],
            "engines": { "app": "^1.0.0", "pluginApi": "^3.0.0", "uiApi": "^3.0.0" }
        }))
        .unwrap()
    }

    #[test]
    fn plugin_auto_update_allows_same_or_narrower_scope_and_blocks_expansion() {
        let old = sample_manifest("1.0.0");
        let safe = sample_manifest("1.1.0");
        assert!(plugin_auto_update_allowed(&old, &safe).is_ok());

        let same_ver = sample_manifest("1.0.0");
        assert!(plugin_auto_update_allowed(&old, &same_ver).is_err());

        let mut extra_perm = sample_manifest("1.1.0");
        extra_perm.permissions.push("ipc:connect".into());
        assert!(plugin_auto_update_allowed(&old, &extra_perm).is_err());

        let mut extra_ipc = sample_manifest("1.1.0");
        extra_ipc.ipc_channels.push("discord-ipc-*".into());
        assert!(plugin_auto_update_allowed(&old, &extra_ipc).is_err());

        let mut extra_proc = sample_manifest("1.1.0");
        extra_proc.process_programs.push("yt-dlp".into());
        assert!(plugin_auto_update_allowed(&old, &extra_proc).is_err());

        let mut extra_hide = sample_manifest("1.1.0");
        extra_hide
            .contributes
            .song_menu_hides
            .push("download".into());
        assert!(plugin_auto_update_allowed(&old, &extra_hide).is_err());

        let mut backend_only = sample_manifest("1.0.0");
        backend_only.frontend = None;
        backend_only.backend = Some("backend.wasm".into());
        let with_frontend = sample_manifest("1.1.0");
        assert!(plugin_auto_update_allowed(&backend_only, &with_frontend).is_err());
    }

    #[test]
    fn adapter_auto_update_blocks_active_playback_and_permission_changes() {
        let mut preview = AdapterPackageInfo {
            id: "demo".to_string().try_into().unwrap(),
            name: "Demo".into(),
            description: None,
            authors: vec![],
            repository: None,
            version: "1.1.0".into(),
            kind: "adapter".into(),
            permissions: crate::music::adapter_install::PermissionView {
                system: true,
                state: true,
                credentials: false,
            },
            installed_version: Some("1.0.0".into()),
            permission_changes: vec![],
            authorized: true,
            loaded: true,
            enabled: true,
            load_error: None,
        };
        assert!(adapter_auto_update_allowed(&preview, None).is_ok());
        assert!(adapter_auto_update_allowed(&preview, Some("other")).is_ok());
        assert!(adapter_auto_update_allowed(&preview, Some("demo")).is_err());

        preview.permission_changes.push("账号凭据".into());
        assert!(adapter_auto_update_allowed(&preview, None).is_err());
    }

    #[test]
    fn auto_update_defaults_to_enabled_and_respects_explicit_false() {
        assert!(parse_auto_update_setting(None));
        assert!(parse_auto_update_setting(Some("true")));
        assert!(!parse_auto_update_setting(Some("false")));
    }
}
