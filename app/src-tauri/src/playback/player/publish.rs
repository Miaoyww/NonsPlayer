use super::*;

impl Actor {
    pub(super) fn seek(&mut self, ms: u64) -> TypedResult<()> {
        if self.state.current().is_none() || self.state.duration_ms == 0 {
            return Err(AppError::InvalidInput("当前歌曲尚不可定位".into()));
        }
        let ms = ms.min(self.state.duration_ms);
        self.state.position_ms = ms;
        if !matches!(
            self.state.status,
            PlaybackStatus::Stopped | PlaybackStatus::Error
        ) && self.current_job.is_none()
            && self.audio_engine.has_source()
        {
            // In-place seek keeps the CPAL stream, HTTP connection, and preloaded next track intact.
            self.audio_engine.seek(ms).map_err(AppError::Playback)?;
        }
        self.publish();
        Ok(())
    }

    pub(super) fn publish(&mut self) {
        self.update_media();
        if let Ok(mut shared) = self.shared.write().inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("playback.publish.state_lock", error);
        }) {
            let (state, queue, progress) = shared.update(&self.state);
            if let Some(queue) = queue {
                let queue_arc = Arc::new(queue);
                let _ = self.events.send(PlayerEvent::Queue(queue_arc.clone()));
                let _ = self
                    .app
                    .emit("player-queue", queue_arc.as_ref())
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn("playback.queue.emit", error);
                    });
            }
            let state_arc = Arc::new(state);
            let _ = self.state_watch.send(state_arc.clone());
            let _ = self.events.send(PlayerEvent::State(state_arc.clone()));
            let _ = self
                .app
                .emit("player-state", state_arc.as_ref())
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("playback.state.emit", error);
                });
            if let Some(progress) = progress {
                let _ = self.progress_watch.send(progress.clone());
                let _ = self.events.send(PlayerEvent::Progress(progress.clone()));
                let _ = self
                    .app
                    .emit("player-progress", progress)
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn("playback.progress.emit", error);
                    });
            }
        }
    }

    pub(super) fn update_media(&mut self) {
        let mut failure = None;
        if let Some(media) = &mut self.media {
            if let Err(error) = media.update(&self.state) {
                failure = Some(format!("系统媒体信息同步失败：{error}"));
            }
        }
        if let Some(thumbar) = &mut self.thumbar {
            if let Err(error) = thumbar.update(&self.state) {
                failure.get_or_insert_with(|| format!("任务栏媒体控制同步失败：{error}"));
            }
        }
        match failure {
            Some(message) => {
                if self.state.media_error.as_ref() != Some(&message) {
                    log::error!(
                        target: "nons::media",
                        "operation=update revision={} status={:?} track_key={} reason={message}",
                        self.state.revision,
                        self.state.status,
                        self.state.current().map_or("-", |track| track.key.as_str()),
                    );
                }
                self.state.media_error = Some(message);
            }
            None => {
                let recovered = self.state.media_error.as_deref().is_some_and(|message| {
                    message.starts_with("系统媒体信息同步失败：")
                        || message.starts_with("任务栏媒体控制同步失败：")
                });
                if recovered {
                    self.state.media_error = None;
                    log::info!(target: "nons::media", "operation=update outcome=recovered");
                }
            }
        }
    }
}
