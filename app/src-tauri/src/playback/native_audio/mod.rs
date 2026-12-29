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

use crate::infrastructure::http::Http;
use crate::model::{AppResult, PlayerSnapshot, ResolvedTrack};
use cpal::{traits::DeviceTrait, FromSample, Sample, SampleFormat, SizedSample};
use crossbeam_queue::ArrayQueue;
use decoder::{Decoder, DecoderReaper};
use dsp::{AudioDspOptions, CrossfadeCurve, DspSnapshot, TransitionPlan};
use http_stream::HttpStreamContext;
use mixer::{Mixer, RtCommand, RtState, RtTransitionPlan, Voice};
use output::{OutputEvent, OutputSink, SwitchOutcome};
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
}

#[derive(Clone, Debug)]
pub(crate) struct Feedback {
    pub kind: FeedbackKind,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub error: Option<String>,
    pub retryable: bool,
    pub next_voice_id: Option<u64>,
}

/// Transfers ownership of `Mixer` exclusively into the CPAL callback and hands it back
/// lock-free when the stream is dropped (for seamless device recovery).
struct StreamMixerGuard {
    mixer: Option<Mixer>,
    return_slot: Arc<ArrayQueue<Mixer>>,
}

impl Drop for StreamMixerGuard {
    fn drop(&mut self) {
        if let Some(mixer) = self.mixer.take() {
            let _ = self.return_slot.push(mixer);
        }
    }
}

struct ActiveSource {
    resolved: ResolvedTrack,
    resource: Resource,
    generation: u64,
}

struct Session {
    rt: Arc<RtState>,
    /// Kept only when no CPAL stream is currently attached (e.g. unit tests).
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
    fades: bool,
    crossfade_ms: u32,
    crossfade_curve: CrossfadeCurve,
    dsp_options: AudioDspOptions,
    current_loudness_gain: f32,
    next_loudness_gain: f32,
    use_system_proxy: bool,
    playing: bool,
    volume: f64,
    current_voice_id: Option<u64>,
    current_cue_start_ms: u64,
    current_source: Option<ActiveSource>,
    next_voice_id: Option<u64>,
    next_cue_start_ms: u64,
    next_source: Option<ActiveSource>,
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
            fades: false,
            crossfade_ms: 0,
            crossfade_curve: CrossfadeCurve::EqualPower,
            dsp_options: AudioDspOptions::default(),
            current_loudness_gain: 1.0,
            next_loudness_gain: 1.0,
            use_system_proxy: true,
            playing: false,
            volume: 0.8,
            current_voice_id: None,
            current_cue_start_ms: 0,
            current_source: None,
            next_voice_id: None,
            next_cue_start_ms: 0,
            next_source: None,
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

    fn http_context(&self) -> HttpStreamContext {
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
        let changed = self.device_id != state.device_id;
        if changed {
            let outcome = self
                .ensure_output()
                .switch_device(state.device_id.clone())?;
            self.device_id = state.device_id.clone();
            self.waiting_for_device = false;
            self.last_consumed_at = Instant::now();
            if let SwitchOutcome::FormatChanged(format) = outcome {
                let position_ms = self
                    .session
                    .as_ref()
                    .map_or(0, |s| s.rt.current_position_ms.load(Ordering::Acquire));
                self.reopen_for_format(format.rate, format.channels, position_ms)?;
            }
        }
        Ok(changed)
    }

    /// Switches output device by opening and validating the real CPAL stream on the
    /// `OutputSink` thread once. Leaves the previous stream untouched on error.
    pub fn switch_device(&mut self, device_id: Option<String>) -> AppResult<()> {
        let outcome = self.ensure_output().switch_device(device_id.clone())?;
        self.device_id = device_id;
        self.waiting_for_device = false;
        self.last_consumed_at = Instant::now();
        if let SwitchOutcome::FormatChanged(format) = outcome {
            let position_ms = self
                .session
                .as_ref()
                .map_or(0, |s| s.rt.current_position_ms.load(Ordering::Acquire));
            self.reopen_for_format(format.rate, format.channels, position_ms)?;
        }
        Ok(())
    }

