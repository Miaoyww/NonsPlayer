//! FFmpeg decoding and shared-mode device output, controlled by the playback actor.
//!
//! - Control plane interacts via lock-free atomics and `ArrayQueue` commands/telemetry.
//! - HTTP streaming uses a shared `Http` client pool with bounded in-memory prefetching.
//! - CPAL stream ownership, Windows COM (MTA), endpoint notifications, debounced hot-plug
//!   handling, and device-only recovery live on the dedicated `OutputSink` thread.
//! - Decode plane performs in-place `AudioReader::seek` + `Resampler::flush` without tearing
//!   down the CPAL output stream or dropping the preloaded next track.
//! - Decoder teardown (`thread.join()`) is offloaded to a dedicated `DecoderReaper` thread.

mod buffer;
mod decoder;
mod default_device;
pub(crate) mod dsp;
mod http_stream;
mod mixer;
mod output;
mod output_bridge;
mod wasapi_exclusive;

use crate::infrastructure::http::Http;
use crate::model::{AppResult, AudioOutputMode, AudioOutputStatus, PlayerSnapshot, ResolvedTrack};
use cpal::{traits::DeviceTrait, FromSample, Sample, SampleFormat, SizedSample};
use decoder::{Decoder, DecoderReaper};
pub(crate) use decoder::{PendingDecoder, SourceAudioFormat};
use dsp::{AudioDspOptions, CrossfadeCurve, DspSnapshot, TransitionPlan};
pub(crate) use http_stream::HttpStreamContext;
use mixer::{Mixer, RtCommand, RtState, RtTransitionPlan, Voice};
use output::{OutputEvent, OutputSink, SwitchOutcome};
use output_bridge::{OutputBridge, OutputConsumer};
use std::{
    sync::{atomic::Ordering, Arc},
    time::{Duration, Instant},
};

#[cfg(windows)]
pub(crate) use default_device::{default_output_device_id, ComScope};
pub(crate) use output::output_devices;

pub(crate) type Resource = Option<Arc<crate::music::manager::ResourceTicket>>;

const REBUFFER_MS: u32 = 300;
const OUTPUT_STALL_TIMEOUT: Duration = Duration::from_millis(1200);

#[derive(Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OutputDevice {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FeedbackKind {
    Playing,
    Paused,
    Buffering,
    Progress,
    Ended,
    Error,
    Transition,
    TransitionEnd,
    HandoffReady,
    PreloadError,
    OutputStalled,
    DeviceError,
    OutputStatus,
}

#[derive(Clone, Debug)]
pub(crate) struct Feedback {
    pub kind: FeedbackKind,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub error: Option<String>,
    pub retryable: bool,
    pub next_voice_id: Option<u64>,
    pub output_status: Option<AudioOutputStatus>,
}

struct Session {
    rt: Arc<RtState>,
    output_bridge: Option<OutputBridge>,
    /// Kept only when no output stream is currently attached (e.g. unit tests).
    #[cfg_attr(not(test), allow(dead_code))]
    detached_mixer: Option<Mixer>,
    decoders: Vec<(u64, Decoder)>,
    rate: u32,
    channels: usize,
    drained_at: Option<Instant>,
}

impl Session {
    fn drain_retired(&mut self, reaper: &DecoderReaper) {
        self.rt.drain_retired_dsp();
        self.rt.drain_retired_transition();
        for voice in self.rt.drain_retired() {
            voice.buffer.stop();
            drop(voice);
        }
        let mut i = 0;
        while i < self.decoders.len() {
            if self.decoders[i].1.buffer.stop.load(Ordering::Acquire) {
                let (_, decoder) = self.decoders.swap_remove(i);
                reaper.reap(decoder);
            } else {
                i += 1;
            }
        }
    }

    fn buffer_for(&self, voice_id: u64) -> Option<Arc<buffer::Buffer>> {
        self.decoders
            .iter()
            .find(|(id, _)| *id == voice_id)
            .map(|(_, decoder)| Arc::clone(&decoder.buffer))
    }

    fn decoder_for(&self, voice_id: u64) -> Option<&Decoder> {
        self.decoders
            .iter()
            .find(|(id, _)| *id == voice_id)
            .map(|(_, decoder)| decoder)
    }

