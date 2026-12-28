use super::*;

impl Actor {
    pub(super) async fn skip_failed(&mut self, error: String) -> AppResult<()> {
        let failed = self.state.current().cloned();
        if let Some(track) = &failed {
            self.failed_keys.insert(track.key.clone());
        }
        if self.desired_playing && self.state.private_fm_session.is_none() {
            if let Some(index) = next_available(&self.state, &self.failed_keys) {
                self.state.last_end_reason =
                    Some(nons_music_adapter_sdk::playback_report::PlaybackEndReason::Error);
                self.state.last_end_revision = self.state.revision;
                self.state.last_error_code = Some("playback_failed".into());
                self.load(index, true).await?;
                if let Some(track) = failed {
                    let _ = self
                        .app
                        .emit("playback-notice", skipped_notice(&track.title, &error));
                }
                return Ok(());
            }
        }
        self.desired_playing = false;
        self.state.last_end_reason =
            Some(nons_music_adapter_sdk::playback_report::PlaybackEndReason::Error);
        self.state.last_end_revision = self.state.revision;
        self.state.last_error_code = Some("playback_failed".into());
        self.state.status = PlaybackStatus::Stopped;
        self.state.error = Some(format!("没有后续可播放的歌曲：{error}"));
        self.publish();
        Ok(())
    }

    pub(super) fn stop_with_output_error(&mut self, error: String) -> AppResult<()> {
        self.cancel_jobs();
        self.audio_engine.stop()?;
        self.desired_playing = false;
        self.state.last_end_reason =
            Some(nons_music_adapter_sdk::playback_report::PlaybackEndReason::Error);
        self.state.last_end_revision = self.state.revision;
        self.state.last_error_code = Some("device_error".into());
        self.state.status = PlaybackStatus::Error;
        self.state.error = Some(error);
        self.publish();
        Ok(())
    }
}
