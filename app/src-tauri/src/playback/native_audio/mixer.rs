//! Lock-free real-time mixer owned exclusively by the CPAL callback thread.
//!
//! All control commands enter through `ArrayQueue<RtCommand>`, retired voices exit
//! through `ArrayQueue<Voice>` (so zero deallocations happen on the RT thread),
//! and scalar transport parameters/telemetry flow through atomics.

use super::buffer::{Buffer, Chunk};
use crossbeam_queue::ArrayQueue;
use std::sync::{
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    Arc,
};

const MAX_CHANNELS: usize = 32;
const RT_COMMAND_CAPACITY: usize = 64;
const RT_RETIRED_CAPACITY: usize = 16;

pub(super) struct Voice {
    pub id: u64,
    pub buffer: Arc<Buffer>,
    pub cue_start_ms: u64,
    base_ms: u64,
    local_epoch: u64,
    consumed_in_epoch: u64,
    current: Chunk,
    offset: usize,
}

impl Voice {
    pub fn new(id: u64, buffer: Arc<Buffer>, start_ms: u64, cue_start_ms: u64) -> Self {
        Self {
            id,
            buffer,
            cue_start_ms,
            base_ms: start_ms,
            local_epoch: 0,
            consumed_in_epoch: 0,
            current: Chunk::empty(),
            offset: 0,
        }
    }

    pub fn position_ms(&self) -> u64 {
        let active_epoch = self.buffer.seek_epoch.load(Ordering::Acquire);
        if active_epoch != self.local_epoch {
            return self.buffer.seek_target_ms.load(Ordering::Acquire);
        }
        let channels = self.buffer.channels.max(1) as u64;
        let rate = u64::from(self.buffer.rate.max(1));
        self.base_ms
            .saturating_add(self.consumed_in_epoch / channels * 1000 / rate)
    }

    pub fn duration_ms(&self) -> u64 {
        self.buffer.duration_ms.load(Ordering::Acquire)
    }

    pub fn finished(&self) -> bool {
        let active_epoch = self.buffer.seek_epoch.load(Ordering::Acquire);
        let applied_epoch = self.buffer.applied_epoch.load(Ordering::Acquire);
        let current_exhausted =
            self.offset >= self.current.samples.len() || self.current.epoch != active_epoch;
        active_epoch == applied_epoch
            && self.buffer.done.load(Ordering::Acquire)
            && current_exhausted
            && self.buffer.samples.is_empty()
    }

    pub fn has_samples(&self) -> bool {
        let active_epoch = self.buffer.seek_epoch.load(Ordering::Acquire);
        (self.offset < self.current.samples.len() && self.current.epoch == active_epoch)
            || !self.buffer.samples.is_empty()
    }

    pub(super) fn ready(&self) -> bool {
        !self.buffer.failed.load(Ordering::Acquire) && self.has_samples()
    }

    pub(super) fn buffered_frames(&self) -> u64 {
        let channels = self.buffer.channels.max(1) as u64;
        let current_rem = self.current.samples.len().saturating_sub(self.offset) as u64;
        let queued = self.buffer.buffered_samples.load(Ordering::Relaxed);
        current_rem.saturating_add(queued) / channels
    }

    fn frame(&mut self, output: &mut [f32]) -> bool {
        let active_epoch = self.buffer.seek_epoch.load(Ordering::Acquire);
        if self.offset < self.current.samples.len() && self.current.epoch != active_epoch {
            self.offset = self.current.samples.len();
        }
        while self.offset >= self.current.samples.len() {
            let Some(next) = self.buffer.samples.pop() else {
                return false;
            };
            self.buffer.sub_buffered(next.samples.len() as u64);
            let previous = std::mem::replace(&mut self.current, next);
            self.buffer.recycle(previous);
            if self.current.epoch != active_epoch {
                self.offset = self.current.samples.len();
                continue;
            }
            if self.current.epoch != self.local_epoch {
                self.local_epoch = self.current.epoch;
                self.base_ms = self.current.base_ms;
                self.consumed_in_epoch = 0;
            }
            self.offset = 0;
        }
        let end = self.offset.saturating_add(output.len());
        if end > self.current.samples.len() {
            self.offset = self.current.samples.len();
            return false;
        }
        output.copy_from_slice(&self.current.samples[self.offset..end]);
        self.offset = end;
        self.consumed_in_epoch = self.consumed_in_epoch.saturating_add(output.len() as u64);
        true
    }
}