    fn teardown_with(mut self, reaper: &DecoderReaper) {
        if let Some(mut bridge) = self.output_bridge.take() {
            bridge.shutdown();
        }
        for (_, decoder) in &self.decoders {
            decoder.buffer.stop();
        }
        self.detached_mixer.take();
        for voice in self.rt.drain_retired() {
            voice.buffer.stop();
            drop(voice);
        }
        for (_, decoder) in self.decoders.drain(..) {
            reaper.reap(decoder);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(mut bridge) = self.output_bridge.take() {
            bridge.shutdown();
        }
        for (_, decoder) in &self.decoders {
            decoder.buffer.stop();
        }
        self.detached_mixer.take();
        for voice in self.rt.drain_retired() {
            voice.buffer.stop();
            drop(voice);
        }
    }
}

pub(crate) struct AudioEngine {
    session: Option<Session>,
    output: Option<OutputSink>,
    http: Option<Arc<Http>>,
    reaper: DecoderReaper,
    device_id: Option<String>,
    exclusive_mode: bool,
    output_status: AudioOutputStatus,
    exclusive_suspended: bool,
    fades: bool,
    crossfade_ms: u32,
    crossfade_curve: CrossfadeCurve,
    dsp_options: AudioDspOptions,
    dsp_bypass: bool,
    current_loudness_gain: f32,
    next_loudness_gain: f32,
    use_system_proxy: bool,
    playing: bool,
    volume: f64,
    current_voice_id: Option<u64>,
    current_cue_start_ms: u64,
    current_source_format: Option<SourceAudioFormat>,
    next_voice_id: Option<u64>,
    next_cue_start_ms: u64,
    next_source_format: Option<SourceAudioFormat>,
    voice_id_seq: u64,
    last_status: Option<FeedbackKind>,
    last_progress: Instant,
    last_consumed: u64,
    last_consumed_at: Instant,
    waiting_for_device: bool,
    #[cfg(test)]
    stream_opens: u64,
}

impl AudioEngine {
    #[cfg(test)]
    pub fn new() -> AppResult<Self> {
        Ok(Self::new_inner(None))
    }

    pub fn with_http(http: Arc<Http>) -> AppResult<Self> {
        Ok(Self::new_inner(Some(http)))
    }

    fn new_inner(http: Option<Arc<Http>>) -> Self {
        Self {
            session: None,
            output: None,
            http,
            reaper: DecoderReaper::start(),
            device_id: None,
            exclusive_mode: false,
            output_status: AudioOutputStatus::default(),
            exclusive_suspended: false,
            fades: false,
            crossfade_ms: 0,
            crossfade_curve: CrossfadeCurve::EqualPower,
            dsp_options: AudioDspOptions::default(),
            dsp_bypass: false,
            current_loudness_gain: 1.0,
            next_loudness_gain: 1.0,
            use_system_proxy: true,
            playing: false,
            volume: 0.8,
            current_voice_id: None,
            current_cue_start_ms: 0,
            current_source_format: None,
            next_voice_id: None,
            next_cue_start_ms: 0,
            next_source_format: None,
            voice_id_seq: 1,
            last_status: None,
            last_progress: Instant::now(),
            last_consumed: 0,
            last_consumed_at: Instant::now(),
            waiting_for_device: false,
            #[cfg(test)]
            stream_opens: 0,
        }
    }

    fn ensure_output(&mut self) -> &OutputSink {
        self.output.get_or_insert_with(OutputSink::start)
    }

    pub fn http_context(&self) -> HttpStreamContext {
        if let Some(http) = &self.http {
            HttpStreamContext::new(http.clone(), self.use_system_proxy)
        } else {
            #[cfg(test)]
            {
                HttpStreamContext::fallback(self.use_system_proxy)
            }
            #[cfg(not(test))]
            {
                let http = Arc::new(Http::new().expect("audio HTTP client initialization"));
                HttpStreamContext::new(http, self.use_system_proxy)
            }
        }
    }

    pub fn is_exclusive_enabled(&self) -> bool {
        cfg!(windows) && self.exclusive_mode
    }

    pub fn output_status(&self) -> AudioOutputStatus {
        self.output_status.clone()
    }

    /// Immediately releases any active WASAPI exclusive stream (e.g. before system audio capture).
    pub fn release_exclusive_now(&mut self) {
        if let Some(output) = &self.output {
            if output.suspend_exclusive() {
                self.exclusive_suspended = true;
            }
        }
    }

    fn alloc_voice_id(&mut self) -> u64 {
        let id = self.voice_id_seq;
        self.voice_id_seq = self.voice_id_seq.wrapping_add(1).max(1);
        id
    }

    pub fn has_source(&self) -> bool {
        self.current_voice_id.is_some()
    }

    pub fn next_voice_id(&self) -> Option<u64> {
        self.next_voice_id
    }

