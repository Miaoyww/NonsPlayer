use super::files::*;
use super::*;

impl Downloads {
    pub(super) async fn run_task(self: &Arc<Self>, id: u64) {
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
                    crate::infrastructure::diagnostics::warn(
                        "downloads.persist.skip_existing",
                        &error,
                    );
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

    pub(super) async fn download(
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

    pub(super) fn check_identity(&self, source: &SourceId, expected: &str) -> AppResult<()> {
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

    pub(super) async fn download_to_temp(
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

    pub(super) async fn cover_bytes(&self, track: &Track) -> Option<Vec<u8>> {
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

    pub(super) async fn write_tags(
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

    pub(super) async fn publish(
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

    pub(super) async fn index_file(&self, path: &Path) -> AppResult<()> {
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
