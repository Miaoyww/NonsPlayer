use super::*;

#[test]
fn collection_start_index_respects_shuffle_and_empty_queues() {
    assert_eq!(collection_start_index(0, true), 0);
    assert_eq!(collection_start_index(1, true), 0);
    assert_eq!(collection_start_index(10000, false), 0);
    for _ in 0..100 {
        assert!(collection_start_index(10000, true) < 10000);
    }
}

#[test]
fn assignment_commands_preserve_the_existing_shuffle_repeat_matrix() {
    let mut state = snapshot(0, 0, RepeatMode::Off);
    set_shuffle(&mut state, true);
    assert!(state.shuffle);
    assert_eq!(state.repeat_mode, RepeatMode::Off);

    set_repeat(&mut state, RepeatMode::Off);
    assert!(state.shuffle);
    assert_eq!(state.repeat_mode, RepeatMode::Off);

    set_repeat(&mut state, RepeatMode::All);
    assert!(!state.shuffle);
    assert!(state.shuffle_order.is_empty());
    assert_eq!(state.repeat_mode, RepeatMode::All);

    set_repeat(&mut state, RepeatMode::Off);
    assert_eq!(state.repeat_mode, RepeatMode::Off);
    assert!(!state.shuffle);
}

#[test]
fn assignment_commands_are_noops_when_already_at_the_target() {
    let mut state = snapshot(0, 0, RepeatMode::One);
    state.shuffle = false;
    let order = state.shuffle_order.clone();
    set_repeat(&mut state, RepeatMode::One);
    assert!(Arc::ptr_eq(&order, &state.shuffle_order));
    set_shuffle(&mut state, false);
    assert!(!state.shuffle);
    assert_eq!(state.repeat_mode, RepeatMode::One);
}

#[test]
fn local_preference_is_online_only_and_respects_explicit_streaming() {
    let state = snapshot(0, 0, RepeatMode::Off);
    let online = &state.queue[0];
    assert!(prefers_local(online, None, false));
    assert!(!prefers_local(online, None, true));
    assert!(!prefers_local(
        online,
        Some(&crate::music::service::PlaybackSelection {
            provider: Some("official".into()),
            track: None,
            streaming: true,
        }),
        false,
    ));
    let mut local = online.clone();
    local.source = TrackSource::Local {
        path: r"C:\music\song.flac".into(),
        netease_id: None,
        cue: None,
    };
    assert!(!prefers_local(&local, None, false));
}

#[test]
fn resource_retry_is_limited_to_stream_playback_and_bounded_attempts() {
    assert!(resource_retry_allowed(
        true,
        Some(PlaybackMode::Stream),
        Some("track"),
        None,
    ));
    assert!(resource_retry_allowed(
        true,
        Some(PlaybackMode::Stream),
        Some("track"),
        Some(("track", MAX_RESOURCE_RETRIES - 1)),
    ));
    assert!(!resource_retry_allowed(
        true,
        Some(PlaybackMode::Local),
        Some("track"),
        None,
    ));
    assert!(!resource_retry_allowed(
        true,
        Some(PlaybackMode::Stream),
        Some("track"),
        Some(("track", MAX_RESOURCE_RETRIES)),
    ));
    assert!(!resource_retry_allowed(
        false,
        Some(PlaybackMode::Stream),
        Some("track"),
        None,
    ));
    assert!(!resource_retry_allowed(true, None, Some("track"), None));
}

#[test]
fn downloaded_audio_keeps_online_track_identity() {
    let state = snapshot(0, 0, RepeatMode::Off);
    let online = &state.queue[0];
    let local = Actor::local_track(online, r"C:\music\song.flac");
    assert_eq!(local.key, online.key);
    assert_eq!(local.title, online.title);
    assert!(matches!(
        local.source,
        TrackSource::Local { ref path, .. } if path == r"C:\music\song.flac"
    ));
}

#[test]
fn retry_is_bound_to_failed_revision_and_keeps_the_current_position() {
    let mut state = snapshot(0, 850, RepeatMode::Off);
    state.status = PlaybackStatus::Error;
    state.revision = 7;
    let key = state.queue[0].key.clone();
    assert_eq!(retry_position(&state, 7, &key), Some((0, 850)));
    assert_eq!(retry_position(&state, 6, &key), None);
    assert_eq!(retry_position(&state, 7, "another-song"), None);
    state.status = PlaybackStatus::Loading;
    assert_eq!(retry_position(&state, 7, &key), None);
    state.status = PlaybackStatus::Stopped;
    state.index = None;
    assert_eq!(retry_position(&state, 7, &key), None);
}

