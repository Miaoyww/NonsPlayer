mod assets;
mod audio_analysis;
pub use audio_analysis::AudioAnalysis;
mod audio_files;
mod capability;
#[cfg(desktop)]
mod clipboard;
#[cfg(target_os = "android")]
#[path = "android_clipboard.rs"]
mod clipboard;
pub(crate) mod configuration;
mod database;
mod diagnostics;
mod dialogs;
mod files;
mod http;
mod install;
mod ipc;
pub mod manifest;
mod music;
mod playback_events;
#[cfg(feature = "plugin-probe")]
pub mod probe;
mod processes;
mod runtime;
mod secrets;
pub(crate) mod settings;
mod transfers;
mod upgrade;
mod windows;

use crate::{model::AppResult, player::Player};
use capability::Context;
use database::Database;
use manifest::Manifest;
use music::SongService;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tauri::{Emitter, Manager, State};
use tauri_plugin_opener::OpenerExt;

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Descriptor {
    pub manifest: Manifest,
    pub enabled: bool,
    pub loaded: bool,
    pub generation: u64,
    pub error: Option<String>,
}
struct Record {
    descriptor: Descriptor,
    context: Context,
    runtime: Option<Arc<tokio::sync::Mutex<runtime::Runtime>>>,
    ready: bool,
}
#[derive(Clone, PartialEq, Eq)]
struct ClipboardChange {
    text: String,
    targets: Vec<(String, u64)>,
}
pub struct PluginManager {
    root: PathBuf,
    database: Arc<Database>,
    configurations: Arc<configuration::Configurations>,
    files: Arc<files::Files>,
    songs: Arc<SongService>,
    http: Arc<http::Http>,
    transfers: Arc<transfers::Transfers>,
    processes: Arc<processes::Processes>,
    ipc: Arc<ipc::Ipc>,
    audio_analysis: Arc<audio_analysis::AudioAnalysis>,
    dialogs: Arc<dialogs::Dialogs>,
    windows: Arc<windows::Windows>,
    player: Arc<Player>,
    waveforms: Arc<crate::playback::waveform::WaveformService>,
    loudness: Arc<crate::playback::loudness::LoudnessService>,
    lyrics: Arc<crate::lyrics::LyricService>,
    lyrics_state: Arc<playback_events::LyricsState>,
    diagnostics: Arc<diagnostics::PluginDiagnostics>,
    app: tauri::AppHandle,
    records: Mutex<BTreeMap<String, Record>>,
    operations: tokio::sync::Mutex<()>,
    engine: Mutex<Option<wasmtime::Engine>>,
    generation: AtomicU64,
    stopped: AtomicBool,
    watcher: Mutex<Option<clipboard::Shutdown>>,
    clipboard_sender: tokio::sync::watch::Sender<Option<ClipboardChange>>,
    lifecycle: tokio::sync::watch::Sender<()>,
}

fn refresh_bundled(root: &Path, source: &Path, id: &str) -> AppResult<()> {
    let staging = root.join(format!(".bundled-{}", id));
    let backup = root.join(format!(".bundled-previous-{}-{}", id, uuid::Uuid::new_v4()));
    let destination = root.join(id);

    if staging.exists() {
        std::fs::remove_dir_all(&staging).map_err(|error| error.to_string())?;
    }
    install::install(source, &staging)?;

    if destination.exists() {
        std::fs::rename(&destination, &backup).map_err(|error| error.to_string())?;
    }
    if let Err(error) = std::fs::rename(&staging, &destination) {
        let restore = if backup.exists() {
            std::fs::rename(&backup, &destination)
        } else {
            Ok(())
        };
        return match restore {
            Ok(()) => Err(format!("随包插件发布失败：{error}")),
            Err(restore_error) => Err(format!(
                "随包插件发布失败：{error}；原插件恢复失败：{restore_error}"
            )),
        };
    }
    if backup.exists() {
        std::fs::remove_dir_all(&backup)
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("plugins.bundled_backup_cleanup", error);
            })
            .ok();
    }
    Ok(())
}

/// 随包插件只包含目录；`.gitkeep` 等占位文件直接忽略。
fn bundled_plugin_directories(bundled: &Path) -> AppResult<Vec<PathBuf>> {
    let mut directories = Vec::new();
    for entry in std::fs::read_dir(bundled).map_err(|e| e.to_string())? {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                crate::infrastructure::diagnostics::warn("plugins.bundled_entry", error);
                continue;
            }
        };
        let path = entry.path();
        if path.is_dir() {
            directories.push(path);
        }
    }
    Ok(directories)
}

