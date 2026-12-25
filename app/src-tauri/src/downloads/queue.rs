use super::files::*;
use super::*;

impl Downloads {
    pub(super) fn restore(&self) -> AppResult<()> {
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

    pub(super) fn link_task(&self, task: &DownloadTask) -> AppResult<()> {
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

    pub(super) fn find_existing_local(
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
                && task.path.as_deref().is_some_and(|path| {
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
            let path = if delete_file { task.path.clone() } else { None };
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
                .emit(
                    "local-library-updated",
                    serde_json::json!({"scanning": false}),
                )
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

    pub(super) fn pump(self: &Arc<Self>) {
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
}
