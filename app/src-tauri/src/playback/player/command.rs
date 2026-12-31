use super::*;

impl Actor {
    pub(super) async fn command(&mut self, command: Command) -> TypedResult<()> {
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
                let result = Box::pin(self.command(*command)).await.map_err(String::from);
                let _ = reply
                    .send(result.clone().map(|_| {
                        crate::platform::android::playback::Snapshot::from_player(&self.state)
                    }))
                    .inspect_err(|_| {
                        crate::infrastructure::diagnostics::warn(
                            "media.reply.send",
                            "媒体会话响应接收端已关闭",
                        );
                    });
                return result.map_err(AppError::Playback);
            }
            command => command,
        };
        if let Command::External { command, reply } = command {
            let result = Box::pin(self.command(*command)).await;
            let validation_error = matches!(
                &result,
                Err(AppError::QueueChanged(_) | AppError::TrackNotInQueue(_))
            );
            if let Err(error) = &result {
                crate::infrastructure::diagnostics::warn("playback.external.command", error);
            }
            let _ = reply.send(result.clone()).inspect_err(|_| {
                crate::infrastructure::diagnostics::warn(
                    "playback.external.reply",
                    "reply receiver dropped",
                );
            });
            return if validation_error { Ok(()) } else { result };
        }
        if matches!(&command, Command::Toggle) {
            return Box::pin(self.command(if self.desired_playing {
                Command::Pause
            } else {
                Command::Resume
            }))
            .await;
        }
        match &command {
            Command::Queue(queue, index) | Command::QueueWithOrigin(queue, index, _)
                if queue.is_empty() || queue.len() > 10000 || *index >= queue.len() =>
            {
                return Err(AppError::InvalidInput(
                    "播放队列无效，最多支持 10000 首歌曲".into(),
                ));
            }
            Command::Jump(index) if *index >= self.state.queue.len() => {
                return Err(AppError::TrackNotInQueue("歌曲不在播放队列中".into()));
            }
            Command::JumpTrack { queue_revision, .. }
            | Command::SetShuffle { queue_revision, .. }
            | Command::SetRepeat { queue_revision, .. } => {
                let current = self
                    .shared
                    .read()
                    .map_err(|_| AppError::Unavailable("播放队列版本不可用".into()))?
                    .queue_version();
                if *queue_revision != current {
                    return Err(AppError::QueueChanged("播放队列已变化，请重新同步".into()));
                }
            }
            Command::Next if self.state.following(true).is_none() => return Ok(()),
            _ => {}
        }
        // In-place seek preserves the preloaded next track; all other queue/mode edits cancel it.
        if matches!(
            &command,
            Command::PlayNext(_)
                | Command::PlayNextNow(_)
                | Command::Remove(_, _)
                | Command::MoveTrack { .. }
                | Command::Repeat
                | Command::Shuffle
                | Command::SetShuffle { .. }
                | Command::SetShuffleNow(_)
                | Command::SetRepeat { .. }
                | Command::SetRepeatNow(_)
                | Command::AppendFm { .. }
                | Command::SelectSource { .. }
                | Command::SetPlaybackMode { .. }
        ) {
            self.cancel_preload()?;
            self.clear_transition_state();
        } else if matches!(
            &command,
            Command::Stop
                | Command::Clear
                | Command::Queue(_, _)
                | Command::QueueWithOrigin(_, _, _)
                | Command::Jump(_)
                | Command::JumpTrack { .. }
        ) {
            self.clear_transition_state();
        }
        self.command_now(command).await
    }

    pub(super) async fn command_now(&mut self, command: Command) -> TypedResult<()> {
        debug_assert!(!matches!(&command, Command::External { .. }));
        if matches!(
            &command,
            Command::PlayNext(_)
                | Command::PlayNextNow(_)
                | Command::Remove(_, _)
                | Command::MoveTrack { .. }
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
                    thumbar.set_theme(theme).map_err(AppError::Internal)?;
                }
            }
            Command::Retry { revision, key } => {
                if let Some((index, position)) = retry_position(&self.state, revision, &key) {
                    let play_instance_id = self.play_instance_id.clone();
                    let recorded_instance_id = self.recorded_instance_id.clone();
                    self.load_at(index, true, position)
                        .await
                        .map_err(AppError::Playback)?;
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
                    .map_err(|e| AppError::Unavailable(e.to_string()))?
                    != scope
                {
                    let _ = reply.send(Ok(false));
                    return Ok(());
                }
                let cached_present = cached.is_some();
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
                let has_cached_prefix = !initial.is_empty();
                let random_start = track.is_none() && self.state.shuffle;
                let cached_ready = ready && has_cached_prefix;
                if !has_cached_prefix {
                    if let Some(track) = track {
                        initial.push(*track);
                    }
                }
                let index = known
                    .as_ref()
                    .and_then(|key| initial.iter().position(|track| &track.key == key))
                    .unwrap_or_else(|| collection_start_index(initial.len(), random_start));
                let key = initial.get(index).map(|track| track.key.clone());
                let prefix = if has_cached_prefix {
                    initial
                        .iter()
                        .map(|track| track.key.clone())
                        .collect::<Vec<_>>()
                } else {
                    Vec::new()
                };
                let refresh = cached_present && !has_cached_prefix && key.is_some();
                if !initial.is_empty() {
                    let origin = origin_for_collection(&entity);
                    Box::pin(self.command_now(Command::QueueWithOrigin(
                        initial,
                        index,
                        Some(origin),
                    )))
                    .await?;
                    if cached_ready {
                        let _ = reply.send(Ok(cached_more));
                        return Ok(());
                    }
                } else {
                    Box::pin(self.command_now(Command::Clear)).await?;
                    self.state.status = PlaybackStatus::Loading;
                    self.desired_playing = true;
                    self.publish();
                }
                let first = key.is_none();
                let serial = self.collection_request.begin(key);
                let music = self.music.clone();
                let store = self.store.clone();
                let sender = self.sender.clone();
                let cancel = self.cancel.clone();
                self.collection_job = Some(tauri::async_runtime::spawn(async move {
                    let result = async {
                        let mut page = if first {
                            music.collection_first_raw(&entity).await?
                        } else if refresh {
                            music.collection_queue_refresh_raw(&entity).await?
                        } else {
                            music.collection_queue_raw(&entity).await?
                        };
                        for track in &mut page.tracks {
                            if track.cover.is_empty() && track.cover.as_reference().is_none() {
                                track.cover = fallback_cover.clone().into();
                            }
                        }
                        let tracks = page.tracks.clone();
                        if entity.kind != crate::music::identity::EntityKind::Playlist
                            || music.collections.is_none()
                        {
                            store_blocking(store, move |store| store.save_tracks(&tracks)).await?;
                        }
                        for track in &mut page.tracks {
                            music.adapters.rewrite_track_cover(track);
                        }
                        Ok((page.tracks, page.more))
                    }
                    .await;
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => {}
                        res = sender.send(Command::CollectionReady {
                            serial,
                            scope,
                            prefix,
                            entity,
                            fallback_cover,
                            result,
                            reply,
                        }) => {
                            if let Err(error) = res {
                                crate::infrastructure::diagnostics::warn("sender.send", error);
                            }
                        }
                    }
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
                    let _ = reply.send(Ok(false)).inspect_err(|_| {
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
                    let _ = reply.send(Ok(false)).inspect_err(|_| {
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
                            return Box::pin(self.command_now(Command::Collection {
                                entity,
                                track: Some(Box::new(track.clone())),
                                cached: None,
                                scope: scope.clone(),
                                fallback_cover,
                                reply,
                            }))
                            .await;
                        }
                    }
                }
                let result = match result {
                    Ok((tracks, more)) => {
                        if tracks.is_empty() {
                            Err("这个收藏还没有可播放的歌曲".into())
                        } else if let Some(key) = key {
                            let hydrate = if entity.kind
                                == crate::music::identity::EntityKind::Playlist
                                && self.music.collections.is_some()
                            {
                                super::super::collection::hydrate_prefix(
                                    &mut self.state,
                                    &key,
                                    &prefix,
                                    tracks,
                                )
                            } else {
                                super::super::collection::hydrate(&mut self.state, &key, tracks)
                            };
                            match hydrate {
                                Ok(()) => {
                                    self.publish();
                                    Ok(more)
                                }
                                Err(error) => Err(error),
                            }
                        } else {
                            let index = collection_start_index(tracks.len(), self.state.shuffle);
                            let origin = origin_for_collection(&entity);
                            match Box::pin(self.command_now(Command::QueueWithOrigin(
                                tracks,
                                index,
                                Some(origin),
                            )))
                            .await
                            {
                                Ok(()) => Ok(more),
                                Err(error) => Err(error.to_string()),
                            }
                        }
                    }
                    Err(error) => Err(error),
                };
                if let Err(error) = &result {
                    crate::infrastructure::diagnostics::warn("collection.prepare", error);
                    self.state.error = Some(format!("歌单准备失败：{error}"));
                    if self.state.current().is_none() {
                        self.state.status = PlaybackStatus::Error;
                        self.desired_playing = false;
                    }
                    self.publish();
                }
                let _ = reply.send(result).inspect_err(|_| {
                    crate::infrastructure::diagnostics::warn(
                        "collection.reply",
                        "reply receiver dropped",
                    );
                });
            }
            Command::Queue(queue, index) => {
                return Box::pin(self.command_now(Command::QueueWithOrigin(queue, index, None)))
                    .await;
            }
            Command::QueueWithOrigin(queue, index, origin) => {
                if queue.is_empty() || queue.len() > 10000 || index >= queue.len() {
                    return Err(AppError::InvalidInput(
                        "播放队列无效，最多支持 10000 首歌曲".into(),
                    ));
                }
                self.state.last_end_reason =
                    Some(nons_music_adapter_sdk::playback_report::PlaybackEndReason::TrackSwitch);
                self.state.last_end_revision = self.state.revision;
                self.state.last_error_code = None;
                self.state.playback_origin = origin;
                self.state.private_fm_session = None;
                self.selections.clear();
                self.stream_overrides.clear();
                self.state.queue = queue.into();
                self.state.index = Some(index);
                self.state.deduplicate_queue();
                let index = self.state.index.unwrap_or(0);
                self.state.reset_shuffle_order(Some(index));
                self.load(index, true).await.map_err(AppError::Playback)?;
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
                let origin = nons_music_adapter_sdk::playback_report::PlaybackOrigin {
                    kind: nons_music_adapter_sdk::playback_report::PlaybackOriginKind::PrivateFm,
                    entity: None,
                };
                Box::pin(self.command_now(Command::QueueWithOrigin(queue, 0, Some(origin))))
                    .await?;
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
                        .map_err(|_| AppError::Unavailable("预加载状态不可用".into()))?;
                    let Some(trim) = self
                        .state
                        .append_private_fm(session, queue_len, tracks)
                        .map_err(AppError::InvalidInput)?
                    else {
                        return Ok(());
                    };
                    let mut displaced = false;
                    if trim > 0 {
                        if let Some(next) = prepared.as_mut() {
                            if let Some(index) = next.index.checked_sub(trim) {
                                next.index = index;
                            } else {
                                *prepared = None;
                                displaced = true;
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
                    if displaced || self.state.status == PlaybackStatus::Loading {
                        self.load(self.state.index.unwrap_or(0), self.desired_playing)
                            .await
                            .map_err(AppError::Playback)?;
                    }
                }
                if exhausted {
                    if let Some(index) = self.state.index {
                        self.load(index + 1, true)
                            .await
                            .map_err(AppError::Playback)?;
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
                let position = self
                    .state
                    .insert_next(tracks)
                    .map_err(AppError::InvalidInput)?;
                if play_now {
                    self.state.last_end_reason = Some(
                        nons_music_adapter_sdk::playback_report::PlaybackEndReason::TrackSwitch,
                    );
                    self.state.last_end_revision = self.state.revision;
                    self.state.last_error_code = None;
                    self.load(position, true)
                        .await
                        .map_err(AppError::Playback)?;
                    return Ok(());
                }
                self.publish();
            }
            Command::Remove(index, key) => {
                let removed_current = self
                    .state
                    .remove_track(index, &key)
                    .map_err(AppError::QueueChanged)?;
                self.selections.remove(&key);
                self.stream_overrides.remove(&key);
                let loading = self.state.status == PlaybackStatus::Loading;
                self.cancel_jobs();
                if self.state.queue.is_empty() {
                    Box::pin(self.command(Command::Clear)).await?;
                } else if let Some(current) = self.state.index {
                    if removed_current || loading {
                        self.state.last_end_reason = Some(
                            nons_music_adapter_sdk::playback_report::PlaybackEndReason::TrackSwitch,
                        );
                        self.state.last_end_revision = self.state.revision;
                        self.state.last_error_code = None;
                        self.load(current, self.desired_playing)
                            .await
                            .map_err(AppError::Playback)?;
                    } else {
                        self.publish();
                    }
                } else {
                    self.publish();
                }
            }
            Command::MoveTrack { from, to, key } => {
                let previous_index = self.state.index;
                let moved = self
                    .state
                    .move_track(from, to, &key)
                    .map_err(AppError::QueueChanged)?;
                if moved {
                    let loading = self.state.status == PlaybackStatus::Loading;
                    if loading && previous_index != self.state.index {
                        self.cancel_jobs();
                        if let Some(current) = self.state.index {
                            self.load(current, self.desired_playing)
                                .await
                                .map_err(AppError::Playback)?;
                            return Ok(());
                        }
                    }
                    self.publish();
                }
            }
            Command::SelectSource {
                revision,
                selection,
                reply,
            } => {
                let result = if revision != self.state.revision {
                    Err("播放歌曲已变化，请重新选择音源".into())
                } else if let (Some(index), Some(current)) =
                    (self.state.index, self.state.current().cloned())
                {
                    if matches!(current.source, crate::model::TrackSource::Local { .. }) {
                        Err("本地歌曲不切换在线音源".into())
                    } else {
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
                        .await
                    }
                } else {
                    Err("没有正在播放的歌曲".into())
                };
                let _ = reply.send(result.clone()).inspect_err(|_| {
                    crate::infrastructure::diagnostics::warn(
                        "source.reply",
                        "reply receiver dropped",
                    );
                });
                result.map_err(AppError::Playback)?;
            }
            Command::SetPlaybackMode {
                revision,
                mode,
                reply,
            } => {
                let result = if revision != self.state.revision {
                    Err("播放歌曲已变化，请重新选择播放方式".into())
                } else if let (Some(index), Some(current)) =
                    (self.state.index, self.state.current().cloned())
                {
                    if matches!(current.source, TrackSource::Local { .. }) {
                        Err("本地音乐无需切换播放方式".into())
                    } else {
                        let key = current.key.clone();
                        let allowed = match mode {
                            PlaybackMode::Local => {
                                if self.local_playback(&current).await.is_none() {
                                    Err("当前歌曲没有可用的本地下载".to_owned())
                                } else {
                                    self.stream_overrides.remove(&key);
                                    self.selections.remove(&key);
                                    Ok(())
                                }
                            }
                            PlaybackMode::Stream => {
                                self.stream_overrides.insert(key);
                                Ok(())
                            }
                        };
                        match allowed {
                            Ok(()) => {
                                self.load_at(
                                    index,
                                    self.desired_playing
                                        || self.state.status == PlaybackStatus::Error,
                                    self.state.position_ms,
                                )
                                .await
                            }
                            Err(error) => Err(error),
                        }
                    }
                } else {
                    Err("没有正在播放的歌曲".into())
                };
                let _ = reply.send(result.clone()).inspect_err(|_| {
                    crate::infrastructure::diagnostics::warn(
                        "playback.mode.reply",
                        "reply receiver dropped",
                    );
                });
                result.map_err(AppError::Playback)?;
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
            Command::Jump(index) => {
                self.state.last_end_reason =
                    Some(nons_music_adapter_sdk::playback_report::PlaybackEndReason::TrackSwitch);
                self.state.last_end_revision = self.state.revision;
                self.state.last_error_code = None;
                self.load(index, true).await.map_err(AppError::Playback)?
            }
            Command::JumpTrack { key, .. } => {
                let index = self
                    .state
                    .queue
                    .iter()
                    .position(|track| track.key == key)
                    .ok_or_else(|| AppError::TrackNotInQueue("歌曲不在播放队列中".into()))?;
                self.state.last_end_reason =
                    Some(nons_music_adapter_sdk::playback_report::PlaybackEndReason::TrackSwitch);
                self.state.last_end_revision = self.state.revision;
                self.state.last_error_code = None;
                self.load(index, true).await.map_err(AppError::Playback)?;
            }
            Command::Repeat | Command::Shuffle => {
                if matches!(command, Command::Shuffle) {
                    self.state.toggle_shuffle(self.state.index);
                } else {
                    self.state.cycle_repeat();
                }
                self.publish();
            }
            Command::SetShuffle { value, .. } | Command::SetShuffleNow(value) => {
                set_shuffle(&mut self.state, value);
                self.publish();
            }
            Command::SetRepeat { mode, .. } | Command::SetRepeatNow(mode) => {
                set_repeat(&mut self.state, mode);
                self.publish();
            }
            Command::Next => {
                if let Some(index) = self.state.following(true) {
                    self.state.last_end_reason = Some(
                        nons_music_adapter_sdk::playback_report::PlaybackEndReason::TrackSwitch,
                    );
                    self.state.last_end_revision = self.state.revision;
                    self.state.last_error_code = None;
                    self.load(index, true).await.map_err(AppError::Playback)?;
                }
            }
            Command::Previous => {
                if let Some(command) = previous_command(&self.state) {
                    Box::pin(self.command_now(command)).await?;
                }
            }
            Command::Pause => {
                self.desired_playing = false;
                self.audio_engine
                    .intent(false, self.state.volume)
                    .map_err(AppError::Playback)?;
                self.state.status = PlaybackStatus::Paused;
                self.publish();
            }
            Command::PauseAndRelease(reply) => {
                let was_playing =
                    self.desired_playing || self.state.status == PlaybackStatus::Playing;
                self.desired_playing = false;
                let res = self.audio_engine.intent(false, self.state.volume);
                self.audio_engine.release_exclusive_now();
                if was_playing {
                    self.state.status = PlaybackStatus::Paused;
                    self.publish();
                }
                let _ = reply.send(res);
                return Ok(());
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
                        self.load_at(self.state.index.unwrap_or(0), true, position)
                            .await
                            .map_err(AppError::Playback)?;
                    } else {
                        self.desired_playing = true;
                        self.audio_engine
                            .intent(true, self.state.volume)
                            .map_err(AppError::Playback)?;
                        let next_status = self.audio_engine.output_status();
                        if self.state.output_status != next_status {
                            self.state.output_status = next_status;
                            self.publish();
                        }
                        return Ok(());
                    }
                }
            }
            Command::Stop | Command::Clear => {
                let clear = matches!(command, Command::Clear);
                self.state.last_end_reason =
                    Some(nons_music_adapter_sdk::playback_report::PlaybackEndReason::UserStop);
                self.state.last_end_revision = self.state.revision;
                self.state.last_error_code = None;
                self.cancel_jobs();
                self.desired_playing = false;
                self.audio_engine.stop().map_err(AppError::Playback)?;
                if clear {
                    self.selections.clear();
                    self.stream_overrides.clear();
                    self.state.playback_origin = None;
                    self.state.private_fm_session = None;
                    self.state.queue = Arc::default();
                    self.state.shuffle_order = Arc::default();
                    self.state.index = None;
                    self.state.duration_ms = 0;
                    self.state.actual_quality = None;
                    self.state.playback_source = None;
                    self.state.playback_mode = None;
                    self.state.current_from_cache = false;
                    self.state.is_preview = false;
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
            Command::Seek(ms) => {
                self.clear_transition_state();
                self.seek(ms)?;
            }
            Command::Volume(value) => {
                if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                    return Err(AppError::InvalidInput("音量必须介于 0 和 1".into()));
                }
                let value = if cfg!(target_os = "android") {
                    1.0
                } else {
                    value
                };
                self.state.volume = value;
                self.audio_engine
                    .intent(self.desired_playing, value)
                    .map_err(AppError::Playback)?;
                self.publish();
            }
            Command::Device(id, reply) => {
                let result = self.select_device(id).await;
                let _ = reply.send(result.clone());
                result.map_err(AppError::Playback)?;
            }
            Command::Options(options, reply) => {
                let result = self.apply_options(options).await;
                let _ = reply.send(result.clone()).inspect_err(|_| {
                    crate::infrastructure::diagnostics::warn(
                        "reply.send",
                        "reply receiver dropped",
                    );
                });
                result.map_err(AppError::Playback)?;
            }
            Command::SetDspOptions(options, reply) => {
                let result = self.apply_dsp_options(options).await;
                let _ = reply.send(result.clone()).inspect_err(|_| {
                    crate::infrastructure::diagnostics::warn(
                        "playback.dsp.reply",
                        "dsp reply receiver dropped",
                    );
                });
                result.map(|_| ()).map_err(AppError::Playback)?;
            }
            Command::SetDspBypass(bypass) => {
                self.audio_engine.set_dsp_bypass(bypass);
                return Ok(());
            }
            Command::SetTransitionPlan(plan, reply) => {
                let result = self.apply_transition_plan(plan).await;
                let _ = reply.send(result.clone()).inspect_err(|_| {
                    crate::infrastructure::diagnostics::warn(
                        "playback.transition.reply",
                        "transition reply receiver dropped",
                    );
                });
                result.map(|_| ()).map_err(AppError::Playback)?;
            }
            Command::ClearTransitionPlan(reply) => {
                self.clear_transition_state();
                let _ = reply.send(Ok(()));
                return Ok(());
            }
            Command::LoudnessReady { key, metadata } => {
                let gain = metadata.effective_gain(self.current_dsp.loudness);
                if self.state.current().is_some_and(|t| t.key == key) {
                    self.audio_engine.set_current_loudness_gain(gain);
                }
                if self
                    .state
                    .following(false)
                    .and_then(|i| self.state.queue.get(i))
                    .is_some_and(|t| t.key == key)
                {
                    self.audio_engine.set_next_loudness_gain(gain);
                }
                return Ok(());
            }
            Command::SongCacheReady { key, quality } => {
                if let Some(track) = self.state.current().filter(|t| t.key == key).cloned() {
                    self.schedule_loudness_scan(track, Some(quality.clone()));
                }
                if let Some(next) = self
                    .state
                    .following(false)
                    .and_then(|i| self.state.queue.get(i))
                    .filter(|t| t.key == key)
                    .cloned()
                {
                    self.schedule_loudness_scan(next, Some(quality));
                }
                return Ok(());
            }
            Command::Resolved {
                generation,
                index,
                key,
                quality,
                result,
                pending,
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
                        let cue_offset_ms = self
                            .transition_plan
                            .read()
                            .ok()
                            .and_then(|g| {
                                g.as_ref()
                                    .filter(|p| p.next_key == resolved.track.key)
                                    .map(|p| p.cue_ms)
                            })
                            .unwrap_or(0);
                        let provider_loudness =
                            resource.as_ref().and_then(|r| r.loudness()).and_then(|l| {
                                crate::playback::loudness::LoudnessMetadata::from_provider(
                                    resolved.track.key.clone(),
                                    &l,
                                )
                            });
                        self.next_provider_loudness = provider_loudness.clone();
                        let next_gain =
                            self.initial_loudness_gain(&resolved.track, provider_loudness.as_ref());
                        self.audio_engine.set_next_loudness_gain(next_gain);
                        self.schedule_loudness_scan(
                            resolved.track.clone(),
                            resolved.quality.clone(),
                        );
                        let prepared_voice = self
                            .audio_engine
                            .prepare_pending_with_cue(
                                resolved.clone(),
                                resource.clone(),
                                generation,
                                cue_offset_ms,
                                pending,
                            )
                            .map_err(AppError::Playback)?;
                        if prepared_voice.is_none() {
                            self.next_attempts = 3;
                            return Ok(());
                        }
                        *self
                            .prepared
                            .lock()
                            .inspect_err(|error| {
                                crate::infrastructure::diagnostics::warn(
                                    "playback.preload.publish_lock",
                                    error,
                                );
                            })
                            .map_err(|_| AppError::Unavailable("预加载状态不可用".into()))? =
                            Some(Prepared {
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
                            // Key song cache by the actual (possibly downgraded) quality returned by the provider.
                            let effective_quality = resolved
                                .quality
                                .clone()
                                .filter(|q| !q.trim().is_empty())
                                .unwrap_or(quality);
                            let cache_ticket = resource.clone();
                            let cache_online =
                                matches!(resolved.track.source, TrackSource::Online { .. });
                            self.current_from_cache =
                                cache_online && resolved.uri.starts_with("file:");
                            self.current_cache_quality =
                                self.current_from_cache.then(|| effective_quality.clone());
                            self.state.current_from_cache = self.current_from_cache;
                            self.state.is_preview =
                                resource.as_ref().is_some_and(|r| r.is_preview());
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

                            let provider_loudness =
                                resource.as_ref().and_then(|r| r.loudness()).and_then(|l| {
                                    crate::playback::loudness::LoudnessMetadata::from_provider(
                                        cache_track.key.clone(),
                                        &l,
                                    )
                                });
                            self.current_provider_loudness = provider_loudness.clone();
                            self.next_provider_loudness = None;
                            let initial_gain = self
                                .initial_loudness_gain(&cache_track, provider_loudness.as_ref());
                            self.audio_engine.set_current_loudness_gain(initial_gain);
                            self.schedule_loudness_scan(
                                cache_track.clone(),
                                Some(effective_quality.clone()),
                            );
                            if let Err(error) = self.audio_engine.load_with_pending(
                                resolved,
                                resource,
                                generation,
                                self.state.position_ms,
                                self.desired_playing,
                                self.state.volume,
                                pending,
                            ) {
                                self.stop_with_output_error(error)
                                    .map_err(AppError::Playback)?;
                                return Ok(());
                            }
                            self.state.output_status = self.audio_engine.output_status();
                            self.publish();
                            if cache_online {
                                if let Some(ticket) = cache_ticket {
                                    self.schedule_song_cache(
                                        cache_track,
                                        effective_quality,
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
                                if let Err(error) = self
                                    .load_at_internal(
                                        index,
                                        self.desired_playing,
                                        self.state.position_ms,
                                        true,
                                    )
                                    .await
                                {
                                    self.state.error = Some(error);
                                    self.publish();
                                }
                            } else {
                                self.skip_failed(error).await.map_err(AppError::Playback)?;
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

    pub(super) async fn apply_options(&mut self, options: PlaybackOptions) -> AppResult<()> {
        let mut options = options;
        options.crossfade_ms = options
            .crossfade_ms
            .clamp(0, crate::playback::native_audio::dsp::MAX_CROSSFADE_MS);
        let encoded = serde_json::to_string(&options).map_err(|e| e.to_string())?;
        store_blocking(self.store.clone(), move |store| {
            store.set_setting("playbackOptions", &encoded)
        })
        .await?;
        self.state.playback_options = options;
        let state_snapshot = self.state.clone();
        self.audio_engine.configure(&state_snapshot)?;
        self.state.output_status = self.audio_engine.output_status();
        self.publish();
        Ok(())
    }

    fn initial_loudness_gain(
        &self,
        track: &Track,
        provider_fallback: Option<&crate::playback::loudness::LoudnessMetadata>,
    ) -> f32 {
        if self.current_dsp.loudness.mode == crate::playback::native_audio::dsp::LoudnessMode::Off {
            return 1.0;
        }
        self.loudness
            .cached_for_track(&track.key)
            .filter(|meta| meta.status == crate::playback::loudness::LoudnessStatus::Ready)
            .or_else(|| provider_fallback.cloned())
            .map_or(1.0, |meta| meta.effective_gain(self.current_dsp.loudness))
    }

    fn schedule_loudness_scan(&self, track: Track, quality: Option<String>) {
        if self.current_dsp.loudness.mode == crate::playback::native_audio::dsp::LoudnessMode::Off {
            return;
        }
        if self
            .loudness
            .cached_for_track(&track.key)
            .is_some_and(|m| m.status == crate::playback::loudness::LoudnessStatus::Ready)
        {
            return;
        }
        let loudness = self.loudness.clone();
        let sender = self.sender.clone();
        let cancel = self.job_cancel.clone();
        let key = track.key.clone();
        tauri::async_runtime::spawn(async move {
            match loudness.resolve_and_measure(track, quality, cancel).await {
                Ok(metadata)
                    if metadata.status == crate::playback::loudness::LoudnessStatus::Ready =>
                {
                    let _ = sender.try_send(Command::LoudnessReady { key, metadata });
                }
                Ok(_) => {}
                Err(error) => {
                    crate::infrastructure::diagnostics::warn("playback.loudness.scan", error);
                }
            }
        });
    }

    async fn apply_dsp_options(
        &mut self,
        options: crate::playback::native_audio::dsp::AudioDspOptions,
    ) -> AppResult<crate::playback::native_audio::dsp::AudioDspOptions> {
        options.validate()?;
        let encoded = serde_json::to_string(&options).map_err(|e| e.to_string())?;
        store_blocking(self.store.clone(), move |store| {
            store.set_setting("audioDspOptions", &encoded)
        })
        .await?;
        self.current_dsp = options.clone();
        if let Ok(mut guard) = self.dsp_options.write() {
            *guard = options.clone();
        }
        self.audio_engine.set_dsp_options(options.clone());
        if let Some(track) = self.state.current().cloned() {
            let gain = self.initial_loudness_gain(
                &track,
                self.current_provider_loudness
                    .as_ref()
                    .filter(|m| m.key == track.key),
            );
            self.audio_engine.set_current_loudness_gain(gain);
            self.schedule_loudness_scan(track, self.state.actual_quality.clone());
        }
        if let Some(next) = self
            .state
            .following(false)
            .and_then(|i| self.state.queue.get(i))
            .cloned()
        {
            let gain = self.initial_loudness_gain(
                &next,
                self.next_provider_loudness
                    .as_ref()
                    .filter(|m| m.key == next.key),
            );
            self.audio_engine.set_next_loudness_gain(gain);
            self.schedule_loudness_scan(next, None);
        }
        Ok(options)
    }

    fn clear_transition_state(&mut self) {
        if let Ok(mut guard) = self.transition_plan.write() {
            *guard = None;
        }
        self.audio_engine.clear_transition_plan();
    }

    async fn apply_transition_plan(
        &mut self,
        plan: crate::playback::native_audio::dsp::TransitionPlan,
    ) -> AppResult<crate::playback::native_audio::dsp::TransitionPlan> {
        plan.validate()?;
        let current_revision = self
            .shared
            .read()
            .map_err(|_| "播放队列版本不可用".to_string())?
            .queue_version();
        if plan.queue_revision != current_revision {
            return Err("播放队列已变化，请重新同步".into());
        }
        let Some(current) = self.state.current() else {
            return Err("当前没有正在播放的曲目".into());
        };
        if current.key != plan.current_key {
            return Err("当前播放曲目与过渡计划不匹配".into());
        }
        let next_track = self
            .state
            .following(false)
            .and_then(|i| self.state.queue.get(i))
            .ok_or("当前没有下一首曲目")?;
        if next_track.key != plan.next_key {
            return Err("下一首曲目与过渡计划不匹配".into());
        }
        let maybe_prepared = self.prepared.lock().ok().and_then(|g| g.clone());
        if let Some(prepared) = maybe_prepared.filter(|p| p.resolved.track.key == plan.next_key) {
            if plan.cue_ms > 0 {
                self.audio_engine.prepare_with_cue(
                    prepared.resolved.clone(),
                    prepared.resource.clone(),
                    prepared.generation,
                    plan.cue_ms,
                )?;
            }
            self.audio_engine.set_transition_plan(&plan)?;
            if let Ok(mut guard) = self.transition_plan.write() {
                *guard = Some(plan.clone());
            }
            return Ok(plan);
        }
        Err("下一首音频尚未预加载完成，无法应用过渡计划".into())
    }
}

fn origin_for_collection(
    entity: &crate::music::identity::EntityRef,
) -> nons_music_adapter_sdk::playback_report::PlaybackOrigin {
    use crate::music::{
        identity::EntityKind,
        playback_report::{PlaybackOrigin, PlaybackOriginKind},
    };
    let kind = match entity.kind {
        EntityKind::Playlist => PlaybackOriginKind::Playlist,
        EntityKind::Album => PlaybackOriginKind::Album,
        EntityKind::Artist => PlaybackOriginKind::Artist,
        EntityKind::Track => PlaybackOriginKind::Direct,
    };
    PlaybackOrigin {
        kind,
        entity: Some(entity.clone()),
    }
}