#[test]
fn unavailable_tracks_stop_boundedly_with_repeat_and_shuffle() {
    let mut state = snapshot(0, 0, RepeatMode::One);
    let mut failed = std::collections::HashSet::new();
    failed.insert(state.queue[0].key.clone());
    assert_eq!(next_available(&state, &failed), Some(1));
    failed.extend(state.queue.iter().map(|t| t.key.clone()));
    assert_eq!(next_available(&state, &failed), None);
    state.shuffle = true;
    state.shuffle_order = vec![2, 0, 1].into();
    assert_eq!(next_available(&state, &failed), None);
    failed.remove(&state.queue[2].key);
    assert_eq!(next_available(&state, &failed), Some(2));
    state.shuffle = false;
    state.index = Some(2);
    state.repeat_mode = RepeatMode::Off;
    assert_eq!(next_available(&state, &failed), None);
}

#[test]
fn skipped_notice_explains_the_reason_and_destination() {
    assert_eq!(
        skipped_notice("示例歌曲", "音乐请求失败，请检查网络后重试"),
        "「示例歌曲」无法播放：音乐请求失败，请检查网络后重试，已跳到下一首"
    );
}

#[test]
fn command_backpressure_and_initialization_failure_have_distinct_errors() {
    let (sender, receiver) = mpsc::channel(1);
    let (events, _) = broadcast::channel(4);
    let (state_watch, _) = watch::channel(Arc::new(
        Publication::new(PlayerSnapshot::default())
            .bootstrap()
            .state,
    ));
    let (progress_watch, _) = watch::channel(
        Publication::new(PlayerSnapshot::default())
            .bootstrap()
            .progress,
    );
    let directory = tempfile::tempdir().unwrap();
    let done = CompletionFlag::new();
    done.mark_done();
    let player = Player {
        sender,
        snapshot: Arc::new(RwLock::new(Publication::new(PlayerSnapshot::default()))),
        dsp_options: Arc::new(RwLock::new(Default::default())),
        transition_plan: Arc::new(RwLock::new(None)),
        events,
        state_watch,
        progress_watch,
        cancel: CancellationToken::new(),
        done,
        task: Mutex::new(None),

        history: PlaybackHistory::start(Arc::new(
            Store::open(&directory.path().join("player.sqlite3")).unwrap(),
        )),
    };
    player.send_typed(Command::Pause).unwrap();
    assert_eq!(
        player.send_typed(Command::Pause).unwrap_err(),
        AppError::Busy("播放核心忙碌，请稍后重试".into())
    );
    drop(receiver);
    assert_eq!(
        player.send_typed(Command::Pause).unwrap_err(),
        AppError::Unavailable("播放核心不可用，请重启应用".into())
    );
    player.snapshot.write().unwrap().snapshot.error =
        Some("无法监视音频设备：Failed to start".into());
    assert_eq!(
        player.send_typed(Command::Pause).unwrap_err(),
        AppError::Unavailable("无法监视音频设备：Failed to start".into())
    );
    player.shutdown();
}

#[test]
fn playback_options_restore_defaults_and_persist_independently() {
    let directory = crate::test_support::TestDir::new();
    let path = directory.0.join("options.sqlite3");
    let store = Store::open(&path).unwrap();
    assert_eq!(
        stored_options(&store, PlaybackOptions::default()).unwrap(),
        PlaybackOptions {
            fades: false,
            crossfade: false,
            ..PlaybackOptions::default()
        }
    );
    assert_eq!(
        serde_json::from_str::<PlaybackOptions>("{}").unwrap(),
        PlaybackOptions::default()
    );
    assert!(PlaybackOptions::default().stream_use_system_proxy);
    let legacy = serde_json::from_str::<PlaybackOptions>(
        r#"{"fades":true,"crossfade":false,"taskbarCover":true,"autoplay":false}"#,
    )
    .unwrap();
    assert!(legacy.stream_use_system_proxy);
    for autoplay in [false, true] {
        for fades in [false, true] {
            for crossfade in [false, true] {
                for stream_use_system_proxy in [false, true] {
                    let options = PlaybackOptions {
                        fades,
                        crossfade,
                        autoplay,
                        stream_use_system_proxy,
                        ..PlaybackOptions::default()
                    };
                    store
                        .set_setting("playbackOptions", &serde_json::to_string(&options).unwrap())
                        .unwrap();
                    let reopened = Store::open(&path).unwrap();
                    assert_eq!(
                        stored_options(&reopened, PlaybackOptions::default()).unwrap(),
                        options
                    );
                }
            }
        }
    }
}

