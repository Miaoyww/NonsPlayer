use super::*;

impl Actor {
    pub(super) async fn engine_feedback(
        &mut self,
        feedback: super::super::native_audio::Feedback,
    ) -> AppResult<()> {
        use super::super::native_audio::FeedbackKind;
        if feedback.kind == FeedbackKind::OutputStatus {
            if let Some(status) = feedback.output_status {
                if self.state.output_status != status {
                    self.state.output_status = status;
                    self.publish();
                }
            }
            return Ok(());
        }
        if !self.audio_engine.has_source() || self.current_job.is_some() {
            return Ok(());
        }
        if feedback.kind == FeedbackKind::OutputStalled {
            log::warn!(
                target: "nons::playback",
                "operation=playback_output_recover stage=stalled position_ms={}",
                self.state.position_ms
            );
            let _ = self.audio_engine.recover_output();
            return Ok(());
        }
        if feedback.kind == FeedbackKind::Transition {
            if self.audio_engine.next_voice_id() != feedback.next_voice_id {
                return Ok(());
            }
            let next = self.prepared.lock().map_err(|_| "预加载状态不可用")?.take();
            if let Some(next) = next.filter(|p| {
                self.state.following(false) == Some(p.index)
                    && p.resource
                        .as_ref()
                        .is_none_or(|r| r.check(p.generation).is_ok())
            }) {
                self.state.last_end_reason =
                    Some(nons_music_adapter_sdk::playback_report::PlaybackEndReason::Natural);
                self.state.last_end_revision = self.state.revision;
                self.state.last_error_code = None;
                self.adopt_prepared(next, feedback.position_ms, feedback.duration_ms, false)
                    .await?;
            } else {
                self.audio_engine.cancel_preload()?;
            }
            return Ok(());
        }
        if feedback.kind == FeedbackKind::HandoffReady {
            if self.audio_engine.next_voice_id() != feedback.next_voice_id {
                return Ok(());
            }
            let next = self.prepared.lock().map_err(|_| "预加载状态不可用")?.take();
            if let Some(next) = next.filter(|p| {
                self.state.following(false) == Some(p.index)
                    && p.resource
                        .as_ref()
                        .is_none_or(|r| r.check(p.generation).is_ok())
            }) {
                let duration = next.resolved.track.duration_ms;
                self.state.last_end_reason =
                    Some(nons_music_adapter_sdk::playback_report::PlaybackEndReason::Natural);
                self.state.last_end_revision = self.state.revision;
                self.state.last_error_code = None;
                self.adopt_prepared(next, 0, duration, true).await?;
            } else {
                self.audio_engine.cancel_preload()?;
            }
            return Ok(());
        }
        if feedback.kind == FeedbackKind::TransitionEnd {
            self.audio_engine.retire()?;
            return Ok(());
        }
        if feedback.kind == FeedbackKind::PreloadError {
            if self.audio_engine.next_voice_id() == feedback.next_voice_id {
                self.prepared.lock().map_err(|_| "预加载状态不可用")?.take();
                self.audio_engine.cancel_preload()?;
            }
            return Ok(());
        }
        self.state.position_ms =
            crate::audio::track_position(self.state.current(), feedback.position_ms);
        if self.state.position_ms >= 1000 && feedback.kind == FeedbackKind::Playing {
            self.failed_keys.clear();
        }
        if feedback.duration_ms > 0 {
            self.state.duration_ms =
                crate::audio::track_duration(self.state.current(), feedback.duration_ms);
        }
        #[cfg(feature = "performance-probe")]
        if feedback.kind == FeedbackKind::Playing && self.desired_playing {
            crate::performance::browser_playing();
        }
        let status = match feedback.kind {
            FeedbackKind::Playing if self.desired_playing => Some(PlaybackStatus::Playing),
            FeedbackKind::Paused if !self.desired_playing => Some(PlaybackStatus::Paused),
            FeedbackKind::Buffering if self.desired_playing => Some(PlaybackStatus::Buffering),
            FeedbackKind::Ended => {
                self.buffering_since = None;
                self.state.last_end_reason =
                    Some(nons_music_adapter_sdk::playback_report::PlaybackEndReason::Natural);
                self.state.last_end_revision = self.state.revision;
                self.state.last_error_code = None;
                if self.desired_playing {
                    if let Some(index) = self.state.following(false) {
                        return self.load(index, true).await;
                    }
                }
                self.desired_playing = false;
                self.state.status = PlaybackStatus::Stopped;
                self.state.position_ms = self.state.duration_ms;
                self.audio_engine.stop()?;
                self.publish();
                return Ok(());
            }
            FeedbackKind::Error => {
                self.buffering_since = None;
                if self.current_from_cache {
                    self.current_from_cache = false;
                    if let Some(track) = self.state.current().cloned() {
                        let quality = self
                            .current_cache_quality
                            .take()
                            .unwrap_or_else(|| "default".into());
                        let cache = self.song_cache.clone();
                        let _ = tokio::task::spawn_blocking(move || cache.remove(&track, &quality))
                            .await
                            .inspect_err(|error| {
                                log::warn!(
                                    target: "nons::playback",
                                    "operation=playback_song_cache stage=invalidate_failed reason={error}"
                                );
                            });
                    }
                }
                let error = feedback
                    .error
                    .filter(|e| e.len() <= 256)
                    .unwrap_or_else(|| "无法解码或播放此音频".into());
                let current_key = self.state.current().map(|track| track.key.clone());
                let retried = self
                    .resource_retry
                    .as_ref()
                    .map(|(key, attempts)| (key.as_str(), *attempts));
                if resource_retry_allowed(
                    feedback.retryable,
                    self.state.playback_mode,
                    current_key.as_deref(),
                    retried,
                ) {
                    if let (Some(index), Some(track)) =
                        (self.state.index, self.state.current().cloned())
                    {
                        let position = self.state.position_ms;
                        let playing = self.desired_playing;
                        let attempt = retried
                            .filter(|(key, _)| *key == track.key.as_str())
                            .map_or(1, |(_, attempts)| attempts.saturating_add(1));
                        log::warn!(
                            target: "nons::playback",
                            "operation=playback_retry stage=start attempt={attempt} key={} position_ms={position} reason={}",
                            crate::infrastructure::diagnostics::field(&track.key),
                            crate::infrastructure::diagnostics::field(&error),
                        );
                        self.resource_retry = Some((track.key, attempt));
                        return self.load_at_internal(index, playing, position, true).await;
                    }
                }
                if feedback.retryable
                    && self
                        .state
                        .playback_mode
                        .is_some_and(|mode| mode != PlaybackMode::Local)
                    && current_key.as_deref().is_some_and(|key| {
                        retried.is_some_and(|(retried_key, attempts)| {
                            retried_key == key && attempts >= MAX_RESOURCE_RETRIES
                        })
                    })
                {
                    log::warn!(
                        target: "nons::playback",
                        "operation=playback_retry stage=exhausted key={} position_ms={} reason={}",
                        current_key
                            .as_deref()
                            .map_or("-".into(), crate::infrastructure::diagnostics::field),
                        self.state.position_ms,
                        crate::infrastructure::diagnostics::field(&error),
                    );
                }
                let local = match self.state.current().cloned() {
                    Some(track)
                        if self.state.playback_mode == Some(PlaybackMode::Local)
                            && matches!(&track.source, TrackSource::Online { .. })
                            && self.local_playback(&track).await.is_some() =>
                    {
                        Some(track)
                    }
                    _ => None,
                };
                if let (Some(track), Some(index)) = (local, self.state.index) {
                    log::info!(
                        target: "nons::playback",
                        "operation=playback_local_fallback stage=stream key={} position_ms={} reason={}",
                        crate::infrastructure::diagnostics::field(&track.key),
                        self.state.position_ms,
                        crate::infrastructure::diagnostics::field(&error),
                    );
                    self.stream_overrides.insert(track.key.clone());
                    return self
                        .load_at(index, self.desired_playing, self.state.position_ms)
                        .await;
                }
                self.audio_engine.stop()?;
                self.skip_failed(error).await?;
                return Ok(());
            }
            FeedbackKind::DeviceError => {
                return self.stop_with_output_error(
                    feedback
                        .error
                        .unwrap_or_else(|| "音频输出设备不可用".into()),
                );
            }
            _ => None,
        };
        if let Some(status) = status {
            if status == PlaybackStatus::Buffering {
                self.buffering_since.get_or_insert_with(Instant::now);
            } else {
                self.buffering_since = None;
            }
            if self.state.status != status {
                self.state.status = status;
                if status == PlaybackStatus::Playing {
                    self.record_playback_history();
                }
                self.publish();
            }
        }
        Ok(())
    }

