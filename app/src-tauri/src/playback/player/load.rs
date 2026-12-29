use super::*;

impl Actor {
    pub(super) async fn adopt_prepared(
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
        let is_preview = next.resource.as_ref().is_some_and(|r| r.is_preview());
        self.state.actual_quality = next.resolved.quality;
        self.state.playback_source = next.source;
        self.state.current_from_cache = current_from_cache;
        self.state.is_preview = is_preview;
        self.refresh_local_playback().await;
        self.state.status = if self.desired_playing {
            PlaybackStatus::Playing
        } else {
            PlaybackStatus::Paused
        };
        self.state.error = None;
        self.resource_retry = None;
        self.current_from_cache = current_from_cache;
        self.current_cache_quality = current_cache_quality;
        self.current_provider_loudness = self.next_provider_loudness.take();
        self.play_instance_id = uuid::Uuid::new_v4().to_string();
        self.recorded_instance_id = None;
        if handoff {
            self.audio_engine.promote_at_end()?;
        } else {
            self.audio_engine.promote()?;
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

    pub(super) async fn load(&mut self, index: usize, playing: bool) -> AppResult<()> {
        self.load_at(index, playing, 0).await
    }

    pub(super) async fn load_at(
        &mut self,
        index: usize,
        playing: bool,
        position: u64,
    ) -> AppResult<()> {
        self.load_at_internal(index, playing, position, false).await
    }

    pub(super) async fn load_at_internal(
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
        self.audio_engine.stop()?;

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
        self.refresh_local_playback().await;
        self.state.error = None;
        self.state.status = PlaybackStatus::Loading;
        self.desired_playing = playing;
        self.current_from_cache = false;
        self.current_cache_quality = None;
        self.current_provider_loudness = None;
        self.next_provider_loudness = None;
        self.state.current_from_cache = false;
        self.state.is_preview = false;
        self.buffering_since = None;
        self.resolve(index, track, false).await;
        self.publish();
        Ok(())
    }

    pub(super) async fn resolve(&mut self, index: usize, track: Track, next: bool) {
        let generation = self.generation.load(Ordering::Acquire);
        let music = self.music.clone();
        let song_cache = self.song_cache.clone();
        let selection = self.selections.get(&track.key).cloned();
        let local = if prefers_local(
            &track,
            selection.as_ref(),
            self.stream_overrides.contains(&track.key),
        ) {
            self.download_mapping(&track).await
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
        let exclusive_probe = self.audio_engine.is_exclusive_enabled();
        let probe_http_context = exclusive_probe.then(|| self.audio_engine.http_context());
        let sender = self.sender.clone();
        let cancel = self.job_cancel.child_token();
        let (quality, downgrade) = store_blocking(self.store.clone(), |store| {
            let quality = store
                .setting("quality")
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "playback.resolve.quality_setting",
                        error,
                    );
                })
                .ok()
                .flatten()
                .unwrap_or_else(|| "exhigh".into());
            let downgrade = store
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
            Ok((quality, downgrade))
        })
        .await
        .unwrap_or_else(|_| ("exhigh".into(), true));

        let task = tauri::async_runtime::spawn(async move {
            if retry > 1 {
                tokio::time::sleep(Duration::from_millis(150 * u64::from(retry - 1))).await;
            }
            if cancel.is_cancelled() {
                return;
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
            log::info!(
                target: "nons::playback",
                "operation=playback_resolve stage=start generation={generation} index={index} next={next} attempt={attempt} source={source_id} provider={provider} track_id={track_id} quality={} allow_downgrade={downgrade}",
                crate::infrastructure::diagnostics::field(&quality)
            );
            let key = track.key.clone();
            let progress_sender = sender.clone();
            let progress_key = key.clone();
            let notify = move |source| {
                if !next {
                    let _ = progress_sender
                        .try_send(Command::SourceAttempt {
                            generation,
                            index,
                            key: progress_key.clone(),
                            source,
                        })
                        .inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "progress_sender.try_send",
                                error,
                            );
                        });
                }
            };
            let resolve = async {
                if let Some(local_track) = local_track {
                    match crate::playback_resource::resolve(local_track).await {
                        Ok(resolved) => Ok((resolved, None, None)),
                        Err(error) => {
                            log::warn!(
                                target: "nons::playback",
                                "operation=playback_resolve stage=local_failed generation={generation} index={index} next={next} source={source_id} track_id={track_id} reason={error}"
                            );
                            music
                                .resolve_selected_notifying(
                                    track, &quality, downgrade, generation, selection, &notify,
                                )
                                .await
                        }
                    }
                } else {
                    if let Some(error) = local_error {
                        log::warn!(
                            target: "nons::playback",
                            "operation=playback_resolve stage=local_unavailable generation={generation} index={index} next={next} source={source_id} track_id={track_id} reason={error}"
                        );
                    }
                    match song_cache
                        .lookup_async(track.clone(), quality.clone())
                        .await
                    {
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
                            log::warn!(
                                target: "nons::playback",
                                "operation=playback_resolve stage=cache_lookup generation={generation} index={index} next={next} track_id={track_id} reason={error}"
                            );
                            music
                                .resolve_selected_notifying(
                                    track, &quality, downgrade, generation, selection, &notify,
                                )
                                .await
                        }
                    }
                }
            };
            let result = tokio::select! {
                biased;
                _ = cancel.cancelled() => return,
                res = tokio::time::timeout(PLAYBACK_RESOLVE_TIMEOUT, resolve) => {
                    res.unwrap_or_else(|_| {
                        log::warn!(
                            target: "nons::playback",
                            "operation=playback_resolve stage=timeout generation={generation} index={index} next={next} attempt={attempt}"
                        );
                        Err("播放解析超时".into())
                    })
                }
            };
            let mut pending_decoder = None;
            let result = match result {
                Ok((resolved, resource, source)) => {
                    if let Some(http_context) = probe_http_context {
                        let probe_resolved = resolved.clone();
                        let probe_resource = resource.clone();
                        // Keep the decoder's own token independent from `job_cancel` once probing
                        // completes so unrelated queue edits (e.g. removing another track) never
                        // cancel an already-activated playback stream.
                        let decoder_cancel = CancellationToken::new();
                        let bridge_decoder_cancel = decoder_cancel.clone();
                        let probe_done = CancellationToken::new();
                        let probe_done_guard = probe_done.clone();
                        let job_cancel = cancel.child_token();
                        tauri::async_runtime::spawn(async move {
                            tokio::select! {
                                biased;
                                _ = probe_done_guard.cancelled() => {}
                                _ = job_cancel.cancelled() => {
                                    bridge_decoder_cancel.cancel();
                                }
                            }
                        });
                        let join = tokio::task::spawn_blocking(move || {
                            crate::playback::native_audio::PendingDecoder::open(
                                probe_resolved,
                                probe_resource,
                                generation,
                                http_context,
                                decoder_cancel,
                            )
                        });
                        let probed = tokio::select! {
                            biased;
                            _ = cancel.cancelled() => {
                                probe_done.cancel();
                                return;
                            }
                            res = join => {
                                probe_done.cancel();
                                res.map_err(|e| format!("音频格式探测任务失败：{e}")).and_then(|r| r)
                            }
                        };
                        match probed {
                            Ok(pending) => {
                                pending_decoder = Some(pending);
                                Ok((resolved, resource, source))
                            }
                            Err(error) => Err(error),
                        }
                    } else {
                        Ok((resolved, resource, source))
                    }
                }
                Err(error) => Err(error),
            };
            match &result {
                Ok(_) => {
                    log::info!(
                        target: "nons::playback",
                        "operation=playback_resolve stage=complete generation={generation} index={index} next={next} attempt={attempt} elapsed_ms={} source={source_id} provider={provider} track_id={track_id} code=ok",
                        started.elapsed().as_millis()
                    )
                }
                Err(error) => {
                    log::warn!(
                        target: "nons::playback",
                        "operation=playback_resolve stage=failed generation={generation} index={index} next={next} attempt={attempt} elapsed_ms={} source={source_id} provider={provider} track_id={track_id} reason={error}",
                        started.elapsed().as_millis()
                    )
                }
            }
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {}
                res = sender.send(Command::Resolved {
                    generation,
                    index,
                    key,
                    quality,
                    result: Box::new(result),
                    pending: pending_decoder,
                    next,
                }) => {
                    if let Err(error) = res {
                        crate::infrastructure::diagnostics::warn("sender.send", error);
                    }
                }
            }
        });
        if next {
            self.next_job = Some(task);
        } else {
            self.current_job = Some(task);
        }
    }
}
