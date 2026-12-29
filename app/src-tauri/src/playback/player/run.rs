use super::*;

impl Actor {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        app: tauri::AppHandle,
        store: Arc<Store>,
        http: Arc<crate::infrastructure::http::Http>,
        music: Arc<MusicService>,
        song_cache: Arc<crate::playback::song_cache::SongCache>,
        loudness: Arc<crate::playback::loudness::LoudnessService>,
        dsp_options: Arc<RwLock<crate::playback::native_audio::dsp::AudioDspOptions>>,
        transition_plan: Arc<RwLock<Option<crate::playback::native_audio::dsp::TransitionPlan>>>,
        current_dsp: crate::playback::native_audio::dsp::AudioDspOptions,
        history: Arc<PlaybackHistory>,
        shared: Arc<RwLock<Publication>>,
        sender: mpsc::Sender<Command>,
        events: broadcast::Sender<PlayerEvent>,
        state_watch: watch::Sender<Arc<PlayerState>>,
        progress_watch: watch::Sender<PlayerProgress>,
        cancel: CancellationToken,
        hwnd: isize,
        thumbar: AppResult<ThumbarControls>,
        media_cover_runtime: crate::infrastructure::covers::CoverRuntime,
    ) -> AppResult<Self> {
        let mut state = shared
            .read()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("playback.actor.restore_lock", error);
            })
            .map_err(|_| "播放状态不可用")?
            .snapshot
            .clone();
        let media = match MediaControls::new(
            hwnd,
            sender.clone(),
            Some(MediaCover {
                runtime: media_cover_runtime,
                app: app.clone(),
            }),
        ) {
            Ok(m) => Some(m),
            Err(e) => {
                log::error!(target: "nons::media", "operation=initialize reason={e}");
                state.media_error = Some(format!("系统媒体控制初始化失败：{e}"));
                None
            }
        };
        let thumbar = match thumbar {
            Ok(controls) => Some(controls),
            Err(error) => {
                log::error!(
                    target: "nons::media",
                    "operation=thumbar_initialize reason={error}"
                );
                state
                    .media_error
                    .get_or_insert_with(|| format!("任务栏媒体控制初始化失败：{error}"));
                None
            }
        };
        let prepared = Arc::new(Mutex::new(None::<Prepared>));
        let generation = Arc::new(AtomicU64::new(0));
        let mut audio_engine = AudioEngine::with_http(http)?;
        audio_engine.set_dsp_options(current_dsp.clone());
        if let Err(error) = audio_engine.configure(&state) {
            crate::infrastructure::diagnostics::warn("playback.restore.device", error);
            state.device_id = None;
            store.set_setting("webAudioDevice", "null")?;
            let _ = audio_engine.configure(&state);
        }
        state.output_status = audio_engine.output_status();
        let job_cancel = cancel.child_token();
        Ok(Self {
            audio_engine,
            selections: Default::default(),
            stream_overrides: Default::default(),
            app,
            store,
            history,
            music,
            song_cache,
            loudness,
            dsp_options,
            transition_plan,
            current_dsp,
            shared,
            sender,
            events,
            state_watch,
            progress_watch,
            cancel,
            job_cancel,
            state,
            media,
            thumbar,
            desired_playing: false,
            failed_keys: Default::default(),
            resource_retry: None,
            current_from_cache: false,
            current_cache_quality: None,
            current_provider_loudness: None,
            next_provider_loudness: None,
            generation,
            prepared,
            current_job: None,
            collection_job: None,
            collection_request: Default::default(),
            next_job: None,
            next_cache_job: None,
            next_cache_key: None,
            next_cache_running: Arc::new(AtomicBool::new(false)),
            next_attempt: None,
            next_attempts: 0,
            buffering_since: None,
            listen_last: Instant::now(),
            listen_pending_ms: 0,
            play_instance_id: uuid::Uuid::new_v4().to_string(),
            recorded_instance_id: None,
        })
    }

    pub(super) async fn run(mut self, mut receiver: mpsc::Receiver<Command>) {
        self.publish();
        let now = tokio::time::Instant::now();
        let mut poll_interval =
            tokio::time::interval_at(now + Duration::from_millis(20), Duration::from_millis(20));
        poll_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut tick_interval =
            tokio::time::interval_at(now + Duration::from_millis(250), Duration::from_millis(250));
        tick_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut save_interval =
            tokio::time::interval_at(now + Duration::from_secs(5), Duration::from_secs(5));
        save_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let save_running = Arc::new(AtomicBool::new(false));

        loop {
            tokio::select! {
                _ = self.cancel.cancelled() => break,
                command = receiver.recv() => {
                    match command {
                        Some(Command::Shutdown) | None => break,
                        Some(command) => {
                            if let Err(error) = self.command(command).await {
                                self.state.error = Some(error.to_string());
                                self.publish();
                            }
                        }
                    }
                }
                _ = poll_interval.tick() => {
                    if let Some(feedback) = self.audio_engine.poll() {
                        if let Err(error) = self.engine_feedback(feedback).await {
                            self.state.error = Some(error);
                            self.publish();
                        }
                    }
                }
                _ = tick_interval.tick() => {
                    self.tick().await;
                }
                _ = save_interval.tick() => {
                    spawn_periodic_save(self.store.clone(), self.state.clone(), &save_running);
                }
            }
        }
        self.flush_listening();
        self.cancel_jobs();
        self.audio_engine.shutdown();
        let snapshot = self.state.clone();
        let _ = store_blocking(self.store.clone(), move |store| {
            store.save_player(&snapshot)
        })
        .await
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("playback.persist.snapshot", error);
        });
    }
}

/// Persists the player snapshot off the actor loop with single-flight coalescing so long-running
/// SQLite writes (such as local library scans) never stall playback commands.
pub(super) fn spawn_periodic_save(
    store: Arc<Store>,
    snapshot: PlayerSnapshot,
    in_flight: &Arc<AtomicBool>,
) -> bool {
    if in_flight
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return false;
    }
    let guard = CacheTaskGuard(Arc::clone(in_flight));
    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        if let Err(error) = store.save_player(&snapshot) {
            crate::infrastructure::diagnostics::warn("playback.persist.periodic", error);
        }
    });
    true
}
