use super::*;

impl ExtensionStore {
    pub(crate) fn new(
        store: Arc<Store>,
        plugins: Arc<PluginManager>,
        adapters: Arc<AdapterInstaller>,
        bundled_directory: Option<PathBuf>,
    ) -> Arc<Self> {
        Arc::new(Self {
            http: plugins.shared_http(),
            store,
            plugins,
            adapters,
            bundled_directory,
            tickets: Mutex::new(Tickets::default()),
            prepare_slots: tokio::sync::Semaphore::new(1),
            requests: tokio::sync::Semaphore::new(4),
            install: tokio::sync::Mutex::new(()),
        })
    }
    pub(crate) fn cleanup(&self) {
        if let Ok(mut tickets) = self.tickets.lock() {
            tickets.0.clear();
        }
    }
    pub(crate) fn start_cleanup(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                let Some(store) = weak.upgrade() else { break };
                if let Ok(mut tickets) = store.tickets.lock() {
                    tickets.prune();
                };
            }
        });
    }
    pub(super) fn source(&self, source: Option<Source>) -> AppResult<Source> {
        select_source(&self.store, source)
    }
    pub(super) async fn catalog(&self, source: Source) -> AppResult<Catalog> {
        let _slot = self
            .requests
            .try_acquire()
            .map_err(|_| "商店请求繁忙，请稍后重试")?;
        tokio::time::timeout(INDEX_TIMEOUT, async {
            let mut response = fetch(&self.http, source.url(), false, INDEX_TIMEOUT).await?;
            if response
                .content_length()
                .is_some_and(|n| n > INDEX_BYTES as u64)
            {
                return Err("商店索引超过大小上限".into());
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|error| network_error(error, false))?
            {
                if chunk.len() > INDEX_BYTES.saturating_sub(bytes.len()) {
                    return Err("商店索引超过大小上限".into());
                }
                bytes.extend_from_slice(&chunk);
            }
            parse_catalog(&bytes)
        })
        .await
        .map_err(|_| "读取商店索引超时，请重试".to_owned())?
    }
    pub(super) async fn inventory(self: &Arc<Self>) -> AppResult<Inventory> {
        let this = self.clone();
        blocking(move || {
            let mut result = Inventory::default();
            for (id, version) in this.plugins.installed_versions()? {
                result.installed.insert((Kind::Plugin, id), version);
            }
            for (id, version) in this.adapters.installed_versions()? {
                result
                    .installed
                    .insert((Kind::Adapter, id.as_str().to_owned()), version);
            }
            // Cargo.lock identifies the native library actually linked into this host.
            let native_version = native_version(include_str!("../../../Cargo.lock"))?;
            result
                .bundled
                .insert("netease".into(), native_version.into());
            if let Some(bundled_directory) = &this.bundled_directory {
                match std::fs::read_dir(bundled_directory) {
                    Ok(entries) => {
                        for entry in entries {
                            let entry = entry.map_err(|e| e.to_string())?;
                            if !entry.file_type().map_err(|e| e.to_string())?.is_dir() {
                                continue;
                            }
                            let path = entry.path();
                            let mut bytes = Vec::new();
                            std::fs::File::open(path.join("manifest.json"))
                                .map_err(|e| e.to_string())?
                                .take(16385)
                                .read_to_end(&mut bytes)
                                .map_err(|e| e.to_string())?;
                            if bytes.len() > 16384 {
                                return Err("随包适配器描述超过大小上限".into());
                            }
                            let package = crate::music::adapter_install::parse_package(&bytes)
                                .map_err(|e| e.to_string())?;
                            let id = match (&package.descriptor, &package.resource_provider) {
                                (Some(d), None) => {
                                    d.validate().map_err(|e| e.to_string())?;
                                    d.source.as_str()
                                }
                                (None, Some(d)) => {
                                    d.validate().map_err(|e| e.to_string())?;
                                    d.id.as_str()
                                }
                                _ => return Err("随包适配器身份无效".into()),
                            };
                            if let Some(version) = package.version {
                                Version::parse(&version).map_err(|e| e.to_string())?;
                                result.bundled.insert(id.to_owned(), version);
                            }
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                    Err(error) => return Err(error.to_string()),
                }
            }
            for (id, version) in &result.bundled {
                result
                    .installed
                    .insert((Kind::Adapter, id.clone()), version.clone());
            }
            Ok(result)
        })
        .await
    }
    pub(super) async fn index(self: &Arc<Self>, source: Source) -> AppResult<Index> {
        let catalog = self.catalog(source).await?;
        let inventory = self.inventory().await?;
        let mut index = Index {
            source,
            url: source.url(),
            generated_at: catalog.generated_at,
            plugins: Vec::new(),
            adapters: Vec::new(),
        };
        for entry in catalog.entries {
            let value = entry.decorated(inventory.installed(&entry), inventory.bundled(&entry));
            match entry.kind {
                Kind::Plugin => index.plugins.push(value),
                Kind::Adapter => index.adapters.push(value),
            }
        }
        Ok(index)
    }
    pub(super) async fn download(&self, artifact: &Artifact) -> AppResult<tempfile::TempPath> {
        download_artifact(&self.http, artifact).await
    }
    pub(super) async fn package_review(
        self: &Arc<Self>,
        kind: Kind,
        path: PathBuf,
        id: String,
        version: String,
        repository: String,
        authors: Vec<AdapterAuthor>,
    ) -> AppResult<Review> {
        let this = self.clone();
        blocking(move || {
            let (
                actual_id,
                actual_version,
                name,
                installed_version,
                permissions,
                mut warnings,
                actual_repository,
                actual_authors,
            ) = match kind {
                Kind::Plugin => {
                    let manifest = this.plugins.preview(&path)?;
                    let installed = this.plugins.installed_versions()?.remove(&manifest.id);
                    let mut permissions = manifest.permissions.clone();
                    permissions.extend(manifest.file_roots.iter().map(|h| format!("files:{h}")));
                    let warnings = plugin_review_warnings(&manifest);
                    let authors = manifest
                        .authors
                        .clone()
                        .unwrap_or_default()
                        .into_iter()
                        .map(|author| AdapterAuthor {
                            name: author.name,
                            link: author.link,
                        })
                        .collect();
                    (
                        manifest.id,
                        manifest.version,
                        manifest.name,
                        installed,
                        permissions,
                        warnings,
                        manifest.repository,
                        authors,
                    )
                }
                Kind::Adapter => {
                    let preview = this.adapters.preview(&path)?;
                    let mut permissions = Vec::new();
                    for (enabled, name) in [
                        (preview.permissions.system, "system"),
                        (preview.permissions.state, "state"),
                        (preview.permissions.credentials, "credentials"),
                    ] {
                        if enabled {
                            permissions.push(name.into());
                        }
                    }
                    (
                        preview.id.as_str().to_owned(),
                        preview.version,
                        preview.name,
                        preview.installed_version,
                        permissions,
                        preview.permission_changes,
                        preview.repository,
                        preview.authors,
                    )
                }
            };
            verify_identity(&id, &version, &actual_id, &actual_version)?;
            verify_attribution(
                &repository,
                &authors,
                actual_repository.as_deref(),
                &actual_authors,
            )?;
            higher_version(&version, installed_version.as_deref())?;
            if permissions
                .iter()
                .any(|p| p == "credentials" || p == "account:credentials")
            {
                warnings.push("此扩展可读取账号凭据，请确认信任作者".into());
            }
            if permissions.iter().any(|p| p == "process:spawn") {
                warnings.push("此扩展申请敏感系统权限，请确认信任作者".into());
            }
            warnings.push("此扩展可访问任意网络地址，请确认信任作者".into());
            let permissions = permissions
                .iter()
                .map(|permission| permission_label(kind, permission))
                .collect();
            Ok(Review {
                token: String::new(),
                kind,
                id,
                version,
                name,
                installed_version,
                permissions,
                warnings,
            })
        })
        .await
    }
    pub(super) async fn prepare(
        self: &Arc<Self>,
        source: Source,
        kind: Kind,
        id: String,
        version: String,
    ) -> AppResult<Review> {
        let _slot = self
            .prepare_slots
            .try_acquire()
            .map_err(|_| "正在准备其他安装包，请稍后重试")?;
        {
            let mut tickets = self.tickets.lock().map_err(|_| "安装确认状态不可用")?;
            tickets.prune();
            if tickets.0.len() >= MAX_PENDING {
                return Err("待确认安装包已达上限，请先关闭其他安装确认".into());
            }
        }
        let catalog = self.catalog(source).await?;
        let entry = find_entry(&catalog, kind, &id)?;
        let inventory = self.inventory().await?;
        let artifact = entry
            .review(
                inventory.installed(entry),
                inventory.bundled(entry),
                &version,
            )?
            .clone();
        let file = self.download(&artifact).await?;
        let mut review = self
            .package_review(
                kind,
                file.to_path_buf(),
                id,
                version,
                entry.repository.clone(),
                entry.authors.clone(),
            )
            .await?;
        if entry.flag("deprecated") {
            review.warnings.push("此扩展已弃用，确认后仍可安装".into());
        }
        review.token = uuid::Uuid::new_v4().to_string();
        self.tickets
            .lock()
            .map_err(|_| "安装确认状态不可用")?
            .0
            .insert(
                review.token.clone(),
                Pending {
                    expires: token_expiry(),
                    source,
                    artifact,
                    file,
                    review: review.clone(),
                },
            );
        Ok(review)
    }
    pub(super) async fn install(
        self: &Arc<Self>,
        token: &str,
        confirmed: bool,
        app: &tauri::AppHandle,
    ) -> AppResult<()> {
        let _operation = self
            .install
            .try_lock()
            .map_err(|_| "正在安装其他扩展，请稍后重试")?;
        let pending = self
            .tickets
            .lock()
            .map_err(|_| "安装确认状态不可用")?
            .take(token)?;
        if !confirmed {
            return Err("安装前必须确认权限".into());
        }
        let catalog = self.catalog(pending.source).await?;
        let entry = find_entry(&catalog, pending.review.kind, &pending.review.id)?;
        let inventory = self.inventory().await?;
        let artifact = entry.review(
            inventory.installed(entry),
            inventory.bundled(entry),
            &pending.review.version,
        )?;
        unchanged_artifact(artifact, &pending.artifact)?;
        let path = pending.file.to_path_buf();
        let expected = artifact.clone();
        blocking(move || verify_file(&path, &expected)).await?;
        let mut review = self
            .package_review(
                entry.kind,
                pending.file.to_path_buf(),
                pending.review.id.clone(),
                pending.review.version.clone(),
                entry.repository.clone(),
                entry.authors.clone(),
            )
            .await?;
        if entry.flag("deprecated") {
            review.warnings.push("此扩展已弃用，确认后仍可安装".into());
        }
        review.token.clone_from(&pending.review.token);
        if review != pending.review {
            return Err("安装确认信息已变化，请重新准备并确认".into());
        }
        match entry.kind {
            Kind::Plugin => {
                self.plugins
                    .install_reviewed(pending.file.to_path_buf(), true)
                    .await?
            }
            Kind::Adapter => {
                self.adapters
                    .install(pending.file.to_path_buf(), true)
                    .await?;
                let _ = app.emit("adapters-changed", ()).inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "extension_store.adapters_changed",
                        error,
                    );
                });
            }
        }
        let _ = app
            .emit("extension-store-changed", ())
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("extension_store.changed", error);
            });
        Ok(())
    }
}
