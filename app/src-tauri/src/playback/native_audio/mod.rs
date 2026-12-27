//! FFmpeg decoding and shared-mode device output, controlled by the playback actor.

mod buffer;
mod decoder;
mod default_device;
mod mixer;

use crate::model::{AppResult, PlayerSnapshot, ResolvedTrack};
use cpal::{
    traits::{DeviceTrait, HostTrait, StreamTrait},
    FromSample, Sample, SampleFormat, SizedSample,
};
use decoder::Decoder;
use mixer::{Mixer, Voice};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use super::control::{Control, Feedback, FeedbackKind};
use super::{control::NextSource, engine::Resource};
pub(crate) use default_device::OutputDeviceMonitor;
#[cfg(windows)]
pub(crate) use default_device::{default_output_device_id, ComScope};

const CROSSFADE_MS: u32 = 3000;

struct Session {
    stream: Option<cpal::Stream>,
    mixer: Arc<Mutex<Mixer>>,
    decoders: Vec<Decoder>,
    output_failed: Arc<AtomicBool>,
    latency_ms: Arc<AtomicU64>,
    drained_at: Option<Instant>,
    #[cfg(target_os = "android")]
    running: bool,
}

#[cfg(target_os = "android")]
impl Session {
    fn set_running(&mut self, running: bool) {
        if self.running == running {
            return;
        }
        let Some(stream) = &self.stream else {
            return;
        };
        let result = if running {
            stream.play()
        } else {
            stream.pause()
        };
        match result {
            Ok(()) => self.running = running,
            Err(error) => crate::infrastructure::diagnostics::warn(
                if running {
                    "playback.audio.android_resume"
                } else {
                    "playback.audio.android_pause"
                },
                error,
            ),
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        for decoder in &self.decoders {
            decoder.buffer.stop();
        }
        self.stream.take();
        self.decoders.clear();
    }
}

pub(crate) struct AudioEngine {
    control: Control,
    session: Option<Session>,
    current: Option<(ResolvedTrack, Resource, u64)>,
    prepared: Option<(ResolvedTrack, Resource, u64)>,
    sequence: u64,
    last_sequence: u64,
    last_status: Option<FeedbackKind>,
    last_progress: Instant,
    last_consumed: u64,
    last_consumed_at: Instant,
    recovering_device: bool,
}

const OUTPUT_STALL_TIMEOUT: Duration = Duration::from_millis(1200);

impl AudioEngine {
    pub fn new() -> AppResult<Self> {
        Ok(Self {
            control: Control::default(),
            session: None,
            current: None,
            prepared: None,
            sequence: 0,
            last_sequence: 0,
            last_status: None,
            last_progress: Instant::now(),
            last_consumed: 0,
            last_consumed_at: Instant::now(),
            recovering_device: false,
        })
    }

    pub fn control(&self) -> Control {
        self.control.clone()
    }

    pub fn configure(&mut self, state: &PlayerSnapshot) -> AppResult<bool> {
        let previous = self.control.device_id.clone();
        let changed = previous != state.device_id
            || self
                .session
                .as_ref()
                .is_some_and(|session| session.output_failed.load(Ordering::Acquire));
        if changed {
            // Validate saved endpoint IDs even when nothing is playing.
            let _ = select_device_and_config(state.device_id.as_deref())?;
            self.control.device_id = state.device_id.clone();
        }
        self.control.fades = state.playback_options.fades;
        self.control.crossfade_ms = if state.playback_options.crossfade {
            CROSSFADE_MS
        } else {
            0
        };
        if let Some(session) = &self.session {
            session
                .mixer
                .lock()
                .unwrap()
                .configure(self.control.fades, self.control.crossfade_ms);
        }
        Ok(changed)
    }

    pub fn emit(&mut self, _app: &tauri::AppHandle) -> AppResult<()> {
        Ok(())
    }

    pub fn cancel_preload(&mut self, _app: &tauri::AppHandle) -> AppResult<()> {
        self.cancel_prepared()
    }