impl PluginManager {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        app: tauri::AppHandle,
        data: &Path,
        music: Arc<crate::music::service::MusicService>,
        player: Arc<Player>,
        waveforms: Arc<crate::playback::waveform::WaveformService>,
        loudness: Arc<crate::playback::loudness::LoudnessService>,
        audio_analysis: Arc<audio_analysis::AudioAnalysis>,
        lyrics: Arc<crate::lyrics::LyricService>,
        http: Arc<http::Http>,
        bundled_directory: Option<PathBuf>,
    ) -> AppResult<Arc<Self>> {
        let root = data.join("plugins");
        #[cfg(not(target_os = "android"))]
        std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let (clipboard_sender, receiver) = tokio::sync::watch::channel(None);
        #[cfg(not(target_os = "android"))]
        let database = Arc::new(Database::open(&data.join("plugins.sqlite3"))?);
        #[cfg(target_os = "android")]
        let database = Arc::new(Database::open_memory()?);
        let configurations = Arc::new(configuration::Configurations::new(database.clone()));
        let files = Arc::new(files::Files::new(
            data.join("plugin-data"),
            database.clone(),
        ));
        let manager = Arc::new(Self {
            root,
            database,
            configurations,
            files,
            songs: Arc::new(SongService::new(music)),
            http,
            transfers: Arc::new(transfers::Transfers::default()),
            processes: Arc::new(processes::Processes::default()),
            ipc: Arc::new(ipc::Ipc::default()),
            audio_analysis,
            dialogs: Arc::new(dialogs::Dialogs::default()),
            windows: Arc::new(windows::Windows::default()),
            player,
            waveforms,
            loudness,
            lyrics,
            lyrics_state: Arc::new(playback_events::LyricsState::default()),
            diagnostics: Arc::new(diagnostics::PluginDiagnostics::default()),
            app,
            records: Default::default(),
            operations: Default::default(),
            engine: Default::default(),
            generation: AtomicU64::new(1),
            stopped: AtomicBool::new(false),
            watcher: Default::default(),
            clipboard_sender,
            lifecycle: tokio::sync::watch::channel(()).0,
        });
        // Functional plugins are desktop-only (ADR 0011): keep Android empty with no disk DB or idle tasks.
        #[cfg(target_os = "android")]
        {
            let _ = (bundled_directory, receiver);
            Ok(manager)
        }
        #[cfg(not(target_os = "android"))]
        {
            let mut receiver = receiver;
            // Bundled fixtures are available only to debug builds.
            if let Some(bundled) = bundled_directory {
                if bundled.is_dir() {
                    for path in bundled_plugin_directories(&bundled)? {
                        let manifest = match Manifest::read(&path) {
                            Ok(manifest) => manifest,
                            Err(error) => {
                                crate::infrastructure::diagnostics::warn(
                                    "plugins.bundled_manifest",
                                    error,
                                );
                                continue;
                            }
                        };
                        if let Err(error) = refresh_bundled(&manager.root, &path, &manifest.id) {
                            crate::infrastructure::diagnostics::warn(
                                "plugins.bundled_refresh",
                                error,
                            );
                        }
                    }
                }
            }
            manager.discover()?;
            let weak = Arc::downgrade(&manager);
            let mut changes = manager.configurations.changes.subscribe();
            tauri::async_runtime::spawn(async move {
                loop {
                    let ids = match changes.recv().await {
                        Ok(id) => vec![id],
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            let Some(manager) = weak.upgrade() else {
                                break;
                            };
                            manager
                                .list()
                                .inspect_err(|error| {
                                    crate::infrastructure::diagnostics::warn(
                                        "plugins.configuration_reload",
                                        error,
                                    )
                                })
                                .unwrap_or_default()
                                .into_iter()
                                .filter(|p| p.manifest.configuration.is_some())
                                .map(|p| p.manifest.id)
                                .collect()
                        }
                        Err(_) => break,
                    };
                    let Some(manager) = weak.upgrade() else {
                        break;
                    };
                    if manager.stopped.load(Ordering::SeqCst) {
                        break;
                    }
                    for id in ids {
                        let _ = (manager
                            .app
                            .emit("plugin-config-changed", serde_json::json!({"pluginId":id})))
                        .inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "plugins.config_changed.emit",
                                error,
                            );
                        });
                        let target = manager
                            .lock()
                            .inspect_err(|error| {
                                crate::infrastructure::diagnostics::warn(
                                    "plugins.config_changed.lookup_runtime",
                                    error,
                                );
                            })
                            .ok()
                            .and_then(|r| {
                                r.get(&id)
                                    .filter(|r| r.descriptor.loaded && r.runtime.is_some())
                                    .map(|r| r.descriptor.generation)
                            });
                        if let Some(generation) = target {
                            if let Ok(snapshot) = (manager.configurations.snapshot(&id))
                                .inspect_err(|error| {
                                    crate::infrastructure::diagnostics::warn(
                                        "plugins.config_changed.read_snapshot",
                                        error,
                                    );
                                })
                            {
                                if let Ok(args) = (serde_json::to_string(
                                &serde_json::json!({"revision":snapshot.revision,"pendingReload":snapshot.pending_reload}),
                            )).inspect_err(|error| { crate::infrastructure::diagnostics::warn("plugins.config_changed.serialize_event", error); }) {
                                let _ = (manager
                                    .invoke(&id, generation, "event:config-changed", &args)
                                    .await).inspect_err(|error| { crate::infrastructure::diagnostics::warn("plugins.config_changed.invoke", error); });
                            }
                            }
                        }
                    }
                }
            });
            let weak = Arc::downgrade(&manager);
            tauri::async_runtime::spawn(async move {
                while receiver.changed().await.is_ok() {
                    let change = receiver.borrow_and_update().clone();
                    let Some(manager) = weak.upgrade() else {
                        break;
                    };
                    if manager.stopped.load(Ordering::SeqCst) {
                        break;
                    }
                    if let Some(change) = change {
                        // Release consumed plaintext without discarding a newer change.
                        manager.clipboard_sender.send_if_modified(|pending| {
                            if pending.as_ref() == Some(&change) {
                                *pending = None;
                            }
                            false
                        });
                        manager.deliver_clipboard(&change).await;
                    }
                }
            });
            let weak = Arc::downgrade(&manager);
            let mut player_events = manager.player.subscribe_events();
            tauri::async_runtime::spawn(async move {
                let mut last_lyrics_key: Option<String> = None;
                loop {
                    match player_events.recv().await {
                        Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                    let Some(manager) = weak.upgrade() else {
                        break;
                    };
                    if manager.stopped.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(snapshot) = manager.player.snapshot() else {
                        continue;
                    };
                    let current_track = snapshot.current().cloned();
                    let next_key = current_track.as_ref().map(|t| t.key.clone());
                    if next_key != last_lyrics_key {
                        last_lyrics_key = next_key.clone();
                        if manager.has_lyrics_subscribers() {
                            match current_track {
                                None => {
                                    let payload = manager.lyrics_state.clear();
                                    manager.deliver_lyrics_event(payload).await;
                                }
                                Some(track) => {
                                    let manager = manager.clone();
                                    tauri::async_runtime::spawn(async move {
                                        let key = track.key.clone();
                                        match manager
                                            .lyrics_state
                                            .fetch_for_track(track, &manager.lyrics)
                                            .await
                                        {
                                            Ok(payload) => {
                                                let still_current = manager
                                                    .player
                                                    .snapshot()
                                                    .ok()
                                                    .and_then(|s| {
                                                        s.current().map(|t| t.key.clone())
                                                    })
                                                    .as_deref()
                                                    == Some(key.as_str());
                                                if still_current
                                                    && !manager.stopped.load(Ordering::SeqCst)
                                                {
                                                    manager.deliver_lyrics_event(payload).await;
                                                }
                                            }
                                            Err(error) => {
                                                crate::infrastructure::diagnostics::warn(
                                                    "plugins.lyrics.fetch",
                                                    error,
                                                );
                                            }
                                        }
                                    });
                                }
                            }
                        } else {
                            let _ = manager.lyrics_state.clear();
                        }
                    }
                }
            });
            Ok(manager)
        }
    }
    fn lock(&self) -> AppResult<std::sync::MutexGuard<'_, BTreeMap<String, Record>>> {
        self.records
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("plugins.registry.lock", error);
            })
            .map_err(|_| "插件注册表不可用".into())
    }
    fn context(&self, manifest: &Manifest, generation: u64) -> Context {
        Context {
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            generation,
            permissions: manifest.permissions.iter().cloned().collect(),
            file_roots: manifest.file_roots.clone(),
            ipc_channels: manifest.ipc_channels.clone(),
            process_programs: manifest.process_programs.clone(),
            plugin_dir: self.root.join(&manifest.id),
            http: self.http.clone(),
            transfers: self.transfers.clone(),
            processes: self.processes.clone(),
            ipc: self.ipc.clone(),
            audio_analysis: self.audio_analysis.clone(),
            dialogs: self.dialogs.clone(),
            windows: self.windows.clone(),
            window_exports: manifest
                .contributes
                .windows
                .iter()
                .map(|w| (w.id.clone(), w.export.clone()))
                .collect(),
            active: Arc::new(AtomicBool::new(false)),
            cancel: tokio_util::sync::CancellationToken::new(),
            database: self.database.clone(),
            configurations: self.configurations.clone(),
            files: self.files.clone(),
            songs: self.songs.clone(),
            player: self.player.clone(),
            waveforms: self.waveforms.clone(),
            loudness: self.loudness.clone(),
            lyrics: self.lyrics.clone(),
            lyrics_state: self.lyrics_state.clone(),
            app: self.app.clone(),
            event_budget: Arc::new(Mutex::new((Instant::now(), 0))),
            diagnostic_budget: Arc::new(Mutex::new((Instant::now(), 0))),
            cache_budget: Arc::new(Mutex::new((Instant::now(), 0))),
            diagnostics: self.diagnostics.clone(),
        }
    }
    pub fn discover(&self) -> AppResult<()> {
        if cfg!(target_os = "android") {
            return Ok(());
        }
        let mut records = self.lock()?;
        for entry in std::fs::read_dir(&self.root).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let id = entry.file_name().to_string_lossy().to_string();
            if !manifest::valid_id(&id) || records.contains_key(&id) {
                continue;
            }
            let meta = std::fs::symlink_metadata(entry.path()).map_err(|e| e.to_string())?;
            if manifest::is_link(&meta) || !meta.is_dir() {
                continue;
            }
            let (manifest, configuration) = match Manifest::read_configured(&entry.path()) {
                Ok((manifest, configuration)) if manifest.id == id => (manifest, configuration),
                Ok(_) => {
                    crate::infrastructure::diagnostics::warn(
                        "plugins.discover",
                        "manifest ID does not match directory",
                    );
                    continue;
                }
                Err(error) => {
                    crate::infrastructure::diagnostics::warn(
                        "plugins.discover",
                        format!("plugin={id} skipped_package reason={error}"),
                    );
                    continue;
                }
            };
            let generation = self.generation.fetch_add(1, Ordering::SeqCst);
            self.configurations.register(&id, configuration)?;
            let context = self.context(&manifest, generation);
            let descriptor = Descriptor {
                enabled: self.database.enabled(&id, &manifest.authorization())?,
                loaded: false,
                generation,
                error: None,
                manifest,
            };
            records.insert(
                id,
                Record {
                    descriptor,
                    context,
                    runtime: None,
                    ready: false,
                },
            );
        }
        Ok(())
    }
    pub fn list(&self) -> AppResult<Vec<Descriptor>> {
        Ok(self
            .lock()?
            .values()
            .map(|r| r.descriptor.clone())
            .collect())
    }
    fn notify(&self) {
        let _ = (self.app.emit("plugins-changed", ())).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("self.app.emit", error);
        });
    }
    pub async fn startup(self: &Arc<Self>) {
        if let Ok(plugins) = (self.list()).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("plugins.startup.list", error);
        }) {
            for plugin in plugins {
                if plugin.enabled {
                    let _ = (self.action(&plugin.manifest.id, "load", false).await).inspect_err(
                        |error| {
                            crate::infrastructure::diagnostics::warn("self.action", error);
                        },
                    );
                }
            }
        }
    }
    #[cfg(feature = "plugin-probe")]
    pub async fn install(self: &Arc<Self>, source: PathBuf) -> AppResult<()> {
        self.install_reviewed(source, false).await
    }
    fn get_engine(&self) -> AppResult<wasmtime::Engine> {
        let mut engine = self
            .engine
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("plugins.engine.lock", error);
            })
            .map_err(|_| "WASM Engine 不可用")?;
        if engine.is_none() {
            *engine = Some(runtime::engine()?);
        }
        engine.clone().ok_or_else(|| "WASM Engine 不可用".into())
    }
    pub async fn action(
        self: &Arc<Self>,
        id: &str,
        action: &str,
        confirmed: bool,
    ) -> AppResult<()> {
        let _operation = self.operations.lock().await;
        if !manifest::valid_id(id) {
            return Err("插件 ID 无效".into());
        }
        if !self.lock()?.contains_key(id) {
            return Err("插件未安装".into());
        }
        match action {
            "enable" => {
                if !confirmed {
                    return Err("请先确认插件权限和前端信任说明".into());
                }
                let scope = self
                    .lock()?
                    .get(id)
                    .ok_or("插件未安装")?
                    .descriptor
                    .manifest
                    .authorization();
                self.database.authorize(id, &scope)?;
                self.lock()?
                    .get_mut(id)
                    .ok_or("插件未安装")?
                    .descriptor
                    .enabled = true;
                self.load(id).await?;
            }
            "load" => {
                if !self.lock()?.get(id).ok_or("插件未安装")?.descriptor.enabled {
                    return Err("插件未启用".into());
                }
                self.load(id).await?;
            }
            "disable" => {
                self.database.enable(id, false)?;
                self.lock()?
                    .get_mut(id)
                    .ok_or("插件未安装")?
                    .descriptor
                    .enabled = false;
                self.unload(id).await?;
            }
            "unload" => {
                self.unload(id).await?;
            }
            "reload" => {
                self.unload(id).await?;
                if self.lock()?.get(id).ok_or("插件未安装")?.descriptor.enabled {
                    self.load(id).await?;
                }
            }
            "uninstall" | "uninstall-keep-data" => {
                self.database.enable(id, false)?;
                self.lock()?
                    .get_mut(id)
                    .ok_or("插件未安装")?
                    .descriptor
                    .enabled = false;
                self.unload(id).await?;
                let files = self.files.clone();
                let plugin_id = id.to_string();
                let program = self.root.join(id);
                let database = self.database.clone();
                let keep = action == "uninstall-keep-data";
                tauri::async_runtime::spawn_blocking(move || -> AppResult<()> {
                    files.revoke(&plugin_id, None)?;
                    secrets::clear(&plugin_id, &database)?;
                    std::fs::remove_dir_all(program).map_err(|e| e.to_string())?;
                    if !keep {
                        files.clear_data(&plugin_id)?;
                        database.remove(&plugin_id)?;
                    }
                    Ok(())
                })
                .await
                .map_err(|e| e.to_string())??;
                self.configurations.register(id, None)?;
                if !keep {
                    let _ = self.diagnostics.clear(id);
                }
                self.lock()?.remove(id);
            }
            _ => return Err("未知插件操作".into()),
        }
        self.sync_watcher()?;
        self.notify();
        Ok(())
    }
    async fn load(self: &Arc<Self>, id: &str) -> AppResult<()> {
        if self.lock()?.get(id).ok_or("插件未安装")?.descriptor.loaded {
            return Ok(());
        }
        let (manifest, configuration) = Manifest::read_configured(&self.root.join(id))?;
        if manifest.backend.is_some()
            && self
                .lock()?
                .values()
                .filter(|r| r.descriptor.loaded && r.runtime.is_some())
                .count()
                >= 4
        {
            return Err("同时加载的带后端插件最多 4 个".into());
        }
        let old = self
            .lock()?
            .get(id)
            .ok_or("插件未安装")?
            .descriptor
            .manifest
            .clone();
        if manifest.id != id || manifest.authorization() != old.authorization() {
            return Err("插件权限或版本已改变，请重新安装并授权".into());
        }
        if !self.database.enabled(id, &manifest.authorization())? {
            return Err("插件权限范围已改变，请重新确认授权".into());
        }
        let started = std::time::Instant::now();
        let generation = self.generation.fetch_add(1, Ordering::SeqCst);
        self.configurations.register(id, configuration)?;
        self.configurations.loaded(id)?;
        let context = self.context(&manifest, generation);
        context.active.store(true, Ordering::SeqCst);
        let runtime = if let Some(entry) = &manifest.backend {
            let entry_path = manifest::checked_file(&self.root.join(id), entry)?;
            let engine = if runtime::Runtime::is_js_entry(&entry_path) {
                None
            } else {
                Some(self.get_engine()?)
            };
            match runtime::Runtime::load(engine, &entry_path, context.clone()).await {
                Ok(runtime) => Some(Arc::new(tokio::sync::Mutex::new(runtime))),
                Err(error) => {
                    context.deactivate();
                    self.configurations.unloaded(id);
                    self.files.close_instance(id, generation);
                    self.processes.revoke(id, generation);
                    self.ipc.revoke(id, generation);
                    self.audio_analysis.revoke(id, generation);
                    if self.dialogs.revoke(id, generation) {
                        let _ = self.app.emit("plugin-dialog-changed", ());
                    }
                    self.windows.revoke(id, generation);
                    self.lock()?
                        .get_mut(id)
                        .ok_or("插件未安装")?
                        .descriptor
                        .error = Some(error.clone());
                    self.diagnostics.record(
                        id,
                        "lifecycle",
                        "error",
                        "load",
                        Some(started.elapsed().as_millis() as u64),
                        false,
                        &error,
                    );
                    self.notify();
                    return Err(error);
                }
            }
        } else {
            None
        };
        let mut records = self.lock()?;
        let record = records.get_mut(id).ok_or("插件未安装")?;
        record.context = context;
        record.runtime = runtime;
        record.ready = manifest.frontend.is_none();
        record.descriptor.manifest = manifest;
        record.descriptor.loaded = true;
        record.descriptor.generation = generation;
        record.descriptor.error = None;
        drop(records);
        self.diagnostics.record(
            id,
            "lifecycle",
            "info",
            "load",
            Some(started.elapsed().as_millis() as u64),
            true,
            "",
        );
        Ok(())
    }
    async fn unload(&self, id: &str) -> AppResult<()> {
        let runtime = {
            let mut records = self.lock()?;
            let record = records.get_mut(id).ok_or("插件未安装")?;
            record.context.deactivate();
            self.files.close_instance(id, record.descriptor.generation);
            self.processes.revoke(id, record.descriptor.generation);
            self.ipc.revoke(id, record.descriptor.generation);
            self.audio_analysis.revoke(id, record.descriptor.generation);
            if self.dialogs.revoke(id, record.descriptor.generation) {
                let _ = self.app.emit("plugin-dialog-changed", ());
            }
            self.windows.revoke(id, record.descriptor.generation);
            self.configurations.unloaded(id);
            record.descriptor.loaded = false;
            record.ready = false;
            record.runtime.take()
        };
        self.notify();
        self.diagnostics
            .record(id, "lifecycle", "info", "unload", None, true, "");
        if let Some(runtime) = runtime {
            let _ = (tokio::time::timeout(Duration::from_secs(1), async {
                runtime.lock().await.shutdown().await
            })
            .await)
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("shutdown_timeout", error);
                });
        }
        Ok(())
    }
    pub fn scoped(&self, id: &str, generation: u64) -> AppResult<Context> {
        let records = self.lock()?;
        let record = records.get(id).ok_or("插件未安装")?;
        if !record.descriptor.loaded || record.descriptor.generation != generation {
            return Err("插件加载代次已失效".into());
        }
        record.context.check(None)?;
        Ok(record.context.clone())
    }
    pub async fn call(
        self: &Arc<Self>,
        id: &str,
        generation: u64,
        method: &str,
        args: &str,
    ) -> AppResult<String> {
        if method.starts_with("event:") {
            return Err("SDK 不允许发送宿主事件".into());
        }
        self.invoke(id, generation, method, args).await
    }
    async fn invoke(
        self: &Arc<Self>,
        id: &str,
        generation: u64,
        method: &str,
        args: &str,
    ) -> AppResult<String> {
        let context = self.scoped(id, generation)?;
        let started = std::time::Instant::now();
        let runtime = self
            .lock()?
            .get(id)
            .and_then(|r| r.runtime.clone())
            .ok_or("插件没有后端")?;
        let mut runtime = runtime.lock().await;
        context.check(None)?;
        let result = runtime.call(method, args).await;
        if runtime.is_faulted() {
            if let Err(error) = &result {
                self.fault(id, generation, error)?;
            }
        }
        let elapsed_ms = started.elapsed().as_millis() as u64;
        match result {
            Ok(value) => {
                context.check(None)?;
                self.diagnostics
                    .record(id, "call", "info", method, Some(elapsed_ms), true, "");
                Ok(value)
            }
            Err(error) => {
                log::warn!(target: "nons::plugins", "operation=plugins.invoke stage=backend_call plugin={} generation={} method={} elapsed_ms={} reason={}", id, generation, crate::infrastructure::diagnostics::redact(method), elapsed_ms, error);
                self.diagnostics.record(
                    id,
                    "call",
                    "warn",
                    method,
                    Some(elapsed_ms),
                    false,
                    &error,
                );
                Err(error)
            }
        }
    }
    pub fn fault(self: &Arc<Self>, id: &str, generation: u64, error: &str) -> AppResult<()> {
        if let Some(record) = self
            .lock()?
            .get_mut(id)
            .filter(|r| r.descriptor.loaded && r.descriptor.generation == generation)
        {
            record.context.deactivate();
            self.files.close_instance(id, generation);
            self.processes.revoke(id, generation);
            self.ipc.revoke(id, generation);
            self.audio_analysis.revoke(id, generation);
            self.windows.revoke(id, generation);
            self.configurations.unloaded(id);
            record.descriptor.loaded = false;
            record.descriptor.error = Some(error.chars().take(512).collect());
            record.runtime = None;
            record.ready = false;
        }
        self.diagnostics
            .record(id, "lifecycle", "error", "fault", None, false, error);
        self.lifecycle.send_replace(());
        self.sync_watcher()?;
        self.notify();
        Ok(())
    }
    pub fn ready(self: &Arc<Self>, id: &str, generation: u64) -> AppResult<()> {
        self.scoped(id, generation)?.check(Some("ui"))?;
        {
            let mut records = self.lock()?;
            let record = records.get_mut(id).ok_or("插件未安装")?;
            if !record.descriptor.loaded || record.descriptor.generation != generation {
                return Err("插件加载代次已失效".into());
            }
            record.ready = true;
        }
        let result = self.sync_watcher();
        if result.is_ok() {
            self.diagnostics
                .record(id, "lifecycle", "info", "ready", None, true, "");
        }
        if let Err(error) = &result {
            self.fault(id, generation, error)?;
        }
        self.lifecycle.send_replace(());
        result
    }
    #[cfg(any(desktop, feature = "plugin-probe"))]
    pub(crate) fn frontend_detached(self: &Arc<Self>) -> AppResult<()> {
        for record in self.lock()?.values_mut() {
            record.ready = false;
        }
        self.sync_watcher()
    }
    pub fn has_clipboard_subscribers(&self) -> bool {
        self.lock().is_ok_and(|records| {
            records.values().any(|r| {
                r.descriptor.loaded && r.ready && r.context.permissions.contains("clipboard:read")
            })
        })
    }
    fn sync_watcher(self: &Arc<Self>) -> AppResult<()> {
        let mut watcher = self
            .watcher
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn(
                    "plugins.clipboard.sync_watcher.lock",
                    error,
                );
            })
            .map_err(|_| "剪贴板监听不可用")?;
        if self.has_clipboard_subscribers() && watcher.is_none() {
            *watcher = Some(clipboard::start(self)?);
        }
        if !self.has_clipboard_subscribers() {
            self.clipboard_sender.send_replace(None);
            if let Some(watcher) = watcher.take() {
                watcher.stop();
            }
        }
        if !self.lock()?.values().any(|record| record.runtime.is_some()) {
            *self
                .engine
                .lock()
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("plugins.engine.release.lock", error);
                })
                .map_err(|_| "WASM Engine 不可用")? = None;
        }
        Ok(())
    }
    fn queue_clipboard(&self, text: String) {
        if text.len() > clipboard::MAX_TEXT {
            return;
        }
        let targets = self
            .lock()
            .map(|records| {
                records
                    .values()
                    .filter(|r| {
                        r.descriptor.loaded
                            && r.ready
                            && r.context.permissions.contains("clipboard:read")
                    })
                    .map(|r| (r.context.id.clone(), r.context.generation))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if !targets.is_empty() {
            self.clipboard_sender
                .send_replace(Some(ClipboardChange { text, targets }));
        }
    }
    fn has_lyrics_subscribers(&self) -> bool {
        self.lock().is_ok_and(|records| {
            records
                .values()
                .any(|r| r.descriptor.loaded && r.context.permissions.contains("lyrics:read"))
        })
    }
    pub fn notify_lyrics_updated(
        self: &Arc<Self>,
        track: crate::model::Track,
        lyrics: crate::model::Lyrics,
    ) {
        if self.stopped.load(Ordering::SeqCst) {
            return;
        }
        let is_current = self
            .player
            .snapshot()
            .ok()
            .and_then(|s| s.current().map(|t| t.key.clone()))
            .as_deref()
            == Some(track.key.as_str());
        if !is_current {
            return;
        }
        let payload = self.lyrics_state.update_for_track(&track, Some(lyrics));
        if !self.has_lyrics_subscribers() {
            return;
        }
        let manager = self.clone();
        tauri::async_runtime::spawn(async move {
            manager.deliver_lyrics_event(payload).await;
        });
    }
    pub fn attach_playback_events(
        self: &Arc<Self>,
        mut stream: crate::playback::tracking::PluginEventStream,
    ) {
        let weak = Arc::downgrade(self);
        tauri::async_runtime::spawn(async move {
            while let Some(event) = stream.receiver.recv().await {
                let Some(manager) = weak.upgrade() else {
                    break;
                };
                if manager.stopped.load(Ordering::SeqCst) {
                    break;
                }
                manager.deliver_playback_event(event).await;
            }
        });
    }
    pub fn attach_queue_events(
        self: &Arc<Self>,
        mut receiver: tokio::sync::broadcast::Receiver<crate::playback::publication::PlayerEvent>,
    ) {
        let weak = Arc::downgrade(self);
        tauri::async_runtime::spawn(async move {
            loop {
                let event = match receiver.recv().await {
                    Ok(event) => event,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        crate::infrastructure::diagnostics::warn(
                            "plugins.queue_events.lagged",
                            format!("skipped={skipped}"),
                        );
                        continue;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                if !matches!(event, crate::playback::publication::PlayerEvent::Queue(_)) {
                    continue;
                }
                let Some(manager) = weak.upgrade() else {
                    break;
                };
                if manager.stopped.load(Ordering::SeqCst) {
                    break;
                }
                if let Ok(bootstrap) = manager.player.bootstrap() {
                    let payload = capability::queue_changed_payload(&bootstrap);
                    manager
                        .deliver_raw_player_event(
                            "plugin-queue-changed",
                            "event:queue-changed",
                            payload,
                        )
                        .await;
                }
            }
        });
    }
    async fn deliver_raw_player_event(
        self: &Arc<Self>,
        frontend_event: &str,
        backend_method: &str,
        payload: serde_json::Value,
    ) {
        let targets: Vec<(String, u64, bool)> = self
            .lock()
            .map(|records| {
                records
                    .values()
                    .filter(|r| {
                        r.descriptor.loaded && r.context.permissions.contains("player:read")
                    })
                    .map(|r| {
                        (
                            r.context.id.clone(),
                            r.context.generation,
                            r.runtime.is_some(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        if targets.is_empty() {
            return;
        }
        let serialized = payload.to_string();
        for (id, generation, has_backend) in targets {
            if self.scoped(&id, generation).is_err() {
                continue;
            }
            let _ = self
                .app
                .emit(
                    frontend_event,
                    serde_json::json!({"pluginId": id, "generation": generation, "payload": payload}),
                )
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("plugins.playback.emit", error);
                });
            if has_backend {
                let _ = self
                    .invoke(&id, generation, backend_method, &serialized)
                    .await
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn("plugins.playback.invoke", error);
                    });
            }
        }
    }
    async fn deliver_playback_event(self: &Arc<Self>, event: playback_events::DispatchedEvent) {
        let targets: Vec<(String, u64, bool)> = self
            .lock()
            .map(|records| {
                records
                    .values()
                    .filter(|r| {
                        r.descriptor.loaded && r.context.permissions.contains("player:read")
                    })
                    .map(|r| {
                        (
                            r.context.id.clone(),
                            r.context.generation,
                            r.runtime.is_some(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        if targets.is_empty() {
            return;
        }
        let payload = event.to_json();
        let serialized = payload.to_string();
        let frontend_event = event.frontend_event();
        let backend_method = event.backend_method();
        for (id, generation, has_backend) in targets {
            if self.scoped(&id, generation).is_err() {
                continue;
            }
            let _ = self
                .app
                .emit(
                    frontend_event,
                    serde_json::json!({"pluginId": id, "generation": generation, "payload": payload}),
                )
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("plugins.playback.emit", error);
                });
            if has_backend {
                let _ = self
                    .invoke(&id, generation, backend_method, &serialized)
                    .await
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn("plugins.playback.invoke", error);
                    });
            }
        }
    }
    async fn deliver_lyrics_event(
        self: &Arc<Self>,
        payload: playback_events::LyricsSnapshotPayload,
    ) {
        let targets: Vec<(String, u64, bool)> = self
            .lock()
            .map(|records| {
                records
                    .values()
                    .filter(|r| {
                        r.descriptor.loaded && r.context.permissions.contains("lyrics:read")
                    })
                    .map(|r| {
                        (
                            r.context.id.clone(),
                            r.context.generation,
                            r.runtime.is_some(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        if targets.is_empty() {
            return;
        }
        let Ok(json_value) = serde_json::to_value(&payload) else {
            return;
        };
        let serialized = json_value.to_string();
        for (id, generation, has_backend) in targets {
            if self.scoped(&id, generation).is_err() {
                continue;
            }
            let _ = self
                .app
                .emit(
                    "plugin-lyrics-changed",
                    serde_json::json!({"pluginId": id, "generation": generation, "payload": json_value}),
                )
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("plugins.lyrics.emit", error);
                });
            if has_backend {
                let _ = self
                    .invoke(&id, generation, "event:lyrics-changed", &serialized)
                    .await
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn("plugins.lyrics.invoke", error);
                    });
            }
        }
    }
    async fn deliver_clipboard(self: &Arc<Self>, change: &ClipboardChange) {
        for (id, generation) in &change.targets {
            if self.scoped(id, *generation).is_err() {
                continue;
            }
            let _ = (self.app.emit(
                "plugin-clipboard-changed",
                serde_json::json!({"pluginId":id,"generation":generation,"text":change.text}),
            ))
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("self.app.emit", error);
            });
            let _ = (self
                .invoke(
                    id,
                    *generation,
                    "event:clipboard-text",
                    &serde_json::json!({"text":change.text}).to_string(),
                )
                .await)
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("plugins.event.invoke", error);
                });
        }
    }
    fn resource(
        &self,
        request: &tauri::http::Request<Vec<u8>>,
    ) -> AppResult<assets::ResourceResponse> {
        let uri = request.uri();
        let decoded = percent_encoding::percent_decode_str(uri.path())
            .decode_utf8()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("plugins.asset.decode_path", error);
            })
            .map_err(|_| "插件资源编码无效")?;
        let path = decoded.trim_start_matches('/');
        let mut parts = path.splitn(3, '/');
        let id = parts.next().ok_or("插件资源无效")?;
        let generation = parts
            .next()
            .and_then(|v| {
                v.parse::<u64>()
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "plugins.asset.parse_generation",
                            error,
                        );
                    })
                    .ok()
            })
            .ok_or("资源代次无效")?;
        let relative = parts.next().ok_or("资源路径无效")?;
        let context = self.scoped(id, generation)?;
        context.check(Some("ui"))?;
        if request.method() != tauri::http::Method::GET
            && request.method() != tauri::http::Method::HEAD
        {
            return Ok(assets::ResourceResponse::method_not_allowed());
        }
        if let Some(module) = relative.strip_prefix("_host/") {
            let (bytes, mime) = host_module(module)?;
            return Ok(assets::ResourceResponse::from_bytes(
                bytes,
                mime,
                request.method(),
            ));
        }
        let file = {
            let records = self.lock()?;
            let manifest = &records.get(id).ok_or("插件未安装")?.descriptor.manifest;
            if manifest.frontend.as_deref() != Some(relative) && !relative.starts_with("assets/") {
                return Err("资源不在公开范围".into());
            }
            manifest::checked_file(&self.root.join(id), relative)?
        };
        let response = assets::read(&file, request.method(), request.headers())?;
        context.check(None)?;
        Ok(response)
    }
    pub async fn account_changed(&self) {
        self.songs.clear().await;
    }
    pub(crate) async fn music_cache_status(
        &self,
    ) -> AppResult<crate::infrastructure::other_cache::Usage> {
        self.songs.cache_status().await
    }
    pub(crate) async fn clear_music_cache(&self) {
        self.songs.clear().await;
    }
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.lifecycle.send_replace(());
        if let Ok(records) = (self.lock()).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("plugins.stop.registry_lock", error);
        }) {
            for record in records.values() {
                record.context.deactivate();
                self.files
                    .close_instance(&record.descriptor.manifest.id, record.descriptor.generation);
                self.processes
                    .revoke(&record.context.id, record.context.generation);
                self.ipc
                    .revoke(&record.context.id, record.context.generation);
                self.dialogs.shutdown();
                self.windows
                    .revoke(&record.context.id, record.context.generation);
            }
        }
        if let Ok(mut watcher) = (self.watcher.lock()).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("plugins.stop.watcher_lock", error);
        }) {
            if let Some(watcher) = watcher.take() {
                watcher.stop();
            }
        }
        if let Ok(mut engine) = (self.engine.lock()).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("plugins.stop.engine_lock", error);
        }) {
            *engine = None;
        }
        self.audio_analysis.revoke_all();
        self.clipboard_sender.send_replace(None);
    }
}
fn host_module(module: &str) -> AppResult<(Vec<u8>, &'static str)> {
    let (object, exports) = match module {
        "react.mjs" => ("react", "Children,Fragment,Profiler,StrictMode,Suspense,Component,PureComponent,createContext,createElement,cloneElement,isValidElement,forwardRef,memo,lazy,startTransition,useActionState,useCallback,useContext,useDebugValue,useDeferredValue,useEffect,useId,useImperativeHandle,useInsertionEffect,useLayoutEffect,useMemo,useOptimistic,useReducer,useRef,useState,useSyncExternalStore,useTransition,use,act,cache,version"),
        "jsx-runtime.mjs" => ("jsx", "Fragment,jsx,jsxs"),
        "sdk.mjs" => ("sdk", "reportCaughtError,usePluginClipboard,usePluginHttp,useMusicSource,usePluginCache,usePluginBackend,usePluginEvent,usePluginStorage,usePluginConfig,usePluginFiles,usePluginProcesses,usePluginIpc,usePluginAudioAnalysis,usePluginRuntime,usePluginPlayerEvents,usePluginPlayback,usePluginLyrics,usePluginUi,usePluginWindows,usePluginNavigate,usePluginRoute,useFullscreenPlayerPanel,usePlayer,useTheme,useCoverSource,useSongPlayback,SongArtists,SongLikeButton,SongIdentity,DownloadedSongList,MusicPageHeader,Button,Progress,Input,Icon,Tabs,TabsList,TabsTab,TabsPanel,TabsPanels"),
        _ => return Err("未知宿主桥接模块".into()),
    };
    Ok((format!("const host=globalThis.__NONS_PLUGIN_HOST__.{object};export default host;export const {{{exports}}}=host;").into_bytes(), "text/javascript"))
}

