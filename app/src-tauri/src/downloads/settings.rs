use super::files::*;
use super::*;

impl Downloads {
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

    pub(super) fn quality(&self) -> AppResult<String> {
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

    pub(super) fn filename_format(&self) -> AppResult<String> {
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

    pub(super) fn ensure_folder(&self) -> AppResult<()> {
        let directory = self.current_directory()?;
        std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
        std::fs::create_dir_all(&self.temporary).map_err(|error| error.to_string())?;
        if let Err(error) = self.folders.add(display_path(&directory)) {
            crate::infrastructure::diagnostics::warn("downloads.local_folder.ensure", &error);
        }
        Ok(())
    }

    pub(super) fn current_directory(&self) -> AppResult<PathBuf> {
        self.directory
            .lock()
            .map(|path| path.clone())
            .map_err(|_| "下载目录锁不可用".into())
    }

    pub(super) fn persist(&self) -> AppResult<()> {
        let value = {
            let state = self.state.lock().map_err(|_| "下载任务锁不可用")?;
            serde_json::to_string(&state.tasks).map_err(|error| error.to_string())?
        };
        self.store.set_setting(TASKS_KEY, &value)
    }

    pub(super) fn changed(&self) {
        let tasks = self.list().unwrap_or_default();
        let _ = self
            .app
            .emit("downloads-changed", tasks)
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("downloads.changed.emit", error);
            });
    }

    pub(super) fn progress(&self, id: u64, bytes: u64, total: Option<u64>) {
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
}