    pub fn configure(&mut self, state: &PlayerSnapshot) -> AppResult<bool> {
        self.fades = state.playback_options.fades;
        self.crossfade_ms = if state.playback_options.crossfade {
            state
                .playback_options
                .crossfade_ms
                .clamp(0, dsp::MAX_CROSSFADE_MS)
        } else {
            0
        };
        self.crossfade_curve = state.playback_options.crossfade_curve;
        self.use_system_proxy = state.playback_options.stream_use_system_proxy;
        if let Some(session) = &self.session {
            session.rt.set_options(self.fades, self.crossfade_ms);
            session.rt.set_crossfade_curve(self.crossfade_curve);
        }
        let target_exclusive = cfg!(windows) && state.playback_options.exclusive_mode;
        let device_changed = self.device_id != state.device_id;
        let exclusive_changed = self.exclusive_mode != target_exclusive;
        if device_changed || exclusive_changed {
            let source_format = self.current_source_format;
            let outcome = self.ensure_output().switch_device(
                state.device_id.clone(),
                target_exclusive,
                source_format,
            )?;
            self.device_id = state.device_id.clone();
            self.exclusive_mode = target_exclusive;
            self.waiting_for_device = false;
            self.last_consumed_at = Instant::now();
            match outcome {
                SwitchOutcome::Unchanged(status) | SwitchOutcome::Rebound(status) => {
                    self.output_status = status;
                }
            }
        }
        Ok(device_changed || exclusive_changed)
    }

    /// Switches output device by opening and validating the real stream on the
    /// `OutputSink` thread once. Decoders, HTTP streams, and `ResourceTicket` leases
    /// remain untouched even when the target device uses a different sample rate or channels.
    pub fn switch_device(&mut self, device_id: Option<String>) -> AppResult<()> {
        let exclusive = self.exclusive_mode;
        let source_format = self.current_source_format;
        let outcome =
            self.ensure_output()
                .switch_device(device_id.clone(), exclusive, source_format)?;
        self.device_id = device_id;
        self.waiting_for_device = false;
        self.last_consumed_at = Instant::now();
        match outcome {
            SwitchOutcome::Unchanged(status) | SwitchOutcome::Rebound(status) => {
                self.output_status = status;
            }
        }
        Ok(())
    }

    pub fn cancel_preload(&mut self) -> AppResult<()> {
        let expected = self.next_voice_id.take();
        self.next_source_format = None;
        if let Some(session) = &mut self.session {
            if let Some(expected_id) = expected {
                let _ = session
                    .rt
                    .push_command(RtCommand::CancelNext { expected_id });
                if let Some(mixer) = session.detached_mixer.as_mut() {
                    mixer.apply_pending();
                    mixer.publish_telemetry();
                }
                if let Some(buffer) = session.buffer_for(expected_id) {
                    buffer.stop();
                }
            }
            session.drain_retired(&self.reaper);
        }
        Ok(())
    }

    fn dsp_snapshot(&self) -> Box<DspSnapshot> {
        let mut snapshot = DspSnapshot::from_options(&self.dsp_options);
        if self.dsp_bypass {
            snapshot.enabled = false;
        }
        Box::new(snapshot)
    }

    fn push_dsp_snapshot(&mut self) {
        if self.session.is_none() {
            return;
        }
        let snapshot = self.dsp_snapshot();
        if let Some(session) = &mut self.session {
            let _ = session.rt.push_command(RtCommand::SetDsp(snapshot));
            if let Some(mixer) = session.detached_mixer.as_mut() {
                mixer.apply_pending();
            }
            session.rt.drain_retired_dsp();
        }
    }

    pub fn set_dsp_options(&mut self, options: AudioDspOptions) {
        self.dsp_options = options;
        self.push_dsp_snapshot();
    }

    pub fn set_dsp_bypass(&mut self, bypass: bool) {
        if self.dsp_bypass == bypass {
            return;
        }
        self.dsp_bypass = bypass;
        self.push_dsp_snapshot();
    }

    pub fn set_current_loudness_gain(&mut self, gain: f32) {
        self.current_loudness_gain = gain;
        if let (Some(voice_id), Some(session)) = (self.current_voice_id, self.session.as_mut()) {
            let _ = session
                .rt
                .push_command(RtCommand::SetVoiceGain { voice_id, gain });
            if let Some(mixer) = session.detached_mixer.as_mut() {
                mixer.apply_pending();
            }
        }
    }

    pub fn set_next_loudness_gain(&mut self, gain: f32) {
        self.next_loudness_gain = gain;
        if let (Some(voice_id), Some(session)) = (self.next_voice_id, self.session.as_mut()) {
            let _ = session
                .rt
                .push_command(RtCommand::SetVoiceGain { voice_id, gain });
            if let Some(mixer) = session.detached_mixer.as_mut() {
                mixer.apply_pending();
            }
        }
    }

