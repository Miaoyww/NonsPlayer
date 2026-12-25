use super::*;

impl Actor {
    pub(super) fn adopt_prepared(
        &mut self,
        next: Prepared,
        position_ms: u64,
        duration_ms: u64,
        handoff: bool,
    ) -> AppResult<()> {
        self.state.index = Some(next.index);
        self.state.revision += 1;
        self.state.position_ms = crate::audio::track_position(self.state.current(), position_ms);
        let duration = if duration_ms > 0 {
            duration_ms
        } else {
            next.resolved.track.duration_ms
        };
        self.state.duration_ms = crate::audio::track_duration(self.state.current(), duration);
        self.state.playback_mode = Some(
            if matches!(next.resolved.track.source, TrackSource::Local { .. }) {
                PlaybackMode::Local
            } else {
                PlaybackMode::Stream
            },
        );
        let current_from_cache = matches!(&next.resolved.track.source, TrackSource::Online { .. })
            && next.resolved.uri.starts_with("file:");
        let current_cache_quality = current_from_cache
            .then(|| next.resolved.quality.clone())
            .flatten();
        self.state.actual_quality = next.resolved.quality;
        self.state.playback_source = next.source;
        self.refresh_local_playback();
        self.state.status = if self.desired_playing {
            PlaybackStatus::Playing
        } else {
            PlaybackStatus::Paused
        };
        self.state.error = None;
        self.resource_retry = None;
        self.current_from_cache = current_from_cache;
        self.current_cache_quality = current_cache_quality;
        self.play_instance_id = uuid::Uuid::new_v4().to_string();
        self.recorded_instance_id = None;
        if handoff {
            self.audio_engine
                .promote_at_end(&self.app, self.state.position_ms)?;
        } else {
            self.audio_engine
                .promote(&self.app, self.state.position_ms)?;
        }
        if self.desired_playing {
            self.record_playback_history();
        }
        self.next_attempt = None;
        self.next_attempts = 0;
        self.next_cache_job = None;
        self.next_cache_key = None;
        self.publish();
        Ok(())
    }

    pub(super) fn load(&mut self, index: usize, playing: bool) -> AppResult<()> {
        self.load_at(index, playing, 0)
    }

    pub(super) fn load_at(&mut self, index: usize, playing: bool, position: u64) -> AppResult<()> {
        self.load_at_internal(index, playing, position, false)
    }

    pub(super) fn load_at_internal(
        &mut self,
        index: usize,
        playing: bool,
        position: u64,
        retrying: bool,
    ) -> AppResult<()> {
        if !retrying {
            self.resource_retry = None;
        }
        let track = self
            .state
            .queue
            .get(index)
            .cloned()
            .ok_or("歌曲不在播放队列中")?;
        self.cancel_jobs();

        self.audio_engine.stop(&self.app)?;

        self.state.revision += 1;
        if !retrying {
            self.play_instance_id = uuid::Uuid::new_v4().to_string();
            self.recorded_instance_id = None;
        }
        self.state.index = Some(index);
        self.state.position_ms = if track.duration_ms > 0 {
            position.min(track.duration_ms)
        } else {
            position
        };
        self.state.duration_ms = track.duration_ms;
        self.state.actual_quality = None;
        self.state.playback_source = None;
        self.state.playback_mode = None;
        self.refresh_local_playback();
        self.state.error = None;
        self.state.status = PlaybackStatus::Loading;
        self.desired_playing = playing;
        self.current_from_cache = false;
        self.current_cache_quality = None;
        self.buffering_since = None;
        self.resolve(index, track, false);
        self.publish();
        Ok(())
    }

