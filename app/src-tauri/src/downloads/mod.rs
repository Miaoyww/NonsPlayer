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
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tauri::{Emitter, State};
use tauri_plugin_opener::OpenerExt;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DownloadState {
    Waiting,
    Running,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DownloadSkipReason {
    AlreadyQueued,
    AlreadyDownloaded,
}

#[derive(Clone, Debug, Serialize)]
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

#[derive(Clone, Debug, Serialize, Deserialize)]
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

#[derive(Clone, Debug, Serialize)]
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
    cancels: HashMap<u64, Arc<AtomicBool>>,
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

impl Downloads {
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

    fn restore(&self) -> AppResult<()> {
        let mut tasks = self
            .store
            .setting(TASKS_KEY)?
            .and_then(|value| {
                serde_json::from_str::<Vec<DownloadTask>>(&value)
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn("downloads.restore.decode", error);
                    })
                    .ok()
            })
            .unwrap_or_default();
        for task in &mut tasks {
            if !QUALITIES.contains(&task.quality.as_str()) {
                task.quality = DEFAULT_QUALITY.into();
            }
            if !FILENAME_FORMATS.contains(&task.filename_format.as_str()) {
                task.filename_format = DEFAULT_FILENAME_FORMAT.into();
            }
            if task.state == DownloadState::Running {
                task.state = DownloadState::Failed;
                task.error = Some("上次下载已中断，请重试".into());
            }
            if task.state == DownloadState::Waiting {
                task.bytes = 0;
                task.total = None;
            }
        }
        for task in &tasks {
            if task.state == DownloadState::Completed {
                if let Err(error) = self.link_task(task) {
                    crate::infrastructure::diagnostics::warn("downloads.restore.link", error);
                }
            }
        }
        // Deduplicate historical tasks by (track.key, quality), keeping the highest-priority
        // (and latest) record so stale duplicate failed/cancelled entries are cleared on startup.
        let mut seen = HashSet::new();
        let mut deduped = Vec::with_capacity(tasks.len());
        let priority = |state: DownloadState| match state {
            DownloadState::Running => 3,
            DownloadState::Waiting => 2,
            DownloadState::Completed => 1,
            DownloadState::Failed | DownloadState::Cancelled => 0,
        };
        let mut best: HashMap<(String, String), (u8, usize)> = HashMap::new();
        for (idx, task) in tasks.iter().enumerate() {
            let key = (task.track.key.clone(), task.quality.clone());
            let rank = (priority(task.state), idx);
            match best.get(&key) {
                Some(&existing) if existing >= rank => {}
                _ => {
                    best.insert(key, rank);
                }
            }
        }
        for (idx, task) in tasks.into_iter().enumerate() {
            let key = (task.track.key.clone(), task.quality.clone());
            if best.get(&key).is_some_and(|&(_, keep_idx)| keep_idx == idx) && seen.insert(key) {
                deduped.push(task);
            }
        }
        let mut tasks = deduped;
        prune_finished(&mut tasks, MAX_FINISHED_TASKS);
        self.state.lock().map_err(|_| "下载任务锁不可用")?.tasks = tasks;
        self.persist()
    }

    fn link_task(&self, task: &DownloadTask) -> AppResult<()> {
        let name = task.path.as_deref().ok_or("下载记录缺少本地文件")?;
        let path = self.current_directory()?.join(name);
        if !path.is_file() {
            return Err("本地下载文件不存在".into());
        }
        let path = path
            .to_string_lossy()
            .trim_start_matches(r"\\?\")
            .to_string();
        self.store
            .link_download(&task.track.key, &path, task.actual_quality.as_deref())
    }

    pub fn enqueue(self: &Arc<Self>, track: Track) -> AppResult<DownloadTask> {
        let mut results = self.enqueue_many(vec![track])?;
        let result = results.pop().ok_or("没有可入队的下载任务")?;
        if let Some(error) = result.error {
            return Err(error.into());
        }
        result.task.ok_or_else(|| "没有可入队的下载任务".into())
    }

    fn find_existing_local(
        &self,
        track: &Track,
        directory: &Path,
        filename_format: &str,
    ) -> Option<String> {
        let is_valid = |path: &str| -> Option<String> {
            if crate::local::source::metadata(path).is_ok_and(|meta| meta.is_file()) {
                return Some(path.to_owned());
            }
            let joined = directory.join(path);
            if joined.is_file() {
                return Some(
                    joined
                        .to_string_lossy()
                        .trim_start_matches(r"\\?\")
                        .to_owned(),
                );
            }
            None
        };
        match self.store.download_local(&track.key) {
            Ok(Some(local)) => {
                if let Some(found) = is_valid(&local.path) {
                    return Some(found);
                }
            }
            Ok(None) => {}
            Err(error) => {
                crate::infrastructure::diagnostics::warn("downloads.exists.download_local", &error);
            }
        }
        if let Some(netease_id) = track.netease_id() {
            match self.store.local_paths_by_netease_id(netease_id) {
                Ok(paths) => {
                    for path in paths {
                        if let Some(found) = is_valid(&path) {
                            return Some(found);
                        }
                    }
                }
                Err(error) => {
                    crate::infrastructure::diagnostics::warn("downloads.exists.netease_id", &error);
                }
            }
        }
        match self
            .store
            .local_paths_by_title_artist(&track.title, &track.artist)
        {
            Ok(paths) => {
                for path in paths {
                    if let Some(found) = is_valid(&path) {
                        return Some(found);
                    }
                }
            }
            Err(error) => {
                crate::infrastructure::diagnostics::warn("downloads.exists.title_artist", &error);
            }
        }
        let base = filename(track, filename_format);
        for ext in ["flac", "mp3", "m4a", "ogg", "opus", "wav", "aac", "webm"] {
            let candidate = directory.join(format!("{base}.{ext}"));
            if candidate.is_file() {
                return Some(
                    candidate
                        .to_string_lossy()
                        .trim_start_matches(r"\\?\")
                        .to_owned(),
                );
            }
        }
        None
    }

    pub fn enqueue_many(
        self: &Arc<Self>,
        tracks: Vec<Track>,
    ) -> AppResult<Vec<DownloadEnqueueResult>> {
        if tracks.len() > MAX_BATCH_TRACKS {
            return Err(format!("单次最多批量下载 {MAX_BATCH_TRACKS} 首"));
        }
        let quality = self.quality()?;
        let filename_format = self.filename_format()?;
        self.ensure_folder()?;
        let directory = self.current_directory()?;
        let mut state = self.state.lock().map_err(|_| "下载任务锁不可用")?;
        let pruned = prune_finished(&mut state.tasks, MAX_FINISHED_TASKS);

        let mut active = HashMap::new();
        let mut completed = HashMap::new();
        let mut completed_by_key = HashMap::new();
        let mut reusable = HashMap::new();
        for (idx, task) in state.tasks.iter().enumerate().rev() {
            let identity = (task.track.key.clone(), task.quality.clone());
            if matches!(task.state, DownloadState::Waiting | DownloadState::Running) {
                active.entry(identity).or_insert_with(|| task.clone());
            } else if task.state == DownloadState::Completed
                && task
                    .path
                    .as_deref()
                    .is_some_and(|path| {
                        crate::local::source::metadata(path).is_ok_and(|meta| meta.is_file())
                            || directory.join(path).is_file()
                    })
            {
                completed.entry(identity).or_insert_with(|| task.clone());
                completed_by_key
                    .entry(task.track.key.clone())
                    .or_insert_with(|| task.clone());
            } else if matches!(task.state, DownloadState::Failed | DownloadState::Cancelled) {
                reusable.entry(identity).or_insert(idx);
            }
        }

        let mut next_id = state
            .tasks
            .iter()
            .map(|task| task.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let mut accepted = Vec::new();
        let mut reused_any = false;
        let mut results = Vec::with_capacity(tracks.len());
        for track in tracks {
            let track_key = track.key.clone();
            if let Err(error) = online_source(&track) {
                results.push(DownloadEnqueueResult {
                    track_key,
                    task: None,
                    reason: None,
                    error: Some(error),
                });
                continue;
            }
            if serde_json::to_vec(&track)
                .map_err(|error| error.to_string())?
                .len()
                > 64 * 1024
            {
                results.push(DownloadEnqueueResult {
                    track_key,
                    task: None,
                    reason: None,
                    error: Some("歌曲信息超过 64KiB".into()),
                });
                continue;
            }
            let identity = (track_key.clone(), quality.clone());
            if let Some(existing) = active.get(&identity) {
                results.push(DownloadEnqueueResult {
                    track_key,
                    task: Some(existing.clone()),
                    reason: Some(DownloadSkipReason::AlreadyQueued),
                    error: None,
                });
                continue;
            }
            if let Some(existing) = completed
                .get(&identity)
                .or_else(|| completed_by_key.get(&track_key))
            {
                results.push(DownloadEnqueueResult {
                    track_key,
                    task: Some(existing.clone()),
                    reason: Some(DownloadSkipReason::AlreadyDownloaded),
                    error: None,
                });
                continue;
            }
            if self
                .find_existing_local(&track, &directory, &filename_format)
                .is_some()
            {
                results.push(DownloadEnqueueResult {
                    track_key,
                    task: None,
                    reason: Some(DownloadSkipReason::AlreadyDownloaded),
                    error: None,
                });
                continue;
            }
            if let Some(idx) = reusable.remove(&identity) {
                let task = &mut state.tasks[idx];
                task.track = track;
                task.state = DownloadState::Waiting;
                task.filename_format = filename_format.clone();
                task.actual_quality = None;
                task.bytes = 0;
                task.total = None;
                task.path = None;
                task.error = None;
                task.warning = None;
                task.completed_at = None;
                let snapshot = task.clone();
                reused_any = true;
                active.insert(identity, snapshot.clone());
                results.push(DownloadEnqueueResult {
                    track_key,
                    task: Some(snapshot),
                    reason: None,
                    error: None,
                });
                continue;
            }
            let id = next_id;
            next_id = next_id.saturating_add(1);
            let task = DownloadTask {
                id,
                track,
                state: DownloadState::Waiting,
                quality: quality.clone(),
                filename_format: filename_format.clone(),
                actual_quality: None,
                bytes: 0,
                total: None,
                path: None,
                error: None,
                warning: None,
                completed_at: None,
            };
            active.insert(identity, task.clone());
            accepted.push(task.clone());
            results.push(DownloadEnqueueResult {
                track_key,
                task: Some(task),
                reason: None,
                error: None,
            });
        }
        if accepted.is_empty() && !reused_any {
            drop(state);
            if pruned {
                if let Err(error) = self.persist() {
                    crate::infrastructure::diagnostics::warn("downloads.persist.prune", &error);
                }
                self.changed();
            }
            return Ok(results);
        }
        state.tasks.extend(accepted.iter().cloned());
        drop(state);
        if let Err(error) = self.persist() {
            let ids: HashSet<u64> = accepted.iter().map(|task| task.id).collect();
            if let Ok(mut state) = self.state.lock() {
                state.tasks.retain(|task| !ids.contains(&task.id));
            }
            return Err(error);
        }
        self.changed();
        self.pump();
        Ok(results)
    }

    pub fn list(&self) -> AppResult<Vec<DownloadTask>> {
        Ok(self
            .state
            .lock()
            .map_err(|_| "下载任务锁不可用")?
            .tasks
            .clone())
    }

    pub fn cancel(&self, id: u64) -> AppResult<()> {
        let mut state = self.state.lock().map_err(|_| "下载任务锁不可用")?;
        let Some(task) = state.tasks.iter_mut().find(|task| task.id == id) else {
            return Err("下载任务不存在".into());
        };
        if matches!(
            task.state,
            DownloadState::Completed | DownloadState::Failed | DownloadState::Cancelled
        ) {
            return Ok(());
        }
        task.state = DownloadState::Cancelled;
        task.error = None;
        if let Some(cancel) = state.cancels.get(&id) {
            cancel.store(true, Ordering::Release);
        }
        drop(state);
        self.persist()?;
        self.changed();
        Ok(())
    }

    pub fn retry(self: &Arc<Self>, id: u64) -> AppResult<()> {
        let mut state = self.state.lock().map_err(|_| "下载任务锁不可用")?;
        let Some(task) = state.tasks.iter_mut().find(|task| task.id == id) else {
            return Err("下载任务不存在".into());
        };
        if !matches!(task.state, DownloadState::Failed | DownloadState::Cancelled) {
            return Ok(());
        }
        let directory = self.current_directory().ok();
        if let Some(dir) = directory.as_deref() {
            if let Some(existing_path) =
                self.find_existing_local(&task.track, dir, &task.filename_format)
            {
                let size = crate::local::source::metadata(&existing_path)
                    .map(|m| m.len())
                    .unwrap_or(0);
                task.state = DownloadState::Completed;
                task.bytes = size;
                task.total = Some(size);
                task.path = Some(existing_path);
                task.error = None;
                task.warning = Some("本地已存在相同歌曲，已跳过重复下载".into());
                task.completed_at = Some(now_millis());
                drop(state);
                self.persist()?;
                self.changed();
                return Ok(());
            }
        }
        task.state = DownloadState::Waiting;
        task.bytes = 0;
        task.total = None;
        task.path = None;
        task.error = None;
        task.warning = None;
        task.actual_quality = None;
        task.completed_at = None;
        drop(state);
        self.persist()?;
        self.changed();
        self.pump();
        Ok(())
    }

    pub fn remove(&self, id: u64, delete_file: bool) -> AppResult<()> {
        let path = {
            let mut state = self.state.lock().map_err(|_| "下载任务锁不可用")?;
            let Some(task) = state.tasks.iter().find(|task| task.id == id) else {
                return Ok(());
            };
            if matches!(task.state, DownloadState::Waiting | DownloadState::Running) {
                return Err("请先取消正在进行的下载".into());
            }
            let path = if delete_file {
                task.path.clone()
            } else {
                None
            };
            state.tasks.retain(|task| task.id != id);
            path
        };
        if let Some(raw_path) = path {
            let resolved = download_path(&self.current_directory()?, Some(&raw_path))?;
            if let Err(error) = std::fs::remove_file(&resolved) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    return Err(format!("删除本地文件失败：{error}"));
                }
            }
            let display = display_path(&resolved);
            if let Err(error) = self.store.delete_local_tracks_by_path(&display) {
                crate::infrastructure::diagnostics::warn("downloads.remove.db_cleanup", &error);
            }
            let _ = self
                .app
                .emit("local-library-updated", serde_json::json!({"scanning": false}))
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("downloads.remove.emit", error);
                });
        }
        self.persist()?;
        self.changed();
        Ok(())
    }

    pub fn clear_finished(&self) -> AppResult<()> {
        let mut state = self.state.lock().map_err(|_| "下载任务锁不可用")?;
        state
            .tasks
            .retain(|task| matches!(task.state, DownloadState::Waiting | DownloadState::Running));
        drop(state);
        self.persist()?;
        self.changed();
        Ok(())
    }

    pub fn settings(&self) -> AppResult<DownloadSettings> {
        Ok(DownloadSettings {
            directory: display_path(&self.current_directory()?),
            quality: self.quality()?,
            filename_format: self.filename_format()?,
        })
    }

    pub fn set_directory(&self, path: String) -> AppResult<DownloadSettings> {
        let path = PathBuf::from(path.trim());
        if !path.is_absolute() {
            return Err("下载目录必须是绝对路径".into());
        }
        let path =
            normalize_directory(&path).map_err(|error| format!("无法使用下载目录：{error}"))?;
        let origin = display_path(&path);
        self.store.set_setting(DIRECTORY_KEY, &origin)?;
        *self.directory.lock().map_err(|_| "下载目录锁不可用")? = path;
        if let Err(error) = self.folders.add(origin) {
            crate::infrastructure::diagnostics::warn(
                "downloads.directory.local_folder.add",
                &error,
            );
        }
        self.settings()
    }

    pub fn set_quality(&self, quality: String) -> AppResult<DownloadSettings> {
        if !QUALITIES.contains(&quality.as_str()) {
            return Err("下载音质无效".into());
        }
        self.store.set_setting(QUALITY_KEY, &quality)?;
        self.settings()
    }

    pub fn set_filename_format(&self, format: String) -> AppResult<DownloadSettings> {
        if !FILENAME_FORMATS.contains(&format.as_str()) {
            return Err("文件名格式无效".into());
        }
        self.store.set_setting(FILENAME_FORMAT_KEY, &format)?;
        self.settings()
    }

    pub fn open_directory(&self, app: &tauri::AppHandle) -> AppResult<()> {
        let directory = self.current_directory()?;
        app.opener()
            .open_path(directory.to_string_lossy(), None::<&str>)
            .map_err(|error| error.to_string())
    }

    pub fn reveal_path(&self, id: u64) -> AppResult<PathBuf> {
        let state = self.state.lock().map_err(|_| "下载任务锁不可用")?;
        let task = state
            .tasks
            .iter()
            .find(|task| task.id == id)
            .ok_or("下载任务不存在")?;
        let path = download_path(&self.current_directory()?, task.path.as_deref())?;
        if !path.is_file() {
            crate::infrastructure::diagnostics::warn(
                "downloads.reveal.missing",
                format!("id={id} path={}", path.display()),
            );
            return Err("下载文件已被移动或删除。".into());
        }
        Ok(path)
    }

    fn quality(&self) -> AppResult<String> {
        let value = self
            .store
            .setting(QUALITY_KEY)?
            .unwrap_or_else(|| DEFAULT_QUALITY.into());
        Ok(if QUALITIES.contains(&value.as_str()) {
            value
        } else {
            DEFAULT_QUALITY.into()
        })
    }

    fn filename_format(&self) -> AppResult<String> {
        let value = self
            .store
            .setting(FILENAME_FORMAT_KEY)?
            .unwrap_or_else(default_filename_format);
        Ok(if FILENAME_FORMATS.contains(&value.as_str()) {
            value
        } else {
            DEFAULT_FILENAME_FORMAT.into()
        })
    }

    fn ensure_folder(&self) -> AppResult<()> {
        let directory = self.current_directory()?;
        std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
        std::fs::create_dir_all(&self.temporary).map_err(|error| error.to_string())?;
        if let Err(error) = self.folders.add(display_path(&directory)) {
            crate::infrastructure::diagnostics::warn("downloads.local_folder.ensure", &error);
        }
        Ok(())
    }

    fn current_directory(&self) -> AppResult<PathBuf> {
        self.directory
            .lock()
            .map(|path| path.clone())
            .map_err(|_| "下载目录锁不可用".into())
    }

    fn persist(&self) -> AppResult<()> {
        let value = {
            let state = self.state.lock().map_err(|_| "下载任务锁不可用")?;
            serde_json::to_string(&state.tasks).map_err(|error| error.to_string())?
        };
        self.store.set_setting(TASKS_KEY, &value)
    }

    fn changed(&self) {
        let tasks = self.list().unwrap_or_default();
        let _ = self
            .app
            .emit("downloads-changed", tasks)
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("downloads.changed.emit", error);
            });
    }

    fn progress(&self, id: u64, bytes: u64, total: Option<u64>) {
        if let Ok(mut state) = self.state.lock() {
            if let Some(task) = state.tasks.iter_mut().find(|task| task.id == id) {
                task.bytes = bytes;
                task.total = total;
            }
        }
        let _ = self
            .app
            .emit("downloads-progress", DownloadProgress { id, bytes, total })
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("downloads.progress.emit", error);
            });
    }

    fn pump(self: &Arc<Self>) {
        let id = {
            let Ok(mut state) = self.state.lock() else {
                return;
            };
            if state.worker {
                return;
            }
            let Some(index) = state
                .tasks
                .iter()
                .position(|task| task.state == DownloadState::Waiting)
            else {
                return;
            };
            state.worker = true;
            let id = state.tasks[index].id;
            let task = &mut state.tasks[index];
            task.state = DownloadState::Running;
            task.actual_quality = None;
            task.bytes = 0;
            task.total = None;
            task.path = None;
            task.error = None;
            task.warning = None;
            task.completed_at = None;
            state.cancels.insert(id, Arc::new(AtomicBool::new(false)));
            id
        };
        self.changed();
        if let Err(error) = self.persist() {
            crate::infrastructure::diagnostics::warn("downloads.persist.running", &error);
        }
        let this = self.clone();
        tauri::async_runtime::spawn(async move {
            this.run_task(id).await;
            if let Ok(mut state) = this.state.lock() {
                state.worker = false;
                state.cancels.remove(&id);
            }
            this.pump();
        });
    }

    async fn run_task(self: &Arc<Self>, id: u64) {
        let (track, quality, filename_format, cancel) = {
            let Ok(state) = self.state.lock() else {
                return;
            };
            let Some(task) = state.tasks.iter().find(|task| task.id == id) else {
                return;
            };
            let Some(cancel) = state.cancels.get(&id).cloned() else {
                return;
            };
            (
                task.track.clone(),
                task.quality.clone(),
                task.filename_format.clone(),
                cancel,
            )
        };
        if cancel.load(Ordering::Acquire) {
            return;
        }
        if let Ok(directory) = self.current_directory() {
            if let Some(existing_path) =
                self.find_existing_local(&track, &directory, &filename_format)
            {
                let size = crate::local::source::metadata(&existing_path)
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "downloads.skip_existing.metadata",
                            error,
                        );
                    })
                    .map(|m| m.len())
                    .unwrap_or(0);
                let mut state = match self.state.lock() {
                    Ok(state) => state,
                    Err(error) => {
                        crate::infrastructure::diagnostics::warn(
                            "downloads.skip_existing.lock",
                            &error,
                        );
                        return;
                    }
                };
                if let Some(task) = state.tasks.iter_mut().find(|task| task.id == id) {
                    task.state = DownloadState::Completed;
                    task.bytes = size;
                    task.total = Some(size);
                    task.path = Some(existing_path);
                    task.error = None;
                    task.warning = Some("本地已存在相同歌曲，已跳过重复下载".into());
                    task.completed_at = Some(now_millis());
                }
                drop(state);
                if let Err(error) = self.persist() {
                    crate::infrastructure::diagnostics::warn("downloads.persist.skip_existing", &error);
                }
                self.changed();
                return;
            }
        }
        let result = self
            .download(id, &track, &quality, &filename_format, &cancel)
            .await;
        let cancelled = cancel.load(Ordering::Acquire);
        let mut state = match self.state.lock() {
            Ok(state) => state,
            Err(error) => {
                crate::infrastructure::diagnostics::warn("downloads.finish.lock", &error);
                return;
            }
        };
        let Some(task) = state.tasks.iter_mut().find(|task| task.id == id) else {
            return;
        };
        if cancelled || task.state == DownloadState::Cancelled {
            task.state = DownloadState::Cancelled;
            task.error = None;
        } else {
            match result {
                Ok(outcome) => {
                    task.state = DownloadState::Completed;
                    task.bytes = outcome.bytes;
                    task.total = outcome.total;
                    task.actual_quality = Some(outcome.actual_quality);
                    task.path = Some(outcome.path);
                    task.warning = outcome.warning;
                    task.error = None;
                    task.completed_at = Some(now_millis());
                }
                Err(error) => {
                    task.state = DownloadState::Failed;
                    task.error = Some(error);
                }
            }
        }
        drop(state);
        if let Err(error) = self.persist() {
            crate::infrastructure::diagnostics::warn("downloads.persist", &error);
        }
        self.changed();
    }

    async fn download(
        &self,
        id: u64,
        track: &Track,
        quality: &str,
        filename_format: &str,
        cancel: &AtomicBool,
    ) -> AppResult<DownloadOutcome> {
        let source = online_source(track)?;
        let identity = self
            .music
            .adapters
            .cache_identity(&source)
            .map_err(|error| error.to_string())?;
        let generation = self.generation.fetch_add(1, Ordering::Relaxed);
        let (_, ticket, _) = self
            .music
            .resolve(track.clone(), quality, true, generation)
            .await?;
        let ticket = ticket.ok_or("无法解析下载资源")?;
        let actual_quality = ticket.quality().to_owned();
        let url = ticket.uri().to_owned();
        let headers = ticket.headers().to_vec();
        drop(ticket);
        self.check_identity(&source, &identity)?;

        let parsed = download_url(&url)?;
        let temporary = self.temporary.join(format!(
            ".nons-download-{id}-{:016x}.part",
            fastrand::u64(..)
        ));
        let downloaded = self
            .download_to_temp(id, &temporary, &parsed, &headers, cancel)
            .await;
        let (bytes, total) = match downloaded {
            Ok(value) => value,
            Err(error) => {
                if let Err(remove_error) = tokio::fs::remove_file(&temporary).await {
                    crate::infrastructure::diagnostics::warn(
                        "downloads.cleanup_temp.download_failed",
                        &remove_error,
                    );
                }
                return Err(error);
            }
        };
        let format = match audio_format(&temporary).await {
            Ok(format) => format,
            Err(error) => {
                if let Err(remove_error) = tokio::fs::remove_file(&temporary).await {
                    crate::infrastructure::diagnostics::warn(
                        "downloads.cleanup_temp.format_failed",
                        &remove_error,
                    );
                }
                return Err(error);
            }
        };
        let cover = self.cover_bytes(track).await;
        let cover_warning = match self.write_tags(&temporary, track, cover.clone()).await {
            Ok(warning) => warning,
            Err(error) => {
                if let Err(remove_error) = tokio::fs::remove_file(&temporary).await {
                    crate::infrastructure::diagnostics::warn(
                        "downloads.cleanup_temp.tags_failed",
                        &remove_error,
                    );
                }
                return Err(error);
            }
        };
        if let Err(error) = self.check_identity(&source, &identity) {
            if let Err(remove_error) = tokio::fs::remove_file(&temporary).await {
                crate::infrastructure::diagnostics::warn(
                    "downloads.cleanup_temp.identity_changed",
                    &remove_error,
                );
            }
            return Err(error);
        }
        let path = match self
            .publish(&temporary, track, filename_format, format)
            .await
        {
            Ok(path) => path,
            Err(error) => {
                if let Err(remove_error) = tokio::fs::remove_file(&temporary).await {
                    crate::infrastructure::diagnostics::warn(
                        "downloads.cleanup_temp.publish_failed",
                        &remove_error,
                    );
                }
                return Err(error);
            }
        };
        let mut warnings = Vec::new();
        if let Some(cover) = cover_warning {
            warnings.push(cover);
        }
        let path_text = path
            .to_string_lossy()
            .trim_start_matches(r"\\?\")
            .to_string();
        if let Err(error) = self
            .store
            .link_download(&track.key, &path_text, Some(&actual_quality))
        {
            warnings.push(format!("本地播放关联保存失败：{error}"));
        }
        if let Err(error) = self.index_file(&path).await {
            warnings.push(error);
        }
        Ok(DownloadOutcome {
            bytes,
            total,
            actual_quality,
            path: path_text,
            warning: (!warnings.is_empty()).then(|| warnings.join("；")),
        })
    }

    fn check_identity(&self, source: &SourceId, expected: &str) -> AppResult<()> {
        if self
            .music
            .adapters
            .cache_identity(source)
            .map_err(|error| error.to_string())?
            != expected
        {
            return Err("下载期间账号或来源已变化，请重试".into());
        }
        Ok(())
    }

    async fn download_to_temp(
        &self,
        id: u64,
        path: &Path,
        url: &url::Url,
        headers: &[(String, String)],
        cancel: &AtomicBool,
    ) -> AppResult<(u64, Option<u64>)> {
        if headers.len() > 32 {
            return Err("下载请求头过多".into());
        }
        let mut request = self
            .http
            .client(url)
            .get(url.clone())
            .timeout(Duration::from_secs(24 * 60 * 60));
        for (name, value) in headers {
            let name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| "下载请求头无效")?;
            if matches!(
                name.as_str(),
                "host" | "content-length" | "transfer-encoding" | "connection"
            ) {
                continue;
            }
            let value =
                reqwest::header::HeaderValue::from_str(value).map_err(|_| "下载请求头无效")?;
            request = request.header(name, value);
        }
        let mut response = tokio::time::timeout(Duration::from_secs(30), request.send())
            .await
            .map_err(|_| "连接下载资源超时")?
            .map_err(|error| {
                crate::infrastructure::diagnostics::warn("downloads.http.send", &error);
                "连接下载资源失败".to_owned()
            })?;
        if !response.status().is_success() {
            return Err(format!(
                "下载服务器返回 HTTP {}",
                response.status().as_u16()
            ));
        }
        let total = response.content_length();
        if total.is_some_and(|total| total > MAX_BYTES) {
            return Err("下载资源超过 512MiB 上限".into());
        }
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .await
            .map_err(|error| format!("无法创建下载文件：{error}"))?;
        let mut bytes = 0u64;
        let mut network_wait = Duration::ZERO;
        let mut last_progress = Instant::now();
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err("下载已取消".into());
            }
            let started = Instant::now();
            let chunk = tokio::time::timeout(Duration::from_secs(30), response.chunk())
                .await
                .map_err(|_| "读取下载内容超时")?
                .map_err(|error| {
                    crate::infrastructure::diagnostics::warn("downloads.http.chunk", &error);
                    "读取下载内容失败".to_owned()
                })?;
            network_wait += started.elapsed();
            if network_wait > MAX_NETWORK_WAIT {
                return Err("下载网络等待超过 10 分钟".into());
            }
            let Some(chunk) = chunk else {
                break;
            };
            bytes = bytes.saturating_add(chunk.len() as u64);
            if bytes > MAX_BYTES {
                return Err("下载资源超过 512MiB 上限".into());
            }
            file.write_all(&chunk)
                .await
                .map_err(|error| format!("写入下载文件失败：{error}"))?;
            if last_progress.elapsed() >= Duration::from_millis(250) {
                last_progress = Instant::now();
                self.progress(id, bytes, total);
            }
        }
        file.flush()
            .await
            .map_err(|error| format!("保存下载文件失败：{error}"))?;
        file.sync_all()
            .await
            .map_err(|error| format!("保存下载文件失败：{error}"))?;
        drop(file);
        if bytes == 0 || total.is_some_and(|total| total != bytes) {
            return Err("下载内容不完整".into());
        }
        self.progress(id, bytes, total);
        Ok((bytes, total))
    }

    async fn cover_bytes(&self, track: &Track) -> Option<Vec<u8>> {
        let url = track.cover.to_string();
        if !url.starts_with("http://") && !url.starts_with("https://") {
            return None;
        }
        match tokio::time::timeout(Duration::from_secs(8), self.covers.read(url, &self.app)).await {
            Ok(Ok(bytes)) if !bytes.is_empty() => Some(bytes),
            Ok(Ok(_)) => None,
            Ok(Err(error)) => {
                crate::infrastructure::diagnostics::warn("downloads.cover.read", &error);
                None
            }
            Err(_) => {
                crate::infrastructure::diagnostics::warn(
                    "downloads.cover.timeout",
                    "cover download timed out",
                );
                None
            }
        }
    }

    async fn write_tags(
        &self,
        path: &Path,
        track: &Track,
        cover: Option<Vec<u8>>,
    ) -> AppResult<Option<String>> {
        match write_tags_file(
            path,
            &track.title,
            &track.artist,
            &track.album,
            cover.clone(),
        )
        .await
        {
            Ok(()) => Ok(None),
            Err(error) if cover.is_some() => {
                crate::infrastructure::diagnostics::warn("downloads.tags.cover_retry", &error);
                if let Some(cover) = cover.clone() {
                    if let Some(shrunk) = shrink_cover(cover).await {
                        if write_tags_file(
                            path,
                            &track.title,
                            &track.artist,
                            &track.album,
                            Some(shrunk),
                        )
                        .await
                        .is_ok()
                        {
                            return Ok(Some("封面过大，已压缩后写入".into()));
                        }
                    }
                }
                write_tags_file(path, &track.title, &track.artist, &track.album, None).await?;
                Ok(Some(format!("封面写入失败，已保留其它标签：{error}")))
            }
            Err(error) => Err(error),
        }
    }

    async fn publish(
        &self,
        temporary: &Path,
        track: &Track,
        filename_format: &str,
        format: &str,
    ) -> AppResult<PathBuf> {
        let base = filename(track, filename_format);
        let directory = self.current_directory()?;
        for index in 1..=1000 {
            let name = if index == 1 {
                format!("{base}.{format}")
            } else {
                format!("{base} ({index}).{format}")
            };
            let target = directory.join(name);
            if tokio::fs::try_exists(&target).await.unwrap_or(false) {
                continue;
            }
            match move_file(temporary, &target).await {
                Ok(()) => return Ok(target),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(format!("保存下载文件失败：{error}")),
            }
        }
        Err("无法为下载文件生成可用文件名".into())
    }

    async fn index_file(&self, path: &Path) -> AppResult<()> {
        let folders = self.folders.clone();
        let origin = path.parent().ok_or("下载文件缺少所在目录")?.to_path_buf();
        let origin = display_path(&origin);
        let path = path
            .to_string_lossy()
            .trim_start_matches(r"\\?\")
            .to_string();
        tauri::async_runtime::spawn_blocking(move || folders.index_file(path, origin))
            .await
            .map_err(|error| error.to_string())??;
        Ok(())
    }
}

