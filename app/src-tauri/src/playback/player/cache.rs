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
        let current_generation = self.generation.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(20)).await;
            if current_generation.load(Ordering::Acquire) != generation {
                return;
            }
            match cache.cache_resource(&track, &quality, ticket).await {
                Ok(Some(path)) => log::info!(
                    target: "nons::playback",
                    "operation=playback_song_cache stage=complete key={} path={}",
                    crate::infrastructure::diagnostics::field(&track.key),
                    crate::infrastructure::diagnostics::field(&path.to_string_lossy())
                ),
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

    pub(super) fn cancel_jobs(&mut self) {
        self.cancel_collection();
        self.generation.fetch_add(1, Ordering::AcqRel);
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
        if let Ok(mut slot) = (self.prepared.lock()).inspect_err(|error| {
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

    pub(super) fn schedule_next_cache(&mut self) {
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
        let quality = self
            .store
            .setting("quality")
            .ok()
            .flatten()
            .unwrap_or_else(|| "exhigh".into());
        let downgrade = self
            .store
            .setting("allowDowngrade")
            .ok()
            .flatten()
            .as_deref()
            != Some("false");
        let selection = self.selections.get(&track.key).cloned();
        let music = self.music.clone();
        let cache = self.song_cache.clone();
        let current_generation = self.generation.clone();
        let key = track.key.clone();
        let running = self.next_cache_running.clone();
        running.store(true, Ordering::Release);
        self.next_cache_key = Some(key.clone());
        self.next_cache_job = Some(tauri::async_runtime::spawn(async move {
            let _guard = CacheTaskGuard(running);
            let notify = |_: crate::music::manager::PlaybackSource| {};
            let resolve = music
                .resolve_selected_notifying(
                    track, &quality, downgrade, generation, selection, &notify,
                )
                .await;
            let result = tokio::time::timeout(PLAYBACK_RESOLVE_TIMEOUT, async { resolve })
                .await
                .unwrap_or_else(|_| Err("下一首缓存解析超时".into()));
            if current_generation.load(Ordering::Acquire) != generation {
                return;
            }
            match result {
                Ok((resolved, Some(ticket), _)) => {
                    if let Err(error) = cache
                        .cache_resource(&resolved.track, &quality, ticket)
                        .await
                    {
                        log::warn!(
                            target: "nons::playback",
                            "operation=playback_next_cache stage=failed key={} reason={}",
                            crate::infrastructure::diagnostics::field(&key),
                            crate::infrastructure::diagnostics::field(&error)
                        );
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