#[tauri::command]
pub fn plugin_list(manager: State<'_, Arc<PluginManager>>) -> AppResult<Vec<Descriptor>> {
    manager.list()
}
#[tauri::command]
pub fn plugin_open_folder(manager: State<'_, Arc<PluginManager>>) -> AppResult<()> {
    manager
        .app
        .opener()
        .open_path(manager.root.to_string_lossy(), None::<&str>)
        .map_err(|error| error.to_string())
}
#[tauri::command]
pub fn plugin_discover(manager: State<'_, Arc<PluginManager>>) -> AppResult<Vec<Descriptor>> {
    manager.discover()?;
    manager.notify();
    manager.list()
}
#[tauri::command]
pub async fn plugin_package_preview(
    path: String,
    manager: State<'_, Arc<PluginManager>>,
) -> AppResult<Manifest> {
    let manager = manager.inner().clone();
    tauri::async_runtime::spawn_blocking(move || manager.preview(Path::new(&path)))
        .await
        .map_err(|error| error.to_string())?
}
#[tauri::command]
pub async fn plugin_install(
    path: String,
    confirmed: Option<bool>,
    expected_manifest: Option<Manifest>,
    manager: State<'_, Arc<PluginManager>>,
) -> AppResult<()> {
    let confirmed = confirmed.unwrap_or(false);
    if confirmed && expected_manifest.is_none() {
        return Err("确认安装前必须预览插件包并提供 expectedManifest".into());
    }
    manager
        .inner()
        .install_reviewed_expected(path.into(), confirmed, expected_manifest)
        .await
}
#[tauri::command]
pub async fn plugin_action(
    id: String,
    action: String,
    confirmed: bool,
    manager: State<'_, Arc<PluginManager>>,
) -> AppResult<()> {
    manager.inner().action(&id, &action, confirmed).await
}
#[tauri::command]
pub async fn plugin_call(
    id: String,
    generation: u64,
    method: String,
    args: String,
    manager: State<'_, Arc<PluginManager>>,
) -> AppResult<String> {
    manager.inner().call(&id, generation, &method, &args).await
}
#[tauri::command]
pub async fn plugin_host_call(
    id: String,
    generation: u64,
    operation: String,
    args: String,
    manager: State<'_, Arc<PluginManager>>,
) -> AppResult<String> {
    let context = manager.scoped(&id, generation)?;
    let started = std::time::Instant::now();
    let result = context.call(&operation, &args).await;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    match &result {
        Ok(_) => {
            if operation != "diagnostic.report" {
                manager.diagnostics.record(
                    &id,
                    "capability",
                    "info",
                    &operation,
                    Some(elapsed_ms),
                    true,
                    "",
                );
            }
        }
        Err(error) => {
            log::warn!(target: "nons::plugins", "operation=plugins.host_call stage=capability_call plugin={} generation={} capability={} elapsed_ms={} reason={}", id, generation, crate::infrastructure::diagnostics::redact(&operation), elapsed_ms, error);
            if operation != "diagnostic.report" {
                manager.diagnostics.record(
                    &id,
                    "capability",
                    "warn",
                    &operation,
                    Some(elapsed_ms),
                    false,
                    error,
                );
            }
        }
    }
    result
}
#[tauri::command]
pub fn plugin_ready(
    id: String,
    generation: u64,
    manager: State<'_, Arc<PluginManager>>,
) -> AppResult<()> {
    manager.inner().ready(&id, generation)
}
#[tauri::command]
pub fn plugin_diagnostics_list(
    id: String,
    manager: State<'_, Arc<PluginManager>>,
) -> AppResult<Vec<diagnostics::PluginDiagnosticEntry>> {
    if !manifest::valid_id(&id) {
        return Err("插件 ID 无效".into());
    }
    manager.diagnostics.list(&id)
}
#[tauri::command]
pub fn plugin_diagnostics_clear(
    id: String,
    manager: State<'_, Arc<PluginManager>>,
) -> AppResult<()> {
    if !manifest::valid_id(&id) {
        return Err("插件 ID 无效".into());
    }
    manager.diagnostics.clear(&id)
}
#[tauri::command]
pub fn plugin_dialog_current(
    manager: State<'_, Arc<PluginManager>>,
) -> Option<dialogs::PluginDialogView> {
    manager.dialogs.current()
}
#[tauri::command]
pub fn plugin_dialog_respond(
    id: u64,
    confirmed: bool,
    manager: State<'_, Arc<PluginManager>>,
) -> AppResult<()> {
    if manager.dialogs.respond(id, confirmed) {
        let _ = manager.app.emit("plugin-dialog-changed", ());
    }
    Ok(())
}
#[tauri::command]
pub fn plugin_fault(
    id: String,
    generation: u64,
    error: String,
    manager: State<'_, Arc<PluginManager>>,
) -> AppResult<()> {
    manager.inner().fault(&id, generation, &error)
}

