//! Runtime installation and lifecycle for external music adapter Components.
//!
//! Installed packages are copied into application data before they are loaded.
//! The package itself never runs from the user selected path. A permission
//! fingerprint is persisted only after the user has confirmed the preview.

use super::{
    external::{host::Permissions, ExternalAdapter, ResourceComponent},
    identity::SourceId,
    provider::ResourceProviderDescriptor,
    service::MusicService,
};
use crate::{
    infrastructure::{http::Http, package_archive},
    model::AppResult,
    storage::Store,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

const MANIFEST_BYTES: usize = 64 * 1024;
const AUTH_PREFIX: &str = "musicAdapterAuthorizationV1:";
const ENABLED_PREFIX: &str = "musicAdapterEnabledV1:";
const PROVIDER_ENABLED_PREFIX: &str = "resourceProviderEnabledV1:";

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Package {
    pub(crate) version: Option<String>,
    #[serde(default)]
    pub(crate) authors: Vec<AdapterAuthor>,
    #[serde(default)]
    pub(crate) repository: Option<String>,
    pub(crate) descriptor: Option<super::adapter::SourceDescriptor>,
    pub(crate) resource_provider: Option<ResourceProviderDescriptor>,
    #[serde(default)]
    pub(crate) settings: Option<super::settings::AdapterSettingsDefinition>,
    #[serde(default)]
    pub(crate) connection_methods: Vec<super::adapter::LoginMethod>,
    #[serde(default)]
    pub(crate) lifecycle: super::external::AdapterLifecycle,
    pub(crate) permissions: Permissions,
    #[serde(skip)]
    pub(crate) lyric_platforms: std::collections::BTreeSet<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AdapterAuthor {
    pub(crate) name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) link: Option<String>,
}
#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PermissionView {
    pub system: bool,
    pub state: bool,
    pub credentials: bool,
}
impl From<&Permissions> for PermissionView {
    fn from(value: &Permissions) -> Self {
        Self {
            system: value.system,
            state: value.state,
            credentials: value.credentials,
        }
    }
}

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AdapterPackageInfo {
    pub id: SourceId,
    pub name: String,
    pub description: Option<String>,
    pub authors: Vec<AdapterAuthor>,
    pub repository: Option<String>,
    pub version: String,
    pub kind: String,
    pub permissions: PermissionView,
    pub installed_version: Option<String>,
    pub permission_changes: Vec<String>,
    pub authorized: bool,
    pub loaded: bool,
    pub enabled: bool,
    pub load_error: Option<String>,
}

#[derive(Clone)]
struct PackageWithPath {
    path: PathBuf,
    package: Package,
}

pub(crate) struct AdapterInstaller {
    root: PathBuf,
    music: Arc<MusicService>,
    store: Arc<Store>,
    http: Arc<Http>,
    operations: tokio::sync::Mutex<()>,
}

impl AdapterInstaller {
    pub(crate) fn new(
        root: PathBuf,
        music: Arc<MusicService>,
        store: Arc<Store>,
        http: Arc<Http>,
    ) -> AppResult<Arc<Self>> {
        fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        Ok(Arc::new(Self {
            root,
            music,
            store,
            http,
            operations: tokio::sync::Mutex::new(()),
        }))
    }

