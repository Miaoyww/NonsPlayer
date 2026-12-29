use super::*;

impl Actor {
    /// Switches the output device by opening/validating the real CPAL stream on the
    /// dedicated `OutputSink` thread first. Only commits `state.device_id` and SQLite after
    /// the switch succeeds; on failure, the previous stream remains active untouched.
    pub(super) async fn select_device(&mut self, id: Option<String>) -> AppResult<()> {
        let id = if cfg!(target_os = "android") {
            None
        } else {
            id
        };
        if self.state.device_id == id {
            return Ok(());
        }
        self.audio_engine.switch_device(id.clone())?;
        let encoded_id = serde_json::to_string(&id).map_err(|e| e.to_string())?;
        store_blocking(self.store.clone(), move |store| {
            store.set_setting("webAudioDevice", &encoded_id)
        })
        .await?;
        self.state.device_id = id;
        self.state.output_status = self.audio_engine.output_status();
        self.publish();
        Ok(())
    }
}
