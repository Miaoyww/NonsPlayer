use super::*;

impl Actor {
    pub(super) fn command(&mut self, command: Command) -> AppResult<()> {
        if let Command::Retry { revision, key } = &command {
            if retry_position(&self.state, *revision, key).is_none() {
                return Ok(());
            }
        }
        if !matches!(
            &command,
            Command::Resolved { .. }
                | Command::SourceAttempt { .. }
                | Command::CollectionReady { .. }
        ) {
            self.failed_keys.clear();
        }

        #[cfg(target_os = "android")]
        let command = match command {
            Command::Media { command, reply } => {
                let result = self.command(*command);
                let _ = (reply.send(result.clone().map(|_| {
                    crate::platform::android::playback::Snapshot::from_player(&self.state)
                })))
                .inspect_err(|_| {
                    crate::infrastructure::diagnostics::warn(
                        "media.reply.send",
                        "媒体会话响应接收端已关闭",
                    );
                });
                return result;
            }
            command => command,
        };
        if let Command::External { command, reply } = command {
            let result = self.command(*command);
            let validation_error = matches!(
                &result,
                Err(error)
                    if error.contains("播放队列已变化")
                        || error.contains("歌曲不在播放队列")
            );
            if let Err(error) = &result {
                crate::infrastructure::diagnostics::warn("playback.external.command", error);
            }
            let _ = (reply.send(result.clone())).inspect_err(|_| {
                crate::infrastructure::diagnostics::warn(
                    "playback.external.reply",
                    "reply receiver dropped",
                );
            });
            return if validation_error { Ok(()) } else { result };
        }
        if matches!(&command, Command::Toggle) {
            return self.command(if self.desired_playing {
                Command::Pause
            } else {
                Command::Resume
            });
        }
        match &command {
            Command::Queue(queue, index)
                if queue.is_empty() || queue.len() > 10000 || *index >= queue.len() =>
            {
                return Err("播放队列无效，最多支持 10000 首歌曲".into());
            }
            Command::Jump(index) if *index >= self.state.queue.len() => {
                return Err("歌曲不在播放队列中".into());
            }
            Command::JumpTrack { queue_revision, .. }
            | Command::SetShuffle { queue_revision, .. }
            | Command::SetRepeat { queue_revision, .. } => {
                let current = self
                    .shared
                    .read()
                    .map_err(|_| "播放队列版本不可用")?
                    .queue_revision();
                if *queue_revision != current {
                    return Err("播放队列已变化，请重新同步".into());
                }
            }
            Command::Next if self.state.following(true).is_none() => return Ok(()),
            _ => {}
        }
        if matches!(
            &command,
            Command::PlayNext(_)
                | Command::PlayNextNow(_)
                | Command::Remove(_, _)
                | Command::Repeat
                | Command::Shuffle
                | Command::SetShuffle { .. }
                | Command::SetShuffleNow(_)
                | Command::SetRepeat { .. }
                | Command::SetRepeatNow(_)
                | Command::Seek(_)
                | Command::AppendFm { .. }
                | Command::SelectSource { .. }
                | Command::SetPlaybackMode { .. }
        ) {
            if let Some(job) = self.next_job.take() {
                job.abort();
            }
            self.prepared.lock().map_err(|_| "预加载状态不可用")?.take();
            self.audio_engine.cancel_preload(&self.app)?;
            self.next_attempt = None;
            self.next_attempts = 0;
        }
        self.command_now(command)
    }