pub fn protocol(
    context: tauri::UriSchemeContext<'_, tauri::Wry>,
    request: tauri::http::Request<Vec<u8>>,
) -> tauri::http::Response<Vec<u8>> {
    let origin = request
        .headers()
        .get("origin")
        .and_then(|v| {
            v.to_str()
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("plugins.asset.parse_origin", error);
                })
                .ok()
        })
        .unwrap_or("");
    let allowed = matches!(
        origin,
        "http://tauri.localhost"
            | "https://tauri.localhost"
            | "tauri://localhost"
            | "http://localhost:1420"
            | "http://plugin.localhost"
            | "https://plugin.localhost"
            | "plugin://localhost"
    );
    let result = if allowed || origin.is_empty() {
        context
            .app_handle()
            .try_state::<Arc<PluginManager>>()
            .ok_or("插件服务尚未就绪".to_string())
            .and_then(|manager| manager.resource(&request))
    } else {
        Err("插件资源来源无效".into())
    };
    let mut builder = tauri::http::Response::builder()
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff");
    if allowed {
        builder = builder.header("Access-Control-Allow-Origin", origin);
    }
    match result {
        Ok(response) => {
            let mut builder = builder
                .status(response.status)
                .header("Content-Type", response.content_type)
                .header("Content-Length", response.content_length)
                .header("Accept-Ranges", "bytes");
            if response.status == tauri::http::StatusCode::METHOD_NOT_ALLOWED {
                builder = builder.header("Allow", "GET, HEAD");
            }
            if let Some(content_range) = response.content_range {
                builder = builder.header("Content-Range", content_range);
            }
            builder.body(response.body).expect("valid response")
        }
        Err(error) => {
            crate::infrastructure::diagnostics::warn("plugins.resource", error);
            builder
                .status(403)
                .body(Vec::new())
                .expect("valid response")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_plugin_scan_ignores_placeholder_files() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join(".gitkeep"), b"").unwrap();
        std::fs::create_dir(temp.path().join("sample")).unwrap();
        assert_eq!(
            bundled_plugin_directories(temp.path()).unwrap(),
            vec![temp.path().join("sample")]
        );
    }
}
