use super::*;

impl Actor {
    pub(super) fn schedule_song_cache(
        &self,
        track: Track,
        quality: String,
        ticket: Arc<crate::music::manager::ResourceTicket>,
        generation: u64,
    ) {
        let cache = self.song_cache.clone();
        let app = self.app.clone();
        let sender = self.sender.clone();
        let current_generation = self.generation.clone();
        let cancel = self.job_cancel.child_token();
        tauri::async_runtime::spawn(async move {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_secs(20)) => {}
            }
            if current_generation.load(Ordering::Acquire) != generation || cancel.is_cancelled() {
                return;
            }
            match cache
                .cache_resource(&track, &quality, ticket, generation, &cancel)
                .await
            {
                Ok(Some(path)) => {
                    log::info!(
                        target: "nons::playback",
                        "operation=playback_song_cache stage=complete key={} path={}",
                        crate::infrastructure::diagnostics::field(&track.key),
                        crate::infrastructure::diagnostics::field(&path.to_string_lossy())
                    );
                    let _ = sender.try_send(Command::SongCacheReady {
                        key: track.key.clone(),
                        quality: quality.clone(),
                    });
                    if let Err(error) = app.emit("song-cache-entry-ready", track.key.clone()) {
                        crate::infrastructure::diagnostics::warn(
                            "playback.song_cache.emit_ready",
                            error,
                        );
                    }
                }
                Ok(None) => {}
                Err(error) => log::warn!(
                    target: "nons::playback",
                    "operation=playback_song_cache stage=failed key={} reason={}",
                    crate::infrastructure::diagnostics::field(&track.key),
                    crate::infrastructure::diagnostics::field(&error)
                ),
            }
        });
    }

    pub(super) fn cancel_preload(&mut self) -> TypedResult<()> {
        if let Some(job) = self.next_job.take() {
            job.abort();
        }
        self.prepared
            .lock()
            .map_err(|_| AppError::Unavailable("预加载状态不可用".into()))?
            .take();
        self.audio_engine
            .cancel_preload()
            .map_err(AppError::Playback)?;
        self.next_attempt = None;
        self.next_attempts = 0;
        Ok(())
    }

    pub(super) fn cancel_jobs(&mut self) {
        self.cancel_collection();
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.job_cancel.cancel();
        self.job_cancel = self.cancel.child_token();
        if let Some(job) = self.current_job.take() {
            job.abort();
        }
        if let Some(job) = self.next_job.take() {
            job.abort();
        }
        if let Some(job) = self.next_cache_job.take() {
            job.abort();
        }
        self.next_cache_key = None;
        if let Ok(mut slot) = self.prepared.lock().inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("playback.cancel.prepared_lock", error);
        }) {
            *slot = None;
        }
        self.next_attempt = None;
        self.next_attempts = 0;
    }

    pub(super) fn cancel_collection(&mut self) {
        self.collection_request.cancel();
        if let Some(job) = self.collection_job.take() {
            job.abort();
        }
    }

    pub(super) async fn schedule_next_cache(&mut self) {
        if self.next_cache_running.load(Ordering::Acquire) {
            return;
        }
        self.next_cache_job = None;
        if !self.desired_playing
            || self.state.status != PlaybackStatus::Playing
            || self.state.position_ms < 5_000
        {
            return;
        }
        let Some(index) = self.state.following(false) else {
            return;
        };
        let track = self.state.queue[index].clone();
        if matches!(track.source, TrackSource::Local { .. })
            || self.next_cache_key.as_deref() == Some(track.key.as_str())
            || !self.song_cache.is_enabled().unwrap_or(false)
        {
            return;
        }
        let generation = self.generation.load(Ordering::Acquire);
        let (quality, downgrade) = store_blocking(self.store.clone(), |store| {
            let quality = store
                .setting("quality")
                .ok()
                .flatten()
                .unwrap_or_else(|| "exhigh".into());
            let downgrade =
                store.setting("allowDowngrade").ok().flatten().as_deref() != Some("false");
            Ok((quality, downgrade))
        })
        .await
        .unwrap_or_else(|_| ("exhigh".into(), true));

        let selection = self.selections.get(&track.key).cloned();
        let music = self.music.clone();
        let cache = self.song_cache.clone();
        let app = self.app.clone();
        let sender = self.sender.clone();
        let current_generation = self.generation.clone();
        let key = track.key.clone();
        let running = self.next_cache_running.clone();
        let cancel = self.job_cancel.child_token();
        running.store(true, Ordering::Release);
        self.next_cache_key = Some(key.clone());
        self.next_cache_job = Some(tauri::async_runtime::spawn(async move {
            let _guard = CacheTaskGuard(running);
            // Check SongCache before making any online resolve request.
            if let Ok(Some(_)) = cache.lookup_async(track.clone(), quality.clone()).await {
                return;
            }
            if cancel.is_cancelled() || current_generation.load(Ordering::Acquire) != generation {
                return;
            }
            let notify = |_: crate::music::manager::PlaybackSource| {};
            // Wrap the future directly inside tokio::time::timeout (not after awaiting!).
            let result = tokio::select! {
                biased;
                _ = cancel.cancelled() => return,
                res = tokio::time::timeout(
                    PLAYBACK_RESOLVE_TIMEOUT,
                    music.resolve_selected_notifying(
                        track, &quality, downgrade, generation, selection, &notify,
                    ),
                ) => {
                    res.unwrap_or_else(|_| Err("下一首缓存解析超时".into()))
                }
            };
            if cancel.is_cancelled() || current_generation.load(Ordering::Acquire) != generation {
                return;
            }
            match result {
                Ok((resolved, Some(ticket), _)) => {
                    let effective_quality = resolved
                        .quality
                        .as_deref()
                        .filter(|q| !q.trim().is_empty())
                        .unwrap_or(&quality);
                    match cache
                        .cache_resource(
                            &resolved.track,
                            effective_quality,
                            ticket,
                            generation,
                            &cancel,
                        )
                        .await
                    {
                        Ok(Some(_)) => {
                            let _ = sender.try_send(Command::SongCacheReady {
                                key: key.clone(),
                                quality: effective_quality.to_owned(),
                            });
                            if let Err(error) = app.emit("song-cache-entry-ready", key.clone()) {
                                crate::infrastructure::diagnostics::warn(
                                    "playback.next_cache.emit_ready",
                                    error,
                                );
                            }
                        }
                        Ok(None) => {}
                        Err(error) => log::warn!(
                            target: "nons::playback",
                            "operation=playback_next_cache stage=failed key={} reason={}",
                            crate::infrastructure::diagnostics::field(&key),
                            crate::infrastructure::diagnostics::field(&error)
                        ),
                    }
                }
                Ok(_) => {}
                Err(error) => log::warn!(
                    target: "nons::playback",
                    "operation=playback_next_cache stage=resolve_failed key={} reason={}",
                    crate::infrastructure::diagnostics::field(&key),
                    crate::infrastructure::diagnostics::field(&error)
                ),
            }
        }));
    }
}