async fn shrink_cover(bytes: Vec<u8>) -> Option<Vec<u8>> {
    tauri::async_runtime::spawn_blocking(move || {
        let image = image::load_from_memory(&bytes).ok()?;
        let resized = image.thumbnail(4096, 4096);
        let mut output = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut output, 90)
            .encode_image(&resized)
            .ok()?;
        Some(output)
    })
    .await
    .ok()?
}

async fn write_tags_file(
    path: &Path,
    title: &str,
    artist: &str,
    album: &str,
    cover: Option<Vec<u8>>,
) -> AppResult<()> {
    let path = path.to_path_buf();
    let title = title.to_owned();
    let artist = artist.to_owned();
    let album = album.to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|error| format!("无法打开下载文件：{error}"))?;
        tag_editor::write_download_tags(&mut file, &title, &artist, &album, cover.as_deref())
    })
    .await
    .map_err(|error| error.to_string())?
}

fn online_source(track: &Track) -> AppResult<SourceId> {
    match &track.source {
        TrackSource::Online { track } => Ok(track.reference.source.clone()),
        TrackSource::Local { .. } => Err("只能下载在线歌曲".into()),
    }
}

fn download_url(input: &str) -> AppResult<url::Url> {
    if input.len() > 2048 {
        return Err("下载地址超过 2048 字节".into());
    }
    let url = url::Url::parse(input).map_err(|_| "下载地址无效")?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err("下载地址无效".into());
    }
    Ok(url)
}

