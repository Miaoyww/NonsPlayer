use super::files::*;
use super::*;
use crate::infrastructure::transfer::{self, DownloadOptions, PartFileGuard, TransferError};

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
        if cancel.is_cancelled() {
            return;
        }
        if let Ok(directory) = self.current_directory() {
            let this = Arc::clone(self);
            let check_track = track.clone();
            let check_format = filename_format.clone();
            let existing = tokio::task::spawn_blocking(move || {
                this.find_existing_local(&check_track, &directory, &check_format)
                    .map(|path| {
                        let size = crate::local::source::metadata(&path)
                            .inspect_err(|error| {
                                crate::infrastructure::diagnostics::warn(
                                    "downloads.skip_existing.metadata",
                                    error,
                                );
                            })
                            .map(|m| m.len())
                            .unwrap_or(0);
                        (path, size)
                    })
            })
            .await
            .ok()
            .flatten();
            if let Some((existing_path, size)) = existing {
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
        let cancelled = cancel.is_cancelled();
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
        cancel: &CancellationToken,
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
        ticket
            .check(generation)
            .map_err(|error| error.to_string())?;
        let actual_quality = ticket.quality().to_owned();
        self.check_identity(&source, &identity)?;

        let urls: Vec<&str> = ticket.urls();
        let headers: Vec<(String, String)> = ticket.headers().to_vec();
        let valid_urls: Vec<String> = urls
            .into_iter()
            .filter_map(|url| download_url(url).ok().map(|parsed| parsed.into()))
            .collect();
        if valid_urls.is_empty() {
            return Err("下载地址无效".into());
        }
        let url_refs: Vec<&str> = valid_urls.iter().map(String::as_str).collect();

        let temporary = self.temporary.join(format!(
            ".nons-download-{id}-{:016x}.part",
            fastrand::u64(..)
        ));
        let mut guard = PartFileGuard::new(temporary.clone());
        let check_ticket = ticket.clone();
        let allow = move || check_ticket.check(generation).is_ok();
        let options = DownloadOptions {
            headers: &headers,
            max_bytes: MAX_BYTES,
            connect_timeout: Duration::from_secs(30),
            chunk_timeout: Duration::from_secs(30),
            max_network_wait: Some(MAX_NETWORK_WAIT),
            follow_redirects: true,
            require_exact_length: true,
            cancel: Some(cancel),
            allow: Some(&allow),
            log_target: "downloads.http",
        };
        let stats = transfer::download_with_fallback(
            &self.http,
            &url_refs,
            &temporary,
            &options,
            |bytes, total| self.progress(id, bytes, total),
            |_| true,
        )
        .await
        .map_err(|error| match error {
            TransferError::Cancelled => "下载已取消".to_owned(),
            other => other.message(),
        })?;
        drop(ticket);

        let format = audio_format(&temporary).await?;
        let cover = self.cover_bytes(track).await;
        let cover_warning = self.write_tags(&temporary, track, cover).await?;
        self.check_identity(&source, &identity)?;
        let path = self
            .publish(&temporary, track, filename_format, format)
            .await?;
        guard.disarm();

        let mut warnings = Vec::new();
        if let Some(cover) = cover_warning {
            warnings.push(cover);
        }
        let path_text = path
            .to_string_lossy()
            .trim_start_matches(r"\\?\")
            .to_string();
        let store = self.store.clone();
        let link_key = track.key.clone();
        let link_path = path_text.clone();
        let link_quality = actual_quality.clone();
        match tokio::task::spawn_blocking(move || {
            store.link_download(&link_key, &link_path, Some(&link_quality))
        })
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(error)) => warnings.push(format!("本地播放关联保存失败：{error}")),
            Err(error) => warnings.push(format!("本地播放关联保存失败：{error}")),
        }
        if let Err(error) = self.index_file(&path).await {
            warnings.push(error);
        }
        Ok(DownloadOutcome {
            bytes: stats.bytes,
            total: stats.total,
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

    pub(super) async fn cover_bytes(&self, track: &Track) -> Option<Vec<u8>> {
        let url = track.cover.to_string();
        if !url.starts_with("http://")
            && !url.starts_with("https://")
            && !nons_music_adapter_sdk::cover::is_host_cover_url(&url)
        {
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
            match transfer::atomic_commit(temporary, &target, false).await {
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
