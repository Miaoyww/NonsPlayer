use super::*;

impl Actor {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        app: tauri::AppHandle,
        store: Arc<Store>,
        music: Arc<MusicService>,
        song_cache: Arc<crate::playback::song_cache::SongCache>,
        history: Arc<PlaybackHistory>,
        shared: Arc<RwLock<Publication>>,
        sender: SyncSender<Command>,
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
        let mut audio_engine = super::super::engine::create(sender.clone())?;
        if let Err(error) = audio_engine.configure(&state) {
            crate::infrastructure::diagnostics::warn("playback.restore.device", error);
            state.device_id = None;
            store.set_setting("webAudioDevice", "null")?;
            audio_engine.configure(&state)?;
        }
        Ok(Self {
            audio_engine,
            selections: Default::default(),
            stream_overrides: Default::default(),
            app,
            store,
            history,
            music,
            song_cache,
            shared,
            sender,
            state,
            media,
            thumbar,
            desired_playing: false,
            failed_keys: Default::default(),
            resource_retry: None,
            current_from_cache: false,
            current_cache_quality: None,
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
            last_tick: Instant::now(),
            last_save: Instant::now(),
            listen_last: Instant::now(),
            listen_pending_ms: 0,
            play_instance_id: uuid::Uuid::new_v4().to_string(),
            recorded_instance_id: None,
        })
    }

    pub(super) fn run(&mut self, receiver: Receiver<Command>) {
        self.publish();
        loop {
            match receiver.recv_timeout(Duration::from_millis(20)) {
                Ok(Command::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Ok(command) => {
                    if let Err(error) = self.command(command) {
                        self.state.error = Some(error);
                        self.publish();
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if let Some(feedback) = self.audio_engine.poll() {
                if let Err(error) = self.engine_feedback(feedback) {
                    self.state.error = Some(error);
                    self.publish();
                }
            }
            if self.last_tick.elapsed() >= Duration::from_millis(250) {
                self.tick();
                self.last_tick = Instant::now();
            }
            if self.last_save.elapsed() >= Duration::from_secs(5) {
                if let Err(e) = self.store.save_player(&self.state) {
                    self.state.error = Some(format!("播放记录保存失败：{e}"));
                    self.publish();
                }
                self.last_save = Instant::now();
            }
        }
        self.flush_listening();
        self.cancel_jobs();
        let _ = (self.store.save_player(&self.state)).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("playback.persist.snapshot", error);
        });
    }
}