async fn audio_format(path: &Path) -> AppResult<&'static str> {
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|error| format!("无法读取下载文件：{error}"))?;
    let mut head = [0u8; 16];
    let count = file
        .read(&mut head)
        .await
        .map_err(|error| format!("无法读取下载文件：{error}"))?;
    let head = &head[..count];
    if head.starts_with(b"fLaC") {
        return Ok("flac");
    }
    if head.starts_with(b"ID3")
        || (head.len() >= 2 && head[0] == 0xff && head[1] & 0xe0 == 0xe0 && head[1] & 6 != 0)
    {
        return Ok("mp3");
    }
    if head.len() >= 8 && &head[4..8] == b"ftyp" {
        return Ok("m4a");
    }
    if head.starts_with(b"OggS") {
        return Ok("ogg");
    }
    if head.starts_with(b"RIFF") && head.len() >= 12 && &head[8..12] == b"WAVE" {
        return Ok("wav");
    }
    Err("下载资源不是受支持的音频文件".into())
}

fn download_path(directory: &Path, value: Option<&str>) -> AppResult<PathBuf> {
    let value = value
        .filter(|value| !value.is_empty())
        .ok_or("下载完成后才能定位文件。")?;
    let path = Path::new(value);
    Ok(if path.is_absolute() {
        path.to_path_buf()
    } else {
        directory.join(path)
    })
}