#[test]
fn invalid_saved_playback_options_fall_back_to_snapshot_options() {
    let directory = crate::test_support::TestDir::new();
    let store = Store::open(&directory.0.join("options.sqlite3")).unwrap();
    store.set_setting("playbackOptions", "{invalid").unwrap();
    let fallback = PlaybackOptions {
        fades: true,
        crossfade: true,
        ..PlaybackOptions::default()
    };
    assert_eq!(stored_options(&store, fallback).unwrap(), fallback);
}

fn snapshot(index: usize, position_ms: u64, mode: RepeatMode) -> PlayerSnapshot {
    PlayerSnapshot {
        queue: (0..3)
            .map(|id| {
                Track::from_music(nons_music_adapter_sdk::identity::MusicTrack {
                    title: id.to_string(),
                    aliases: vec![],
                    artist: String::new(),
                    artists: vec![],
                    album_reference: None,
                    album: String::new(),
                    duration_ms: 180_000,
                    cover: Default::default(),
                    reference: nons_music_adapter_sdk::identity::EntityRef {
                        source: "netease".to_string().try_into().unwrap(),
                        kind: nons_music_adapter_sdk::identity::EntityKind::Track,
                        id: (id).to_string().try_into().unwrap(),
                    },
                    associations: vec![],
                    lyric_identifiers: vec![],
                    unavailable_reason: None,
                })
                .unwrap()
            })
            .collect::<Vec<_>>()
            .into(),
        index: Some(index),
        position_ms,
        duration_ms: 180_000,
        repeat_mode: mode,
        status: PlaybackStatus::Playing,
        ..PlayerSnapshot::default()
    }
}

#[test]
fn saved_progress_survives_reopening_the_player_store() {
    let directory = crate::test_support::TestDir::new();
    let path = directory.0.join("player.sqlite3");
    let mut saved = snapshot(1, 42_000, RepeatMode::Off);
    saved.error = Some("old playback error".into());
    saved.media_error = Some("old media error".into());
    saved.actual_quality = Some("lossless".into());
    saved.revision = 7;
    let store = Store::open(&path).unwrap();
    store.save_player(&saved).unwrap();
    drop(store);
    let store = Store::open(&path).unwrap();
    let restored =
        restore_player(serde_json::from_str(&store.setting("player").unwrap().unwrap()).unwrap());
    assert_eq!(restored.index, Some(1));
    assert_eq!(restored.position_ms, 42_000);
    assert_eq!(restored.duration_ms, 180_000);
    assert_eq!(restored.status, PlaybackStatus::Stopped);
    assert_eq!(restored.revision, 0);
    assert!(restored.error.is_none());
    assert!(restored.media_error.is_none());
    assert!(restored.actual_quality.is_none());
}

#[test]
fn restored_progress_is_bounded_and_invalid_selection_is_cleared() {
    let restored = restore_player(snapshot(1, 200_000, RepeatMode::Off));
    assert_eq!(restored.position_ms, 180_000);
    let restored = restore_player(snapshot(3, 42_000, RepeatMode::Off));
    assert_eq!(restored.index, None);
    assert_eq!(restored.position_ms, 0);
    assert_eq!(restored.duration_ms, 0);
    let mut saved = snapshot(1, 42_000, RepeatMode::Off);
    Arc::make_mut(&mut saved.queue)[1].duration_ms = 0;
    let restored = restore_player(saved);
    assert_eq!(restored.duration_ms, 180_000);
    assert_eq!(restored.position_ms, 42_000);
}

#[test]
fn startup_autoplay_requires_enabled_setting_and_a_stopped_current_track() {
    let mut state = snapshot(1, 42_000, RepeatMode::Off);
    state.status = PlaybackStatus::Stopped;
    assert!(!should_autoplay_on_startup(&state));
    state.playback_options.autoplay = true;
    assert!(should_autoplay_on_startup(&state));
    state.index = None;
    assert!(!should_autoplay_on_startup(&state));
    state.index = Some(1);
    state.status = PlaybackStatus::Paused;
    assert!(!should_autoplay_on_startup(&state));
}

#[test]
fn fm_edits_end_session_and_late_batches_are_rejected() {
    for insert in [false, true] {
        let mut state = snapshot(1, 0, RepeatMode::Off);
        state.private_fm_session = Some(7);
        let new_track = state.queue[0].clone();
        if insert {
            state.insert_next(vec![new_track.clone()]).unwrap();
        } else {
            state.remove_track(0, &new_track.key).unwrap();
        }
        assert_eq!(state.private_fm_session, None);
        let original_len = state.queue.len();
        assert_eq!(
            state
                .append_private_fm(7, original_len, vec![new_track])
                .unwrap(),
            None
        );
        assert_eq!(state.queue.len(), original_len);
    }
}