    pub(crate) async fn startup(&self) {
        let _guard = self.operations.lock().await;
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) => {
                crate::infrastructure::diagnostics::warn("adapter.install_startup_read", error);
                return;
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false)
                || entry.file_name().to_string_lossy().starts_with('.')
            {
                continue;
            }
            let info = match read_package(&path) {
                Ok(info) => info,
                Err(error) => {
                    crate::infrastructure::diagnostics::warn(
                        "adapter.install_startup_package",
                        format!(
                            "adapter={} skipped_package reason={error}",
                            entry.file_name().to_string_lossy()
                        ),
                    );
                    continue;
                }
            };
            if let Some(source) = source_of(&info.package) {
                if source == super::bundled::default_source() {
                    continue;
                }
                let begin = if info.package.descriptor.is_some() {
                    source_descriptor(&info.package)
                        .ok_or_else(|| "适配器描述缺失".to_owned())
                        .and_then(|descriptor| {
                            self.music
                                .adapters
                                .begin_loading_with_settings(
                                    descriptor,
                                    info.package.settings.clone(),
                                    info.package.connection_methods.clone(),
                                )
                                .map_err(|error| error.to_string())
                        })
                } else {
                    info.package
                        .resource_provider
                        .clone()
                        .ok_or_else(|| "音源描述缺失".to_owned())
                        .and_then(|descriptor| {
                            self.music
                                .adapters
                                .begin_resource_loading(descriptor, info.package.settings.clone())
                                .map_err(|error| error.to_string())
                        })
                };
                if let Err(error) = begin {
                    crate::infrastructure::diagnostics::warn(
                        "adapter.install_startup_begin",
                        error,
                    );
                    continue;
                }
                match self.authorization_status(&source, &info.package) {
                    Ok(AuthorizationStatus::Current) => {}
                    Ok(AuthorizationStatus::Legacy) => {
                        match permission_fingerprint(&info.package.permissions).and_then(
                            |fingerprint| self.store.set_setting(&auth_key(&source), &fingerprint),
                        ) {
                            Ok(()) => log::info!(
                                target: "nons::adapter",
                                "source={} stage=auth_migrate result=ok",
                                source.as_str()
                            ),
                            Err(error) => crate::infrastructure::diagnostics::warn(
                                "adapter.auth_migrate",
                                error,
                            ),
                        }
                    }
                    Ok(AuthorizationStatus::Unauthorized) => {
                        self.loading_failed(&info.package, &source, "适配器尚未获得安装授权");
                        continue;
                    }
                    Err(error) => {
                        crate::infrastructure::diagnostics::warn("adapter.auth_check", error);
                        self.loading_failed(&info.package, &source, "适配器授权状态读取失败");
                        continue;
                    }
                }
                if let Err(error) = self.load_package(&info.path, &info.package, false).await {
                    self.loading_failed(&info.package, &source, &error);
                }
            }
        }
    }

    fn loading_failed(&self, package: &Package, source: &SourceId, error: &str) {
        if package.resource_provider.is_some() {
            self.music.adapters.resource_loading_failed(source, error);
        } else {
            self.music.adapters.loading_failed(source, error);
        }
    }

    pub(crate) fn preview(&self, source: &Path) -> AppResult<AdapterPackageInfo> {
        let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let directory = temp.path().join("package");
        install_source(source, &directory)?;
        let info = read_package(&directory)?;
        let id = source_of(&info.package).ok_or("适配器描述缺失")?;
        let destination = self.root.join(id.as_str());
        let installed_version = if destination.exists() {
            read_installed_package(&destination)?.version
        } else {
            None
        };
        self.info(&info, installed_version)
    }

    pub(crate) async fn install(
        &self,
        source: PathBuf,
        authorized: bool,
    ) -> AppResult<AdapterPackageInfo> {
        let _guard = self.operations.lock().await;
        if !authorized {
            return Err("安装适配器前必须确认权限".into());
        }
        let staging = self.root.join(format!(".staging-{}", uuid::Uuid::new_v4()));
        let staging_for_task = staging.clone();
        let source_for_task = source.clone();
        let result = async {
            let package =
                tauri::async_runtime::spawn_blocking(move || -> AppResult<PackageWithPath> {
                    install_source(&source_for_task, &staging_for_task)?;
                    read_package(&staging_for_task)
                })
                .await
                .map_err(|error| format!("适配器解包任务失败：{error}"))??;
            let id = source_of(&package.package).ok_or("适配器描述缺失")?;
            if id == super::bundled::default_source() {
                return Err("不能覆盖或安装内置网易云适配器".into());
            }
            let destination = self.root.join(id.as_str());
            let previous = if destination.exists() {
                Some(read_installed_package(&destination)?)
            } else {
                None
            };
            let new_version =
                semver::Version::parse(package.package.version.as_deref().unwrap_or("0.0.0"))
                    .map_err(|_| "适配器版本无效")?;
            if let Some(previous) = &previous {
                let old_version =
                    semver::Version::parse(previous.version.as_deref().unwrap_or("0.0.0"))
                        .map_err(|_| "已安装适配器版本无效")?;
                if !new_version.cmp_precedence(&old_version).is_gt() {
                    return Err("只能安装更高版本的适配器".into());
                }
                if std::mem::discriminant(&previous.descriptor)
                    != std::mem::discriminant(&package.package.descriptor)
                {
                    return Err("适配器类型不能在升级时改变".into());
                }
            }
            let old_auth = self.store.setting(&auth_key(&id))?;
            self.store.set_setting(
                &auth_key(&id),
                &permission_fingerprint(&package.package.permissions)?,
            )?;
            let backup =
                self.root
                    .join(format!(".backup-{}-{}", id.as_str(), uuid::Uuid::new_v4()));
            let backup_move = backup.clone();
            let destination_move = destination.clone();
            let staging_move = staging.clone();
            tauri::async_runtime::spawn_blocking(move || -> AppResult<()> {
                if destination_move.exists() {
                    move_directory(&destination_move, &backup_move)
                        .map_err(|error| format!("已安装适配器备份失败：{error}"))?;
                }
                if let Err(error) = move_directory(&staging_move, &destination_move) {
                    if destination_move.exists() {
                        let _ = fs::remove_dir_all(&destination_move).inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "adapter.install_remove_partial",
                                error,
                            );
                        });
                    }
                    if backup_move.exists() {
                        let _ =
                            move_directory(&backup_move, &destination_move).inspect_err(|error| {
                                crate::infrastructure::diagnostics::warn(
                                    "adapter.install_restore_package",
                                    error,
                                );
                            });
                    }
                    return Err(format!("适配器包移动失败：{error}"));
                }
                Ok(())
            })
            .await
            .map_err(|error| format!("适配器安装移动任务失败：{error}"))?
            .inspect_err(|_| {
                let _ = restore_setting(&self.store, &auth_key(&id), old_auth.as_deref());
            })?;
            let replacing = previous.as_ref().is_some_and(|_| self.is_loaded(&id));
            if let Err(error) = self
                .load_package(&destination, &package.package, replacing)
                .await
            {
                let destination_rb = destination.clone();
                let backup_rb = backup.clone();
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    let _ = fs::remove_dir_all(&destination_rb).inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "adapter.install_remove_rejected",
                            error,
                        );
                    });
                    if backup_rb.exists() {
                        let _ = move_directory(&backup_rb, &destination_rb).inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "adapter.install_restore_package",
                                error,
                            );
                        });
                    }
                })
                .await
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("adapter.install_restore_join", error);
                });
                restore_setting(&self.store, &auth_key(&id), old_auth.as_deref())?;
                return Err(format!("适配器 Component 加载失败：{error}"));
            }
            if backup.exists() {
                let backup_cleanup = backup.clone();
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    let _ = fs::remove_dir_all(&backup_cleanup).inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "adapter.install_remove_backup",
                            error,
                        );
                    });
                })
                .await
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "adapter.install_remove_backup_join",
                        error,
                    );
                });
            }
            self.info(
                &PackageWithPath {
                    path: destination,
                    package: package.package,
                },
                previous.and_then(|item| item.version),
            )
        }
        .await;
        if result.is_err() && staging.exists() {
            let _ = fs::remove_dir_all(&staging).inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("adapter.install_remove_staging", error);
            });
        }
        result.inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("adapter.install", error);
        })
    }

    pub(crate) async fn uninstall(&self, id: SourceId, remove_data: bool) -> AppResult<()> {
        let _guard = self.operations.lock().await;
        if id == super::bundled::default_source() {
            return Err("不能卸载内置网易云适配器".into());
        }
        let destination = self.root.join(id.as_str());
        let package = read_package(&destination)?;
        let trash = self
            .root
            .join(format!(".remove-{}-{}", id.as_str(), uuid::Uuid::new_v4()));
        move_directory(&destination, &trash)?;
        let was_loaded = self.is_loaded(&id);
        let result = if package.package.descriptor.is_some() {
            self.music.adapters.remove(&id).map_err(|e| e.to_string())
        } else {
            self.music
                .adapters
                .remove_resource_provider(&id)
                .map_err(|e| e.to_string())
        };
        if let Err(error) = result {
            if was_loaded {
                let _ = move_directory(&trash, &destination);
                return Err(error);
            }
        }
        if let Err(error) = fs::remove_dir_all(&trash) {
            let _ = move_directory(&trash, &destination);
            return Err(error.to_string());
        }
        if remove_data {
            if let Some(accounts) = &self.music.accounts {
                for record in accounts.records(&id).map_err(|e| e.to_string())? {
                    accounts
                        .remove(&record.reference)
                        .map_err(|e| e.to_string())?;
                }
            }
            self.store
                .remove_setting(&format!("musicAdapterStateV1:{}", id.as_str()))?;
            self.store
                .remove_setting(&format!("adapterPreferencesV1:{}", id.as_str()))?;
            self.music.adapters.clear_configuration(&id);
            let _ = self.music.adapters.clear_diagnostics(id.as_str());
        }
        self.store.remove_setting(&auth_key(&id))?;
        self.store
            .remove_setting(&format!("{ENABLED_PREFIX}{}", id.as_str()))?;
        self.store
            .remove_setting(&format!("{PROVIDER_ENABLED_PREFIX}{}", id.as_str()))?;
        Ok(())
    }

    pub(crate) fn list(&self) -> AppResult<Vec<AdapterPackageInfo>> {
        let mut result = Vec::new();
        for entry in fs::read_dir(&self.root).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            if !entry.file_type().map_err(|e| e.to_string())?.is_dir()
                || entry.file_name().to_string_lossy().starts_with('.')
            {
                continue;
            }
            if let Ok(info) = read_package(&entry.path()) {
                result.push(self.info(
                    &info,
                    Some(info.package.version.clone().unwrap_or_default()),
                )?);
            }
        }
        result.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(result)
    }

    pub(crate) fn installed_versions(&self) -> AppResult<Vec<(SourceId, String)>> {
        let mut versions = Vec::new();
        for entry in fs::read_dir(&self.root).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            if !entry
                .file_type()
                .map_err(|error| error.to_string())?
                .is_dir()
                || entry.file_name().to_string_lossy().starts_with('.')
            {
                continue;
            }
            match read_installed_package(&entry.path()) {
                Ok(package) => {
                    if let (Some(id), Some(version)) = (source_of(&package), package.version) {
                        versions.push((id, version));
                    }
                }
                Err(error) => crate::infrastructure::diagnostics::warn(
                    "adapter.installed_versions",
                    format!(
                        "adapter={} ignored_package reason={error}",
                        entry.file_name().to_string_lossy()
                    ),
                ),
            }
        }
        Ok(versions)
    }

    fn info(
        &self,
        info: &PackageWithPath,
        installed_version: Option<String>,
    ) -> AppResult<AdapterPackageInfo> {
        let id = source_of(&info.package).ok_or("适配器描述缺失")?;
        let descriptor = source_descriptor(&info.package);
        let version = info.package.version.clone().ok_or("适配器版本缺失")?;
        let (loaded, enabled, load_error) = if info.package.descriptor.is_some() {
            self.music
                .adapters
                .statuses()
                .map_err(|e| e.to_string())?
                .into_iter()
                .find(|s| s.descriptor.source == id)
                .map(|s| {
                    (
                        !s.loading && s.load_error.is_none(),
                        s.enabled,
                        s.load_error,
                    )
                })
                .unwrap_or((false, false, None))
        } else {
            self.music
                .adapters
                .resource_provider_statuses()
                .map_err(|e| e.to_string())?
                .into_iter()
                .find(|s| s.descriptor.id == id)
                .map(|s| {
                    (
                        !s.loading && s.load_error.is_none(),
                        s.enabled,
                        s.load_error,
                    )
                })
                .unwrap_or((false, false, None))
        };
        let permission_changes = if self.root.join(id.as_str()) != info.path
            && self.root.join(id.as_str()).is_dir()
        {
            read_installed_package(&self.root.join(id.as_str()))
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("adapter.preview_permissions", error);
                })
                .ok()
                .map(|old| permission_changes(&old.permissions, &info.package.permissions))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        Ok(AdapterPackageInfo {
            id,
            name: descriptor
                .as_ref()
                .map(|d| d.display_name.clone())
                .unwrap_or_else(|| {
                    info.package
                        .resource_provider
                        .as_ref()
                        .map(|d| d.display_name.clone())
                        .unwrap_or_default()
                }),
            description: descriptor.and_then(|d| d.description).or_else(|| {
                info.package
                    .resource_provider
                    .as_ref()
                    .and_then(|d| d.description.clone())
            }),
            authors: info.package.authors.clone(),
            repository: info.package.repository.clone(),
            version,
            kind: if info.package.descriptor.is_some() {
                "adapter"
            } else {
                "provider"
            }
            .into(),
            permissions: (&info.package.permissions).into(),
            installed_version,
            permission_changes,
            authorized: self.is_authorized(&source_of(&info.package).unwrap(), &info.package)?,
            loaded,
            enabled,
            load_error,
        })
    }

    fn is_loaded(&self, id: &SourceId) -> bool {
        self.music
            .adapters
            .statuses()
            .map(|v| {
                v.into_iter()
                    .any(|s| s.descriptor.source == *id && !s.loading && s.load_error.is_none())
            })
            .unwrap_or(false)
            || self
                .music
                .adapters
                .resource_provider_statuses()
                .map(|v| {
                    v.into_iter()
                        .any(|s| s.descriptor.id == *id && !s.loading && s.load_error.is_none())
                })
                .unwrap_or(false)
    }

    fn authorization_status(
        &self,
        id: &SourceId,
        package: &Package,
    ) -> AppResult<AuthorizationStatus> {
        let stored = self.store.setting(&auth_key(id))?;
        let Some(stored) = stored.as_deref() else {
            return Ok(AuthorizationStatus::Unauthorized);
        };
        if stored == permission_fingerprint(&package.permissions)? {
            return Ok(AuthorizationStatus::Current);
        }
        if stored == legacy_permission_fingerprint(&package.permissions)? {
            return Ok(AuthorizationStatus::Legacy);
        }
        Ok(AuthorizationStatus::Unauthorized)
    }

    fn is_authorized(&self, id: &SourceId, package: &Package) -> AppResult<bool> {
        Ok(self.authorization_status(id, package)? != AuthorizationStatus::Unauthorized)
    }

    async fn load_package(
        &self,
        directory: &Path,
        package: &Package,
        replacing: bool,
    ) -> AppResult<()> {
        let accounts = self.music.accounts.clone().ok_or("账号服务未就绪")?;
        if let Some(descriptor) = &package.resource_provider {
            let host_identity = super::adapter::SourceDescriptor {
                source: descriptor.id.clone(),
                display_name: descriptor.display_name.clone(),
                description: descriptor.description.clone(),
                platforms: Default::default(),
                contract_version: descriptor.contract_version,
                login_methods: vec![],
                capabilities: Default::default(),
                share_link_templates: Default::default(),
            };
            let services = Arc::new(super::external::host::Services::new(
                accounts,
                Arc::downgrade(&self.music.adapters),
                self.store.clone(),
                self.http.clone(),
                package.permissions.clone(),
                host_identity,
            )?);
            let adapter = ResourceComponent::load_with_lifecycle(
                &component_path(directory)?,
                descriptor.clone(),
                services,
                package.settings.clone(),
                package.lifecycle,
            )
            .await
            .map_err(|e| e.to_string())?;
            let enabled = self
                .store
                .setting(&format!(
                    "{PROVIDER_ENABLED_PREFIX}{}",
                    descriptor.id.as_str()
                ))?
                .as_deref()
                != Some("false");
            if replacing {
                self.music
                    .adapters
                    .replace_resource_provider_with_enabled(Arc::new(adapter), enabled)
                    .map_err(|e| e.to_string())?;
            } else {
                self.music
                    .adapters
                    .register_resource_provider_with_enabled(Arc::new(adapter), enabled)
                    .map_err(|e| e.to_string())?;
            }
        } else if let Some(descriptor) = &package.descriptor {
            let services = Arc::new(super::external::host::Services::new(
                accounts.clone(),
                Arc::downgrade(&self.music.adapters),
                self.store.clone(),
                self.http.clone(),
                package.permissions.clone(),
                descriptor.clone(),
            )?);
            let adapter = ExternalAdapter::load_with_host_lifecycle_and_lyrics(
                &component_path(directory)?,
                services,
                package.settings.clone(),
                package.connection_methods.clone(),
                package.lifecycle,
                package.lyric_platforms.clone(),
            )
            .await
            .map_err(|e| e.to_string())?;
            let source = descriptor.source.clone();
            let session_accounts = accounts.clone();
            let session_source = source.clone();
            let session = Arc::new(move || session_accounts.session(&session_source));
            if replacing {
                self.music
                    .adapters
                    .replace(Arc::new(adapter), session)
                    .map_err(|e| e.to_string())?;
            } else {
                self.music
                    .adapters
                    .register(Arc::new(adapter), session)
                    .map_err(|e| e.to_string())?;
            }
            if self
                .store
                .setting(&format!("{ENABLED_PREFIX}{}", source.as_str()))?
                .as_deref()
                == Some("false")
            {
                self.music
                    .adapters
                    .set_enabled(&source, false)
                    .map_err(|e| e.to_string())?;
            }
        } else {
            return Err("适配器描述缺失".into());
        }
        Ok(())
    }
}

