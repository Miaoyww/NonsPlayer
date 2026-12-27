use super::*;

impl Actor {
    pub(super) async fn select_device(&mut self, id: Option<String>) -> AppResult<()> {
        let id = if cfg!(target_os = "android") {
            None
        } else {
            id
        };
        self.cancel_preload().map_err(String::from)?;
        let previous = self.state.device_id.clone();
        let encoded_id = serde_json::to_string(&id).map_err(|e| e.to_string())?;
        store_blocking(self.store.clone(), move |store| {
            store.set_setting("webAudioDevice", &encoded_id)
        })
        .await?;
        self.state.device_id = id;
        let state_snapshot = self.state.clone();
        let changed = match self.audio_engine.configure(&state_snapshot) {
            Ok(changed) => changed,
            Err(error) => {
                self.state.device_id = previous.clone();
                let rollback = serde_json::to_string(&previous).map_err(|e| e.to_string())?;
                let _ = store_blocking(self.store.clone(), move |store| {
                    store.set_setting("webAudioDevice", &rollback)
                })
                .await;
                let _ = self.audio_engine.configure(&self.state);
                return Err(error);
            }
        };
        if changed {
            if let Err(error) = self.reload_current_after_device_change().await {
                self.state.device_id = previous.clone();
                let rollback = serde_json::to_string(&previous).map_err(|e| e.to_string())?;
                let _ = store_blocking(self.store.clone(), move |store| {
                    store.set_setting("webAudioDevice", &rollback)
                })
                .await;
                let _ = self.audio_engine.configure(&self.state);
                return Err(error);
            }
        }
        self.publish();
        Ok(())
    }

    pub(super) async fn default_device_changed(&mut self) -> AppResult<()> {
        if self.state.device_id.is_some() {
            return Ok(());
        }
        let Some(index) = self.state.index else {
            return Ok(());
        };
        if self.state.current().is_none() {
            return Ok(());
        }
        if !self.audio_engine.has_source() && self.current_job.is_none() {
            return Ok(());
        }
        log::info!(
            target: "nons::playback",
            "operation=playback_default_device_changed index={index} position_ms={} playing={}",
            self.state.position_ms,
            self.desired_playing
        );
        if let Err(error) = self.reload_current_after_device_change().await {
            return self.stop_with_output_error(error);
        }
        Ok(())
    }

    pub(super) async fn reload_current_after_device_change(&mut self) -> AppResult<()> {
        if !self.audio_engine.has_source() && self.current_job.is_none() {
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
        self.load_at_internal(index, playing, position, false).await
    }
}
