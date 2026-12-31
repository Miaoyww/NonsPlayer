//! Dedicated OS thread owning the audio output stream (CPAL shared or Windows WASAPI exclusive),
//! COM apartment (MTA on Windows), endpoint notifications, debounced hot-plug handling, and
//! device-only recovery.
//!
//! Keeping all COM/device/stream teardown off Tokio workers guarantees:
//! - Zero STA/MTA mixing on Tokio threads.
//! - Zero `std::thread::sleep` or `Stream::drop` stalls in the playback actor.
//! - Transient Bluetooth profile switches or exclusive preemptions enter a recoverable path
//!   instead of stopping playback with a fatal error or overwriting the user's saved settings.

#[cfg(windows)]
use super::wasapi_exclusive::ExclusiveStream;
use super::{
    build_stream, decoder::SourceAudioFormat, default_device::EndpointWatcher, mixer::Mixer,
    mixer::RtState, OutputDevice,
};
use crate::model::{AppResult, AudioOutputMode, AudioOutputStatus};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use crossbeam_queue::ArrayQueue;
use std::{
    sync::{atomic::Ordering, mpsc, Arc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const ENDPOINT_DEBOUNCE: Duration = Duration::from_millis(300);
const SWITCH_RETRY_DELAYS_MS: [u64; 2] = [120, 240];
const RECOVERY_RETRY_DELAYS_MS: [u64; 4] = [150, 300, 600, 1200];
#[cfg(windows)]
const EXCLUSIVE_RECOVERY_RETRY_DELAYS_MS: [u64; 2] = [150, 300];

#[derive(Clone, Debug)]
pub(super) enum OutputEvent {
    /// Device temporarily unavailable during recovery; Mixer & decoders stay alive.
    Waiting,
    /// Output stream rebound cleanly with the existing format.
    Rebound,
    /// Output device switched to a different sample rate or channel count.
    FormatChanged {
        rate: u32,
        channels: usize,
        position_ms: u64,
        status: AudioOutputStatus,
    },
    /// An explicitly pinned device remained unavailable after recovery retries.
    DeviceUnavailable { error: String },
    /// Active output mode/format or exclusive fallback status changed.
    StatusChanged(AudioOutputStatus),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct OutputFormat {
    pub rate: u32,
    pub channels: usize,
    pub status: AudioOutputStatus,
}

#[derive(Clone, Debug)]
pub(super) enum OpenOutcome {
    Opened(OutputFormat),
    /// Exclusive open fell back to shared mode whose rate/channels differ from the prepared mixer.
    FallbackFormatChanged(OutputFormat),
}

#[derive(Clone, Debug)]
pub(super) enum SwitchOutcome {
    Unchanged(AudioOutputStatus),
    Rebound(AudioOutputStatus),
    FormatChanged(OutputFormat),
}

#[allow(dead_code)]
enum OutputStream {
    Shared(cpal::Stream),
    #[cfg(windows)]
    WasapiExclusive(ExclusiveStream),
}

impl OutputStream {
    fn is_exclusive(&self) -> bool {
        match self {
            Self::Shared(_) => false,
            #[cfg(windows)]
            Self::WasapiExclusive(_) => true,
        }
    }
}

enum Signal {
    ProbeFormat {
        device_id: Option<String>,
        exclusive: bool,
        preferred_source: Option<SourceAudioFormat>,
        reply: mpsc::Sender<AppResult<OutputFormat>>,
    },
    Open {
        device_id: Option<String>,
        exclusive: bool,
        preferred_source: Option<SourceAudioFormat>,
        mixer: Mixer,
        rt: Arc<RtState>,
        reply: mpsc::Sender<AppResult<OpenOutcome>>,
    },
    SwitchDevice {
        device_id: Option<String>,
        exclusive: bool,
        preferred_source: Option<SourceAudioFormat>,
        reply: mpsc::Sender<AppResult<SwitchOutcome>>,
    },
    SuspendExclusive {
        reply: mpsc::Sender<bool>,
    },
    ResumeExclusive {
        preferred_source: Option<SourceAudioFormat>,
        reply: mpsc::Sender<AppResult<SwitchOutcome>>,
    },
    Rebind,
    Close {
        reply: mpsc::Sender<()>,
    },
    EndpointChanged,
    StreamError,
    Shutdown,
}

struct ActiveStream {
    stream: Option<OutputStream>,
    rt: Arc<RtState>,
    mixer_return: Arc<ArrayQueue<Mixer>>,
    detached_mixer: Option<Mixer>,
    rate: u32,
    channels: usize,
    endpoint_id: Option<String>,
    status: AudioOutputStatus,
}

impl ActiveStream {
    fn take_mixer(&mut self) -> Option<Mixer> {
        self.stream.take();
        self.detached_mixer
            .take()
            .or_else(|| self.mixer_return.pop())
    }

    fn current_position_ms(&self) -> u64 {
        self.rt.current_position_ms.load(Ordering::Acquire)
    }

    fn into_dropped(mut self) {
        self.stream.take();
        self.detached_mixer.take();
        while self.mixer_return.pop().is_some() {}
    }

    fn is_exclusive_active(&self) -> bool {
        self.stream.as_ref().is_some_and(OutputStream::is_exclusive)
    }
}

fn cpal_format_meta(supported: &cpal::SupportedStreamConfig) -> (Option<u16>, Option<String>) {
    use cpal::SampleFormat;
    match supported.sample_format() {
        SampleFormat::I8 | SampleFormat::U8 => (Some(8), Some("8-bit".into())),
        SampleFormat::I16 | SampleFormat::U16 => (Some(16), Some("16-bit".into())),
        SampleFormat::I24 | SampleFormat::U24 => (Some(24), Some("24-bit".into())),
        SampleFormat::I32 | SampleFormat::U32 => (Some(32), Some("32-bit".into())),
        SampleFormat::F32 => (Some(32), Some("32-bit float".into())),
        SampleFormat::F64 => (Some(64), Some("64-bit float".into())),
        SampleFormat::I64 | SampleFormat::U64 => (Some(64), Some("64-bit".into())),
        _ => (None, None),
    }
}

fn shared_status(
    supported: &cpal::SupportedStreamConfig,
    fallback_reason: Option<String>,
    fallback_seq: u64,
) -> AudioOutputStatus {
    let (bit_depth, sample_format) = cpal_format_meta(supported);
    AudioOutputStatus {
        mode: AudioOutputMode::Shared,
        sample_rate: Some(supported.sample_rate()),
        channels: Some(supported.channels()),
        bit_depth,
        sample_format,
        fallback_reason,
        fallback_seq,
    }
}

#[cfg(windows)]
fn exclusive_status(
    format: super::wasapi_exclusive::ExclusiveFormat,
    fallback_seq: u64,
) -> AudioOutputStatus {
    AudioOutputStatus {
        mode: AudioOutputMode::WasapiExclusive,
        sample_rate: Some(format.rate),
        channels: Some(format.channels as u16),
        bit_depth: Some(format.sample_format.bit_depth()),
        sample_format: Some(format.sample_format.label().into()),
        fallback_reason: None,
        fallback_seq,
    }
}

struct SinkRuntime {
    active: Option<ActiveStream>,
    target_device_id: Option<String>,
    exclusive_requested: bool,
    preferred_source: Option<SourceAudioFormat>,
    suspended_exclusive: bool,
    events: Arc<ArrayQueue<OutputEvent>>,
    signal_tx: mpsc::Sender<Signal>,
    debounce_until: Option<Instant>,
    retry_attempt: usize,
    #[cfg(windows)]
    exclusive_retry_attempt: usize,
    retry_at: Option<Instant>,
    waiting_reported: bool,
    unavailable_reported: bool,
    fallback_seq: u64,
    last_status: AudioOutputStatus,
    #[cfg(windows)]
    enumerator: Option<windows::Win32::Media::Audio::IMMDeviceEnumerator>,
}

impl SinkRuntime {
    fn new(events: Arc<ArrayQueue<OutputEvent>>, signal_tx: mpsc::Sender<Signal>) -> Self {
        Self {
            active: None,
            target_device_id: None,
            exclusive_requested: false,
            preferred_source: None,
            suspended_exclusive: false,
            events,
            signal_tx,
            debounce_until: None,
            retry_attempt: 0,
            #[cfg(windows)]
            exclusive_retry_attempt: 0,
            retry_at: None,
            waiting_reported: false,
            unavailable_reported: false,
            fallback_seq: 0,
            last_status: AudioOutputStatus::default(),
            #[cfg(windows)]
            enumerator: super::default_device::create_enumerator().ok(),
        }
    }

    fn emit(&self, event: OutputEvent) {
        let _ = self.events.push(event);
    }

    fn publish_status(&mut self, status: AudioOutputStatus) {
        if self.last_status != status {
            self.last_status = status.clone();
            self.emit(OutputEvent::StatusChanged(status));
        }
    }

    fn clear_recovery(&mut self) {
        self.retry_attempt = 0;
        #[cfg(windows)]
        {
            self.exclusive_retry_attempt = 0;
        }
        self.retry_at = None;
        self.waiting_reported = false;
        self.unavailable_reported = false;
    }

    fn current_default_id(&self) -> Option<String> {
        #[cfg(windows)]
        {
            self.enumerator
                .as_ref()
                .and_then(|e| super::default_device::query_default_endpoint_id(e).ok())
        }
        #[cfg(not(windows))]
        {
            cpal::default_host()
                .default_output_device()
                .and_then(|d| d.id().ok().map(|id| id.to_string()))
        }
    }

    fn next_deadline(&self) -> Option<Instant> {
        match (self.debounce_until, self.retry_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    fn effective_exclusive(&self, requested: bool) -> bool {
        cfg!(windows) && requested
    }

    fn handle_probe(
        &mut self,
        device_id: Option<String>,
        exclusive: bool,
        preferred_source: Option<SourceAudioFormat>,
    ) -> AppResult<OutputFormat> {
        #[cfg(windows)]
        if self.effective_exclusive(exclusive) {
            let source = preferred_source.unwrap_or(SourceAudioFormat {
                rate: 48_000,
                channels: 2,
            });
            match ExclusiveStream::probe(device_id.as_deref(), source.rate, source.channels) {
                Ok((format, _)) => {
                    return Ok(OutputFormat {
                        rate: format.rate,
                        channels: format.channels,
                        status: exclusive_status(format, self.fallback_seq),
                    });
                }
                Err(error) => {
                    log::warn!(
                        target: "nons::audio",
                        "operation=playback.wasapi_exclusive.probe_fallback reason={}",
                        error.message
                    );
                    let (_, supported, _) =
                        select_device_and_config(device_id.as_deref(), &SWITCH_RETRY_DELAYS_MS)?;
                    return Ok(OutputFormat {
                        rate: supported.sample_rate(),
                        channels: supported.channels() as usize,
                        status: shared_status(&supported, Some(error.message), self.fallback_seq),
                    });
                }
            }
        }
        let _ = (exclusive, preferred_source);
        let (_, supported, _) =
            select_device_and_config(device_id.as_deref(), &SWITCH_RETRY_DELAYS_MS)?;
        Ok(OutputFormat {
            rate: supported.sample_rate(),
            channels: supported.channels() as usize,
            status: shared_status(&supported, None, self.fallback_seq),
        })
    }

    fn open_shared_stream(
        &mut self,
        device_id: Option<&str>,
        delays_ms: &[u64],
        mixer: Mixer,
        mixer_return: Arc<ArrayQueue<Mixer>>,
        rt: Arc<RtState>,
        fallback_reason: Option<String>,
        increment_fallback: bool,
    ) -> AppResult<(OutputStream, OutputFormat, Option<String>)> {
        let (device, supported, endpoint_id) = select_device_and_config(device_id, delays_ms)?;
        let rate = supported.sample_rate();
        let channels = supported.channels() as usize;
        rt.output_failed.store(false, Ordering::Release);
        let stream = build_stream(
            &device,
            &supported,
            mixer,
            mixer_return,
            rt,
            self.stream_error_callback(),
        )?;
        stream
            .play()
            .map_err(|error| format!("启动音频输出失败：{error}"))?;
        if increment_fallback && fallback_reason.is_some() {
            self.fallback_seq = self.fallback_seq.saturating_add(1);
        }
        let status = shared_status(&supported, fallback_reason, self.fallback_seq);
        Ok((
            OutputStream::Shared(stream),
            OutputFormat {
                rate,
                channels,
                status,
            },
            endpoint_id,
        ))
    }

    fn handle_open(
        &mut self,
        device_id: Option<String>,
        exclusive: bool,
        preferred_source: Option<SourceAudioFormat>,
        mixer: Mixer,
        rt: Arc<RtState>,
    ) -> AppResult<OpenOutcome> {
        if let Some(old) = self.active.take() {
            old.into_dropped();
        }
        self.target_device_id = device_id.clone();
        self.exclusive_requested = self.effective_exclusive(exclusive);
        self.preferred_source = preferred_source;
        self.suspended_exclusive = false;
        self.clear_recovery();
        self.debounce_until = None;

        let expected_rate = mixer.current_rate();
        let expected_channels = mixer.current_channels();
        let mixer_return = Arc::new(ArrayQueue::new(1));
        rt.output_failed.store(false, Ordering::Release);

        #[cfg(windows)]
        if self.exclusive_requested {
            let source = preferred_source.unwrap_or(SourceAudioFormat {
                rate: expected_rate,
                channels: expected_channels,
            });
            match ExclusiveStream::open(
                device_id.as_deref(),
                source.rate,
                source.channels,
                mixer,
                mixer_return.clone(),
                rt.clone(),
                self.stream_error_callback(),
            ) {
                Ok(stream) => {
                    let fmt = stream.format();
                    let endpoint_id = stream.endpoint_id();
                    let status = exclusive_status(fmt, self.fallback_seq);
                    log::info!(
                        target: "nons::audio",
                        "operation=playback.wasapi_exclusive.opened rate={} ch={} bits={} timing={:?}",
                        fmt.rate,
                        fmt.channels,
                        fmt.sample_format.bit_depth(),
                        stream.timing()
                    );
                    if fmt.rate != expected_rate || fmt.channels != expected_channels {
                        drop(stream);
                        while mixer_return.pop().is_some() {}
                        return Ok(OpenOutcome::FallbackFormatChanged(OutputFormat {
                            rate: fmt.rate,
                            channels: fmt.channels,
                            status,
                        }));
                    }
                    self.active = Some(ActiveStream {
                        stream: Some(OutputStream::WasapiExclusive(stream)),
                        rt,
                        mixer_return,
                        detached_mixer: None,
                        rate: fmt.rate,
                        channels: fmt.channels,
                        endpoint_id,
                        status: status.clone(),
                    });
                    self.publish_status(status.clone());
                    return Ok(OpenOutcome::Opened(OutputFormat {
                        rate: fmt.rate,
                        channels: fmt.channels,
                        status,
                    }));
                }
                Err(error) => {
                    log::warn!(
                        target: "nons::audio",
                        "operation=playback.wasapi_exclusive.open_fallback reason={} device_unavailable={}",
                        error.message,
                        error.device_unavailable
                    );
                    let Some(recovered_mixer) = mixer_return.pop() else {
                        return Err(error.message);
                    };
                    // Probe shared config first to ensure rate/channels match the prepared mixer.
                    let (_, supported, _) =
                        select_device_and_config(device_id.as_deref(), &SWITCH_RETRY_DELAYS_MS)?;
                    if supported.sample_rate() != expected_rate
                        || supported.channels() as usize != expected_channels
                    {
                        drop(recovered_mixer);
                        self.fallback_seq = self.fallback_seq.saturating_add(1);
                        let status =
                            shared_status(&supported, Some(error.message), self.fallback_seq);
                        self.publish_status(status.clone());
                        return Ok(OpenOutcome::FallbackFormatChanged(OutputFormat {
                            rate: supported.sample_rate(),
                            channels: supported.channels() as usize,
                            status,
                        }));
                    }
                    let (stream, fmt, endpoint_id) = self.open_shared_stream(
                        device_id.as_deref(),
                        &SWITCH_RETRY_DELAYS_MS,
                        recovered_mixer,
                        mixer_return.clone(),
                        rt.clone(),
                        Some(error.message),
                        true,
                    )?;
                    self.active = Some(ActiveStream {
                        stream: Some(stream),
                        rt,
                        mixer_return,
                        detached_mixer: None,
                        rate: fmt.rate,
                        channels: fmt.channels,
                        endpoint_id,
                        status: fmt.status.clone(),
                    });
                    self.publish_status(fmt.status.clone());
                    return Ok(OpenOutcome::Opened(fmt));
                }
            }
        }

        let (stream, fmt, endpoint_id) = self.open_shared_stream(
            device_id.as_deref(),
            &SWITCH_RETRY_DELAYS_MS,
            mixer,
            mixer_return.clone(),
            rt.clone(),
            None,
            false,
        )?;
        self.active = Some(ActiveStream {
            stream: Some(stream),
            rt,
            mixer_return,
            detached_mixer: None,
            rate: fmt.rate,
            channels: fmt.channels,
            endpoint_id,
            status: fmt.status.clone(),
        });
        self.publish_status(fmt.status.clone());
        Ok(OpenOutcome::Opened(fmt))
    }

    fn handle_switch(
        &mut self,
        device_id: Option<String>,
        exclusive: bool,
        preferred_source: Option<SourceAudioFormat>,
    ) -> AppResult<SwitchOutcome> {
        let exclusive = self.effective_exclusive(exclusive);
        let source_for_probe = preferred_source.or(self.preferred_source);
        let probed = self.handle_probe(device_id.clone(), exclusive, source_for_probe)?;

        let Some(active) = self.active.as_mut() else {
            self.target_device_id = device_id;
            self.exclusive_requested = exclusive;
            self.preferred_source = source_for_probe;
            self.suspended_exclusive = false;
            self.clear_recovery();
            self.debounce_until = None;
            let status = if exclusive && probed.status.fallback_reason.is_some() {
                self.fallback_seq = self.fallback_seq.saturating_add(1);
                AudioOutputStatus {
                    fallback_seq: self.fallback_seq,
                    ..probed.status
                }
            } else {
                probed.status
            };
            self.publish_status(status.clone());
            return Ok(SwitchOutcome::Unchanged(status));
        };

        let same_target = self.target_device_id == device_id;
        let same_mode = self.exclusive_requested == exclusive
            && (!exclusive || active.is_exclusive_active() || self.suspended_exclusive);
        let output_failed = active.rt.output_failed.load(Ordering::Acquire);
        if same_target
            && same_mode
            && (active.stream.is_some() || self.suspended_exclusive)
            && !output_failed
        {
            return Ok(SwitchOutcome::Unchanged(active.status.clone()));
        }

        if probed.rate != active.rate || probed.channels != active.channels {
            log::info!(
                target: "nons::audio",
                "operation=playback.audio.switch stage=format_changed follow_default={} exclusive={exclusive} old_rate={} old_ch={} new_rate={} new_ch={}",
                device_id.is_none(),
                active.rate,
                active.channels,
                probed.rate,
                probed.channels,
            );
            self.target_device_id = device_id;
            self.exclusive_requested = exclusive;
            self.preferred_source = source_for_probe;
            self.suspended_exclusive = false;
            self.clear_recovery();
            self.debounce_until = None;
            if let Some(old) = self.active.take() {
                old.into_dropped();
            }
            return Ok(SwitchOutcome::FormatChanged(probed));
        }

        // If exclusive stream is currently suspended (paused), update config without grabbing device.
        if self.suspended_exclusive && exclusive {
            self.target_device_id = device_id;
            self.exclusive_requested = true;
            self.preferred_source = source_for_probe;
            self.clear_recovery();
            self.debounce_until = None;
            return Ok(SwitchOutcome::Unchanged(probed.status));
        }

        let Some(mixer) = active.take_mixer() else {
            return Err("音频混音状态不可用".into());
        };
        let active_rate = active.rate;
        let active_channels = active.channels;
        let mixer_return = active.mixer_return.clone();
        let rt = active.rt.clone();
        let prev_device_id = self.target_device_id.clone();
        let prev_exclusive = self.exclusive_requested;
        self.suspended_exclusive = false;

        match self.open_matching_stream(
            device_id.as_deref(),
            exclusive,
            source_for_probe,
            active_rate,
            active_channels,
            mixer,
            mixer_return.clone(),
            rt,
        ) {
            Ok((stream, status, endpoint_id)) => {
                if let Some(active) = self.active.as_mut() {
                    active.stream = Some(stream);
                    active.endpoint_id = endpoint_id;
                    active.status = status.clone();
                }
                self.target_device_id = device_id;
                self.exclusive_requested = exclusive;
                self.preferred_source = source_for_probe;
                self.clear_recovery();
                self.debounce_until = None;
                self.publish_status(status.clone());
                Ok(SwitchOutcome::Rebound(status))
            }
            Err(SwitchOpenError::FormatChanged(fmt)) => {
                if let Some(old) = self.active.take() {
                    old.into_dropped();
                }
                self.target_device_id = device_id;
                self.exclusive_requested = exclusive;
                self.preferred_source = source_for_probe;
                self.clear_recovery();
                self.debounce_until = None;
                Ok(SwitchOutcome::FormatChanged(fmt))
            }
            Err(SwitchOpenError::Failed(error)) => {
                if let Some(active) = self.active.as_mut() {
                    if let Some(recovered) = active.mixer_return.pop() {
                        active.detached_mixer = Some(recovered);
                    }
                }
                if prev_device_id != device_id || prev_exclusive != exclusive {
                    self.try_restore_active(&prev_device_id, prev_exclusive);
                }
                Err(error)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn open_matching_stream(
        &mut self,
        device_id: Option<&str>,
        exclusive: bool,
        preferred_source: Option<SourceAudioFormat>,
        expected_rate: u32,
        expected_channels: usize,
        mixer: Mixer,
        mixer_return: Arc<ArrayQueue<Mixer>>,
        rt: Arc<RtState>,
    ) -> Result<(OutputStream, AudioOutputStatus, Option<String>), SwitchOpenError> {
        rt.output_failed.store(false, Ordering::Release);
        #[cfg(windows)]
        if self.effective_exclusive(exclusive) {
            let source = preferred_source.unwrap_or(SourceAudioFormat {
                rate: expected_rate,
                channels: expected_channels,
            });
            match ExclusiveStream::open(
                device_id,
                source.rate,
                source.channels,
                mixer,
                mixer_return.clone(),
                rt.clone(),
                self.stream_error_callback(),
            ) {
                Ok(stream) => {
                    let fmt = stream.format();
                    let endpoint_id = stream.endpoint_id();
                    let status = exclusive_status(fmt, self.fallback_seq);
                    if fmt.rate != expected_rate || fmt.channels != expected_channels {
                        drop(stream);
                        return Err(SwitchOpenError::FormatChanged(OutputFormat {
                            rate: fmt.rate,
                            channels: fmt.channels,
                            status,
                        }));
                    }
                    return Ok((OutputStream::WasapiExclusive(stream), status, endpoint_id));
                }
                Err(error) => {
                    log::warn!(
                        target: "nons::audio",
                        "operation=playback.wasapi_exclusive.switch_fallback reason={}",
                        error.message
                    );
                    let Some(recovered_mixer) = mixer_return.pop() else {
                        return Err(SwitchOpenError::Failed(error.message));
                    };
                    let (_, supported, _) =
                        select_device_and_config(device_id, &SWITCH_RETRY_DELAYS_MS)
                            .map_err(SwitchOpenError::Failed)?;
                    if supported.sample_rate() != expected_rate
                        || supported.channels() as usize != expected_channels
                    {
                        drop(recovered_mixer);
                        self.fallback_seq = self.fallback_seq.saturating_add(1);
                        let status =
                            shared_status(&supported, Some(error.message), self.fallback_seq);
                        self.publish_status(status.clone());
                        return Err(SwitchOpenError::FormatChanged(OutputFormat {
                            rate: supported.sample_rate(),
                            channels: supported.channels() as usize,
                            status,
                        }));
                    }
                    let (stream, fmt, endpoint_id) = self
                        .open_shared_stream(
                            device_id,
                            &SWITCH_RETRY_DELAYS_MS,
                            recovered_mixer,
                            mixer_return,
                            rt,
                            Some(error.message),
                            true,
                        )
                        .map_err(SwitchOpenError::Failed)?;
                    return Ok((stream, fmt.status, endpoint_id));
                }
            }
        }
        let _ = (exclusive, preferred_source);
        let (_, supported, _) = select_device_and_config(device_id, &SWITCH_RETRY_DELAYS_MS)
            .map_err(SwitchOpenError::Failed)?;
        if supported.sample_rate() != expected_rate
            || supported.channels() as usize != expected_channels
        {
            let _ = mixer_return.push(mixer);
            return Err(SwitchOpenError::FormatChanged(OutputFormat {
                rate: supported.sample_rate(),
                channels: supported.channels() as usize,
                status: shared_status(&supported, None, self.fallback_seq),
            }));
        }
        let (stream, fmt, endpoint_id) = self
            .open_shared_stream(
                device_id,
                &SWITCH_RETRY_DELAYS_MS,
                mixer,
                mixer_return,
                rt,
                None,
                false,
            )
            .map_err(SwitchOpenError::Failed)?;
        Ok((stream, fmt.status, endpoint_id))
    }

    fn handle_suspend_exclusive(&mut self) -> bool {
        let Some(active) = self.active.as_mut() else {
            return false;
        };
        if !active.is_exclusive_active() {
            return false;
        }
        if let Some(mixer) = active.take_mixer() {
            active.detached_mixer = Some(mixer);
        }
        self.suspended_exclusive = true;
        self.debounce_until = None;
        self.clear_recovery();
        log::info!(
            target: "nons::audio",
            "operation=playback.wasapi_exclusive.suspended"
        );
        true
    }

    fn handle_resume_exclusive(
        &mut self,
        preferred_source: Option<SourceAudioFormat>,
    ) -> AppResult<SwitchOutcome> {
        if let Some(src) = preferred_source {
            self.preferred_source = Some(src);
        }
        if !self.suspended_exclusive {
            let status = self
                .active
                .as_ref()
                .map_or_else(|| self.last_status.clone(), |a| a.status.clone());
            return Ok(SwitchOutcome::Unchanged(status));
        }
        self.suspended_exclusive = false;
        let Some(active) = self.active.as_mut() else {
            return Ok(SwitchOutcome::Unchanged(self.last_status.clone()));
        };
        let Some(mixer) = active.take_mixer() else {
            return Err("音频混音状态不可用".into());
        };
        let rate = active.rate;
        let channels = active.channels;
        let mixer_return = active.mixer_return.clone();
        let rt = active.rt.clone();
        let device_id = self.target_device_id.clone();
        let exclusive = self.exclusive_requested;
        let source = self.preferred_source;

        match self.open_matching_stream(
            device_id.as_deref(),
            exclusive,
            source,
            rate,
            channels,
            mixer,
            mixer_return,
            rt,
        ) {
            Ok((stream, status, endpoint_id)) => {
                if let Some(active) = self.active.as_mut() {
                    active.stream = Some(stream);
                    active.endpoint_id = endpoint_id;
                    active.status = status.clone();
                }
                self.clear_recovery();
                self.publish_status(status.clone());
                Ok(SwitchOutcome::Rebound(status))
            }
            Err(SwitchOpenError::FormatChanged(fmt)) => {
                if let Some(old) = self.active.take() {
                    old.into_dropped();
                }
                self.clear_recovery();
                Ok(SwitchOutcome::FormatChanged(fmt))
            }
            Err(SwitchOpenError::Failed(error)) => {
                if let Some(active) = self.active.as_mut() {
                    if let Some(recovered) = active.mixer_return.pop() {
                        active.detached_mixer = Some(recovered);
                    }
                }
                self.schedule_recovery_retry(error.clone());
                Err(error)
            }
        }
    }

    fn try_restore_active(&mut self, device_id: &Option<String>, exclusive: bool) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        let Some(mixer) = active.take_mixer() else {
            return;
        };
        let rate = active.rate;
        let channels = active.channels;
        let mixer_return = active.mixer_return.clone();
        let rt = active.rt.clone();
        let source = self.preferred_source;
        if let Ok((stream, status, endpoint_id)) = self.open_matching_stream(
            device_id.as_deref(),
            exclusive,
            source,
            rate,
            channels,
            mixer,
            mixer_return,
            rt,
        ) {
            if let Some(active) = self.active.as_mut() {
                active.stream = Some(stream);
                active.endpoint_id = endpoint_id;
                active.status = status.clone();
            }
            self.publish_status(status);
            return;
        }
        if let Some(active) = self.active.as_mut() {
            if let Some(recovered) = active.mixer_return.pop() {
                active.detached_mixer = Some(recovered);
            }
        }
    }

    fn handle_rebind(&mut self, force_endpoint_check: bool) {
        if self.suspended_exclusive {
            return;
        }
        let Some(active) = self.active.as_ref() else {
            self.clear_recovery();
            return;
        };
        if force_endpoint_check && self.target_device_id.is_some() {
            if !active.rt.output_failed.load(Ordering::Acquire) && active.stream.is_some() {
                return;
            }
        }
        if force_endpoint_check && self.target_device_id.is_none() {
            let current_default = self.current_default_id();
            if current_default.is_some()
                && current_default == active.endpoint_id
                && active.stream.is_some()
                && !active.rt.output_failed.load(Ordering::Acquire)
            {
                return;
            }
        }

        let target = self.target_device_id.clone();

        #[cfg(windows)]
        if self.exclusive_requested {
            let source = self.preferred_source.unwrap_or(SourceAudioFormat {
                rate: active.rate,
                channels: active.channels,
            });
            let active_rate = active.rate;
            let active_channels = active.channels;
            let position_ms = active.current_position_ms();
            let Some(active_mut) = self.active.as_mut() else {
                return;
            };
            let Some(mixer) = active_mut.take_mixer() else {
                return;
            };
            let mixer_return = active_mut.mixer_return.clone();
            let rt = active_mut.rt.clone();
            rt.output_failed.store(false, Ordering::Release);

            match ExclusiveStream::open(
                target.as_deref(),
                source.rate,
                source.channels,
                mixer,
                mixer_return.clone(),
                rt.clone(),
                self.stream_error_callback(),
            ) {
                Ok(stream) => {
                    let fmt = stream.format();
                    let endpoint_id = stream.endpoint_id();
                    let status = exclusive_status(fmt, self.fallback_seq);
                    if fmt.rate != active_rate || fmt.channels != active_channels {
                        log::info!(
                            target: "nons::audio",
                            "operation=playback.audio.rebind stage=format_changed mode=exclusive follow_default={} old_rate={active_rate} old_ch={active_channels} new_rate={} new_ch={} position_ms={position_ms}",
                            target.is_none(),
                            fmt.rate,
                            fmt.channels,
                        );
                        drop(stream);
                        if let Some(old) = self.active.take() {
                            old.into_dropped();
                        }
                        self.clear_recovery();
                        self.publish_status(status.clone());
                        self.emit(OutputEvent::FormatChanged {
                            rate: fmt.rate,
                            channels: fmt.channels,
                            position_ms,
                            status,
                        });
                        return;
                    }
                    if let Some(active) = self.active.as_mut() {
                        active.stream = Some(OutputStream::WasapiExclusive(stream));
                        active.endpoint_id = endpoint_id;
                        active.status = status.clone();
                    }
                    self.clear_recovery();
                    self.publish_status(status);
                    self.emit(OutputEvent::Rebound);
                    return;
                }
                Err(error) => {
                    if let Some(active) = self.active.as_mut() {
                        if let Some(recovered) = active.mixer_return.pop() {
                            active.detached_mixer = Some(recovered);
                        }
                    }
                    if error.device_unavailable {
                        self.schedule_recovery_retry(error.message);
                        return;
                    }
                    // Retry exclusive up to 2 short backoffs before falling back to shared mode.
                    if let Some(&delay_ms) =
                        EXCLUSIVE_RECOVERY_RETRY_DELAYS_MS.get(self.exclusive_retry_attempt)
                    {
                        self.exclusive_retry_attempt += 1;
                        self.retry_at = Some(Instant::now() + Duration::from_millis(delay_ms));
                        log::warn!(
                            target: "nons::audio",
                            "operation=playback.wasapi_exclusive.recovery_retry attempt={} delay_ms={delay_ms} reason={}",
                            self.exclusive_retry_attempt,
                            error.message
                        );
                        if !self.waiting_reported {
                            self.waiting_reported = true;
                            self.emit(OutputEvent::Waiting);
                        }
                        return;
                    }
                    log::warn!(
                        target: "nons::audio",
                        "operation=playback.wasapi_exclusive.recovery_fallback_shared reason={}",
                        error.message
                    );
                    self.rebind_shared(target.as_deref(), Some(error.message), true);
                    return;
                }
            }
        }

        self.rebind_shared(target.as_deref(), None, false);
    }

    fn rebind_shared(
        &mut self,
        target: Option<&str>,
        fallback_reason: Option<String>,
        increment_fallback: bool,
    ) {
        let result = select_device_and_config(target, &[]);
        match result {
            Ok((device, supported, endpoint_id)) => {
                let new_rate = supported.sample_rate();
                let new_channels = supported.channels() as usize;
                let Some(active) = self.active.as_mut() else {
                    return;
                };
                if new_rate != active.rate || new_channels != active.channels {
                    let position_ms = active.current_position_ms();
                    let endpoint_changed = endpoint_id != active.endpoint_id;
                    let output_failed = active.rt.output_failed.load(Ordering::Acquire);
                    log::info!(
                        target: "nons::audio",
                        "operation=playback.audio.rebind stage=format_changed mode=shared follow_default={} endpoint_changed={endpoint_changed} output_failed={output_failed} old_rate={} old_ch={} new_rate={new_rate} new_ch={new_channels} position_ms={position_ms} fallback_reason={:?}",
                        target.is_none(),
                        active.rate,
                        active.channels,
                        fallback_reason,
                    );
                    if let Some(old) = self.active.take() {
                        old.into_dropped();
                    }
                    if increment_fallback && fallback_reason.is_some() {
                        self.fallback_seq = self.fallback_seq.saturating_add(1);
                    }
                    let status = shared_status(&supported, fallback_reason, self.fallback_seq);
                    self.clear_recovery();
                    self.publish_status(status.clone());
                    self.emit(OutputEvent::FormatChanged {
                        rate: new_rate,
                        channels: new_channels,
                        position_ms,
                        status,
                    });
                    return;
                }
                let Some(mixer) = active.take_mixer() else {
                    return;
                };
                active.rt.output_failed.store(false, Ordering::Release);
                let mixer_return = active.mixer_return.clone();
                let rt = active.rt.clone();
                match build_stream(
                    &device,
                    &supported,
                    mixer,
                    mixer_return,
                    rt,
                    self.stream_error_callback(),
                )
                .and_then(|stream| {
                    stream
                        .play()
                        .map_err(|error| format!("恢复音频输出失败：{error}"))
                        .map(|()| stream)
                }) {
                    Ok(stream) => {
                        if increment_fallback && fallback_reason.is_some() {
                            self.fallback_seq = self.fallback_seq.saturating_add(1);
                        }
                        let status = shared_status(&supported, fallback_reason, self.fallback_seq);
                        if let Some(active) = self.active.as_mut() {
                            active.stream = Some(OutputStream::Shared(stream));
                            active.endpoint_id = endpoint_id;
                            active.status = status.clone();
                        }
                        self.clear_recovery();
                        self.publish_status(status);
                        self.emit(OutputEvent::Rebound);
                    }
                    Err(error) => {
                        if let Some(active) = self.active.as_mut() {
                            if let Some(recovered) = active.mixer_return.pop() {
                                active.detached_mixer = Some(recovered);
                            }
                        }
                        self.schedule_recovery_retry(error);
                    }
                }
            }
            Err(error) => {
                if let Some(active) = self.active.as_mut() {
                    if let Some(mixer) = active.take_mixer() {
                        active.detached_mixer = Some(mixer);
                    }
                }
                self.schedule_recovery_retry(error);
            }
        }
    }

    fn schedule_recovery_retry(&mut self, error: String) {
        if let Some(&delay_ms) = RECOVERY_RETRY_DELAYS_MS.get(self.retry_attempt) {
            self.retry_attempt += 1;
            self.retry_at = Some(Instant::now() + Duration::from_millis(delay_ms));
            log::warn!(
                target: "nons::audio",
                "operation=playback.audio.output_retry attempt={} delay_ms={delay_ms} follow_default={} reason={error}",
                self.retry_attempt,
                self.target_device_id.is_none()
            );
            if !self.waiting_reported {
                self.waiting_reported = true;
                self.emit(OutputEvent::Waiting);
            }
            return;
        }
        self.retry_at = None;
        if self.target_device_id.is_none() {
            if !self.waiting_reported {
                self.waiting_reported = true;
                self.emit(OutputEvent::Waiting);
            }
            log::warn!(
                target: "nons::audio",
                "operation=playback.audio.output_waiting reason={error}"
            );
        } else if !self.unavailable_reported {
            self.unavailable_reported = true;
            log::warn!(
                target: "nons::audio",
                "operation=playback.audio.pinned_unavailable reason={error}"
            );
            self.emit(OutputEvent::DeviceUnavailable { error });
        }
    }

    fn handle_close(&mut self) {
        self.clear_recovery();
        self.suspended_exclusive = false;
        self.debounce_until = None;
        if let Some(old) = self.active.take() {
            old.into_dropped();
        }
    }

    fn stream_error_callback(&self) -> Arc<dyn Fn() + Send + Sync> {
        let tx = self.signal_tx.clone();
        Arc::new(move || {
            let _ = tx.send(Signal::StreamError);
        })
    }
}

enum SwitchOpenError {
    FormatChanged(OutputFormat),
    Failed(String),
}

pub(super) struct OutputSink {
    sender: mpsc::Sender<Signal>,
    pub events: Arc<ArrayQueue<OutputEvent>>,
    thread: Option<JoinHandle<()>>,
}

impl OutputSink {
    pub fn start() -> Self {
        let (sender, receiver) = mpsc::channel::<Signal>();
        let events = Arc::new(ArrayQueue::new(32));
        let worker_events = events.clone();
        let watcher_tx = sender.clone();
        let thread = thread::Builder::new()
            .name("nons-audio-output".into())
            .spawn(move || run_sink(receiver, worker_events, watcher_tx))
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("playback.output_sink.spawn", error);
            })
            .ok();
        Self {
            sender,
            events,
            thread,
        }
    }

    pub fn probe_format(
        &self,
        device_id: Option<String>,
        exclusive: bool,
        preferred_source: Option<SourceAudioFormat>,
    ) -> AppResult<OutputFormat> {
        let (reply, rx) = mpsc::channel();
        self.sender
            .send(Signal::ProbeFormat {
                device_id,
                exclusive,
                preferred_source,
                reply,
            })
            .map_err(|_| "音频输出线程不可用".to_string())?;
        rx.recv().map_err(|_| "读取音频设备配置失败".to_string())?
    }

    pub fn open(
        &self,
        device_id: Option<String>,
        exclusive: bool,
        preferred_source: Option<SourceAudioFormat>,
        mixer: Mixer,
        rt: Arc<RtState>,
    ) -> AppResult<OpenOutcome> {
        let (reply, rx) = mpsc::channel();
        self.sender
            .send(Signal::Open {
                device_id,
                exclusive,
                preferred_source,
                mixer,
                rt,
                reply,
            })
            .map_err(|_| "音频输出线程不可用".to_string())?;
        rx.recv().map_err(|_| "打开音频输出失败".to_string())?
    }

    pub fn switch_device(
        &self,
        device_id: Option<String>,
        exclusive: bool,
        preferred_source: Option<SourceAudioFormat>,
    ) -> AppResult<SwitchOutcome> {
        let (reply, rx) = mpsc::channel();
        self.sender
            .send(Signal::SwitchDevice {
                device_id,
                exclusive,
                preferred_source,
                reply,
            })
            .map_err(|_| "音频输出线程不可用".to_string())?;
        rx.recv().map_err(|_| "切换音频输出设备失败".to_string())?
    }

    pub fn suspend_exclusive(&self) -> bool {
        let (reply, rx) = mpsc::channel();
        if self.sender.send(Signal::SuspendExclusive { reply }).is_ok() {
            rx.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
        } else {
            false
        }
    }

    pub fn resume_exclusive(
        &self,
        preferred_source: Option<SourceAudioFormat>,
    ) -> AppResult<SwitchOutcome> {
        let (reply, rx) = mpsc::channel();
        self.sender
            .send(Signal::ResumeExclusive {
                preferred_source,
                reply,
            })
            .map_err(|_| "音频输出线程不可用".to_string())?;
        rx.recv().map_err(|_| "恢复音频独占输出失败".to_string())?
    }

    pub fn request_rebind(&self) {
        let _ = self.sender.send(Signal::Rebind);
    }

    pub fn close(&self) {
        let (reply, rx) = mpsc::channel();
        if self.sender.send(Signal::Close { reply }).is_ok() {
            let _ = rx.recv_timeout(Duration::from_secs(2));
        }
    }

    pub fn shutdown(&mut self) {
        let _ = self.sender.send(Signal::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for OutputSink {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run_sink(
    receiver: mpsc::Receiver<Signal>,
    events: Arc<ArrayQueue<OutputEvent>>,
    watcher_tx: mpsc::Sender<Signal>,
) {
    #[cfg(windows)]
    let _com = super::default_device::ComScope::initialize();

    let signal_tx = watcher_tx.clone();
    let _watcher = EndpointWatcher::register(move || {
        let _ = watcher_tx.send(Signal::EndpointChanged);
    });

    let mut sink = SinkRuntime::new(events, signal_tx);

    loop {
        let signal = match sink.next_deadline() {
            Some(deadline) => {
                let timeout = deadline.saturating_duration_since(Instant::now());
                match receiver.recv_timeout(timeout) {
                    Ok(signal) => Some(signal),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            None => match receiver.recv() {
                Ok(signal) => Some(signal),
                Err(_) => break,
            },
        };

        if let Some(signal) = signal {
            match signal {
                Signal::ProbeFormat {
                    device_id,
                    exclusive,
                    preferred_source,
                    reply,
                } => {
                    let _ = reply.send(sink.handle_probe(device_id, exclusive, preferred_source));
                }
                Signal::Open {
                    device_id,
                    exclusive,
                    preferred_source,
                    mixer,
                    rt,
                    reply,
                } => {
                    let _ = reply.send(sink.handle_open(
                        device_id,
                        exclusive,
                        preferred_source,
                        mixer,
                        rt,
                    ));
                }
                Signal::SwitchDevice {
                    device_id,
                    exclusive,
                    preferred_source,
                    reply,
                } => {
                    let _ = reply.send(sink.handle_switch(device_id, exclusive, preferred_source));
                }
                Signal::SuspendExclusive { reply } => {
                    let _ = reply.send(sink.handle_suspend_exclusive());
                }
                Signal::ResumeExclusive {
                    preferred_source,
                    reply,
                } => {
                    let _ = reply.send(sink.handle_resume_exclusive(preferred_source));
                }
                Signal::Rebind => {
                    sink.retry_attempt = 0;
                    #[cfg(windows)]
                    {
                        sink.exclusive_retry_attempt = 0;
                    }
                    sink.retry_at = None;
                    sink.handle_rebind(false);
                }
                Signal::Close { reply } => {
                    sink.handle_close();
                    let _ = reply.send(());
                }
                Signal::EndpointChanged => {
                    if sink.debounce_until.is_none() {
                        log::info!(
                            target: "nons::audio",
                            "operation=playback.audio.endpoint_changed follow_default={} has_active={} exclusive_suspended={}",
                            sink.target_device_id.is_none(),
                            sink.active.is_some(),
                            sink.suspended_exclusive,
                        );
                    }
                    sink.debounce_until = Some(Instant::now() + ENDPOINT_DEBOUNCE);
                    sink.retry_attempt = 0;
                    #[cfg(windows)]
                    {
                        sink.exclusive_retry_attempt = 0;
                    }
                }
                Signal::StreamError => {
                    if sink.debounce_until.is_none() {
                        log::warn!(
                            target: "nons::audio",
                            "operation=playback.audio.stream_error follow_default={} has_active={}",
                            sink.target_device_id.is_none(),
                            sink.active.is_some(),
                        );
                    }
                    sink.retry_attempt = 0;
                    sink.debounce_until = Some(Instant::now() + Duration::from_millis(80));
                }
                Signal::Shutdown => {
                    sink.handle_close();
                    break;
                }
            }
        } else {
            let now = Instant::now();
            if sink.debounce_until.is_some_and(|d| now >= d) {
                sink.debounce_until = None;
                sink.handle_rebind(true);
            } else if sink.retry_at.is_some_and(|d| now >= d) {
                sink.retry_at = None;
                sink.handle_rebind(false);
            }
        }
    }
}

fn select_device_and_config(
    selected: Option<&str>,
    delays_ms: &[u64],
) -> AppResult<(cpal::Device, cpal::SupportedStreamConfig, Option<String>)> {
    let mut attempt = 0usize;
    loop {
        let result = select_device(selected).and_then(|(device, endpoint_id)| {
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
            Ok((device, supported, endpoint_id))
        });
        match result {
            Ok(tuple) => return Ok(tuple),
            Err(error) => {
                let Some(&delay_ms) = delays_ms.get(attempt) else {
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
fn select_device(selected: Option<&str>) -> AppResult<(cpal::Device, Option<String>)> {
    let host = cpal::default_host();
    let default_id = match selected {
        Some(_) => None,
        None => Some(super::default_device::default_output_device_id()?),
    };
    let mut matched = None;
    for device in host
        .output_devices()
        .map_err(|error| format!("枚举音频设备失败：{error}"))?
    {
        let Ok(id) = device.id() else {
            continue;
        };
        let is_match = match (selected, &default_id) {
            (Some(selected), _) => id.to_string() == selected,
            (None, Some(default_id)) => id.id() == default_id,
            (None, None) => false,
        };
        if is_match {
            matched = Some((device, Some(id.id().to_owned())));
            break;
        }
    }
    match (matched, default_id) {
        (Some(pair), _) => Ok(pair),
        (None, Some(_)) => Err("没有可用的音频输出设备".into()),
        (None, None) => Err("所选音频输出设备不可用".into()),
    }
}

#[cfg(not(windows))]
fn select_device(selected: Option<&str>) -> AppResult<(cpal::Device, Option<String>)> {
    let host = cpal::default_host();
    if let Some(selected) = selected {
        let device = host
            .output_devices()
            .map_err(|error| format!("枚举音频设备失败：{error}"))?
            .find(|device| device.id().map(|id| id.to_string()).ok().as_deref() == Some(selected))
            .ok_or_else(|| "所选音频输出设备不可用".to_owned())?;
        let id = device.id().ok().map(|id| id.to_string());
        Ok((device, id))
    } else {
        let device = host
            .default_output_device()
            .ok_or_else(|| "没有可用的音频输出设备".to_owned())?;
        let id = device.id().ok().map(|id| id.to_string());
        Ok((device, id))
    }
}

#[cfg(not(target_os = "android"))]
pub(crate) fn output_devices() -> AppResult<Vec<OutputDevice>> {
    Ok(cpal::default_host()
        .output_devices()
        .map_err(|error| format!("枚举音频设备失败：{error}"))?
        .filter_map(|device| {
            Some(OutputDevice {
                id: device.id().ok()?.to_string(),
                name: device.description().ok()?.name().to_owned(),
            })
        })
        .collect())
}

#[cfg(target_os = "android")]
pub(crate) fn output_devices() -> AppResult<Vec<OutputDevice>> {
    Ok(Vec::new())
}