    pub(super) fn command_now(&mut self, command: Command) -> AppResult<()> {
        debug_assert!(!matches!(&command, Command::External { .. }));
        if matches!(
            &command,
            Command::PlayNext(_)
                | Command::PlayNextNow(_)
                | Command::Remove(_, _)
                | Command::Pause
                | Command::Next
                | Command::Previous
        ) {
            self.cancel_collection();
        }
        let play_now = matches!(&command, Command::PlayNextNow(_));
        match command {
            Command::External { .. } => unreachable!("external commands are unwrapped first"),
            Command::Theme(theme) => {
                if let Some(thumbar) = &mut self.thumbar {
                    thumbar.set_theme(theme)?;
                }
            }
            Command::Retry { revision, key } => {
                if let Some((index, position)) = retry_position(&self.state, revision, &key) {
                    let play_instance_id = self.play_instance_id.clone();
                    let recorded_instance_id = self.recorded_instance_id.clone();
                    self.load_at(index, true, position)?;
                    self.play_instance_id = play_instance_id;
                    self.recorded_instance_id = recorded_instance_id;
                }
            }
            #[cfg(target_os = "android")]
            Command::Media { .. } => unreachable!("Media commands are unwrapped before dispatch"),
            Command::Collection {
                entity,
                track,
                cached,
                scope,
                fallback_cover,
                reply,
            } => {
                if self
                    .music
                    .adapters
                    .cache_identity(&entity.source)
                    .map_err(|e| e.to_string())?
                    != scope
                {
                    let _ = reply.send(Ok(false));
                    return Ok(());
                }
                let known = track.as_ref().map(|track| track.key.clone());
                let (mut initial, ready, cached_more) = cached
                    .map(|cached| (cached.tracks, cached.ready, cached.more))
                    .unwrap_or_default();
                if known
                    .as_ref()
                    .is_some_and(|key| !initial.iter().any(|track| &track.key == key))
                {
                    initial.clear();
                }
                let random_start = track.is_none() && self.state.shuffle;
                let cached_ready = ready && !initial.is_empty();
                if initial.is_empty() {
                    if let Some(track) = track {
                        initial.push(*track);
                    }
                }
                let index = known
                    .as_ref()
                    .and_then(|key| initial.iter().position(|track| &track.key == key))
                    .unwrap_or_else(|| collection_start_index(initial.len(), random_start));
                let key = initial.get(index).map(|track| track.key.clone());
                let prefix = initial
                    .iter()
                    .map(|track| track.key.clone())
                    .collect::<Vec<_>>();
                if !initial.is_empty() {
                    self.command_now(Command::Queue(initial, index))?;
                    if cached_ready {
                        let _ = reply.send(Ok(cached_more));
                        return Ok(());
                    }
                } else {
                    self.command_now(Command::Clear)?;
                    self.state.status = PlaybackStatus::Loading;
                    self.desired_playing = true;
                    self.publish();
                }
                let first = key.is_none();
                let serial = self.collection_request.begin(key);
                let music = self.music.clone();
                let store = self.store.clone();
                let sender = self.sender.clone();
                self.collection_job = Some(tauri::async_runtime::spawn(async move {
                    let result = async {
                        let mut page = if first {
                            music.collection_first(&entity).await?
                        } else {
                            music.collection_queue(&entity).await?
                        };
                        for track in &mut page.tracks {
                            if track.cover.is_empty() {
                                track.cover = fallback_cover.clone().into();
                            }
                        }
                        // Metadata persistence must not block the audio actor.
                        let tracks = page.tracks.clone();
                        if entity.kind != crate::music::identity::EntityKind::Playlist
                            || music.collections.is_none()
                        {
                            tauri::async_runtime::spawn_blocking(move || {
                                store.save_tracks(&tracks)
                            })
                            .await
                            .map_err(|error| error.to_string())??;
                        }
                        Ok((page.tracks, page.more))
                    }
                    .await;
                    let _ = tauri::async_runtime::spawn_blocking(move || {
                        let _ = (sender.send(Command::CollectionReady {
                            serial,
                            scope,
                            prefix,
                            entity,
                            fallback_cover,
                            result,
                            reply,
                        }))
                        .inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn("sender.send", error);
                        });
                    })
                    .await
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn("collection.deliver.join", error);
                    });
                }));
            }
            Command::CollectionReady {
                serial,
                scope,
                prefix,
                entity,
                fallback_cover,
                result,
                reply,
            } => {
                let Some(key) = self.collection_request.take(serial) else {
                    let _ = (reply.send(Ok(false))).inspect_err(|_| {
                        crate::infrastructure::diagnostics::warn(
                            "collection.reply",
                            "reply receiver dropped",
                        );
                    });
                    return Ok(());
                };
                self.collection_job = None;
                if self
                    .music
                    .adapters
                    .cache_identity(&entity.source)
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "playback.collection.context",
                            error,
                        );
                    })
                    .ok()
                    .as_ref()
                    != Some(&scope)
                {
                    if self.state.current().is_none() {
                        self.desired_playing = false;
                        self.state.status = PlaybackStatus::Stopped;
                        self.publish();
                    }
                    let _ = (reply.send(Ok(false))).inspect_err(|_| {
                        crate::infrastructure::diagnostics::warn(
                            "collection.reply",
                            "reply receiver dropped",
                        );
                    });
                    return Ok(());
                }
                if key.is_none() {
                    if let Ok((tracks, true)) = &result {
                        if let Some(track) =
                            tracks.get(collection_start_index(tracks.len(), self.state.shuffle))
                        {
                            // Start the opening song now; a new actor-owned request hydrates
                            // the full collection without restarting this song.
                            return self.command_now(Command::Collection {
                                entity,
                                track: Some(Box::new(track.clone())),
                                cached: None,
                                scope: scope.clone(),
                                fallback_cover,
                                reply,
                            });
                        }
                    }
                }
                let result = result.and_then(|(tracks, more)| {
                    if tracks.is_empty() {
                        return Err("这个收藏还没有可播放的歌曲".into());
                    }
                    if let Some(key) = key {
                        if entity.kind == crate::music::identity::EntityKind::Playlist
                            && self.music.collections.is_some()
                        {
                            super::super::collection::hydrate_prefix(
                                &mut self.state,
                                &key,
                                &prefix,
                                tracks,
                            )?;
                        } else {
                            super::super::collection::hydrate(&mut self.state, &key, tracks)?;
                        }
                        self.publish();
                    } else {
                        let index = collection_start_index(tracks.len(), self.state.shuffle);
                        self.command_now(Command::Queue(tracks, index))?;
                    }
                    Ok(more)
                });
                if let Err(error) = &result {
                    crate::infrastructure::diagnostics::warn("collection.prepare", error);
                    // A known song remains playable even if its collection cannot be expanded.
                    self.state.error = Some(format!("歌单准备失败：{error}"));
                    if self.state.current().is_none() {
                        self.state.status = PlaybackStatus::Error;
                        self.desired_playing = false;
                    }
                    self.publish();
                }
                let _ = (reply.send(result)).inspect_err(|_| {
                    crate::infrastructure::diagnostics::warn(
                        "collection.reply",
                        "reply receiver dropped",
                    );
                });
            }
            Command::Queue(queue, index) => {
                if queue.is_empty() || queue.len() > 10000 || index >= queue.len() {
                    return Err("播放队列无效，最多支持 10000 首歌曲".into());
                }
                self.state.private_fm_session = None;
                self.selections.clear();
                self.stream_overrides.clear();
                self.state.queue = queue.into();
                self.state.index = Some(index);
                self.state.deduplicate_queue();
                let index = self.state.index.unwrap_or(0);
                self.state.reset_shuffle_order(Some(index));
                self.load(index, true)?;
            }
            Command::RefreshTrack(track) => {
                let queue = Arc::make_mut(&mut self.state.queue);
                let mut changed = false;
                for item in queue {
                    if item.key == track.key {
                        *item = track.clone();
                        changed = true;
                    }
                }
                if changed {
                    self.publish();
                }
            }
            Command::FmQueue(queue) => {
                self.command_now(Command::Queue(queue, 0))?;
                self.state.shuffle = false;
                self.state.shuffle_order = Arc::default();
                self.state.repeat_mode = crate::model::RepeatMode::Off;
                self.state.private_fm_session = Some(self.state.revision);
                self.publish();
            }
            Command::AppendFm {
                session,
                queue_len,
                tracks,
            } => {
                let exhausted = self.state.status == PlaybackStatus::Stopped
                    && self.state.duration_ms > 0
                    && self.state.position_ms >= self.state.duration_ms
                    && self.state.index == self.state.queue.len().checked_sub(1);
                // Keep any prepared successor aligned with the trimmed queue.
                let (trim, displaced) = {
                    let mut prepared = self
                        .prepared
                        .lock()
                        .inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "playback.fm.prepared_lock",
                                error,
                            );
                        })
                        .map_err(|_| "预加载状态不可用")?;
                    let Some(trim) = self.state.append_private_fm(session, queue_len, tracks)?
                    else {
                        return Ok(());
                    };
                    let mut displaced = false;
                    if trim > 0 {
                        for slot in [&mut *prepared] {
                            if let Some(next) = slot {
                                if let Some(index) = next.index.checked_sub(trim) {
                                    next.index = index;
                                } else {
                                    *slot = None;
                                    displaced = true;
                                }
                            }
                        }
                    }
                    (trim, displaced)
                };
                if trim > 0 {
                    let retained: std::collections::HashSet<_> = self
                        .state
                        .queue
                        .iter()
                        .map(|track| track.key.as_str())
                        .collect();
                    self.selections
                        .retain(|key, _| retained.contains(key.as_str()));
                    if let Some(job) = self.next_job.take() {
                        job.abort();
                    }
                    self.next_attempt = None;
                    self.next_attempts = 0;
                    if displaced || self.state.status == PlaybackStatus::Loading {
                        self.load(self.state.index.unwrap_or(0), self.desired_playing)?;
                    }
                }
                if exhausted {
                    if let Some(index) = self.state.index {
                        self.load(index + 1, true)?;
                    }
                }
                self.publish();
            }
            Command::PlayNext(tracks) | Command::PlayNextNow(tracks) => {
                if !play_now
                    && tracks.iter().all(|t| {
                        self.state
                            .current()
                            .is_some_and(|current| current.key == t.key)
                    })
                {
                    return Ok(());
                }
                let position = self.state.insert_next(tracks)?;
                if play_now {
                    self.load(position, true)?;
                    return Ok(());
                }
                if let Some(job) = self.next_job.take() {
                    job.abort();
                }
                self.prepared.lock().map_err(|_| "预加载状态不可用")?.take();
                self.next_attempt = None;
                self.next_attempts = 0;
                self.publish();
            }
            Command::Remove(index, key) => {
                let removed_current = self.state.remove_track(index, &key)?;
                self.selections.remove(&key);
                self.stream_overrides.remove(&key);
                let loading = self.state.status == PlaybackStatus::Loading;
                self.cancel_jobs();
                if self.state.queue.is_empty() {
                    self.command(Command::Clear)?;
                } else if let Some(current) = self.state.index {
                    if removed_current || loading {
                        self.load(current, self.desired_playing)?;
                    } else {
                        self.publish();
                    }
                } else {
                    self.publish();
                }
            }
            Command::SelectSource {
                revision,
                selection,
                reply,
            } => {
                let result = (|| {
                    if revision != self.state.revision {
                        return Err("播放歌曲已变化，请重新选择音源".into());
                    }
                    let index = self.state.index.ok_or("没有正在播放的歌曲")?;
                    let current = self.state.current().ok_or("没有正在播放的歌曲")?;
                    if matches!(current.source, crate::model::TrackSource::Local { .. }) {
                        return Err("本地歌曲不切换在线音源".into());
                    }
                    let key = current.key.clone();
                    if selection.streaming {
                        self.stream_overrides.insert(key.clone());
                    } else {
                        self.stream_overrides.remove(&key);
                    }
                    self.selections.insert(key, selection);
                    self.load_at(
                        index,
                        self.desired_playing || self.state.status == PlaybackStatus::Error,
                        self.state.position_ms,
                    )
                })();
                let _ = (reply.send(result.clone())).inspect_err(|_| {
                    crate::infrastructure::diagnostics::warn(
                        "source.reply",
                        "reply receiver dropped",
                    );
                });
                result?;
            }
            Command::SetPlaybackMode {
                revision,
                mode,
                reply,
            } => {
                let result = (|| {
                    if revision != self.state.revision {
                        return Err("播放歌曲已变化，请重新选择播放方式".into());
                    }
                    let index = self.state.index.ok_or("没有正在播放的歌曲")?;
                    let current = self.state.current().ok_or("没有正在播放的歌曲")?;
                    if matches!(current.source, TrackSource::Local { .. }) {
                        return Err("本地音乐无需切换播放方式".into());
                    }
                    let key = current.key.clone();
                    match mode {
                        PlaybackMode::Local => {
                            if self.local_playback(current).is_none() {
                                return Err("当前歌曲没有可用的本地下载".into());
                            }
                            self.stream_overrides.remove(&key);
                            self.selections.remove(&key);
                        }
                        PlaybackMode::Stream => {
                            self.stream_overrides.insert(key);
                        }
                    }
                    self.load_at(
                        index,
                        self.desired_playing || self.state.status == PlaybackStatus::Error,
                        self.state.position_ms,
                    )
                })();
                let _ = reply.send(result.clone()).inspect_err(|_| {
                    crate::infrastructure::diagnostics::warn(
                        "playback.mode.reply",
                        "reply receiver dropped",
                    );
                });
                result?;
            }
            Command::SourceAttempt {
                generation,
                index,
                key,
                source,
            } => {
                if generation == self.generation.load(Ordering::Acquire)
                    && self.state.index == Some(index)
                    && self.state.current().is_some_and(|track| track.key == key)
                {
                    self.state.playback_source = Some(source);
                    self.publish();
                }
            }
            Command::Jump(index) => self.load(index, true)?,
            Command::JumpTrack { key, .. } => {
                let index = self
                    .state
                    .queue
                    .iter()
                    .position(|track| track.key == key)
                    .ok_or("歌曲不在播放队列中")?;
                self.load(index, true)?;
            }
            Command::Repeat | Command::Shuffle => {
                self.prepared.lock().map_err(|_| "预加载状态不可用")?.take();
                if matches!(command, Command::Shuffle) {
                    self.state.toggle_shuffle(self.state.index);
                } else {
                    self.state.cycle_repeat();
                }
                if let Some(job) = self.next_job.take() {
                    job.abort();
                }
                self.next_attempt = None;
                self.next_attempts = 0;
                self.publish();
            }
            Command::SetShuffle { value, .. } | Command::SetShuffleNow(value) => {
                self.prepared.lock().map_err(|_| "预加载状态不可用")?.take();
                set_shuffle(&mut self.state, value);
                if let Some(job) = self.next_job.take() {
                    job.abort();
                }
                self.next_attempt = None;
                self.next_attempts = 0;
                self.publish();
            }
            Command::SetRepeat { mode, .. } | Command::SetRepeatNow(mode) => {
                self.prepared.lock().map_err(|_| "预加载状态不可用")?.take();
                set_repeat(&mut self.state, mode);
                if let Some(job) = self.next_job.take() {
                    job.abort();
                }
                self.next_attempt = None;
                self.next_attempts = 0;
                self.publish();
            }
            Command::Next => {
                if let Some(index) = self.state.following(true) {
                    self.load(index, true)?;
                }
            }
            Command::Previous => {
                if let Some(command) = previous_command(&self.state) {
                    self.command_now(command)?;
                }
            }
            Command::Pause => {
                self.desired_playing = false;

                self.audio_engine
                    .intent(&self.app, false, self.state.volume, None)?;

                self.state.status = PlaybackStatus::Paused;
                self.publish();
            }
            Command::Resume => {
                if self.state.current().is_some() {
                    if matches!(
                        self.state.status,
                        PlaybackStatus::Stopped | PlaybackStatus::Error
                    ) {
                        let position = if self.state.duration_ms > 0
                            && self.state.position_ms >= self.state.duration_ms
                        {
                            0
                        } else {
                            self.state.position_ms
                        };
                        self.load_at(self.state.index.unwrap_or(0), true, position)?;
                    } else {
                        self.desired_playing = true;

                        self.audio_engine
                            .intent(&self.app, true, self.state.volume, None)?;
                        return Ok(());
                    }
                }
            }
            Command::Stop | Command::Clear => {
                let clear = matches!(command, Command::Clear);
                self.cancel_jobs();
                self.desired_playing = false;

                self.audio_engine.stop(&self.app)?;

                if clear {
                    self.selections.clear();
                    self.stream_overrides.clear();
                    self.state.private_fm_session = None;
                    self.state.queue = Arc::default();
                    self.state.shuffle_order = Arc::default();
                    self.state.index = None;
                    self.state.duration_ms = 0;
                    self.state.actual_quality = None;
                    self.state.playback_source = None;
                    self.state.playback_mode = None;
                    self.state.local_playback_available = false;
                    self.state.local_playback_quality = None;
                    self.state.media_error = None;
                    self.state.revision += 1;
                }
                self.state.status = PlaybackStatus::Stopped;
                self.state.position_ms = 0;
                self.state.error = None;
                self.publish();
            }
            Command::Seek(ms) => self.seek(ms)?,
            Command::Volume(value) => {
                if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                    return Err("音量必须介于 0 和 1".into());
                }
                let value = if cfg!(target_os = "android") {
                    1.0
                } else {
                    value
                };

                self.state.volume = value;

                self.audio_engine
                    .intent(&self.app, self.desired_playing, value, None)?;

                self.publish();
            }
            Command::Device(id, reply) => {
                let result = self.select_device(id);
                let _ = reply.send(result.clone());
                result?;
            }
            Command::OutputDevices(reply) => {
                let result = super::super::engine::output_devices();
                if let Err(error) = &result {
                    crate::infrastructure::diagnostics::warn("playback.audio.devices", error);
                }
                let _ = (reply.send(result)).inspect_err(|_| {
                    crate::infrastructure::diagnostics::warn(
                        "playback.audio.devices_reply",
                        "音频设备列表接收端已关闭",
                    );
                });
            }
            Command::DefaultDeviceChanged => self.default_device_changed()?,
            Command::Options(options, reply) => {
                let result = self.apply_options(options);
                let _ = (reply.send(result.clone())).inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("reply.send", error);
                });
                result?;
            }
            Command::Resolved {
                generation,
                index,
                key,
                quality,
                result,
                next,
            } => {
                if generation != self.generation.load(Ordering::Acquire) {
                    return Ok(());
                }
                if next {
                    if self.state.following(false) != Some(index)
                        || self
                            .state
                            .queue
                            .get(index)
                            .is_none_or(|track| track.key != key)
                    {
                        return Ok(());
                    }
                    self.next_job = None;
                    if let Ok((resolved, resource, source)) = *result {
                        if resource
                            .as_ref()
                            .is_some_and(|r| r.check(generation).is_err())
                        {
                            return Ok(());
                        }

                        self.audio_engine.prepare(
                            &self.app,
                            resolved.clone(),
                            resource.clone(),
                            generation,
                        )?;

                        *self
                            .prepared
                            .lock()
                            .inspect_err(|error| {
                                crate::infrastructure::diagnostics::warn(
                                    "playback.preload.publish_lock",
                                    error,
                                );
                            })
                            .map_err(|_| "预加载状态不可用")? = Some(Prepared {
                            generation,
                            index,
                            resolved,
                            resource,
                            source,
                        });
                    }
                } else {
                    self.current_job = None;
                    let result = (*result).and_then(|(resolved, resource, source)| {
                        if let Some(resource) = &resource {
                            resource.check(generation).map_err(|e| e.to_string())?;
                        }
                        Ok((resolved, resource, source))
                    });
                    match result {
                        Ok((resolved, resource, source)) => {
                            let cache_track = resolved.track.clone();
                            let cache_quality = quality.clone();
                            let cache_ticket = resource.clone();
                            let cache_online =
                                matches!(resolved.track.source, TrackSource::Online { .. });
                            self.current_from_cache =
                                cache_online && resolved.uri.starts_with("file:");
                            self.current_cache_quality =
                                self.current_from_cache.then(|| quality.clone());
                            self.state.playback_mode = Some(
                                if matches!(resolved.track.source, TrackSource::Local { .. }) {
                                    PlaybackMode::Local
                                } else {
                                    PlaybackMode::Stream
                                },
                            );
                            self.state.actual_quality = resolved.quality.clone();
                            self.state.playback_source = source;
                            self.publish();

                            if let Err(error) = self.audio_engine.load(
                                &self.app,
                                resolved,
                                resource,
                                generation,
                                self.state.position_ms,
                                self.desired_playing,
                                self.state.volume,
                            ) {
                                self.stop_with_output_error(error)?;
                                return Ok(());
                            }
                            if cache_online {
                                if let Some(ticket) = cache_ticket {
                                    self.schedule_song_cache(
                                        cache_track,
                                        cache_quality,
                                        ticket,
                                        generation,
                                    );
                                }
                            }
                            return Ok(());
                        }
                        Err(error) => {
                            let attempts = self
                                .resource_retry
                                .as_ref()
                                .filter(|(retried, _)| retried == &key)
                                .map_or(0, |(_, attempts)| *attempts);
                            if attempts < MAX_RESOURCE_RETRIES {
                                let attempt = attempts.saturating_add(1);
                                self.resource_retry = Some((key.clone(), attempt));
                                log::warn!(
                                    target: "nons::playback",
                                    "operation=playback_resolve_retry stage=start attempt={attempt} key={} reason={}",
                                    crate::infrastructure::diagnostics::field(&key),
                                    crate::infrastructure::diagnostics::field(&error)
                                );
                                if let Err(error) = self.load_at_internal(
                                    index,
                                    self.desired_playing,
                                    self.state.position_ms,
                                    true,
                                ) {
                                    self.state.error = Some(error);
                                    self.publish();
                                }
                            } else {
                                self.skip_failed(error)?;
                            }
                        }
                    }
                }
            }
            Command::Toggle => unreachable!("toggle is resolved before command dispatch"),
            Command::Shutdown => {}
        }
        Ok(())
    }

    pub(super) fn apply_options(&mut self, options: PlaybackOptions) -> AppResult<()> {
        self.store.set_setting(
            "playbackOptions",
            &serde_json::to_string(&options).map_err(|e| e.to_string())?,
        )?;
        self.state.playback_options = options;
        if self.audio_engine.configure(&self.state)? {
            self.reload_current_after_device_change()?;
        }
        self.audio_engine.emit(&self.app)?;
        self.publish();
        Ok(())
    }
}