    fn cancel_prepared(&mut self) -> AppResult<()> {
        if let Some(session) = &mut self.session {
            let mut mixer = session.mixer.lock().unwrap();
            if let Some(next) = mixer.next.take() {
                next.buffer.stop();
            }
            // A queue edit may arrive after the callback switched voices, before actor promotion.
            if self.control.next.is_some() && mixer.transition_started {
                if let Some(outgoing) = mixer.outgoing.take() {
                    let cancelled = std::mem::replace(&mut mixer.current, outgoing);
                    cancelled.buffer.stop();
                }
                mixer.transition_started = false;
                mixer.transition_finished = false;
            }
            drop(mixer);
            session
                .decoders
                .retain(|decoder| !decoder.buffer.stop.load(Ordering::Acquire));
        }
        self.prepared = None;
        self.control.next = None;
        Ok(())
    }

    pub fn prepare(
        &mut self,
        app: &tauri::AppHandle,
        resolved: ResolvedTrack,
        resource: Resource,
        generation: u64,
    ) -> AppResult<()> {
        self.cancel_preload(app)?;
        if !self.ready_to_prepare() {
            return Err("音频过渡尚未完成".into());
        }
        if let Some(resource) = &resource {
            resource
                .check(generation)
                .map_err(|error| error.to_string())?;
        }
        let session = self.session.as_mut().ok_or("当前音频尚未启动")?;
        let token = uuid::Uuid::new_v4().to_string();
        let (rate, channels) = {
            let mixer = session.mixer.lock().unwrap();
            (mixer.current.buffer.rate, mixer.current.buffer.channels)
        };
        let decoder = Decoder::spawn_with_resource(
            resolved.clone(),
            rate,
            channels,
            0,
            resource.clone(),
            generation,
        )?;
        let start_ms = resolved.track.cue().map_or(0, |cue| cue.start_ms);
        session.mixer.lock().unwrap().next = Some(Voice::new(
            decoder.buffer.clone(),
            start_ms,
            start_ms,
            token.clone(),
        ));
        self.control.next = Some(NextSource {
            source: token,
            start_ms,
            end_ms: resolved.track.cue().map(|cue| cue.end_ms),
        });
        session.decoders.push(decoder);
        self.prepared = Some((resolved, resource, generation));
        Ok(())
    }

    pub fn promote(&mut self, _app: &tauri::AppHandle, position_ms: u64) -> AppResult<()> {
        let prepared = self.prepared.take().ok_or("下一首音频尚未准备")?;
        let next = self.control.next.take().ok_or("下一首音频尚未准备")?;
        self.current = Some(prepared);
        self.control.source = Some(next.source);
        self.control.start_ms = next.start_ms;
        self.control.end_ms = next.end_ms;
        self.control.position_ms = position_ms;
        self.last_status = None;
        if let Some(session) = &mut self.session {
            session.drained_at = None;
        }
        self.last_status = None;
        self.last_consumed = 0;
        self.last_consumed_at = Instant::now();
        Ok(())
    }

    pub fn promote_at_end(&mut self, _app: &tauri::AppHandle, position_ms: u64) -> AppResult<()> {
        let prepared = self.prepared.take().ok_or("下一首音频尚未准备")?;
        let next = self.control.next.take().ok_or("下一首音频尚未准备")?;
        {
            let session = self.session.as_mut().ok_or("当前音频尚未启动")?;
            let mut mixer = session.mixer.lock().unwrap();
            let token = mixer.promote_at_end().ok_or("下一首音频尚未准备好交接")?;
            if token != next.source {
                return Err("预加载音频状态已变化".into());
            }
            session.drained_at = None;
        }
        self.current = Some(prepared);
        self.control.source = Some(next.source);
        self.control.start_ms = next.start_ms;
        self.control.end_ms = next.end_ms;
        self.control.position_ms = position_ms;
        self.last_sequence = 0;
        self.last_status = None;
        self.last_progress = Instant::now();
        self.last_consumed = 0;
        self.last_consumed_at = Instant::now();
        Ok(())
    }

    pub fn retire(&mut self) -> AppResult<()> {
        if let Some(session) = &mut self.session {
            let mut mixer = session.mixer.lock().unwrap();
            if let Some(outgoing) = mixer.outgoing.take() {
                outgoing.buffer.stop();
            }
            mixer.transition_started = false;
            mixer.transition_finished = false;
            drop(mixer);
            session
                .decoders
                .retain(|decoder| !decoder.buffer.stop.load(Ordering::Acquire));
        }
        Ok(())
    }