fn source_of(package: &Package) -> Option<SourceId> {
    package
        .descriptor
        .as_ref()
        .map(|d| d.source.clone())
        .or_else(|| package.resource_provider.as_ref().map(|d| d.id.clone()))
}
fn source_descriptor(package: &Package) -> Option<super::adapter::SourceDescriptor> {
    package.descriptor.clone().or_else(|| {
        package
            .resource_provider
            .as_ref()
            .map(|d| super::adapter::SourceDescriptor {
                source: d.id.clone(),
                display_name: d.display_name.clone(),
                description: d.description.clone(),
                platforms: Default::default(),
                contract_version: d.contract_version,
                login_methods: vec![],
                capabilities: Default::default(),
                share_link_templates: Default::default(),
            })
    })
}
fn auth_key(id: &SourceId) -> String {
    format!("{AUTH_PREFIX}{}", id.as_str())
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AuthorizationStatus {
    Unauthorized,
    Current,
    Legacy,
}

fn permission_fingerprint(permissions: &Permissions) -> AppResult<String> {
    let bytes = serde_json::to_vec(&serde_json::json!({
        "state": permissions.state,
        "credentials": permissions.credentials,
    }))
    .map_err(|e| e.to_string())?;
    Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
}

fn legacy_permission_fingerprint(permissions: &Permissions) -> AppResult<String> {
    let bytes = serde_json::to_vec(&serde_json::json!({
        "system": permissions.system,
        "state": permissions.state,
        "credentials": permissions.credentials,
    }))
    .map_err(|e| e.to_string())?;
    Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
}
fn permission_changes(old: &Permissions, new: &Permissions) -> Vec<String> {
    let mut changes = Vec::new();
    if old.credentials != new.credentials {
        changes.push("账号凭据".to_owned());
    }
    if old.state != new.state {
        changes.push("专属状态".to_owned());
    }
    changes
}
fn restore_setting(store: &Store, key: &str, value: Option<&str>) -> AppResult<()> {
    match value {
        Some(value) => store.set_setting(key, value),
        None => store.remove_setting(key),
    }
}

pub(crate) fn parse_package(bytes: &[u8]) -> Result<Package, serde_json::Error> {
    let mut raw: serde_json::Value = serde_json::from_slice(bytes)?;
    let lyric_platforms = raw
        .get_mut("descriptor")
        .and_then(|value| value.as_object_mut())
        .and_then(|descriptor| descriptor.remove("lyricPlatforms"))
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or_default();
    let mut package: Package = serde_json::from_value(raw)?;
    package.lyric_platforms = lyric_platforms;
    Ok(package)
}

/// Reads inventory metadata without requiring the installed runtime contract or manifest attribution.
fn read_installed_package(directory: &Path) -> AppResult<Package> {
    let package = read_package_manifest(directory)?;
    let id = source_of(&package).ok_or("适配器描述缺失")?;
    if directory.file_name().and_then(|name| name.to_str()) != Some(id.as_str()) {
        return Err("已安装适配器 ID 与目录不匹配，不能替换".into());
    }
    Ok(package)
}

fn read_package_manifest(directory: &Path) -> AppResult<Package> {
    let meta =
        fs::symlink_metadata(directory).map_err(|error| format!("适配器包目录不可读：{error}"))?;
    if !meta.is_dir() || is_link(&meta) {
        return Err("适配器包目录无效".into());
    }
    let manifest = directory.join("manifest.json");
    let mut bytes = Vec::new();
    fs::File::open(&manifest)
        .map_err(|error| format!("适配器包缺少 manifest.json：{error}"))?
        .take((MANIFEST_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MANIFEST_BYTES {
        return Err("适配器描述过大".into());
    }
    let package = parse_package(&bytes).map_err(|_| "适配器描述无效")?;
    nons_music_adapter_sdk::lyric::validate_lyric_platforms(&package.lyric_platforms)
        .map_err(|_| "适配器歌词平台声明无效")?;
    if let Some(settings) = &package.settings {
        settings.validate().map_err(|_| "适配器设置声明无效")?;
    }
    if !super::adapter::LoginMethod::validate_all(&package.connection_methods) {
        return Err("适配器连接方式无效".into());
    }
    if !package.connection_methods.is_empty()
        && !package.descriptor.as_ref().is_some_and(|descriptor| {
            descriptor
                .capabilities
                .contains(&nons_music_adapter_sdk::adapter::Capability::Account)
        })
    {
        return Err("连接方式需要账号能力".into());
    }
    let version = package.version.as_deref().ok_or("适配器版本缺失")?;
    semver::Version::parse(version).map_err(|_| "适配器版本无效")?;
    match (&package.descriptor, &package.resource_provider) {
        (Some(_), None) | (None, Some(_)) => (),
        _ => return Err("适配器必须声明一种描述".into()),
    }
    Ok(package)
}

fn read_package(directory: &Path) -> AppResult<PackageWithPath> {
    let package = read_package_manifest(directory)?;
    let contract_version = package
        .descriptor
        .as_ref()
        .map(|d| d.contract_version)
        .or_else(|| {
            package
                .resource_provider
                .as_ref()
                .map(|d| d.contract_version)
        })
        .ok_or("适配器描述缺失")?;
    if !nons_music_adapter_sdk::supports_contract_version(contract_version) {
        return Err(format!(
            "适配器契约版本不兼容：包声明 {contract_version}，当前支持 {}",
            super::CONTRACT_VERSION
        ));
    }
    match (&package.descriptor, &package.resource_provider) {
        (Some(d), None) => d.validate().map_err(|e| e.to_string())?,
        (None, Some(d)) => {
            d.validate().map_err(|e| e.to_string())?;
            if package.permissions.credentials {
                return Err("音源适配器不能申请账号权限".into());
            }
        }
        _ => return Err("适配器必须声明一种描述".into()),
    }
    let component = component_path(directory)?;
    let component_meta = fs::symlink_metadata(&component)
        .map_err(|error| format!("适配器 Component 不可读：{error}"))?;
    if !component_meta.is_file() || is_link(&component_meta) {
        return Err("适配器 Component 无效".into());
    }
    Ok(PackageWithPath {
        path: directory.to_path_buf(),
        package,
    })
}
fn component_path(directory: &Path) -> AppResult<PathBuf> {
    for candidate in [
        "adapter.component.wasm",
        "dist/adapter.component.wasm",
        "adapter.js",
        "dist/adapter.js",
    ] {
        let path = directory.join(candidate);
        if path.exists() {
            return Ok(path);
        }
    }
    Err("适配器包缺少 adapter.component.wasm 或 adapter.js（应位于包根或 dist/）".into())
}
fn is_link(meta: &fs::Metadata) -> bool {
    package_archive::is_link(meta)
}
fn install_source(source: &Path, target: &Path) -> AppResult<()> {
    fs::create_dir(target).map_err(|e| e.to_string())?;
    let result = (|| {
        let meta =
            fs::symlink_metadata(source).map_err(|error| format!("安装来源不可读：{error}"))?;
        if is_link(&meta) {
            return Err("安装来源不允许链接".into());
        }
        if meta.is_dir() {
            package_archive::copy_directory(source, target, "适配器包")
        } else {
            package_archive::extract_zip(source, target, "适配器包")
        }
    })()
    .and_then(|_| normalize_package_root(target));
    if result.is_err() {
        let _ = fs::remove_dir_all(target);
    }
    result
}
fn normalize_package_root(target: &Path) -> AppResult<()> {
    if target.join("manifest.json").is_file() {
        return Ok(());
    }
    let entries = fs::read_dir(target)
        .map_err(|error| format!("适配器包根目录不可读：{error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("适配器包根目录项不可读：{error}"))?;
    if entries.len() != 1 || !entries[0].file_type().map_err(|e| e.to_string())?.is_dir() {
        return Err("适配器包根目录缺少 manifest.json".into());
    }
    let nested = entries[0].path();
    if is_link(&fs::symlink_metadata(&nested).map_err(|e| e.to_string())?) {
        return Err("适配器包根目录不允许链接".into());
    }
    package_archive::copy_directory(&nested, target, "适配器包")?;
    fs::remove_dir_all(&nested).map_err(|e| e.to_string())?;
    Ok(())
}
fn move_directory(source: &Path, target: &Path) -> AppResult<()> {
    package_archive::move_directory(source, target, "适配器")
}

#[tauri::command]
pub async fn adapter_package_preview(
    path: String,
    installer: tauri::State<'_, Arc<AdapterInstaller>>,
) -> AppResult<AdapterPackageInfo> {
    let installer = installer.inner().clone();
    tauri::async_runtime::spawn_blocking(move || installer.preview(Path::new(&path)))
        .await
        .map_err(|error| error.to_string())?
}
#[tauri::command]
pub async fn adapter_install(
    path: String,
    authorized: bool,
    installer: tauri::State<'_, Arc<AdapterInstaller>>,
    app: tauri::AppHandle,
) -> AppResult<AdapterPackageInfo> {
    let result = installer.install(path.into(), authorized).await?;
    use tauri::Emitter;
    let _ = app.emit("adapters-changed", ());
    Ok(result)
}
#[tauri::command]
pub async fn adapter_uninstall(
    source: SourceId,
    remove_data: bool,
    installer: tauri::State<'_, Arc<AdapterInstaller>>,
    app: tauri::AppHandle,
) -> AppResult<()> {
    installer.uninstall(source, remove_data).await?;
    use tauri::Emitter;
    let _ = app.emit("adapters-changed", ());
    Ok(())
}
#[tauri::command]
pub async fn adapter_installed_list(
    installer: tauri::State<'_, Arc<AdapterInstaller>>,
) -> AppResult<Vec<AdapterPackageInfo>> {
    let installer = installer.inner().clone();
    tauri::async_runtime::spawn_blocking(move || installer.list())
        .await
        .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::{write::SimpleFileOptions, ZipWriter};

    #[test]
    fn package_paths_reject_traversal_and_absolute_names() {
        for path in ["../escape", "/absolute", "C:/absolute", "a/../b"] {
            assert!(
                package_archive::safe_relative(path).is_err(),
                "accepted unsafe path {path}"
            );
        }
        assert_eq!(
            package_archive::safe_relative("assets/icon.png").unwrap(),
            PathBuf::from("assets/icon.png")
        );
    }

    #[test]
    fn zip_import_rejects_traversal_and_removes_staging() {
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("adapter.zip");
        let mut zip = ZipWriter::new(fs::File::create(&archive).unwrap());
        zip.start_file("../escape", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"bad").unwrap();
        zip.finish().unwrap();
        let staging = root.path().join("staging");
        assert!(install_source(&archive, &staging).is_err());
        assert!(!staging.exists());
        assert!(!root.path().join("escape").exists());
    }

    #[test]
    fn permission_changes_identify_each_changed_capability() {
        let old = Permissions {
            system: false,
            state: false,
            credentials: false,
        };
        let new = Permissions {
            system: true,
            state: true,
            credentials: true,
        };
        assert_eq!(permission_changes(&old, &new), vec!["账号凭据", "专属状态"]);
    }

    #[test]
    fn removed_network_and_system_fields_do_not_affect_authorization() {
        let legacy: Permissions = serde_json::from_value(serde_json::json!({
            "http": false,
            "websocket": true,
            "httpHosts": ["old.example"],
            "websocketHosts": ["socket.example"],
            "system": true,
            "state": false,
            "credentials": false
        }))
        .unwrap();
        let current: Permissions = serde_json::from_value(serde_json::json!({
            "state": false,
            "credentials": false
        }))
        .unwrap();
        assert_eq!(
            permission_fingerprint(&legacy).unwrap(),
            permission_fingerprint(&current).unwrap()
        );
        assert!(permission_changes(&legacy, &current).is_empty());
    }

    #[test]
    fn legacy_stored_authorization_fingerprint_is_accepted_and_migrated_on_startup() {
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&directory.path().join("state.sqlite3")).unwrap());
        let adapters = Arc::new(crate::music::manager::AdapterManager::default());
        let installer = AdapterInstaller::new(
            directory.path().join("adapters"),
            Arc::new(crate::music::service::MusicService::new(adapters.clone())),
            store.clone(),
            Arc::new(Http::new().unwrap()),
        )
        .unwrap();
        let package = installer.root.join("fixture");
        fs::create_dir(&package).unwrap();
        fs::write(
            package.join("manifest.json"),
            serde_json::json!({
                "version": "1.0.0",
                "authors": [{ "name": "Fixture" }],
                "repository": "https://example.com/fixture",
                "resourceProvider": {
                    "id": "fixture",
                    "displayName": "Fixture",
                    "contractVersion": crate::music::CONTRACT_VERSION,
                    "platforms": ["netease"],
                    "searchPlatforms": []
                },
                "permissions": {
                    "system": true,
                    "state": true,
                    "credentials": false
                }
            })
            .to_string(),
        )
        .unwrap();
        fs::write(package.join("adapter.component.wasm"), b"invalid component").unwrap();
        let parsed = read_package(&package).unwrap();
        let id = source_of(&parsed.package).unwrap();
        let legacy_hash = legacy_permission_fingerprint(&parsed.package.permissions).unwrap();
        let current_hash = permission_fingerprint(&parsed.package.permissions).unwrap();
        assert_ne!(legacy_hash, current_hash);

        store.set_setting(&auth_key(&id), &legacy_hash).unwrap();
        assert!(installer.is_authorized(&id, &parsed.package).unwrap());
        assert_eq!(
            installer
                .authorization_status(&id, &parsed.package)
                .unwrap(),
            AuthorizationStatus::Legacy
        );

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(installer.startup());
        // Should pass authorization, migrate the stored hash, and fail only on component load.
        assert_eq!(
            store.setting(&auth_key(&id)).unwrap().as_deref(),
            Some(current_hash.as_str())
        );
        let status = adapters
            .resource_provider_statuses()
            .unwrap()
            .pop()
            .unwrap();
        assert!(!status.load_error.unwrap().contains("授权"));

        let mut changed = parsed.package.clone();
        changed.permissions.state = false;
        assert!(!installer.is_authorized(&id, &changed).unwrap());
    }

    #[test]
    fn package_component_accepts_the_published_dist_layout() {
        let root = tempfile::tempdir().unwrap();
        let package = root.path().join("adapter");
        fs::create_dir_all(package.join("dist")).unwrap();
        fs::write(
            package.join("manifest.json"),
            serde_json::json!({
                "version": "1.0.0",
                "resourceProvider": {
                    "id": "fixture",
                    "displayName": "Fixture",
                    "contractVersion": crate::music::CONTRACT_VERSION,
                    "platforms": ["netease"],
                    "searchPlatforms": []
                },
                "permissions": {
                    "system": false,
                    "state": false,
                    "credentials": false
                }
            })
            .to_string(),
        )
        .unwrap();
        fs::write(package.join("dist/adapter.component.wasm"), b"component").unwrap();
        assert!(read_package(&package).is_ok());
    }

    #[test]
    fn resource_provider_allows_settings_and_state_but_rejects_credentials() {
        let root = tempfile::tempdir().unwrap();
        let package = root.path().join("adapter");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("adapter.component.wasm"), b"component").unwrap();
        let mut manifest = serde_json::json!({
            "version": "1.0.0",
            "resourceProvider": {
                "id": "fixture",
                "displayName": "Fixture",
                "contractVersion": crate::music::CONTRACT_VERSION,
                "platforms": ["netease"],
                "searchPlatforms": []
            },
            "settings": {
                "version": 1,
                "fields": [{
                    "key": "prefer-lossless",
                    "title": "优先无损",
                    "schema": { "type": "boolean" },
                    "default": true,
                    "editor": { "kind": "switch" }
                }]
            },
            "permissions": {
                "system": false,
                "state": true,
                "credentials": false
            }
        });
        fs::write(package.join("manifest.json"), manifest.to_string()).unwrap();
        assert!(read_package(&package).is_ok());
        manifest["permissions"]["credentials"] = true.into();
        fs::write(package.join("manifest.json"), manifest.to_string()).unwrap();
        assert!(read_package(&package).is_err());

        // Also accept native QuickJS entry (dist/adapter.js).
        manifest["permissions"]["credentials"] = false.into();
        fs::write(package.join("manifest.json"), manifest.to_string()).unwrap();
        fs::remove_file(package.join("adapter.component.wasm")).unwrap();
        fs::create_dir_all(package.join("dist")).unwrap();
        fs::write(
            package.join("dist/adapter.js"),
            "module.exports = { call() { return '{}'; } };",
        )
        .unwrap();
        assert!(read_package(&package).is_ok());
    }

    #[test]
    fn zip_with_one_top_level_folder_is_flattened_before_validation() {
        let root = tempfile::tempdir().unwrap();
        let archive = root.path().join("adapter.zip");
        let mut zip = ZipWriter::new(fs::File::create(&archive).unwrap());
        for (name, bytes) in [
            ("qqmusic/manifest.json", br#"{}"#.as_slice()),
            ("qqmusic/adapter.component.wasm", b"component".as_slice()),
        ] {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
        let staging = root.path().join("staging");
        install_source(&archive, &staging).unwrap();
        assert!(staging.join("manifest.json").is_file());
        assert!(staging.join("adapter.component.wasm").is_file());
        assert!(!staging.join("qqmusic").exists());
    }

    #[tokio::test]
    async fn provider_startup_failure_finishes_loading_for_authorization_and_component_errors() {
        use crate::music::{manager::AdapterManager, service::MusicService};
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&directory.path().join("state.sqlite3")).unwrap());
        let adapters = Arc::new(AdapterManager::default());
        let installer = AdapterInstaller::new(
            directory.path().join("adapters"),
            Arc::new(MusicService::new(adapters.clone())),
            store.clone(),
            Arc::new(Http::new().unwrap()),
        )
        .unwrap();
        let package = installer.root.join("fixture");
        fs::create_dir(&package).unwrap();
        fs::write(package.join("manifest.json"), serde_json::json!({
            "version": "1.0.0",
            "authors": [{ "name": "Fixture" }],
            "repository": "https://example.com/fixture",
            "resourceProvider": { "id": "fixture", "displayName": "Fixture", "contractVersion": crate::music::CONTRACT_VERSION,
                "platforms": ["netease"], "searchPlatforms": [] },
            "permissions": { "system": false,
                "state": false, "credentials": false }
        }).to_string()).unwrap();
        fs::write(package.join("adapter.component.wasm"), b"invalid component").unwrap();
        installer.startup().await;
        let status = adapters
            .resource_provider_statuses()
            .unwrap()
            .pop()
            .unwrap();
        assert!(!status.loading && !status.enabled);
        assert!(status.load_error.unwrap().contains("授权"));
        let parsed = read_package(&package).unwrap();
        let id = source_of(&parsed.package).unwrap();
        store
            .set_setting(
                &auth_key(&id),
                &permission_fingerprint(&parsed.package.permissions).unwrap(),
            )
            .unwrap();
        installer.startup().await;
        let status = adapters
            .resource_provider_statuses()
            .unwrap()
            .pop()
            .unwrap();
        assert!(!status.loading && !status.enabled);
        assert!(status.load_error.is_some());
    }

    #[tokio::test]
    #[ignore = "Requires NONS_REAL_ADAPTER_ZIP; installs into isolated temporary storage"]
    async fn real_downloaded_package_can_install_and_restore() {
        use crate::music::{
            accounts::{AccountManager, CredentialStore},
            MusicResult,
        };

        #[derive(Default)]
        struct Secrets(std::sync::Mutex<std::collections::BTreeMap<String, Vec<u8>>>);
        impl CredentialStore for Secrets {
            fn read(&self, key: &str) -> MusicResult<Option<Vec<u8>>> {
                Ok(self.0.lock().unwrap().get(key).cloned())
            }
            fn write(&self, key: &str, bytes: &[u8]) -> MusicResult<()> {
                self.0.lock().unwrap().insert(key.into(), bytes.to_vec());
                Ok(())
            }
            fn delete(&self, key: &str) -> MusicResult<()> {
                self.0.lock().unwrap().remove(key);
                Ok(())
            }
        }

        let source = PathBuf::from(
            std::env::var_os("NONS_REAL_ADAPTER_ZIP").expect("set NONS_REAL_ADAPTER_ZIP"),
        );
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&directory.path().join("accounts.sqlite3")).unwrap());
        let secrets = Arc::new(Secrets::default());
        let http = Arc::new(Http::new().unwrap());
        let create = || {
            let accounts = Arc::new(AccountManager::new(store.clone(), secrets.clone()).unwrap());
            let (music, _) = crate::music::bundled::service(accounts).unwrap();
            AdapterInstaller::new(
                directory.path().join("adapters"),
                Arc::new(music),
                store.clone(),
                http.clone(),
            )
            .unwrap()
        };
        let installer = create();
        let preview = installer.preview(&source).unwrap();
        assert!(!preview.loaded && !preview.authorized);
        assert!(installer.install(source.clone(), false).await.is_err());
        assert!(installer.list().unwrap().is_empty());
        let installed = installer.install(source.clone(), true).await.unwrap();
        assert_eq!(installed.id, preview.id);
        assert_eq!(installed.version, preview.version);
        assert!(installed.loaded && installed.authorized);
        assert!(component_path(&installer.root.join(installed.id.as_str()))
            .unwrap()
            .is_file());
        assert!(installer
            .install(source, true)
            .await
            .err()
            .unwrap()
            .contains("更高版本"));

        let broken = directory.path().join("broken-upgrade");
        fs::create_dir(&broken).unwrap();
        let mut manifest: serde_json::Value = serde_json::from_slice(
            &fs::read(
                installer
                    .root
                    .join(installed.id.as_str())
                    .join("manifest.json"),
            )
            .unwrap(),
        )
        .unwrap();
        let mut version = semver::Version::parse(&installed.version).unwrap();
        version.major += 1;
        manifest["version"] = serde_json::Value::String(version.to_string());
        fs::write(
            broken.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        fs::write(broken.join("adapter.component.wasm"), b"invalid component").unwrap();
        assert!(installer
            .install(broken, true)
            .await
            .err()
            .unwrap()
            .contains("Component"));
        let retained = installer.list().unwrap().pop().unwrap();
        assert_eq!(retained.version, installed.version);
        assert!(retained.loaded && retained.authorized);
        drop(installer);

        let restored = create();
        restored.startup().await;
        let packages = restored.list().unwrap();
        assert_eq!(packages.len(), 1);
        assert!(packages[0].loaded && packages[0].authorized);
        assert_eq!(packages[0].id, installed.id);
        restored
            .uninstall(installed.id.clone(), false)
            .await
            .unwrap();
        assert!(restored.list().unwrap().is_empty());
        assert!(!restored.is_loaded(&installed.id));
        assert!(store.setting(&auth_key(&installed.id)).unwrap().is_none());
        eprintln!(
            "real adapter lifecycle passed: {} v{}",
            installed.id.as_str(),
            installed.version
        );
    }

    #[tokio::test]
    async fn incompatible_installed_adapter_can_be_updated_and_restored_on_restart() {
        use crate::music::accounts::{AccountManager, CredentialStore};
        struct Secrets;
        impl CredentialStore for Secrets {
            fn read(&self, _: &str) -> crate::music::MusicResult<Option<Vec<u8>>> {
                Ok(None)
            }
            fn write(&self, _: &str, _: &[u8]) -> crate::music::MusicResult<()> {
                Ok(())
            }
            fn delete(&self, _: &str) -> crate::music::MusicResult<()> {
                Ok(())
            }
        }
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&directory.path().join("state.sqlite3")).unwrap());
        let create = || {
            let accounts = Arc::new(AccountManager::new(store.clone(), Arc::new(Secrets)).unwrap());
            let (music, _) = crate::music::bundled::service(accounts).unwrap();
            AdapterInstaller::new(
                directory.path().join("adapters"),
                Arc::new(music),
                store.clone(),
                Arc::new(Http::new().unwrap()),
            )
            .unwrap()
        };
        let installer = create();
        let old = installer.root.join("fixture-radio");
        fs::create_dir(&old).unwrap();
        let mut manifest = serde_json::json!({
            "version": "1.0.0",
            "descriptor": {
                "source": "fixture-radio", "displayName": "外部测试来源",
                "description": "验证通用音源能力的测试平台",
                "platforms": ["fixture-radio", "netease"],
                "contractVersion": 1, "capabilities": ["search", "browse"]
            },
            "permissions": {"system": false, "state": false, "credentials": false}
        });
        fs::write(
            old.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        fs::write(old.join("adapter.component.wasm"), b"obsolete component").unwrap();
        assert!(read_package(&old).err().unwrap().contains("契约版本不兼容"));
        installer.startup().await;
        assert_eq!(
            installer.installed_versions().unwrap(),
            vec![(
                SourceId::try_from("fixture-radio".to_owned()).unwrap(),
                "1.0.0".into()
            )]
        );
        let new = directory.path().join("new");
        fs::create_dir(&new).unwrap();
        manifest["version"] = "1.1.0".into();
        manifest["descriptor"]["contractVersion"] = 2.into();
        manifest["authors"] = serde_json::json!([{ "name": "Fixture" }]);
        manifest["repository"] = "https://example.com/fixture".into();
        fs::write(
            new.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        fs::write(new.join("adapter.component.wasm"), b"broken update").unwrap();
        for version in ["0.9.0", "1.0.0", "1.0.0+rebuilt"] {
            manifest["version"] = version.into();
            fs::write(
                new.join("manifest.json"),
                serde_json::to_vec(&manifest).unwrap(),
            )
            .unwrap();
            assert!(installer
                .install(new.clone(), true)
                .await
                .err()
                .unwrap()
                .contains("更高版本"));
        }
        manifest["version"] = "1.1.0".into();
        manifest["descriptor"]["contractVersion"] = 1.into();
        fs::write(
            new.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        assert!(installer
            .preview(&new)
            .err()
            .unwrap()
            .contains("契约版本不兼容"));
        assert!(installer
            .install(new.clone(), true)
            .await
            .err()
            .unwrap()
            .contains("契约版本不兼容"));
        manifest["descriptor"]["contractVersion"] = 2.into();
        fs::write(
            new.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        assert_eq!(
            installer
                .preview(&new)
                .unwrap()
                .installed_version
                .as_deref(),
            Some("1.0.0")
        );
        let id = SourceId::try_from("fixture-radio".to_owned()).unwrap();
        store
            .set_setting(&auth_key(&id), "original-authorization")
            .unwrap();
        let old_manifest = fs::read(old.join("manifest.json")).unwrap();
        let error = installer.install(new.clone(), true).await.err().unwrap();
        assert!(error.contains("Component 加载失败"), "{error}");
        assert_eq!(fs::read(old.join("manifest.json")).unwrap(), old_manifest);
        assert_eq!(
            fs::read(old.join("adapter.component.wasm")).unwrap(),
            b"obsolete component"
        );
        assert_eq!(
            store.setting(&auth_key(&id)).unwrap().as_deref(),
            Some("original-authorization")
        );
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "../../plugins/music-fixture/backend/target/wasm32-unknown-unknown/release/music_fixture.wasm",
        );
        fs::copy(fixture, new.join("adapter.component.wasm"))
            .expect("Build music fixture before running tests");
        store
            .set_setting("musicAdapterStateV1:fixture-radio", "preserved")
            .unwrap();
        let installed = installer
            .install(new.clone(), true)
            .await
            .unwrap_or_else(|error| {
                panic!("compatible update blocked by incompatible old adapter: {error}")
            });
        assert_eq!(installed.version, "1.1.0");
        assert!(installed.loaded && installed.authorized);
        assert!(installer
            .install(new, true)
            .await
            .err()
            .unwrap()
            .contains("更高版本"));
        drop(installer);
        let restored = create();
        restored.startup().await;
        let installed = restored.list().unwrap().pop().unwrap();
        assert_eq!(installed.version, "1.1.0");
        assert!(installed.loaded && installed.authorized);
        assert_eq!(
            store
                .setting("musicAdapterStateV1:fixture-radio")
                .unwrap()
                .as_deref(),
            Some("preserved")
        );
    }

    #[test]
    fn incompatible_installed_provider_metadata_checks_identity_and_version() {
        let directory = tempfile::tempdir().unwrap();
        let package = directory.path().join("fixture");
        fs::create_dir(&package).unwrap();
        let path = package.join("manifest.json");
        let mut manifest = serde_json::json!({
            "version": "1.0.0",
            "authors": [{ "name": "Fixture" }],
            "repository": "https://example.com/fixture",
            "resourceProvider": {
                "id": "fixture", "displayName": "Fixture", "contractVersion": 1,
                "platforms": ["netease"], "searchPlatforms": []
            },
            "permissions": {"system": false, "state": false, "credentials": false}
        });
        fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        fs::write(
            package.join("adapter.component.wasm"),
            b"obsolete component",
        )
        .unwrap();
        assert!(read_package(&package)
            .err()
            .unwrap()
            .contains("契约版本不兼容"));
        let metadata = read_installed_package(&package).unwrap();
        assert!(metadata.resource_provider.is_some());
        assert_eq!(metadata.version.as_deref(), Some("1.0.0"));
        manifest["resourceProvider"]["id"] = "other".into();
        fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert!(read_installed_package(&package)
            .err()
            .unwrap()
            .contains("ID"));
        manifest["resourceProvider"]["id"] = "fixture".into();
        manifest["version"] = "invalid".into();
        fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert!(read_installed_package(&package)
            .err()
            .unwrap()
            .contains("版本无效"));
    }
}