pub(super) enum RtCommand {
    SetNext(Voice),
    CancelNext { expected_id: u64 },
    PromoteAtEnd { expected_id: u64 },
    RetireOutgoing,
    NotifySeek { target_ms: u64 },
}

/// Lock-free atomic state + queues shared between the playback Actor and the CPAL callback.
pub(super) struct RtState {
    pub commands: ArrayQueue<RtCommand>,
    pub retired: ArrayQueue<Voice>,

    // Control plane -> RT plane
    pub playing: AtomicBool,
    pub volume_bits: AtomicU32,
    pub fades: AtomicBool,
    pub crossfade_ms: AtomicU32,
    pub output_failed: AtomicBool,
    pub latency_ms: AtomicU64,

    // RT plane -> Control plane telemetry
    pub current_id: AtomicU64,
    pub current_position_ms: AtomicU64,
    pub current_duration_ms: AtomicU64,
    pub current_consumed: AtomicU64,
    pub current_finished: AtomicBool,
    pub current_buffering: AtomicBool,
    pub current_has_samples: AtomicBool,
    pub current_failed: AtomicBool,
    pub current_failed_retryable: AtomicBool,
    pub next_id: AtomicU64,
    pub next_ready: AtomicBool,
    pub next_failed: AtomicBool,
    pub next_failed_retryable: AtomicBool,
    pub has_outgoing: AtomicBool,
    pub transition_started: AtomicBool,
    pub transition_finished: AtomicBool,
}

impl RtState {
    pub fn new(
        current_id: u64,
        start_ms: u64,
        duration_ms: u64,
        playing: bool,
        volume: f32,
        fades: bool,
        crossfade_ms: u32,
    ) -> Arc<Self> {
        Arc::new(Self {
            commands: ArrayQueue::new(RT_COMMAND_CAPACITY),
            retired: ArrayQueue::new(RT_RETIRED_CAPACITY),
            playing: AtomicBool::new(playing),
            volume_bits: AtomicU32::new(volume.to_bits()),
            fades: AtomicBool::new(fades),
            crossfade_ms: AtomicU32::new(crossfade_ms),
            output_failed: AtomicBool::new(false),
            latency_ms: AtomicU64::new(100),
            current_id: AtomicU64::new(current_id),
            current_position_ms: AtomicU64::new(start_ms),
            current_duration_ms: AtomicU64::new(duration_ms),
            current_consumed: AtomicU64::new(0),
            current_finished: AtomicBool::new(false),
            current_buffering: AtomicBool::new(false),
            current_has_samples: AtomicBool::new(false),
            current_failed: AtomicBool::new(false),
            current_failed_retryable: AtomicBool::new(false),
            next_id: AtomicU64::new(0),
            next_ready: AtomicBool::new(false),
            next_failed: AtomicBool::new(false),
            next_failed_retryable: AtomicBool::new(false),
            has_outgoing: AtomicBool::new(false),
            transition_started: AtomicBool::new(false),
            transition_finished: AtomicBool::new(false),
        })
    }

    pub fn set_intent(&self, playing: bool, volume: f32) {
        self.playing.store(playing, Ordering::Release);
        self.volume_bits.store(volume.to_bits(), Ordering::Release);
    }

    pub fn set_options(&self, fades: bool, crossfade_ms: u32) {
        self.fades.store(fades, Ordering::Release);
        self.crossfade_ms.store(crossfade_ms, Ordering::Release);
    }