fn configured_directory(store: &Store, default: &Path) -> AppResult<PathBuf> {
    let configured = store
        .setting(DIRECTORY_KEY)?
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from);
    if let Some(configured) = configured {
        if configured.is_absolute() {
            match normalize_directory(&configured) {
                Ok(directory) => return Ok(directory),
                Err(error) => crate::infrastructure::diagnostics::warn(
                    "downloads.directory.restore",
                    format!("{}: {error}", configured.display()),
                ),
            }
        } else {
            crate::infrastructure::diagnostics::warn(
                "downloads.directory.restore",
                format!("relative path: {}", configured.display()),
            );
        }
    }
    normalize_directory(default).map_err(|error| format!("无法创建默认下载目录：{error}"))
}

fn normalize_directory(path: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(path)?;
    path.canonicalize()
}

fn display_path(path: &Path) -> String {
    path.to_string_lossy()
        .trim_start_matches(r"\\?\")
        .to_string()
}

async fn move_file(source: &Path, target: &Path) -> std::io::Result<()> {
    match tokio::fs::rename(source, target).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {
            copy_across_devices(source, target).await
        }
        Err(error) => Err(error),
    }
}

async fn copy_across_devices(source: &Path, target: &Path) -> std::io::Result<()> {
    let mut reader = tokio::fs::File::open(source).await?;
    let mut writer = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
        .await?;
    let copied = async {
        tokio::io::copy(&mut reader, &mut writer).await?;
        writer.flush().await?;
        writer.sync_all().await
    }
    .await;
    if let Err(error) = copied {
        drop(writer);
        if let Err(cleanup) = tokio::fs::remove_file(target).await {
            crate::infrastructure::diagnostics::warn("downloads.publish.cleanup", cleanup);
        }
        return Err(error);
    }
    drop(writer);
    if let Err(error) = tokio::fs::remove_file(source).await {
        crate::infrastructure::diagnostics::warn("downloads.publish.source", error);
    }
    Ok(())
}