    pub fn cancel_preload(&mut self) -> AppResult<()> {
        let expected = self.next_voice_id.take();
        self.next_source = None;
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

    pub fn set_dsp_options(&mut self, options: AudioDspOptions) {
        self.dsp_options = options.clone();
        if let Some(session) = &mut self.session {
            let snapshot = Box::new(DspSnapshot::from_options(&options));
            let _ = session.rt.push_command(RtCommand::SetDsp(snapshot));
            if let Some(mixer) = session.detached_mixer.as_mut() {
                mixer.apply_pending();
            }
            session.rt.drain_retired_dsp();
        }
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
        self.cancel_preload()?;
        if !self.ready_to_prepare() {
            return Err("音频过渡尚未完成".into());
        }
        if let Some(resource) = &resource {
            resource
                .check(generation)
                .map_err(|error| error.to_string())?;
        }
        let voice_id = self.alloc_voice_id();
        let http_context = self.http_context();
        let session = self.session.as_mut().ok_or("当前音频尚未启动")?;
        let decoder = Decoder::spawn_with_resource(
            resolved.clone(),
            session.rate,
            session.channels,
            cue_offset_ms,
            resource.clone(),
            generation,
            http_context,
        )?;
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
        self.next_source = Some(ActiveSource {
            resolved,
            resource,
            generation,
        });
        Ok(voice_id)
    }

    pub fn promote(&mut self) -> AppResult<()> {
        let next_id = self.next_voice_id.take().ok_or("下一首音频尚未准备")?;
        self.current_voice_id = Some(next_id);
        self.current_cue_start_ms = self.next_cue_start_ms;
        self.current_source = self.next_source.take();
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
        self.current_source = self.next_source.take();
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
        self.current_source = None;
        self.next_voice_id = None;
        self.next_cue_start_ms = 0;
        self.next_source = None;
        self.playing = false;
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

    #[allow(clippy::too_many_arguments)]
    pub fn load(
        &mut self,
        resolved: ResolvedTrack,
        resource: Resource,
        generation: u64,
        position_ms: u64,
        playing: bool,
        volume: f64,
    ) -> AppResult<()> {
        if let Some(resource) = &resource {
            resource
                .check(generation)
                .map_err(|error| error.to_string())?;
        }
        self.waiting_for_device = false;
        self.load_internal(resolved, resource, generation, position_ms, playing, volume)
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
            // Prevent a pause longer than OUTPUT_STALL_TIMEOUT from tripping a spurious stall
            // on the first poll() before the audio callback advances `consumed`.
            self.last_consumed_at = Instant::now();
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
                OutputEvent::FormatChanged {
                    rate,
                    channels,
                    position_ms,
                } => {
                    self.waiting_for_device = false;
                    let rel_ms = position_ms.saturating_sub(self.current_cue_start_ms);
                    if let Err(error) = self.reopen_for_format(rate, channels, rel_ms) {
                        return Some(Feedback {
                            kind: FeedbackKind::DeviceError,
                            position_ms,
                            duration_ms: 0,
                            error: Some(error),
                            retryable: false,
                            next_voice_id: None,
                        });
                    }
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
                    });
                }
            }
        }
        None
    }

    fn reopen_for_format(&mut self, rate: u32, channels: usize, position_ms: u64) -> AppResult<()> {
        let Some(source) = self.current_source.as_ref() else {
            return Ok(());
        };
        let resolved = source.resolved.clone();
        let resource = source.resource.clone();
        let generation = source.generation;
        if let Some(resource) = &resource {
            if resource.check(generation).is_err() {
                return Err("音频资源已过期".into());
            }
        }
        let playing = self.playing;
        let volume = self.volume;
        let device_id = self.device_id.clone();
        let http_context = self.http_context();

        if let Some(session) = self.session.take() {
            session.teardown_with(&self.reaper);
        }
        self.next_voice_id = None;
        self.next_cue_start_ms = 0;
        self.next_source = None;

        let voice_id = self.alloc_voice_id();
        let cue_start_ms = resolved.track.cue().map_or(0, |cue| cue.start_ms);
        let decoder = Decoder::spawn_with_resource(
            resolved,
            rate,
            channels,
            position_ms,
            resource,
            generation,
            http_context,
        )?;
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
        let _ = rt.push_command(RtCommand::SetDsp(Box::new(DspSnapshot::from_options(
            &self.dsp_options,
        ))));
        self.ensure_output().open(device_id, mixer, rt.clone())?;
        self.session = Some(Session {
            rt,
            detached_mixer: None,
            decoders: vec![(voice_id, decoder)],
            rate,
            channels,
            drained_at: None,
        });
        #[cfg(test)]
        {
            self.stream_opens += 1;
        }
        self.current_voice_id = Some(voice_id);
        self.current_cue_start_ms = cue_start_ms;
        self.last_status = None;
        self.last_consumed = 0;
        self.last_consumed_at = Instant::now();
        self.waiting_for_device = false;
        Ok(())
    }

    pub fn poll(&mut self) -> Option<Feedback> {
        if let Some(feedback) = self.drain_output_events() {
            return Some(feedback);
        }
        let session = self.session.as_mut()?;
        session.drain_retired(&self.reaper);
        let rt = &session.rt;
        let position_ms = rt.current_position_ms.load(Ordering::Acquire);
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
            if drained_at.elapsed() < Duration::from_millis(rt.latency_ms.load(Ordering::Relaxed)) {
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
        })
    }

    fn load_internal(
        &mut self,
        resolved: ResolvedTrack,
        resource: Resource,
        generation: u64,
        position_ms: u64,
        playing: bool,
        volume: f64,
    ) -> AppResult<()> {
        let device_id = self.device_id.clone();
        let format = self.ensure_output().probe_format(device_id.clone())?;
        if let Some(session) = self.session.take() {
            session.teardown_with(&self.reaper);
        }
        self.next_voice_id = None;
        self.next_cue_start_ms = 0;
        self.next_source = None;
        self.next_loudness_gain = 1.0;

        let voice_id = self.alloc_voice_id();
        let cue_start_ms = resolved.track.cue().map_or(0, |cue| cue.start_ms);
        let rate = format.rate;
        let channels = format.channels;
        let http_context = self.http_context();
        let decoder = Decoder::spawn_with_resource(
            resolved.clone(),
            rate,
            channels,
            position_ms,
            resource.clone(),
            generation,
            http_context,
        )?;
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
        let _ = rt.push_command(RtCommand::SetDsp(Box::new(DspSnapshot::from_options(
            &self.dsp_options,
        ))));
        self.ensure_output().open(device_id, mixer, rt.clone())?;
        self.session = Some(Session {
            rt,
            detached_mixer: None,
            decoders: vec![(voice_id, decoder)],
            rate,
            channels,
            drained_at: None,
        });
        #[cfg(test)]
        {
            self.stream_opens += 1;
        }
        self.current_voice_id = Some(voice_id);
        self.current_cue_start_ms = cue_start_ms;
        self.current_source = Some(ActiveSource {
            resolved,
            resource,
            generation,
        });
        self.playing = playing;
        self.volume = volume;
        self.last_status = None;
        self.last_consumed = 0;
        self.last_consumed_at = Instant::now();
        self.waiting_for_device = false;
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
    mixer: Mixer,
    return_slot: Arc<ArrayQueue<Mixer>>,
    rt: Arc<RtState>,
    on_error: Arc<dyn Fn() + Send + Sync>,
) -> AppResult<cpal::Stream> {
    let config = supported.config();
    macro_rules! build {
        ($sample:ty) => {
            build_typed::<$sample>(device, config, mixer, return_slot, rt, on_error)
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
    mixer: Mixer,
    return_slot: Arc<ArrayQueue<Mixer>>,
    rt: Arc<RtState>,
    on_error: Arc<dyn Fn() + Send + Sync>,
) -> AppResult<cpal::Stream> {
    let rate = config.sample_rate;
    let channels = config.channels as usize;
    let error_rt = rt.clone();
    let mut guard = StreamMixerGuard {
        mixer: Some(mixer),
        return_slot,
    };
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
                if let Some(mixer) = guard.mixer.as_mut() {
                    mixer.render(data);
                } else {
                    data.fill(T::EQUILIBRIUM);
                }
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