    pub fn ready_to_prepare(&mut self) -> bool {
        self.control.next.is_none()
            && self.session.as_ref().is_some_and(|session| {
                let mixer = session.mixer.lock().unwrap();
                mixer.outgoing.is_none() && mixer.next.is_none()
            })
    }

    pub fn stop(&mut self, _app: &tauri::AppHandle) -> AppResult<()> {
        self.control.serial = self.control.serial.wrapping_add(1);
        self.session.take();
        self.prepared = None;
        self.current = None;
        self.control.source = None;
        self.control.next = None;
        self.control.playing = false;
        self.last_consumed = 0;
        self.last_consumed_at = Instant::now();
        Ok(())
    }

    pub fn recover_output(&mut self, _app: &tauri::AppHandle) -> AppResult<()> {
        let (device, supported) = select_device_and_config(self.control.device_id.as_deref())?;
        #[cfg(target_os = "android")]
        let playing = self.control.playing;
        let session = self.session.as_mut().ok_or("当前音频尚未启动")?;
        let (rate, channels) = {
            let mixer = session.mixer.lock().unwrap();
            (mixer.current.buffer.rate, mixer.current.buffer.channels)
        };
        if supported.sample_rate() != rate || supported.channels() as usize != channels {
            return Err("音频设备格式已变化".into());
        }
        session.stream.take();
        session.output_failed.store(false, Ordering::Release);
        let stream = build_stream(
            &device,
            &supported,
            session.mixer.clone(),
            session.output_failed.clone(),
            session.latency_ms.clone(),
        )?;
        stream
            .play()
            .map_err(|error| format!("恢复音频输出失败：{error}"))?;
        session.stream = Some(stream);
        #[cfg(target_os = "android")]
        if !playing {
            session.set_running(false);
        }
        self.last_status = None;
        self.last_consumed = 0;
        self.last_consumed_at = Instant::now();
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn load(
        &mut self,
        _app: &tauri::AppHandle,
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
        self.recovering_device = false;
        self.load_internal(resolved, resource, generation, position_ms, playing, volume)
    }

    pub fn intent(
        &mut self,
        _app: &tauri::AppHandle,
        playing: bool,
        volume: f64,
        seek: Option<u64>,
    ) -> AppResult<()> {
        if let Some(position) = seek {
            if let Some((resolved, resource, generation)) = self.current.clone() {
                return self
                    .load_internal(resolved, resource, generation, position, playing, volume);
            }
        }
        self.control.playing = playing;
        self.control.volume = volume;
        if let Some(session) = &mut self.session {
            session.mixer.lock().unwrap().intent(playing, volume as f32);
            session.drained_at = None;
            #[cfg(target_os = "android")]
            session.set_running(playing);
        }
        Ok(())
    }

    pub fn accepts(&mut self, feedback: &Feedback) -> bool {
        if feedback.serial != self.control.serial || feedback.sequence <= self.last_sequence {
            return false;
        }
        self.last_sequence = feedback.sequence;
        true
    }

    pub fn poll(&mut self) -> Option<Feedback> {
        let session = self.session.as_mut()?;
        let mixer = session.mixer.lock().unwrap();
        let position_ms = mixer.current.position_ms();
        let duration_ms = mixer
            .current
            .cue_start_ms
            .saturating_add(mixer.current.duration_ms());
        let consumed = mixer.current.buffer.consumed.load(Ordering::Acquire);
        if consumed != self.last_consumed {
            self.last_consumed = consumed;
            self.last_consumed_at = Instant::now();
        }
        let mut next_source = None;
        let mut error = None;
        let mut retryable = false;
        let kind = if session.output_failed.load(Ordering::Acquire) {
            if self.recovering_device {
                error = Some("系统默认音频设备不可用".into());
                FeedbackKind::DeviceError
            } else {
                self.recovering_device = true;
                FeedbackKind::DeviceDefault
            }
        } else if mixer.transition_started && self.control.next.is_some() {
            next_source = Some(mixer.current.token.clone());
            FeedbackKind::Transition
        } else if mixer.transition_finished {
            FeedbackKind::TransitionEnd
        } else if mixer
            .next
            .as_ref()
            .is_some_and(|voice| voice.buffer.failed.load(Ordering::Acquire))
        {
            let next = mixer.next.as_ref().unwrap();
            retryable = next.buffer.failure_retryable.load(Ordering::Acquire);
            next_source = Some(next.token.clone());
            FeedbackKind::PreloadError
        } else if mixer.current.buffer.failed.load(Ordering::Acquire) {
            error = mixer.current.buffer.error.lock().unwrap().clone();
            retryable = mixer
                .current
                .buffer
                .failure_retryable
                .load(Ordering::Acquire);
            FeedbackKind::Error
        } else if mixer.playing
            && !mixer.buffering
            && !mixer.current.buffer.samples.is_empty()
            && self.last_consumed_at.elapsed() >= OUTPUT_STALL_TIMEOUT
        {
            FeedbackKind::OutputStalled
        } else if mixer.playing
            && mixer.current.finished()
            && mixer.outgoing.is_none()
            && mixer.next.as_ref().is_some_and(Voice::ready)
        {
            let next = mixer.next.as_ref().unwrap();
            next_source = Some(next.token.clone());
            FeedbackKind::HandoffReady
        } else if mixer.playing && mixer.current.finished() && mixer.outgoing.is_none() {
            let drained_at = session.drained_at.get_or_insert_with(Instant::now);
            if drained_at.elapsed()
                < Duration::from_millis(session.latency_ms.load(Ordering::Relaxed))
            {
                return None;
            }
            FeedbackKind::Ended
        } else {
            let status = if !mixer.playing {
                FeedbackKind::Paused
            } else if mixer.buffering || mixer.current.buffer.consumed.load(Ordering::Acquire) == 0
            {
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
        self.sequence = self.sequence.wrapping_add(1);
        Some(Feedback {
            serial: self.control.serial,
            sequence: self.sequence,
            kind,
            position_ms,
            duration_ms,
            error,
            retryable,
            next_source,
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
        let (device, supported) = select_device_and_config(self.control.device_id.as_deref())?;
        self.session.take();
        self.prepared = None;
        let token = uuid::Uuid::new_v4().to_string();
        let cue_start_ms = resolved.track.cue().map_or(0, |cue| cue.start_ms);
        let decoder = Decoder::spawn_with_resource(
            resolved.clone(),
            supported.sample_rate(),
            supported.channels() as usize,
            position_ms,
            resource.clone(),
            generation,
        )?;
        let mixer = Arc::new(Mutex::new(Mixer::new(
            Voice::new(
                decoder.buffer.clone(),
                cue_start_ms.saturating_add(position_ms),
                cue_start_ms,
                token.clone(),
            ),
            playing,
            volume as f32,
            self.control.fades,
            self.control.crossfade_ms,
        )));
        let output_failed = Arc::new(AtomicBool::new(false));
        let latency_ms = Arc::new(AtomicU64::new(100));
        let stream = build_stream(
            &device,
            &supported,
            mixer.clone(),
            output_failed.clone(),
            latency_ms.clone(),
        )?;
        stream
            .play()
            .map_err(|error| format!("启动音频输出失败：{error}"))?;
        self.session = Some(Session {
            stream: Some(stream),
            mixer,
            decoders: vec![decoder],
            output_failed,
            latency_ms,
            drained_at: None,
            #[cfg(target_os = "android")]
            running: true,
        });
        #[cfg(target_os = "android")]
        if !playing {
            if let Some(session) = &mut self.session {
                session.set_running(false);
            }
        }
        self.control.serial = self.control.serial.wrapping_add(1);
        self.last_sequence = 0;
        self.last_status = None;
        self.control.source = Some(token);
        self.control.next = None;
        self.control.position_ms = position_ms;
        self.control.start_ms = cue_start_ms;
        self.control.end_ms = resolved.track.cue().map(|cue| cue.end_ms);
        self.control.playing = playing;
        self.control.volume = volume;
        self.current = Some((resolved, resource, generation));
        self.last_consumed = 0;
        self.last_consumed_at = Instant::now();
        self.recovering_device = false;
        Ok(())
    }
}

const DEVICE_CONFIG_RETRY_DELAYS_MS: [u64; 2] = [120, 240];

fn select_device_and_config(
    selected: Option<&str>,
) -> AppResult<(cpal::Device, cpal::SupportedStreamConfig)> {
    let mut attempt = 0usize;
    loop {
        let result = select_device(selected).and_then(|device| {
            let supported = device.default_output_config().map_err(|error| {
                crate::infrastructure::diagnostics::warn_error(
                    "playback.audio.output_config",
                    &error,
                );
                format!("读取音频设备配置失败：{error}")
            })?;
            if supported.channels() == 0
                || supported.channels() > 32
                || supported.sample_rate() == 0
            {
                return Err("不支持的音频设备配置".into());
            }
            Ok((device, supported))
        });
        match result {
            Ok(pair) => return Ok(pair),
            Err(error) => {
                let Some(&delay_ms) = DEVICE_CONFIG_RETRY_DELAYS_MS.get(attempt) else {
                    return Err(error);
                };
                attempt += 1;
                log::warn!(
                    target: "nons::audio",
                    "operation=playback.audio.device_retry attempt={attempt} delay_ms={delay_ms} reason={error}"
                );
                std::thread::sleep(Duration::from_millis(delay_ms));
            }
        }
    }
}

#[cfg(windows)]
fn select_device(selected: Option<&str>) -> AppResult<cpal::Device> {
    let host = cpal::default_host();
    let default_id = match selected {
        Some(_) => None,
        None => Some(default_device::default_output_device_id()?),
    };
    let device = host
        .output_devices()
        .map_err(|error| format!("枚举音频设备失败：{error}"))?
        .find(|device| {
            let Ok(id) = device.id() else {
                return false;
            };
            match (selected, &default_id) {
                (Some(selected), _) => id.to_string() == selected,
                (None, Some(default_id)) => id.id() == default_id,
                (None, None) => false,
            }
        });
    match (device, default_id) {
        (Some(device), _) => Ok(device),
        (None, Some(_)) => Err("没有可用的音频输出设备".into()),
        (None, None) => Err("所选音频输出设备不可用".into()),
    }
}

#[cfg(not(windows))]
fn select_device(selected: Option<&str>) -> AppResult<cpal::Device> {
    let host = cpal::default_host();
    if let Some(selected) = selected {
        host.output_devices()
            .map_err(|error| format!("枚举音频设备失败：{error}"))?
            .find(|device| device.id().map(|id| id.to_string()).ok().as_deref() == Some(selected))
            .ok_or_else(|| "所选音频输出设备不可用".into())
    } else {
        host.default_output_device()
            .ok_or_else(|| "没有可用的音频输出设备".into())
    }
}

#[cfg(not(target_os = "android"))]
pub(crate) fn output_devices() -> AppResult<Vec<super::engine::OutputDevice>> {
    Ok(cpal::default_host()
        .output_devices()
        .map_err(|error| format!("枚举音频设备失败：{error}"))?
        .filter_map(|device| {
            Some(super::engine::OutputDevice {
                id: device.id().ok()?.to_string(),
                name: device.description().ok()?.name().to_owned(),
            })
        })
        .collect())
}

fn build_stream(
    device: &cpal::Device,
    supported: &cpal::SupportedStreamConfig,
    mixer: Arc<Mutex<Mixer>>,
    failed: Arc<AtomicBool>,
    latency: Arc<AtomicU64>,
) -> AppResult<cpal::Stream> {
    let config = supported.config();
    macro_rules! build {
        ($sample:ty) => {
            build_typed::<$sample>(device, config, mixer, failed, latency)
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
    mixer: Arc<Mutex<Mixer>>,
    failed: Arc<AtomicBool>,
    latency: Arc<AtomicU64>,
) -> AppResult<cpal::Stream> {
    let rate = config.sample_rate;
    let channels = config.channels as usize;
    device
        .build_output_stream(
            config,
            move |data: &mut [T], info| {
                let timestamp = info.timestamp();
                let delay = timestamp.playback.duration_since(timestamp.callback);
                latency.store(
                    output_drain_ms(delay, data.len(), rate, channels),
                    Ordering::Relaxed,
                );
                if let Ok(mut mixer) = mixer.try_lock() {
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
                    failed.store(true, Ordering::Release);
                }
            },
            None,
        )
        .map_err(|error| format!("创建音频输出失败：{error}"))
}

fn output_drain_ms(delay: Duration, samples: usize, rate: u32, channels: usize) -> u64 {
    // The playback timestamp refers to the first frame in this callback, not its end.
    let frames = samples / channels;
    let block_ms = (frames as u64 * 1000).div_ceil(u64::from(rate));
    (delay.as_millis().min(u64::MAX as u128) as u64).saturating_add(block_ms)
}

#[cfg(test)]
mod tests;