fn filename(track: &Track, format: &str) -> String {
    let title = if track.title.trim().is_empty() {
        "歌曲"
    } else {
        track.title.as_str()
    };
    let artist = artist_filename(track);
    let name = match format {
        "title" => title.to_owned(),
        "artist-title" if !artist.is_empty() => format!("{artist} - {title}"),
        _ if !artist.is_empty() => format!("{title} - {artist}"),
        _ => title.to_owned(),
    };
    sanitize(&name)
}

fn artist_filename(track: &Track) -> String {
    let names: Vec<&str> = track
        .artists
        .iter()
        .map(|artist| artist.name.trim())
        .filter(|name| !name.is_empty())
        .collect();
    if !names.is_empty() {
        return names.join(", ");
    }
    track
        .artist
        .split(['/', '、', ';'])
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

fn sanitize(value: &str) -> String {
    let mut value: String = value
        .chars()
        .map(|character| {
            if character.is_control() || r#"<>:"/\|?*"#.contains(character) {
                '_'
            } else {
                character
            }
        })
        .take(80)
        .collect();
    value = value.trim_end_matches(['.', ' ']).to_owned();
    if value.is_empty() {
        return "歌曲".into();
    }
    let upper = value.to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"]
        .into_iter()
        .chain((1..=9).map(|_| "COM"))
        .chain((1..=9).map(|_| "LPT"))
        .any(|prefix| {
            upper == prefix
                || upper
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.len() == 1 && rest.as_bytes()[0].is_ascii_digit())
        });
    if reserved {
        format!("_{value}")
    } else {
        value
    }
}

