//! Native desktop song downloads and their progress state.
use crate::{
    application::Backend,
    infrastructure::{covers::CoverRuntime, http::Http},
    local::{local_folders::LocalFolders, tag_editor},
    model::{AppResult, Track, TrackSource},
    music::{identity::SourceId, service::MusicService},
    storage::{now_millis, Store},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tauri::{Emitter, State};
use tauri_plugin_opener::OpenerExt;
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

const MAX_FINISHED_TASKS: usize = 32;
const MAX_BATCH_TRACKS: usize = 1000;
const MAX_BYTES: u64 = 512 * 1024 * 1024;
const MAX_NETWORK_WAIT: Duration = Duration::from_secs(10 * 60);
const QUALITIES: &[&str] = &["standard", "higher", "exhigh", "lossless", "hires"];
const DEFAULT_QUALITY: &str = "lossless";
const TASKS_KEY: &str = "downloadTasksV1";
const QUALITY_KEY: &str = "downloadQuality";
const FILENAME_FORMAT_KEY: &str = "downloadFilenameFormat";
const DIRECTORY_KEY: &str = "downloadDirectoryV1";
const DEFAULT_FILENAME_FORMAT: &str = "title-artist";
const FILENAME_FORMATS: &[&str] = &["title-artist", "title", "artist-title"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum DownloadState {
    Waiting,
    Running,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum DownloadSkipReason {
    AlreadyQueued,
    AlreadyDownloaded,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DownloadEnqueueResult {
    pub track_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<DownloadTask>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<DownloadSkipReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DownloadTask {
    pub id: u64,
    pub track: Track,
    pub state: DownloadState,
    pub quality: String,
    #[serde(default = "default_filename_format")]
    pub filename_format: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_quality: Option<String>,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<i64>,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DownloadSettings {
    pub directory: String,
    pub quality: String,
    pub filename_format: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DownloadProgress {
    id: u64,
    bytes: u64,
    total: Option<u64>,
}

struct StateData {
    tasks: Vec<DownloadTask>,
    worker: bool,
    cancels: HashMap<u64, CancellationToken>,
}

struct DownloadOutcome {
    bytes: u64,
    total: Option<u64>,
    actual_quality: String,
    path: String,
    warning: Option<String>,
}

fn default_filename_format() -> String {
    DEFAULT_FILENAME_FORMAT.into()
}

fn is_finished(task: &DownloadTask) -> bool {
    matches!(
        task.state,
        DownloadState::Completed | DownloadState::Failed | DownloadState::Cancelled
    )
}

fn prune_finished(tasks: &mut Vec<DownloadTask>, keep: usize) -> bool {
    let finished = tasks.iter().filter(|task| is_finished(task)).count();
    let mut remove = finished.saturating_sub(keep);
    if remove == 0 {
        return false;
    }
    tasks.retain(|task| {
        if remove > 0 && is_finished(task) {
            remove -= 1;
            false
        } else {
            true
        }
    });
    true
}

pub struct Downloads {
    app: tauri::AppHandle,
    store: Arc<Store>,
    music: Arc<MusicService>,
    http: Arc<Http>,
    covers: CoverRuntime,
    folders: Arc<LocalFolders>,
    directory: Mutex<PathBuf>,
    temporary: PathBuf,
    generation: AtomicU64,
    state: Mutex<StateData>,
}

mod files;
mod queue;
mod runner;
mod settings;
use files::*;
#[cfg(test)]
mod tests;

impl Downloads {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        app: tauri::AppHandle,
        store: Arc<Store>,
        music: Arc<MusicService>,
        http: Arc<Http>,
        covers: CoverRuntime,
        folders: Arc<LocalFolders>,
        directory: PathBuf,
        temporary: PathBuf,
    ) -> AppResult<Arc<Self>> {
        let directory = configured_directory(&store, &directory)?;
        std::fs::create_dir_all(&temporary).map_err(|error| error.to_string())?;
        cleanup_temporary_files(&temporary);
        let origin = display_path(&directory);
        let this = Arc::new(Self {
            app,
            store,
            music,
            http,
            covers,
            folders,
            directory: Mutex::new(directory),
            temporary,
            generation: AtomicU64::new(1),
            state: Mutex::new(StateData {
                tasks: Vec::new(),
                worker: false,
                cancels: HashMap::new(),
            }),
        });
        this.restore()?;
        if let Err(error) = this.folders.add(origin) {
            crate::infrastructure::diagnostics::warn("downloads.local_folder.add", &error);
        }
        Ok(this)
    }

    pub fn start(self: &Arc<Self>) {
        self.pump();
    }
}

#[tauri::command]
pub fn downloads_add_many(
    tracks: Vec<Track>,
    backend: State<'_, Backend>,
) -> AppResult<Vec<DownloadEnqueueResult>> {
    backend.downloads.enqueue_many(tracks)
}

#[tauri::command]
pub fn downloads_list(backend: State<'_, Backend>) -> AppResult<Vec<DownloadTask>> {
    backend.downloads.list()
}

#[tauri::command]
pub fn downloads_cancel(id: u64, backend: State<'_, Backend>) -> AppResult<()> {
    backend.downloads.cancel(id)
}

#[tauri::command]
pub fn downloads_retry(id: u64, backend: State<'_, Backend>) -> AppResult<()> {
    backend.downloads.retry(id)
}

#[tauri::command]
pub fn downloads_remove(
    id: u64,
    delete_file: Option<bool>,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    backend.downloads.remove(id, delete_file.unwrap_or(false))
}

#[tauri::command]
pub fn downloads_clear_finished(backend: State<'_, Backend>) -> AppResult<()> {
    backend.downloads.clear_finished()
}

#[tauri::command]
pub fn download_settings(backend: State<'_, Backend>) -> AppResult<DownloadSettings> {
    backend.downloads.settings()
}

#[tauri::command]
pub fn set_download_quality(
    quality: String,
    backend: State<'_, Backend>,
) -> AppResult<DownloadSettings> {
    backend.downloads.set_quality(quality)
}

#[tauri::command]
pub fn set_download_filename_format(
    format: String,
    backend: State<'_, Backend>,
) -> AppResult<DownloadSettings> {
    backend.downloads.set_filename_format(format)
}

#[tauri::command]
pub fn set_download_directory(
    path: String,
    backend: State<'_, Backend>,
) -> AppResult<DownloadSettings> {
    backend.downloads.set_directory(path)
}

#[tauri::command]
pub fn open_download_directory(
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    #[cfg(target_os = "android")]
    {
        let _ = (app, backend);
        return Err("Android 端暂不支持直接打开下载目录".into());
    }
    #[cfg(not(target_os = "android"))]
    backend.downloads.open_directory(&app)
}

#[tauri::command]
pub fn downloads_reveal(
    id: u64,
    app: tauri::AppHandle,
    backend: State<'_, Backend>,
) -> AppResult<()> {
    #[cfg(target_os = "android")]
    {
        let _ = (id, app, backend);
        return Err("Android 端暂不支持在文件管理器中定位下载文件".into());
    }
    #[cfg(not(target_os = "android"))]
    {
        let path = backend.downloads.reveal_path(id)?;
        app.opener()
            .reveal_item_in_dir(path)
            .map_err(|error| error.to_string())
    }
}
