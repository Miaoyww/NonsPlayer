//! Dedicated OS thread owning the audio output stream (CPAL shared or Windows WASAPI exclusive),
//! COM apartment (MTA on Windows), endpoint notifications, debounced hot-plug handling, and
//! device-only recovery.
//!
//! Because `OutputPipe` decouples the `Mixer` internal bus from the physical device format,
//! switching devices, sample rates, channel counts, or exclusive/shared mode never destroys
//! decoders, HTTP connections, `ResourceTicket` leases, buffered PCM, or preloaded tracks.

#[cfg(windows)]
use super::wasapi_exclusive::ExclusiveStream;
use super::{
    build_stream, decoder::SourceAudioFormat, default_device::EndpointWatcher, mixer::RtState,
    output_bridge::OutputPipe, OutputDevice,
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
    /// Device temporarily unavailable during recovery; `Mixer` & decoders stay alive.
    Waiting,
    /// Output stream rebound cleanly (even if the physical rate/channels changed).
    Rebound,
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
pub(super) enum SwitchOutcome {
    Unchanged(AudioOutputStatus),
    Rebound(AudioOutputStatus),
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
        pipe: Arc<OutputPipe>,
        rt: Arc<RtState>,
        reply: mpsc::Sender<AppResult<OutputFormat>>,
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
    pipe: Arc<OutputPipe>,
    rt: Arc<RtState>,
    rate: u32,
    channels: usize,
    endpoint_id: Option<String>,
    status: AudioOutputStatus,
}

impl ActiveStream {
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
        pipe: &Arc<OutputPipe>,
        rt: Arc<RtState>,
        fallback_reason: Option<String>,
        increment_fallback: bool,
    ) -> AppResult<(OutputStream, OutputFormat, Option<String>)> {
        let (device, supported, endpoint_id) = select_device_and_config(device_id, delays_ms)?;
        let rate = supported.sample_rate();
        let channels = supported.channels() as usize;
        if pipe.target_format() != (rate, channels) {
            pipe.set_format(rate, channels);
        }
        let consumer = pipe.consumer(rate, channels);
        rt.output_failed.store(false, Ordering::Release);
        let stream = build_stream(
            &device,
            &supported,
            consumer,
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

    #[cfg(windows)]
    fn open_exclusive_stream(
        &mut self,
        device_id: Option<&str>,
        source: SourceAudioFormat,
        pipe: &Arc<OutputPipe>,
        rt: Arc<RtState>,
    ) -> Result<
        (OutputStream, OutputFormat, Option<String>),
        super::wasapi_exclusive::ExclusiveOpenError,
    > {
        let (probed, _) = ExclusiveStream::probe(device_id, source.rate, source.channels)?;
        if pipe.target_format() != (probed.rate, probed.channels) {
            pipe.set_format(probed.rate, probed.channels);
        }
        rt.output_failed.store(false, Ordering::Release);
        let consumer = pipe.consumer(probed.rate, probed.channels);
        let mut stream = ExclusiveStream::open(
            device_id,
            source.rate,
            source.channels,
            consumer,
            rt.clone(),
            self.stream_error_callback(),
        )?;
        let mut fmt = stream.format();
        if fmt.rate != probed.rate || fmt.channels != probed.channels {
            drop(stream);
            pipe.set_format(fmt.rate, fmt.channels);
            rt.output_failed.store(false, Ordering::Release);
            let consumer = pipe.consumer(fmt.rate, fmt.channels);
            stream = ExclusiveStream::open(
                device_id,
                source.rate,
                source.channels,
                consumer,
                rt,
                self.stream_error_callback(),
            )?;
            fmt = stream.format();
        }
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
        Ok((
            OutputStream::WasapiExclusive(stream),
            OutputFormat {
                rate: fmt.rate,
                channels: fmt.channels,
                status,
            },
            endpoint_id,
        ))
    }

    fn open_stream(
        &mut self,
        device_id: Option<&str>,
        exclusive: bool,
        preferred_source: Option<SourceAudioFormat>,
        pipe: &Arc<OutputPipe>,
        rt: Arc<RtState>,
        delays_ms: &[u64],
    ) -> AppResult<(OutputStream, OutputFormat, Option<String>)> {
        #[cfg(windows)]
        if self.effective_exclusive(exclusive) {
            let (bus_rate, bus_channels) = pipe.bus_format();
            let source = preferred_source.unwrap_or(SourceAudioFormat {
                rate: bus_rate,
                channels: bus_channels,
            });
            match self.open_exclusive_stream(device_id, source, pipe, rt.clone()) {
                Ok(opened) => return Ok(opened),
                Err(error) => {
                    log::warn!(
                        target: "nons::audio",
                        "operation=playback.wasapi_exclusive.fallback_shared reason={} device_unavailable={}",
                        error.message,
                        error.device_unavailable
                    );
                    return self.open_shared_stream(
                        device_id,
                        delays_ms,
                        pipe,
                        rt,
                        Some(error.message),
                        true,
                    );
                }
            }
        }
        let _ = (exclusive, preferred_source);
        self.open_shared_stream(device_id, delays_ms, pipe, rt, None, false)
    }

    fn handle_open(
        &mut self,
        device_id: Option<String>,
        exclusive: bool,
        preferred_source: Option<SourceAudioFormat>,
        pipe: Arc<OutputPipe>,
        rt: Arc<RtState>,
    ) -> AppResult<OutputFormat> {
        self.active.take();
        self.target_device_id = device_id.clone();
        self.exclusive_requested = self.effective_exclusive(exclusive);
        self.preferred_source = preferred_source;
        self.suspended_exclusive = false;
        self.clear_recovery();
        self.debounce_until = None;

        let (stream, fmt, endpoint_id) = self.open_stream(
            device_id.as_deref(),
            exclusive,
            preferred_source,
            &pipe,
            rt.clone(),
            &SWITCH_RETRY_DELAYS_MS,
        )?;
        self.active = Some(ActiveStream {
            stream: Some(stream),
            pipe,
            rt,
            rate: fmt.rate,
            channels: fmt.channels,
            endpoint_id,
            status: fmt.status.clone(),
        });
        self.publish_status(fmt.status.clone());
        Ok(fmt)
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

        let Some(active) = self.active.as_ref() else {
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

        // If exclusive stream is currently suspended (paused), update config without grabbing device.
        if self.suspended_exclusive && exclusive {
            self.target_device_id = device_id;
            self.exclusive_requested = true;
            self.preferred_source = source_for_probe;
            self.clear_recovery();
            self.debounce_until = None;
            return Ok(SwitchOutcome::Unchanged(probed.status));
        }

        let prev_device_id = self.target_device_id.clone();
        let prev_exclusive = self.exclusive_requested;
        let prev_rate = active.rate;
        let prev_channels = active.channels;
        let pipe = Arc::clone(&active.pipe);
        let rt = Arc::clone(&active.rt);
        if let Some(active) = self.active.as_mut() {
            active.stream.take();
        }
        self.suspended_exclusive = false;

        if probed.rate != prev_rate || probed.channels != prev_channels {
            log::info!(
                target: "nons::audio",
                "operation=playback.audio.switch stage=format_changed follow_default={} exclusive={exclusive} old_rate={prev_rate} old_ch={prev_channels} new_rate={} new_ch={}",
                device_id.is_none(),
                probed.rate,
                probed.channels,
            );
        }

        match self.open_stream(
            device_id.as_deref(),
            exclusive,
            source_for_probe,
            &pipe,
            rt.clone(),
            &SWITCH_RETRY_DELAYS_MS,
        ) {
            Ok((stream, fmt, endpoint_id)) => {
                if let Some(active) = self.active.as_mut() {
                    active.stream = Some(stream);
                    active.rate = fmt.rate;
                    active.channels = fmt.channels;
                    active.endpoint_id = endpoint_id;
                    active.status = fmt.status.clone();
                }
                self.target_device_id = device_id;
                self.exclusive_requested = exclusive;
                self.preferred_source = source_for_probe;
                self.clear_recovery();
                self.debounce_until = None;
                self.publish_status(fmt.status.clone());
                Ok(SwitchOutcome::Rebound(fmt.status))
            }
            Err(error) => {
                if prev_device_id != device_id || prev_exclusive != exclusive {
                    self.try_restore_active(&prev_device_id, prev_exclusive, &pipe, rt);
                }
                Err(error)
            }
        }
    }

    fn handle_suspend_exclusive(&mut self) -> bool {
        let Some(active) = self.active.as_mut() else {
            return false;
        };
        if !active.is_exclusive_active() {
            return false;
        }
        active.stream.take();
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
        active.stream.take();
        let pipe = Arc::clone(&active.pipe);
        let rt = Arc::clone(&active.rt);
        let device_id = self.target_device_id.clone();
        let exclusive = self.exclusive_requested;
        let source = self.preferred_source;

        match self.open_stream(
            device_id.as_deref(),
            exclusive,
            source,
            &pipe,
            rt,
            &SWITCH_RETRY_DELAYS_MS,
        ) {
            Ok((stream, fmt, endpoint_id)) => {
                if let Some(active) = self.active.as_mut() {
                    active.stream = Some(stream);
                    active.rate = fmt.rate;
                    active.channels = fmt.channels;
                    active.endpoint_id = endpoint_id;
                    active.status = fmt.status.clone();
                }
                self.clear_recovery();
                self.publish_status(fmt.status.clone());
                Ok(SwitchOutcome::Rebound(fmt.status))
            }
            Err(error) => {
                self.schedule_recovery_retry(error.clone());
                Err(error)
            }
        }
    }

    fn try_restore_active(
        &mut self,
        device_id: &Option<String>,
        exclusive: bool,
        pipe: &Arc<OutputPipe>,
        rt: Arc<RtState>,
    ) {
        let source = self.preferred_source;
        if let Ok((stream, fmt, endpoint_id)) =
            self.open_stream(device_id.as_deref(), exclusive, source, pipe, rt, &[])
        {
            if let Some(active) = self.active.as_mut() {
                active.stream = Some(stream);
                active.rate = fmt.rate;
                active.channels = fmt.channels;
                active.endpoint_id = endpoint_id;
                active.status = fmt.status.clone();
            }
            self.publish_status(fmt.status);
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
        let active_rate = active.rate;
        let active_channels = active.channels;
        let prev_endpoint_id = active.endpoint_id.clone();
        let output_failed = active.rt.output_failed.load(Ordering::Acquire);
        let pipe = Arc::clone(&active.pipe);
        let rt = Arc::clone(&active.rt);
        if let Some(active) = self.active.as_mut() {
            active.stream.take();
        }

        #[cfg(windows)]
        if self.exclusive_requested {
            let (bus_rate, bus_channels) = pipe.bus_format();
            let source = self.preferred_source.unwrap_or(SourceAudioFormat {
                rate: bus_rate,
                channels: bus_channels,
            });
            match self.open_exclusive_stream(target.as_deref(), source, &pipe, rt.clone()) {
                Ok((stream, fmt, endpoint_id)) => {
                    if fmt.rate != active_rate || fmt.channels != active_channels {
                        log::info!(
                            target: "nons::audio",
                            "operation=playback.audio.rebind stage=format_changed mode=exclusive follow_default={} endpoint_changed={} output_failed={output_failed} old_rate={active_rate} old_ch={active_channels} new_rate={} new_ch={}",
                            target.is_none(),
                            endpoint_id != prev_endpoint_id,
                            fmt.rate,
                            fmt.channels,
                        );
                    }
                    if let Some(active) = self.active.as_mut() {
                        active.stream = Some(stream);
                        active.rate = fmt.rate;
                        active.channels = fmt.channels;
                        active.endpoint_id = endpoint_id;
                        active.status = fmt.status.clone();
                    }
                    self.clear_recovery();
                    self.publish_status(fmt.status);
                    self.emit(OutputEvent::Rebound);
                    return;
                }
                Err(error) => {
                    if error.device_unavailable {
                        self.schedule_recovery_retry(error.message);
                        return;
                    }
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
                    self.rebind_shared(
                        target.as_deref(),
                        &pipe,
                        rt,
                        active_rate,
                        active_channels,
                        prev_endpoint_id,
                        output_failed,
                        Some(error.message),
                        true,
                    );
                    return;
                }
            }
        }

        self.rebind_shared(
            target.as_deref(),
            &pipe,
            rt,
            active_rate,
            active_channels,
            prev_endpoint_id,
            output_failed,
            None,
            false,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn rebind_shared(
        &mut self,
        target: Option<&str>,
        pipe: &Arc<OutputPipe>,
        rt: Arc<RtState>,
        active_rate: u32,
        active_channels: usize,
        prev_endpoint_id: Option<String>,
        output_failed: bool,
        fallback_reason: Option<String>,
        increment_fallback: bool,
    ) {
        match self.open_shared_stream(
            target,
            &[],
            pipe,
            rt,
            fallback_reason.clone(),
            increment_fallback,
        ) {
            Ok((stream, fmt, endpoint_id)) => {
                if fmt.rate != active_rate || fmt.channels != active_channels {
                    log::info!(
                        target: "nons::audio",
                        "operation=playback.audio.rebind stage=format_changed mode=shared follow_default={} endpoint_changed={} output_failed={output_failed} old_rate={active_rate} old_ch={active_channels} new_rate={} new_ch={} fallback_reason={:?}",
                        target.is_none(),
                        endpoint_id != prev_endpoint_id,
                        fmt.rate,
                        fmt.channels,
                        fallback_reason,
                    );
                }
                if let Some(active) = self.active.as_mut() {
                    active.stream = Some(stream);
                    active.rate = fmt.rate;
                    active.channels = fmt.channels;
                    active.endpoint_id = endpoint_id;
                    active.status = fmt.status.clone();
                }
                self.clear_recovery();
                self.publish_status(fmt.status);
                self.emit(OutputEvent::Rebound);
            }
            Err(error) => {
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
        self.active.take();
    }

    fn stream_error_callback(&self) -> Arc<dyn Fn() + Send + Sync> {
        let tx = self.signal_tx.clone();
        Arc::new(move || {
            let _ = tx.send(Signal::StreamError);
        })
    }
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
        pipe: Arc<OutputPipe>,
        rt: Arc<RtState>,
    ) -> AppResult<OutputFormat> {
        let (reply, rx) = mpsc::channel();
        self.sender
            .send(Signal::Open {
                device_id,
                exclusive,
                preferred_source,
                pipe,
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
                    pipe,
                    rt,
                    reply,
                } => {
                    let _ = reply.send(sink.handle_open(
                        device_id,
                        exclusive,
                        preferred_source,
                        pipe,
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