    pub(super) fn resolve(&mut self, index: usize, track: Track, next: bool) {
        let generation = self.generation.load(Ordering::Acquire);
        let music = self.music.clone();
        let song_cache = self.song_cache.clone();
        let selection = self.selections.get(&track.key).cloned();
        let local = if prefers_local(
            &track,
            selection.as_ref(),
            self.stream_overrides.contains(&track.key),
        ) {
            self.download_mapping(&track)
        } else {
            None
        };
        let local_track = local
            .as_ref()
            .filter(|local| std::path::Path::new(&local.path).is_file())
            .map(|local| Self::local_track(&track, &local.path));
        let local_error = local
            .as_ref()
            .filter(|local| !std::path::Path::new(&local.path).is_file())
            .map(|_| "本地文件不存在或无法访问".to_owned());
        let retry = if next {
            0
        } else {
            self.resource_retry
                .as_ref()
                .map_or(0, |(_, attempt)| *attempt)
        };
        let attempt = if next { self.next_attempts } else { retry + 1 };
        let sender = self.sender.clone();
        let quality = self
            .store
            .setting("quality")
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("playback.resolve.quality_setting", error);
            })
            .ok()
            .flatten()
            .unwrap_or_else(|| "exhigh".into());
        let downgrade = self
            .store
            .setting("allowDowngrade")
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn(
                    "playback.resolve.downgrade_setting",
                    error,
                );
            })
            .ok()
            .flatten()
            .as_deref()
            != Some("false");
        let task = tauri::async_runtime::spawn(async move {
            if retry > 1 {
                tokio::time::sleep(Duration::from_millis(150 * u64::from(retry - 1))).await;
            }
            let started = Instant::now();
            let source_id = crate::infrastructure::diagnostics::field(track.source_id());
            let track_id = match &track.source {
                TrackSource::Online { track } => {
                    crate::infrastructure::diagnostics::field(track.reference.id.as_str())
                }
                TrackSource::Local { .. } => "local".into(),
            };
            let provider = crate::infrastructure::diagnostics::field(
                selection
                    .as_ref()
                    .and_then(|s| s.provider.as_deref())
                    .unwrap_or("automatic"),
            );
            log::info!(target: "nons::playback", "operation=playback_resolve stage=start generation={generation} index={index} next={next} attempt={attempt} source={source_id} provider={provider} track_id={track_id} quality={} allow_downgrade={downgrade}", crate::infrastructure::diagnostics::field(&quality));
            let key = track.key.clone();
            let progress_sender = sender.clone();
            let progress_key = key.clone();
            let notify = move |source| {
                if !next {
                    let _ = (progress_sender.try_send(Command::SourceAttempt {
                        generation,
                        index,
                        key: progress_key.clone(),
                        source,
                    }))
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn("progress_sender.try_send", error);
                    });
                }
            };
            let resolve = async {
                if let Some(local_track) = local_track {
                    match crate::playback_resource::resolve(local_track).await {
                        Ok(resolved) => Ok((resolved, None, None)),
                        Err(error) => {
                            log::warn!(target: "nons::playback", "operation=playback_resolve stage=local_failed generation={generation} index={index} next={next} source={source_id} track_id={track_id} reason={error}");
                            music
                                .resolve_selected_notifying(
                                    track, &quality, downgrade, generation, selection, &notify,
                                )
                                .await
                        }
                    }
                } else {
                    if let Some(error) = local_error {
                        log::warn!(target: "nons::playback", "operation=playback_resolve stage=local_unavailable generation={generation} index={index} next={next} source={source_id} track_id={track_id} reason={error}");
                    }
                    match song_cache.lookup(&track, &quality) {
                        Ok(Some(path)) => {
                            let uri = url::Url::from_file_path(&path)
                                .map_err(|_| "歌曲缓存路径无效".to_string())?;
                            Ok((
                                ResolvedTrack {
                                    decoded_audio: None,
                                    track,
                                    uri: uri.into(),
                                    quality: Some(quality.clone()),
                                },
                                None,
                                None,
                            ))
                        }
                        Ok(None) => {
                            music
                                .resolve_selected_notifying(
                                    track, &quality, downgrade, generation, selection, &notify,
                                )
                                .await
                        }
                        Err(error) => {
                            log::warn!(target: "nons::playback", "operation=playback_resolve stage=cache_lookup generation={generation} index={index} next={next} track_id={track_id} reason={error}");
                            music
                                .resolve_selected_notifying(
                                    track, &quality, downgrade, generation, selection, &notify,
                                )
                                .await
                        }
                    }
                }
            };
            let result = tokio::time::timeout(PLAYBACK_RESOLVE_TIMEOUT, resolve)
                .await
                .unwrap_or_else(|_| {
                    log::warn!(
                        target: "nons::playback",
                        "operation=playback_resolve stage=timeout generation={generation} index={index} next={next} attempt={attempt}"
                    );
                    Err("播放解析超时".into())
                });
            match &result {
                Ok(_) => {
                    log::info!(target: "nons::playback", "operation=playback_resolve stage=complete generation={generation} index={index} next={next} attempt={attempt} elapsed_ms={} source={source_id} provider={provider} track_id={track_id} code=ok", started.elapsed().as_millis())
                }
                Err(error) => {
                    log::warn!(target: "nons::playback", "operation=playback_resolve stage=failed generation={generation} index={index} next={next} attempt={attempt} elapsed_ms={} source={source_id} provider={provider} track_id={track_id} reason={error}", started.elapsed().as_millis())
                }
            }
            // Bounded channel delivery is performed off the audio thread.
            let _ = tauri::async_runtime::spawn_blocking(move || {
                let _ = (sender.send(Command::Resolved {
                    generation,
                    index,
                    key,
                    quality,
                    result: Box::new(result),
                    next,
                }))
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("sender.send", error);
                });
            })
            .await
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("playback.resolve.deliver.join", error);
            });
        });
        if next {
            self.next_job = Some(task);
        } else {
            self.current_job = Some(task);
        }
    }
}