#[test]
fn fm_append_preserves_playback_and_rejects_old_sessions() {
    let mut state = snapshot(1, 42_000, RepeatMode::Off);
    state.private_fm_session = Some(7);
    let mut track = state.queue[0].clone();
    track.key = "fresh".into();
    assert_eq!(
        state.append_private_fm(6, 3, vec![track.clone()]).unwrap(),
        None
    );
    assert_eq!(
        state.append_private_fm(7, 2, vec![track.clone()]).unwrap(),
        None
    );
    assert_eq!(
        state
            .append_private_fm(7, 3, vec![track.clone(), track])
            .unwrap(),
        Some(0)
    );
    assert_eq!(state.queue.len(), 4);
    assert_eq!(state.index, Some(1));
    assert_eq!(state.position_ms, 42_000);
    assert_eq!(state.private_fm_session, Some(7));
}

#[test]
fn fm_keeps_a_bounded_queue_across_repeated_refills() {
    let mut state = snapshot(1, 42_000, RepeatMode::Off);
    state.private_fm_session = Some(7);
    for id in 3..2003 {
        state.index = Some(state.queue.len() - 2);
        let current_key = state.current().unwrap().key.clone();
        let mut track = state.queue[0].clone();
        track.key = id.to_string();
        let len = state.queue.len();
        state.append_private_fm(7, len, vec![track]).unwrap();
        assert!(state.queue.len() <= 1000);
        assert_eq!(state.current().unwrap().key, current_key);
        assert_eq!(state.position_ms, 42_000);
    }
}

#[test]
fn previous_near_end_switches_track_instead_of_restarting_current() {
    let state = snapshot(1, 179_000, RepeatMode::Off);
    assert!(
        matches!(previous_command(&state), Some(Command::Jump(0))),
        "上一首必须选择队列中的前一首，不能 seek(0) 重播当前歌曲"
    );
}

#[test]
fn previous_selection_is_independent_of_position_status_and_repeat() {
    for mode in [RepeatMode::Off, RepeatMode::All, RepeatMode::One] {
        for position_ms in [0, 3000, 3001, 90_000, 179_000, 180_000] {
            for status in [
                PlaybackStatus::Loading,
                PlaybackStatus::Playing,
                PlaybackStatus::Paused,
                PlaybackStatus::Buffering,
            ] {
                let mut state = snapshot(2, position_ms, mode);
                state.status = status;
                assert!(matches!(previous_command(&state), Some(Command::Jump(1))));
            }
        }
    }
}

#[test]
fn previous_wraps_only_when_repeating_and_requires_current_track() {
    assert!(previous_command(&snapshot(0, 179_000, RepeatMode::Off)).is_none());
    for mode in [RepeatMode::All, RepeatMode::One] {
        assert!(matches!(
            previous_command(&snapshot(0, 179_000, mode)),
            Some(Command::Jump(2))
        ));
    }
    assert!(previous_command(&PlayerSnapshot::default()).is_none());
    let mut state = snapshot(0, 179_000, RepeatMode::All);
    state.queue = Arc::default();
    assert!(previous_command(&state).is_none());
    state = snapshot(3, 179_000, RepeatMode::All);
    assert!(previous_command(&state).is_none());
}

#[tokio::test]
async fn periodic_save_does_not_block_caller_and_coalesces_while_write_lock_is_held() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&dir.path().join("player.sqlite3")).unwrap());
    let in_flight = Arc::new(AtomicBool::new(false));
    let saved = snapshot(1, 12_345, RepeatMode::All);

    // Hold the SQLite write lock to simulate a long-running local library scan.
    let write_guard = store.write_conn().lock().unwrap();
    assert!(run::spawn_periodic_save(
        Arc::clone(&store),
        saved.clone(),
        &in_flight
    ));
    // A second tick while the first save is waiting must coalesce immediately.
    assert!(!run::spawn_periodic_save(
        Arc::clone(&store),
        saved.clone(),
        &in_flight
    ));
    drop(write_guard);

    let deadline = Instant::now() + Duration::from_secs(3);
    while in_flight.load(Ordering::Acquire) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!in_flight.load(Ordering::Acquire));
    let persisted: PlayerSnapshot =
        serde_json::from_str(&store.setting("player").unwrap().unwrap()).unwrap();
    assert_eq!(persisted.position_ms, 12_345);
    assert_eq!(persisted.repeat_mode, RepeatMode::All);
}