    pub fn volume(&self) -> f32 {
        let value = f32::from_bits(self.volume_bits.load(Ordering::Acquire));
        if value.is_finite() {
            value.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    pub fn push_command(&self, command: RtCommand) -> Result<(), RtCommand> {
        self.commands.push(command)
    }

    pub fn drain_retired(&self) -> Vec<Voice> {
        let mut voices = Vec::new();
        while let Some(voice) = self.retired.pop() {
            voices.push(voice);
        }
        voices
    }
}

#[derive(Clone, Copy)]
struct Ramp {
    value: f32,
    target: f32,
    remaining: u64,
}

impl Ramp {
    fn new(value: f32) -> Self {
        Self {
            value,
            target: value,
            remaining: 0,
        }
    }
    fn to(&mut self, target: f32, frames: u64) {
        self.target = target;
        self.remaining = frames;
        if frames == 0 {
            self.value = target;
        }
    }
    fn next(&mut self) -> f32 {
        if self.remaining > 0 {
            self.value += (self.target - self.value) / self.remaining as f32;
            self.remaining -= 1;
        }
        self.value
    }
}

pub(super) struct Mixer {
    pub current: Voice,
    pub next: Option<Voice>,
    pub outgoing: Option<Voice>,
    pub transition_started: bool,
    pub transition_finished: bool,
    pub buffering: bool,
    pub rebuffer_ms: u32,
    pub playing: bool,
    pub fades: bool,
    pub crossfade_ms: u32,
    envelope: Ramp,
    volume: Ramp,
    fade_frame: u64,
    fade_frames: u64,
    pub rt: Arc<RtState>,
}

impl Mixer {
    pub fn new(current: Voice, playing: bool, volume: f32, fades: bool, crossfade_ms: u32) -> Self {
        let rt = RtState::new(
            current.id,
            current.position_ms(),
            current.duration_ms(),
            playing,
            volume,
            fades,
            crossfade_ms,
        );
        Self::with_rt(current, playing, volume, fades, crossfade_ms, rt)
    }

    pub fn with_rt(
        current: Voice,
        playing: bool,
        volume: f32,
        fades: bool,
        crossfade_ms: u32,
        rt: Arc<RtState>,
    ) -> Self {
        let mut envelope = Ramp::new(if playing && !fades { 1.0 } else { 0.0 });
        if playing && fades {
            envelope.to(1.0, u64::from(current.buffer.rate) / 5);
        }
        let mixer = Self {
            current,
            next: None,
            outgoing: None,
            transition_started: false,
            transition_finished: false,
            buffering: false,
            rebuffer_ms: 0,
            playing,
            fades,
            crossfade_ms,
            envelope,
            volume: Ramp::new(volume),
            fade_frame: 0,
            fade_frames: 0,
            rt,
        };
        mixer.publish_telemetry();
        mixer
    }

    pub fn with_rebuffer_ms(mut self, rebuffer_ms: u32) -> Self {
        self.rebuffer_ms = rebuffer_ms;
        self
    }

    fn rebuffer_frames(&self) -> u64 {
        u64::from(self.current.buffer.rate) * u64::from(self.rebuffer_ms) / 1000
    }

    pub fn intent(&mut self, playing: bool, volume: f32) {
        let rate = u64::from(self.current.buffer.rate);
        if self.playing != playing {
            self.playing = playing;
            self.envelope.to(
                if playing { 1.0 } else { 0.0 },
                if self.fades { rate / 5 } else { 0 },
            );
        }
        if self.volume.target != volume {
            self.volume.to(volume, rate / 100);
        }
    }

    pub fn configure(&mut self, fades: bool, crossfade_ms: u32) {
        self.fades = fades;
        self.crossfade_ms = crossfade_ms;
        if !fades {
            self.envelope.to(if self.playing { 1.0 } else { 0.0 }, 0);
        }
    }

    pub fn promote_at_end(&mut self, expected_id: Option<u64>) -> Option<u64> {
        if !self.current.finished() || self.outgoing.is_some() {
            return None;
        }
        if let Some(expected) = expected_id {
            if self.next.as_ref().map(|v| v.id) != Some(expected) {
                return None;
            }
        }
        let next = self.next.take()?;
        if !next.ready() {
            self.next = Some(next);
            return None;
        }
        let previous = std::mem::replace(&mut self.current, next);
        self.retire_voice(previous);
        self.outgoing = None;
        self.transition_started = false;
        self.transition_finished = false;
        self.buffering = false;
        self.envelope = Ramp::new(if self.playing { 1.0 } else { 0.0 });
        Some(self.current.id)
    }

    /// Lock-free and allocation-free command drain run at the start of every audio callback.
    pub fn apply_pending(&mut self) {
        let playing = self.rt.playing.load(Ordering::Acquire);
        let volume = self.rt.volume();
        let fades = self.rt.fades.load(Ordering::Acquire);
        let crossfade_ms = self.rt.crossfade_ms.load(Ordering::Acquire);
        self.configure(fades, crossfade_ms);
        self.intent(playing, volume);

        while let Some(command) = self.rt.commands.pop() {
            match command {
                RtCommand::SetNext(voice) => {
                    if let Some(previous) = self.next.replace(voice) {
                        self.retire_voice(previous);
                    }
                }
                RtCommand::CancelNext { expected_id } => {
                    if self.next.as_ref().is_some_and(|v| v.id == expected_id) {
                        if let Some(next) = self.next.take() {
                            self.retire_voice(next);
                        }
                    } else if self.transition_started && self.current.id == expected_id {
                        if let Some(outgoing) = self.outgoing.take() {
                            let cancelled = std::mem::replace(&mut self.current, outgoing);
                            self.retire_voice(cancelled);
                        }
                        self.transition_started = false;
                        self.transition_finished = false;
                    }
                }
                RtCommand::PromoteAtEnd { expected_id } => {
                    let _ = self.promote_at_end(Some(expected_id));
                }
                RtCommand::RetireOutgoing => {
                    if let Some(outgoing) = self.outgoing.take() {
                        self.retire_voice(outgoing);
                    }
                    self.transition_started = false;
                    self.transition_finished = false;
                }
                RtCommand::NotifySeek { target_ms } => {
                    if let Some(outgoing) = self.outgoing.take() {
                        self.retire_voice(outgoing);
                    }
                    self.transition_started = false;
                    self.transition_finished = false;
                    self.current.offset = self.current.current.samples.len();
                    self.current.base_ms = target_ms;
                    self.current.consumed_in_epoch = 0;
                    self.buffering = false;
                }
            }
        }
    }

    /// Hands a retired voice back to the control plane so deallocation never runs on the RT thread.
    fn retire_voice(&self, voice: Voice) {
        voice.buffer.stop();
        let _ = self.rt.retired.push(voice);
    }

    pub fn publish_telemetry(&self) {
        let rt = &self.rt;
        rt.current_id.store(self.current.id, Ordering::Release);
        rt.current_position_ms
            .store(self.current.position_ms(), Ordering::Release);
        rt.current_duration_ms
            .store(self.current.duration_ms(), Ordering::Release);
        rt.current_consumed
            .store(self.current.consumed_in_epoch, Ordering::Release);
        rt.current_finished
            .store(self.current.finished(), Ordering::Release);
        rt.current_buffering
            .store(self.buffering, Ordering::Release);
        rt.current_has_samples
            .store(self.current.has_samples(), Ordering::Release);
        rt.current_failed.store(
            self.current.buffer.failed.load(Ordering::Acquire),
            Ordering::Release,
        );
        rt.current_failed_retryable.store(
            self.current
                .buffer
                .failure_retryable
                .load(Ordering::Acquire),
            Ordering::Release,
        );
        if let Some(next) = &self.next {
            rt.next_id.store(next.id, Ordering::Release);
            rt.next_ready.store(next.ready(), Ordering::Release);
            rt.next_failed.store(
                next.buffer.failed.load(Ordering::Acquire),
                Ordering::Release,
            );
            rt.next_failed_retryable.store(
                next.buffer.failure_retryable.load(Ordering::Acquire),
                Ordering::Release,
            );
        } else {
            rt.next_id.store(0, Ordering::Release);
            rt.next_ready.store(false, Ordering::Release);
            rt.next_failed.store(false, Ordering::Release);
            rt.next_failed_retryable.store(false, Ordering::Release);
        }
        rt.has_outgoing
            .store(self.outgoing.is_some(), Ordering::Release);
        rt.transition_started
            .store(self.transition_started, Ordering::Release);
        rt.transition_finished
            .store(self.transition_finished, Ordering::Release);
    }

    /// 100% lock-free, allocation-free, panic-free real-time render callback body.
    pub fn render<T: cpal::Sample + cpal::FromSample<f32>>(&mut self, data: &mut [T]) {
        self.apply_pending();
        let channels = self.current.buffer.channels;
        if channels == 0 || channels > MAX_CHANNELS {
            data.fill(T::EQUILIBRIUM);
            self.publish_telemetry();
            return;
        }
        let mut incoming = [0.0; MAX_CHANNELS];
        let mut outgoing = [0.0; MAX_CHANNELS];
        let rebuffer_frames = self.rebuffer_frames();
        let was_buffering = self.buffering;
        let hold_for_rebuffer = was_buffering
            && rebuffer_frames > 0
            && !self.current.buffer.done.load(Ordering::Acquire)
            && self.current.buffered_frames() < rebuffer_frames;
        self.buffering = hold_for_rebuffer;
        for frame in data.chunks_exact_mut(channels) {
            if !self.playing && self.envelope.value == 0.0 {
                frame.fill(T::EQUILIBRIUM);
                continue;
            }
            if hold_for_rebuffer {
                frame.fill(T::EQUILIBRIUM);
                continue;
            }
            let remaining = self.current.duration_ms().saturating_sub(
                self.current
                    .position_ms()
                    .saturating_sub(self.current.cue_start_ms),
            );
            let crossfade_ms = self.next.as_ref().map_or(0, |next| {
                let duration = next.duration_ms();
                if duration > 0 {
                    u64::from(self.crossfade_ms).min(duration)
                } else {
                    u64::from(self.crossfade_ms)
                }
            });
            if crossfade_ms > 0
                && self.playing
                && self.outgoing.is_none()
                && self.current.duration_ms() > 0
                && remaining <= crossfade_ms
                && self.next.as_ref().is_some_and(Voice::ready)
            {
                if let Some(next) = self.next.take() {
                    self.outgoing = Some(std::mem::replace(&mut self.current, next));
                    self.fade_frames =
                        remaining.min(crossfade_ms) * u64::from(self.current.buffer.rate) / 1000;
                    self.fade_frame = 0;
                    self.transition_started = true;
                    self.transition_finished = self.fade_frames == 0;
                }
            }
            incoming[..channels].fill(0.0);
            let consumed = self.current.frame(&mut incoming[..channels]);
            if !consumed && !self.current.finished() {
                self.buffering = true;
            }
            let envelope = if consumed || !self.playing {
                self.envelope.next()
            } else {
                self.envelope.value
            };
            let gain = envelope * self.volume.next();
            let mut incoming_gain = 1.0;
            let mut outgoing_gain = 0.0;
            let mut outgoing_consumed = false;
            if !self.transition_finished {
                if let Some(outgoing_voice) = self.outgoing.as_mut() {
                    // Freeze both voices when incoming PCM stalls, preserving the transition clock.
                    if consumed || self.current.finished() {
                        outgoing[..channels].fill(0.0);
                        outgoing_consumed = outgoing_voice.frame(&mut outgoing[..channels]);
                        self.fade_frame += 1;
                    }
                    incoming_gain = self.fade_frame as f32 / self.fade_frames.max(1) as f32;
                    outgoing_gain = 1.0 - incoming_gain;
                    if self.fade_frame >= self.fade_frames {
                        self.transition_finished = true;
                    }
                }
            }
            for channel in 0..channels {
                let sample = if consumed || outgoing_consumed {
                    incoming[channel] * incoming_gain + outgoing[channel] * outgoing_gain
                } else {
                    0.0
                };
                frame[channel] = T::from_sample((sample * gain).clamp(-1.0, 1.0));
            }
        }
        let tail = data.len() / channels * channels;
        data[tail..].fill(T::EQUILIBRIUM);
        self.publish_telemetry();
    }
}
