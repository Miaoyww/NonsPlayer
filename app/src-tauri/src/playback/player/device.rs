use super::*;

impl Actor {
    pub(super) fn select_device(&mut self, id: Option<String>) -> AppResult<()> {
        let id = if cfg!(target_os = "android") {
            None
        } else {
            id
        };
        {
            if let Some(job) = self.next_job.take() {
                job.abort();
            }
            self.prepared.lock().map_err(|_| "预加载状态不可用")?.take();
            self.audio_engine.cancel_preload(&self.app)?;
            self.next_attempt = None;
            self.next_attempts = 0;
        }
        let previous = self.state.device_id.clone();
        self.store.set_setting(
            "webAudioDevice",
            &serde_json::to_string(&id).map_err(|e| e.to_string())?,
        )?;
        self.state.device_id = id;
        let changed = match self.audio_engine.configure(&self.state) {
            Ok(changed) => changed,
            Err(error) => {
                self.state.device_id = previous.clone();
                self.store.set_setting(
                    "webAudioDevice",
                    &serde_json::to_string(&previous).map_err(|e| e.to_string())?,
                )?;
                let _ = self.audio_engine.configure(&self.state);
                return Err(error);
            }
        };
        if changed {
            if let Err(error) = self.reload_current_after_device_change() {
                self.state.device_id = previous.clone();
                self.store.set_setting(
                    "webAudioDevice",
                    &serde_json::to_string(&previous).map_err(|e| e.to_string())?,
                )?;
                let _ = self.audio_engine.configure(&self.state);
                return Err(error);
            }
        }
        self.audio_engine.emit(&self.app)?;
        self.publish();
        return Ok(());
    }

    pub(super) fn default_device_changed(&mut self) -> AppResult<()> {
        if self.state.device_id.is_some() {
            return Ok(());
        }
        let Some(index) = self.state.index else {
            return Ok(());
        };
        if self.state.current().is_none() {
            return Ok(());
        }
        if self.audio_engine.control().source.is_none() && self.current_job.is_none() {
            return Ok(());
        }
        log::info!(
            target: "nons::playback",
            "operation=playback_default_device_changed index={index} position_ms={} playing={}",
            self.state.position_ms,
            self.desired_playing
        );
        if let Err(error) = self.reload_current_after_device_change() {
            return self.stop_with_output_error(error);
        }
        Ok(())
    }

    pub(super) fn reload_current_after_device_change(&mut self) -> AppResult<()> {
        if self.audio_engine.control().source.is_none() && self.current_job.is_none() {
            return Ok(());
        }
        let Some(index) = self.state.index else {
            return Ok(());
        };
        if self.state.current().is_none() {
            return Ok(());
        }
        let position = self.state.position_ms;
        let playing = self.desired_playing;
        log::info!(
            target: "nons::playback",
            "operation=playback_device_reload index={index} position_ms={position} playing={playing}"
        );
        self.load_at_internal(index, playing, position, false)
    }
}