fn cleanup_temporary_files(directory: &Path) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with(".nons-download-") {
            let _ = std::fs::remove_file(entry.path()).inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("downloads.cleanup", error);
            });
        }
    }
}

#[tauri::command]
pub fn downloads_add(track: Track, backend: State<'_, Backend>) -> AppResult<DownloadTask> {
    backend.downloads.enqueue(track)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str, artist: &str, title: &str) -> Track {
        serde_json::from_value(serde_json::json!({
            "key": format!("netease/track/{id}"),
            "title": title,
            "artist": artist,
            "album": "",
            "durationMs": 1000,
            "cover": {
                "original": "",
                "small": "",
                "normal": "",
                "large": "",
                "exlarge": ""
            },
            "source": {
                "kind": "online",
                "track": {
                    "reference": {"source": "netease", "kind": "track", "id": id},
                    "title": title,
                    "aliases": [],
                    "artist": artist,
                    "artists": [],
                    "album": "",
                    "albumReference": null,
                    "durationMs": 1000,
                    "cover": {
                        "original": "",
                        "small": "",
                        "normal": "",
                        "large": "",
                        "exlarge": ""
                    },
                    "associations": []
                }
            }
        }))
        .unwrap()
    }

    fn task(id: u64, key: &str, state: DownloadState) -> DownloadTask {
        DownloadTask {
            id,
            track: track(&id.to_string(), "Artist", key),
            state,
            quality: DEFAULT_QUALITY.into(),
            filename_format: DEFAULT_FILENAME_FORMAT.into(),
            actual_quality: None,
            bytes: 0,
            total: None,
            path: None,
            error: None,
            warning: None,
            completed_at: None,
        }
    }

    #[test]
    fn finished_history_is_pruned_before_active_tasks() {
        let mut tasks = vec![
            task(1, "old-done", DownloadState::Completed),
            task(2, "waiting", DownloadState::Waiting),
            task(3, "old-failed", DownloadState::Failed),
            task(4, "running", DownloadState::Running),
            task(5, "new-done", DownloadState::Completed),
        ];

        prune_finished(&mut tasks, 1);

        assert_eq!(
            tasks
                .iter()
                .map(|task| task.track.title.as_str())
                .collect::<Vec<_>>(),
            ["waiting", "running", "new-done"]
        );
    }

    #[test]
    fn enqueue_results_use_camel_case_skip_reasons() {
        let value = serde_json::to_value(DownloadEnqueueResult {
            track_key: "netease:1".into(),
            task: None,
            reason: Some(DownloadSkipReason::AlreadyQueued),
            error: None,
        })
        .unwrap();

        assert_eq!(value["trackKey"], "netease:1");
        assert_eq!(value["reason"], "alreadyQueued");
    }

    #[test]
    fn download_urls_allow_credentials_ports_and_private_hosts() {
        for input in [
            "https://user:secret@example.com/a",
            "http://example.com:8080/a",
            "https://127.0.0.1/a",
            "http://localhost/a",
        ] {
            assert!(download_url(input).is_ok(), "{input}");
        }
        assert!(download_url("file:///tmp/a").is_err());
    }

    #[test]
    fn download_names_follow_the_selected_format_and_separate_artists_with_commas() {
        let value = track("12", "Singer / Other", "Title:*?");
        assert_eq!(
            filename(&value, DEFAULT_FILENAME_FORMAT),
            "Title___ - Singer, Other"
        );
        assert_eq!(filename(&value, "title"), "Title___");
        assert_eq!(filename(&value, "artist-title"), "Singer, Other - Title___");
        assert_eq!(sanitize("CON"), "_CON");
        assert_eq!(sanitize("LPT1"), "_LPT1");
    }

    #[test]
    fn download_paths_resolve_relative_files() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("song.flac");
        std::fs::write(&file, b"fLaC").unwrap();
        assert_eq!(
            download_path(directory.path(), Some("song.flac")).unwrap(),
            file
        );
        assert_eq!(
            download_path(directory.path(), Some(file.to_str().unwrap())).unwrap(),
            file
        );
        assert!(download_path(directory.path(), None).is_err());
    }

    #[test]
    fn saved_absolute_directory_takes_precedence() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(&root.path().join("settings.sqlite3")).unwrap();
        let default = root.path().join("default");
        let configured = root.path().join("custom");
        store
            .set_setting(DIRECTORY_KEY, configured.to_str().unwrap())
            .unwrap();

        let directory = configured_directory(&store, &default).unwrap();

        assert_eq!(directory, configured.canonicalize().unwrap());
        assert!(configured.is_dir());
        assert!(!default.exists());
    }

    #[test]
    fn invalid_saved_directory_falls_back_to_default() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(&root.path().join("settings.sqlite3")).unwrap();
        let default = root.path().join("default");
        let file = root.path().join("not-a-directory");
        std::fs::write(&file, b"x").unwrap();
        store
            .set_setting(DIRECTORY_KEY, file.to_str().unwrap())
            .unwrap();

        let directory = configured_directory(&store, &default).unwrap();

        assert_eq!(directory, default.canonicalize().unwrap());
        assert!(default.is_dir());
    }

    #[tokio::test]
    async fn cross_device_copy_publishes_bytes_and_removes_source() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("download.part");
        let target = directory.path().join("song.flac");
        std::fs::write(&source, b"fLaC").unwrap();

        copy_across_devices(&source, &target).await.unwrap();

        assert_eq!(std::fs::read(target).unwrap(), b"fLaC");
        assert!(!source.exists());
    }

    #[tokio::test]
    async fn cross_device_copy_does_not_replace_existing_target() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("download.part");
        let target = directory.path().join("song.flac");
        std::fs::write(&source, b"new").unwrap();
        std::fs::write(&target, b"old").unwrap();

        assert!(copy_across_devices(&source, &target).await.is_err());

        assert_eq!(std::fs::read(target).unwrap(), b"old");
        assert_eq!(std::fs::read(source).unwrap(), b"new");
    }

    #[tokio::test]
    async fn audio_headers_reject_non_audio_and_detect_containers() {
        let directory = tempfile::tempdir().unwrap();
        let flac = directory.path().join("song.part");
        tokio::fs::write(&flac, b"fLaC\0\0\0\0").await.unwrap();
        assert_eq!(audio_format(&flac).await.unwrap(), "flac");
        let html = directory.path().join("bad.part");
        tokio::fs::write(&html, b"<html>login</html>")
            .await
            .unwrap();
        assert!(audio_format(&html).await.is_err());
    }
}