    pub(super) fn record_playback_history(&mut self) {
        if self.recorded_instance_id.as_deref() == Some(self.play_instance_id.as_str()) {
            return;
        }
        if let Some(track) = self.state.current().cloned() {
            self.history.record(self.play_instance_id.clone(), track);
            self.recorded_instance_id = Some(self.play_instance_id.clone());
        }
    }

    pub(super) fn accumulate_listening(&mut self) {
        let now = Instant::now();
        let elapsed = now.saturating_duration_since(self.listen_last);
        self.listen_last = now;
        if self.desired_playing && self.state.status == PlaybackStatus::Playing {
            self.listen_pending_ms += elapsed.min(Duration::from_secs(1)).as_millis() as u64;
            if self.listen_pending_ms >= 10_000 {
                self.flush_listening();
            }
        } else if self.listen_pending_ms >= 1_000 {
            self.flush_listening();
        }
    }

    pub(super) fn flush_listening(&mut self) {
        let seconds = (self.listen_pending_ms / 1000) as i64;
        if seconds == 0 {
            return;
        }
        self.history.record_listening(seconds);
        self.listen_pending_ms -= seconds as u64 * 1000;
    }

    pub(super) async fn recover_stalled_buffering(&mut self) {
        if !self.desired_playing
            || self.state.status != PlaybackStatus::Buffering
            || self.current_job.is_some()
        {
            return;
        }
        let Some(since) = self.buffering_since else {
            return;
        };
        let timeout = if self.state.position_ms == 0 {
            INITIAL_BUFFERING_RETRY_TIMEOUT
        } else {
            BUFFERING_RETRY_TIMEOUT
        };
        if since.elapsed() < timeout {
            return;
        }
        self.buffering_since = None;
        let Some(track) = self.state.current().cloned() else {
            return;
        };
        let attempts = self
            .resource_retry
            .as_ref()
            .filter(|(key, _)| key == &track.key)
            .map_or(0, |(_, attempts)| *attempts);
        if attempts >= MAX_RESOURCE_RETRIES {
            log::warn!(
                target: "nons::playback",
                "operation=playback_buffering_recover stage=exhausted key={} position_ms={}",
                crate::infrastructure::diagnostics::field(&track.key),
                self.state.position_ms
            );
            if let Err(error) = self.skip_failed("播放缓冲超时".into()).await {
                self.state.error = Some(error);
                self.publish();
            }
            return;
        }
        let Some(index) = self.state.index else {
            return;
        };
        let attempt = attempts.saturating_add(1);
        self.resource_retry = Some((track.key.clone(), attempt));
        log::warn!(
            target: "nons::playback",
            "operation=playback_buffering_recover stage=retry attempt={attempt} key={} position_ms={}",
            crate::infrastructure::diagnostics::field(&track.key),
            self.state.position_ms
        );
        if let Err(error) = self
            .load_at_internal(index, self.desired_playing, self.state.position_ms, true)
            .await
        {
            self.state.error = Some(error);
            self.publish();
        }
    }

    pub(super) async fn tick(&mut self) {
        self.accumulate_listening();
        self.recover_stalled_buffering().await;
        self.schedule_next_cache().await;
        if self.desired_playing
            && self.state.status == PlaybackStatus::Playing
            && !self.collection_request.is_pending()
            && self.state.duration_ms > 0
            && self
                .state
                .duration_ms
                .saturating_sub(self.state.position_ms)
                <= 30_000
            && self.next_job.is_none()
            && self.next_attempts < 3
            && self
                .next_attempt
                .is_none_or(|t| t.elapsed() > Duration::from_secs(5))
            && self.audio_engine.ready_to_prepare()
            && self.prepared.lock().map(|p| p.is_none()).unwrap_or(false)
        {
            if let Some(index) = self.state.following(false) {
                self.next_attempt = Some(Instant::now());
                self.next_attempts += 1;
                self.resolve(index, self.state.queue[index].clone(), true)
                    .await;
            }
        }
        self.update_media();
        if let Ok(mut shared) = self.shared.write() {
            let progress = shared.tick(&self.state);
            let _ = self.progress_watch.send(progress.clone());
            let _ = self.events.send(PlayerEvent::Progress(progress.clone()));
            let _ = self.app.emit("player-progress", progress);
        }
    }
}