    pub fn set_transition_plan(&mut self, plan: &TransitionPlan) -> AppResult<()> {
        let (Some(current_id), Some(next_id)) = (self.current_voice_id, self.next_voice_id) else {
            return Err("当前没有可用于过渡的下一首预加载音源".into());
        };
        let Some(session) = self.session.as_mut() else {
            return Err("当前音频尚未启动".into());
        };
        let rt_plan = Box::new(RtTransitionPlan {
            current_id,
            next_id,
            target_ms: plan.target_ms,
            overlap_ms: plan.overlap_ms,
            curve: plan.curve,
            out_gain: dsp::db_to_linear(plan.out_gain_db),
            in_gain: dsp::db_to_linear(plan.in_gain_db),
            out_eq: plan.out_eq,
            in_eq: plan.in_eq,
        });
        session
            .rt
            .push_command(RtCommand::SetTransition(rt_plan))
            .map_err(|_| "音频过渡队列已满")?;
        if let Some(mixer) = session.detached_mixer.as_mut() {
            mixer.apply_pending();
        }
        session.rt.drain_retired_transition();
        Ok(())
    }

    pub fn clear_transition_plan(&mut self) {
        if let Some(session) = self.session.as_mut() {
            let _ = session.rt.push_command(RtCommand::ClearTransition);
            if let Some(mixer) = session.detached_mixer.as_mut() {
                mixer.apply_pending();
            }
            session.rt.drain_retired_transition();
        }
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub fn prepare(
        &mut self,
        resolved: ResolvedTrack,
        resource: Resource,
        generation: u64,
    ) -> AppResult<u64> {
        self.prepare_with_cue(resolved, resource, generation, 0)
    }

    pub fn prepare_with_cue(
        &mut self,
        resolved: ResolvedTrack,
        resource: Resource,
        generation: u64,
        cue_offset_ms: u64,
    ) -> AppResult<u64> {
        self.prepare_pending_with_cue(resolved, resource, generation, cue_offset_ms, None)?
            .ok_or_else(|| "下一首格式与当前独占输出不一致".into())
    }

    /// Preloads the next track. In exclusive mode, if the next track negotiates a different
    /// hardware sample rate or channel count, returns `Ok(None)` so crossfade/preload is skipped
    /// and the stream cleanly switches sample rate once the current track ends.
    pub fn prepare_pending_with_cue(
        &mut self,
        resolved: ResolvedTrack,
        resource: Resource,
        generation: u64,
        cue_offset_ms: u64,
        pending: Option<PendingDecoder>,
    ) -> AppResult<Option<u64>> {
        self.cancel_preload()?;
        if !self.ready_to_prepare() {
            return Err("音频过渡尚未完成".into());
        }
        if let Some(resource) = &resource {
            resource
                .check(generation)
                .map_err(|error| error.to_string())?;
        }
        let next_source_format = pending.as_ref().map(|p| p.source_format);
        if self.is_exclusive_enabled() {
            if let Some(source_format) = next_source_format {
                let device_id = self.device_id.clone();
                let (cur_rate, cur_channels) = self
                    .session
                    .as_ref()
                    .map(|s| (s.rate, s.channels))
                    .ok_or("当前音频尚未启动")?;
                if let Ok(probed) =
                    self.ensure_output()
                        .probe_format(device_id, true, Some(source_format))
                {
                    if probed.rate != cur_rate || probed.channels != cur_channels {
                        log::info!(
                            target: "nons::audio",
                            "operation=playback.wasapi_exclusive.skip_crossfade current_rate={cur_rate} next_rate={} current_ch={cur_channels} next_ch={}",
                            probed.rate,
                            probed.channels
                        );
                        drop(pending);
                        return Ok(None);
                    }
                }
            }
        }
        let voice_id = self.alloc_voice_id();
        let http_context = self.http_context();
        let session = self.session.as_mut().ok_or("当前音频尚未启动")?;
        let decoder = match pending {
            Some(pending) => pending.activate(session.rate, session.channels, cue_offset_ms)?,
            None => Decoder::spawn_with_resource(
                resolved.clone(),
                session.rate,
                session.channels,
                cue_offset_ms,
                resource.clone(),
                generation,
                http_context,
            )?,
        };
        let cue_start_ms = resolved.track.cue().map_or(0, |cue| cue.start_ms);
        let voice = Voice::with_gain(
            voice_id,
            decoder.buffer.clone(),
            cue_start_ms.saturating_add(cue_offset_ms),
            cue_start_ms,
            self.next_loudness_gain,
        );
        if session.rt.push_command(RtCommand::SetNext(voice)).is_err() {
            self.reaper.reap(decoder);
            return Err("音频过渡队列已满".into());
        }
        if let Some(mixer) = session.detached_mixer.as_mut() {
            mixer.apply_pending();
            mixer.publish_telemetry();
        }
        session.decoders.push((voice_id, decoder));
        self.next_voice_id = Some(voice_id);
        self.next_cue_start_ms = cue_start_ms;
        self.next_source_format = next_source_format;
        Ok(Some(voice_id))
    }

    pub fn promote(&mut self) -> AppResult<()> {
        let next_id = self.next_voice_id.take().ok_or("下一首音频尚未准备")?;
        self.current_voice_id = Some(next_id);
        self.current_cue_start_ms = self.next_cue_start_ms;
        self.current_source_format = self.next_source_format.take();
        self.current_loudness_gain = self.next_loudness_gain;
        self.next_loudness_gain = 1.0;
        self.last_status = None;
        self.last_consumed = 0;
        self.last_consumed_at = Instant::now();
        if let Some(session) = &mut self.session {
            session.drained_at = None;
        }
        Ok(())
    }

    pub fn promote_at_end(&mut self) -> AppResult<()> {
        let next_id = self.next_voice_id.take().ok_or("下一首音频尚未准备")?;
        {
            let session = self.session.as_mut().ok_or("当前音频尚未启动")?;
            if let Some(mixer) = session.detached_mixer.as_mut() {
                let promoted = mixer
                    .promote_at_end(Some(next_id))
                    .ok_or("下一首音频尚未准备好交接")?;
                if promoted != next_id {
                    return Err("预加载音频状态已变化".into());
                }
                mixer.publish_telemetry();
            } else {
                session
                    .rt
                    .push_command(RtCommand::PromoteAtEnd {
                        expected_id: next_id,
                    })
                    .map_err(|_| "音频交接队列已满")?;
            }
            session.drained_at = None;
            session.drain_retired(&self.reaper);
        }
        self.current_voice_id = Some(next_id);
        self.current_cue_start_ms = self.next_cue_start_ms;
        self.current_source_format = self.next_source_format.take();
        self.current_loudness_gain = self.next_loudness_gain;
        self.next_loudness_gain = 1.0;
        self.last_status = None;
        self.last_progress = Instant::now();
        self.last_consumed = 0;
        self.last_consumed_at = Instant::now();
        Ok(())
    }

    pub fn retire(&mut self) -> AppResult<()> {
        if let Some(session) = &mut self.session {
            let _ = session.rt.push_command(RtCommand::RetireOutgoing);
            if let Some(mixer) = session.detached_mixer.as_mut() {
                mixer.apply_pending();
                mixer.publish_telemetry();
            }
            session.drain_retired(&self.reaper);
        }
        Ok(())
    }

    pub fn ready_to_prepare(&mut self) -> bool {
        self.next_voice_id.is_none()
            && self.session.as_ref().is_some_and(|session| {
                !session.rt.has_outgoing.load(Ordering::Acquire)
                    && session.rt.next_id.load(Ordering::Acquire) == 0
            })
    }

    pub fn stop(&mut self) -> AppResult<()> {
        if let Some(output) = &self.output {
            output.close();
        }
        if let Some(session) = self.session.take() {
            session.teardown_with(&self.reaper);
        }
        self.current_voice_id = None;
        self.current_cue_start_ms = 0;
        self.current_source_format = None;
        self.next_voice_id = None;
        self.next_cue_start_ms = 0;
        self.next_source_format = None;
        self.playing = false;
        self.exclusive_suspended = false;
        self.waiting_for_device = false;
        self.last_status = None;
        self.last_consumed = 0;
        self.last_consumed_at = Instant::now();
        Ok(())
    }

    /// Requests a non-blocking rebind on the dedicated `OutputSink` thread.
    pub fn recover_output(&mut self) -> AppResult<()> {
        self.last_consumed_at = Instant::now();
        self.ensure_output().request_rebind();
        Ok(())
    }

    #[cfg(test)]
    #[allow(dead_code, clippy::too_many_arguments)]
    pub fn load(
        &mut self,
        resolved: ResolvedTrack,
        resource: Resource,
        generation: u64,
        position_ms: u64,
        playing: bool,
        volume: f64,
    ) -> AppResult<()> {
        self.load_with_pending(
            resolved,
            resource,
            generation,
            position_ms,
            playing,
            volume,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn load_with_pending(
        &mut self,
        resolved: ResolvedTrack,
        resource: Resource,
        generation: u64,
        position_ms: u64,
        playing: bool,
        volume: f64,
        pending: Option<PendingDecoder>,
    ) -> AppResult<()> {
        if let Some(resource) = &resource {
            resource
                .check(generation)
                .map_err(|error| error.to_string())?;
        }
        self.waiting_for_device = false;
        self.exclusive_suspended = false;
        self.load_internal(
            resolved,
            resource,
            generation,
            position_ms,
            playing,
            volume,
            pending,
        )
    }

    /// Performs an in-place seek on the active decoder WITHOUT tearing down the CPAL
    /// stream, reconnecting HTTP (when within buffer), or dropping the preloaded next track.
    pub fn seek(&mut self, position_ms: u64) -> AppResult<()> {
        let current_id = self.current_voice_id.ok_or("当前音频尚未启动")?;
        let target_ms = self.current_cue_start_ms.saturating_add(position_ms);
        let session = self.session.as_mut().ok_or("当前音频尚未启动")?;
        let decoder = session.decoder_for(current_id).ok_or("当前解码器不可用")?;
        decoder.seek(target_ms);
        let _ = session.rt.push_command(RtCommand::NotifySeek { target_ms });
        if let Some(bridge) = session.output_bridge.as_ref() {
            bridge.pipe().notify_seek();
        }
        session
            .rt
            .current_position_ms
            .store(target_ms, Ordering::Release);
        session.rt.current_finished.store(false, Ordering::Release);
        if let Some(mixer) = session.detached_mixer.as_mut() {
            mixer.apply_pending();
            mixer.publish_telemetry();
        }
        session.drained_at = None;
        self.last_consumed = 0;
        self.last_consumed_at = Instant::now();
        Ok(())
    }

    pub fn intent(&mut self, playing: bool, volume: f64) -> AppResult<()> {
        let resuming = !self.playing && playing;
        self.playing = playing;
        self.volume = volume;
        if resuming {
            self.last_consumed_at = Instant::now();
            if self.exclusive_suspended {
                let source_format = self.current_source_format;
                self.exclusive_suspended = false;
                if let Some(output) = self.output.as_ref() {
                    match output.resume_exclusive(source_format) {
                        Ok(SwitchOutcome::Unchanged(status) | SwitchOutcome::Rebound(status)) => {
                            self.output_status = status;
                        }
                        Err(error) => {
                            crate::infrastructure::diagnostics::warn(
                                "playback.wasapi_exclusive.resume",
                                error,
                            );
                        }
                    }
                }
            }
        }
        if let Some(session) = &mut self.session {
            session.rt.set_intent(playing, volume as f32);
            if let Some(mixer) = session.detached_mixer.as_mut() {
                mixer.apply_pending();
                mixer.publish_telemetry();
            }
            session.drained_at = None;
        }
        Ok(())
    }

    fn drain_output_events(&mut self) -> Option<Feedback> {
        let events = self.output.as_ref()?.events.clone();
        while let Some(event) = events.pop() {
            match event {
                OutputEvent::Waiting => {
                    self.waiting_for_device = true;
                    self.last_consumed_at = Instant::now();
                }
                OutputEvent::Rebound => {
                    self.waiting_for_device = false;
                    self.last_consumed_at = Instant::now();
                }
                OutputEvent::DeviceUnavailable { error } => {
                    self.waiting_for_device = false;
                    let position_ms = self
                        .session
                        .as_ref()
                        .map_or(0, |s| s.rt.current_position_ms.load(Ordering::Acquire));
                    return Some(Feedback {
                        kind: FeedbackKind::DeviceError,
                        position_ms,
                        duration_ms: 0,
                        error: Some(error),
                        retryable: false,
                        next_voice_id: None,
                        output_status: None,
                    });
                }
                OutputEvent::StatusChanged(status) => {
                    self.output_status = status.clone();
                    return Some(Feedback {
                        kind: FeedbackKind::OutputStatus,
                        position_ms: 0,
                        duration_ms: 0,
                        error: None,
                        retryable: false,
                        next_voice_id: None,
                        output_status: Some(status),
                    });
                }
            }
        }
        None
    }

    pub fn poll(&mut self) -> Option<Feedback> {
        if let Some(feedback) = self.drain_output_events() {
            return Some(feedback);
        }
        let session = self.session.as_mut()?;
        session.drain_retired(&self.reaper);
        let rt = &session.rt;
        let ring_ms = rt.output_ring_ms.load(Ordering::Acquire);
        let position_ms = rt
            .current_position_ms
            .load(Ordering::Acquire)
            .saturating_sub(ring_ms);
        let duration_ms = self
            .current_cue_start_ms
            .saturating_add(rt.current_duration_ms.load(Ordering::Acquire));
        let consumed = rt.current_consumed.load(Ordering::Acquire);
        if consumed != self.last_consumed {
            self.last_consumed = consumed;
            self.last_consumed_at = Instant::now();
        }

        let current_id = rt.current_id.load(Ordering::Acquire);
        let next_id = rt.next_id.load(Ordering::Acquire);
        let next_ready = rt.next_ready.load(Ordering::Acquire);
        let next_failed = rt.next_failed.load(Ordering::Acquire);
        let has_outgoing = rt.has_outgoing.load(Ordering::Acquire);
        let transition_started = rt.transition_started.load(Ordering::Acquire);
        let transition_finished = rt.transition_finished.load(Ordering::Acquire);
        let current_finished = rt.current_finished.load(Ordering::Acquire);
        let current_buffering = rt.current_buffering.load(Ordering::Acquire);
        let current_has_samples = rt.current_has_samples.load(Ordering::Acquire);
        let current_failed = rt.current_failed.load(Ordering::Acquire);
        let playing = rt.playing.load(Ordering::Acquire);

        if !playing || current_buffering || self.waiting_for_device {
            self.last_consumed_at = Instant::now();
        }

        // Release exclusive hardware handle as soon as pause fade finishes so other apps work.
        let envelope_silent = rt.envelope_silent.load(Ordering::Acquire);
        if !playing
            && !self.exclusive_suspended
            && self.output_status.mode == AudioOutputMode::WasapiExclusive
            && envelope_silent
        {
            if let Some(output) = self.output.as_ref() {
                if output.suspend_exclusive() {
                    self.exclusive_suspended = true;
                }
            }
        }

        let mut next_voice_id = None;
        let mut error = None;
        let mut retryable = false;

        let kind = if transition_started && self.next_voice_id.is_some() {
            next_voice_id = Some(current_id);
            FeedbackKind::Transition
        } else if transition_finished {
            FeedbackKind::TransitionEnd
        } else if next_failed && next_id != 0 {
            retryable = rt.next_failed_retryable.load(Ordering::Acquire);
            next_voice_id = Some(next_id);
            FeedbackKind::PreloadError
        } else if current_failed {
            error = session
                .buffer_for(current_id)
                .and_then(|buffer| buffer.error.lock().ok().and_then(|slot| slot.clone()));
            retryable = rt.current_failed_retryable.load(Ordering::Acquire);
            FeedbackKind::Error
        } else if playing
            && !self.waiting_for_device
            && !current_buffering
            && current_has_samples
            && self.last_consumed_at.elapsed() >= OUTPUT_STALL_TIMEOUT
        {
            self.last_consumed_at = Instant::now();
            FeedbackKind::OutputStalled
        } else if playing && current_finished && !has_outgoing && next_ready && next_id != 0 {
            next_voice_id = Some(next_id);
            FeedbackKind::HandoffReady
        } else if playing && current_finished && !has_outgoing {
            let drained_at = session.drained_at.get_or_insert_with(Instant::now);
            let drain_ms = rt
                .latency_ms
                .load(Ordering::Relaxed)
                .saturating_add(ring_ms);
            if drained_at.elapsed() < Duration::from_millis(drain_ms) {
                return None;
            }
            FeedbackKind::Ended
        } else {
            let status = if !playing {
                FeedbackKind::Paused
            } else if self.waiting_for_device || current_buffering || consumed == 0 {
                FeedbackKind::Buffering
            } else {
                FeedbackKind::Playing
            };
            if self.last_status == Some(status) {
                if self.last_progress.elapsed() < Duration::from_millis(100) {
                    return None;
                }
                self.last_progress = Instant::now();
                FeedbackKind::Progress
            } else {
                self.last_status = Some(status);
                status
            }
        };
        Some(Feedback {
            kind,
            position_ms,
            duration_ms,
            error,
            retryable,
            next_voice_id,
            output_status: None,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn load_internal(
        &mut self,
        resolved: ResolvedTrack,
        resource: Resource,
        generation: u64,
        position_ms: u64,
        playing: bool,
        volume: f64,
        mut pending: Option<PendingDecoder>,
    ) -> AppResult<()> {
        let device_id = self.device_id.clone();
        let exclusive = self.is_exclusive_enabled();
        let source_format = pending.as_ref().map(|p| p.source_format);
        let format =
            self.ensure_output()
                .probe_format(device_id.clone(), exclusive, source_format)?;
        if let Some(output) = &self.output {
            output.close();
        }
        if let Some(session) = self.session.take() {
            session.teardown_with(&self.reaper);
        }
        self.next_voice_id = None;
        self.next_cue_start_ms = 0;
        self.next_source_format = None;
        self.next_loudness_gain = 1.0;

        let voice_id = self.alloc_voice_id();
        let cue_start_ms = resolved.track.cue().map_or(0, |cue| cue.start_ms);
        // Use source format as the internal bus when pre-probed (exclusive mode),
        // or the initial output format otherwise so resampling stays bypassed until a device changes.
        let (bus_rate, bus_channels) =
            source_format.map_or((format.rate, format.channels), |s| (s.rate, s.channels));
        let http_context = self.http_context();
        let decoder = match pending.take() {
            Some(pending) => pending.activate(bus_rate, bus_channels, position_ms)?,
            None => Decoder::spawn_with_resource(
                resolved,
                bus_rate,
                bus_channels,
                position_ms,
                resource,
                generation,
                http_context,
            )?,
        };
        let mixer = Mixer::new(
            Voice::with_gain(
                voice_id,
                decoder.buffer.clone(),
                cue_start_ms.saturating_add(position_ms),
                cue_start_ms,
                self.current_loudness_gain,
            ),
            playing,
            volume as f32,
            self.fades,
            self.crossfade_ms,
        )
        .with_rebuffer_ms(REBUFFER_MS);
        let rt = mixer.rt.clone();
        rt.set_crossfade_curve(self.crossfade_curve);
        let _ = rt.push_command(RtCommand::SetDsp(self.dsp_snapshot()));
        let bridge =
            OutputBridge::start(mixer, bus_rate, bus_channels, format.rate, format.channels)?;
        let opened = self.ensure_output().open(
            device_id,
            exclusive,
            source_format,
            bridge.pipe(),
            rt.clone(),
        )?;
        self.output_status = opened.status;
        self.session = Some(Session {
            rt,
            output_bridge: Some(bridge),
            detached_mixer: None,
            decoders: vec![(voice_id, decoder)],
            rate: bus_rate,
            channels: bus_channels,
            drained_at: None,
        });
        #[cfg(test)]
        {
            self.stream_opens += 1;
        }
        self.current_voice_id = Some(voice_id);
        self.current_cue_start_ms = cue_start_ms;
        self.current_source_format = source_format;
        self.playing = playing;
        self.volume = volume;
        self.last_status = None;
        self.last_consumed = 0;
        self.last_consumed_at = Instant::now();
        self.waiting_for_device = false;
        if !playing && self.output_status.mode == AudioOutputMode::WasapiExclusive {
            if let Some(output) = self.output.as_ref() {
                if output.suspend_exclusive() {
                    self.exclusive_suspended = true;
                }
            }
        }
        Ok(())
    }

    pub fn shutdown(&mut self) {
        let _ = self.stop();
        if let Some(mut output) = self.output.take() {
            output.shutdown();
        }
        self.reaper.shutdown();
    }
}

fn build_stream(
    device: &cpal::Device,
    supported: &cpal::SupportedStreamConfig,
    consumer: OutputConsumer,
    rt: Arc<RtState>,
    on_error: Arc<dyn Fn() + Send + Sync>,
) -> AppResult<cpal::Stream> {
    let config = supported.config();
    macro_rules! build {
        ($sample:ty) => {
            build_typed::<$sample>(device, config, consumer, rt, on_error)
        };
    }
    match supported.sample_format() {
        SampleFormat::I8 => build!(i8),
        SampleFormat::I16 => build!(i16),
        SampleFormat::I24 => build!(cpal::I24),
        SampleFormat::I32 => build!(i32),
        SampleFormat::I64 => build!(i64),
        SampleFormat::U8 => build!(u8),
        SampleFormat::U16 => build!(u16),
        SampleFormat::U32 => build!(u32),
        SampleFormat::U64 => build!(u64),
        SampleFormat::F32 => build!(f32),
        SampleFormat::F64 => build!(f64),
        _ => Err("不支持的音频输出格式".into()),
    }
}

fn build_typed<T: SizedSample + Sample + FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut consumer: OutputConsumer,
    rt: Arc<RtState>,
    on_error: Arc<dyn Fn() + Send + Sync>,
) -> AppResult<cpal::Stream> {
    let rate = config.sample_rate;
    let channels = config.channels as usize;
    let error_rt = rt.clone();
    device
        .build_output_stream(
            config,
            move |data: &mut [T], info| {
                let timestamp = info.timestamp();
                let delay = timestamp.playback.duration_since(timestamp.callback);
                rt.latency_ms.store(
                    output_drain_ms(delay, data.len(), rate, channels),
                    Ordering::Relaxed,
                );
                consumer.render_typed(data);
            },
            move |error| {
                crate::infrastructure::diagnostics::warn_error(
                    "playback.audio.stream_error",
                    &error,
                );
                if !matches!(
                    error.kind(),
                    cpal::ErrorKind::Xrun
                        | cpal::ErrorKind::RealtimeDenied
                        | cpal::ErrorKind::DeviceChanged
                ) {
                    error_rt.output_failed.store(true, Ordering::Release);
                    on_error();
                }
            },
            None,
        )
        .map_err(|error| format!("创建音频输出失败：{error}"))
}

fn output_drain_ms(delay: Duration, samples: usize, rate: u32, channels: usize) -> u64 {
    if channels == 0 || rate == 0 {
        return 0;
    }
    let frames = samples / channels;
    let block_ms = (frames as u64 * 1000).div_ceil(u64::from(rate));
    (delay.as_millis().min(u64::MAX as u128) as u64).saturating_add(block_ms)
}

#[cfg(test)]
mod tests;
