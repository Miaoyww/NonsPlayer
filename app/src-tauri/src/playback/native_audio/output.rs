//! Dedicated OS thread owning the CPAL output stream, COM apartment (MTA on Windows),
//! endpoint notifications, debounced hot-plug handling, and device-only recovery.
//!
//! Keeping all COM/device/stream teardown off Tokio workers guarantees:
//! - Zero STA/MTA mixing on Tokio threads.
//! - Zero `std::thread::sleep` or `Stream::drop` stalls in the playback actor.
//! - Transient Bluetooth profile switches enter a recoverable waiting state instead of
//!   stopping playback with a fatal error or overwriting the user's saved device.

use super::{
    build_stream, default_device::EndpointWatcher, mixer::Mixer, mixer::RtState, OutputDevice,
};
use crate::model::AppResult;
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
    },
    /// An explicitly pinned device remained unavailable after recovery retries.
    DeviceUnavailable { error: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct OutputFormat {
    pub rate: u32,
    pub channels: usize,
}

#[derive(Clone, Debug)]
pub(super) enum SwitchOutcome {
    Unchanged,
    Rebound,
    FormatChanged(OutputFormat),
}

enum Signal {
    ProbeFormat {
        device_id: Option<String>,
        reply: mpsc::Sender<AppResult<OutputFormat>>,
    },
    Open {
        device_id: Option<String>,
        mixer: Mixer,
        rt: Arc<RtState>,
        reply: mpsc::Sender<AppResult<OutputFormat>>,
    },
    SwitchDevice {
        device_id: Option<String>,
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
    stream: Option<cpal::Stream>,
    rt: Arc<RtState>,
    mixer_return: Arc<ArrayQueue<Mixer>>,
    detached_mixer: Option<Mixer>,
    rate: u32,
    channels: usize,
    endpoint_id: Option<String>,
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
}

struct SinkRuntime {
    active: Option<ActiveStream>,
    target_device_id: Option<String>,
    events: Arc<ArrayQueue<OutputEvent>>,
    signal_tx: mpsc::Sender<Signal>,
    debounce_until: Option<Instant>,
    retry_attempt: usize,
    retry_at: Option<Instant>,
    waiting_reported: bool,
    unavailable_reported: bool,
    #[cfg(windows)]
    enumerator: Option<windows::Win32::Media::Audio::IMMDeviceEnumerator>,
}

impl SinkRuntime {
    fn new(events: Arc<ArrayQueue<OutputEvent>>, signal_tx: mpsc::Sender<Signal>) -> Self {
        Self {
            active: None,
            target_device_id: None,
            events,
            signal_tx,
            debounce_until: None,
            retry_attempt: 0,
            retry_at: None,
            waiting_reported: false,
            unavailable_reported: false,
            #[cfg(windows)]
            enumerator: super::default_device::create_enumerator().ok(),
        }
    }

    fn emit(&self, event: OutputEvent) {
        let _ = self.events.push(event);
    }

    fn clear_recovery(&mut self) {
        self.retry_attempt = 0;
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

    fn handle_probe(&mut self, device_id: Option<String>) -> AppResult<OutputFormat> {
        let (_, supported, _) =
            select_device_and_config(device_id.as_deref(), &SWITCH_RETRY_DELAYS_MS)?;
        Ok(OutputFormat {
            rate: supported.sample_rate(),
            channels: supported.channels() as usize,
        })
    }

    fn handle_open(
        &mut self,
        device_id: Option<String>,
        mixer: Mixer,
        rt: Arc<RtState>,
    ) -> AppResult<OutputFormat> {
        if let Some(old) = self.active.take() {
            old.into_dropped();
        }
        self.target_device_id = device_id.clone();
        self.clear_recovery();
        self.debounce_until = None;

        let (device, supported, endpoint_id) =
            select_device_and_config(device_id.as_deref(), &SWITCH_RETRY_DELAYS_MS)?;
        let rate = supported.sample_rate();
        let channels = supported.channels() as usize;
        let mixer_return = Arc::new(ArrayQueue::new(1));
        rt.output_failed.store(false, Ordering::Release);
        let stream = build_stream(
            &device,
            &supported,
            mixer,
            mixer_return.clone(),
            rt.clone(),
            self.stream_error_callback(),
        )?;
        stream
            .play()
            .map_err(|error| format!("启动音频输出失败：{error}"))?;
        self.active = Some(ActiveStream {
            stream: Some(stream),
            rt,
            mixer_return,
            detached_mixer: None,
            rate,
            channels,
            endpoint_id,
        });
        Ok(OutputFormat { rate, channels })
    }

    fn handle_switch(&mut self, device_id: Option<String>) -> AppResult<SwitchOutcome> {
        let (device, supported, endpoint_id) =
            select_device_and_config(device_id.as_deref(), &SWITCH_RETRY_DELAYS_MS)?;
        let new_rate = supported.sample_rate();
        let new_channels = supported.channels() as usize;
        let on_error = self.stream_error_callback();

        let Some(active) = self.active.as_mut() else {
            self.target_device_id = device_id;
            self.clear_recovery();
            self.debounce_until = None;
            return Ok(SwitchOutcome::Unchanged);
        };

        let same_target = self.target_device_id == device_id;
        let same_endpoint = endpoint_id.is_some() && active.endpoint_id == endpoint_id;
        let output_failed = active.rt.output_failed.load(Ordering::Acquire);
        if same_target && same_endpoint && active.stream.is_some() && !output_failed {
            return Ok(SwitchOutcome::Unchanged);
        }

        if new_rate != active.rate || new_channels != active.channels {
            self.target_device_id = device_id;
            self.clear_recovery();
            self.debounce_until = None;
            // Tear down the old stream; caller will re-open with a matching decoder & mixer.
            if let Some(old) = self.active.take() {
                old.into_dropped();
            }
            return Ok(SwitchOutcome::FormatChanged(OutputFormat {
                rate: new_rate,
                channels: new_channels,
            }));
        }

        let Some(mixer) = active.take_mixer() else {
            return Err("音频混音状态不可用".into());
        };
        active.rt.output_failed.store(false, Ordering::Release);
        match build_stream(
            &device,
            &supported,
            mixer,
            active.mixer_return.clone(),
            active.rt.clone(),
            on_error,
        )
        .and_then(|stream| {
            stream
                .play()
                .map_err(|error| format!("启动音频输出失败：{error}"))
                .map(|()| stream)
        }) {
            Ok(stream) => {
                active.stream = Some(stream);
                active.endpoint_id = endpoint_id;
                self.target_device_id = device_id;
                self.clear_recovery();
                self.debounce_until = None;
                Ok(SwitchOutcome::Rebound)
            }
            Err(error) => {
                // Keep the mixer detached and try to restore the previous device ONLY if it was different.
                let previous_id = self.target_device_id.clone();
                if let Some(recovered) = active.mixer_return.pop() {
                    active.detached_mixer = Some(recovered);
                }
                if previous_id != device_id {
                    self.try_restore_active(&previous_id);
                }
                Err(error)
            }
        }
    }

    fn try_restore_active(&mut self, device_id: &Option<String>) {
        let on_error = self.stream_error_callback();
        let Some(active) = self.active.as_mut() else {
            return;
        };
        let Ok((device, supported, endpoint_id)) =
            select_device_and_config(device_id.as_deref(), &[])
        else {
            return;
        };
        if supported.sample_rate() != active.rate
            || supported.channels() as usize != active.channels
        {
            return;
        }
        let Some(mixer) = active.take_mixer() else {
            return;
        };
        active.rt.output_failed.store(false, Ordering::Release);
        if let Ok(stream) = build_stream(
            &device,
            &supported,
            mixer,
            active.mixer_return.clone(),
            active.rt.clone(),
            on_error,
        ) {
            if stream.play().is_ok() {
                active.stream = Some(stream);
                active.endpoint_id = endpoint_id;
                return;
            }
        }
        if let Some(recovered) = active.mixer_return.pop() {
            active.detached_mixer = Some(recovered);
        }
    }

    fn handle_rebind(&mut self, force_endpoint_check: bool) {
        let Some(active) = self.active.as_ref() else {
            self.clear_recovery();
            return;
        };
        if force_endpoint_check && self.target_device_id.is_some() {
            // Pinned device ignores system default changes unless its own stream failed.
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
        let on_error = self.stream_error_callback();
        let result = select_device_and_config(target.as_deref(), &[]);
        match result {
            Ok((device, supported, endpoint_id)) => {
                let new_rate = supported.sample_rate();
                let new_channels = supported.channels() as usize;
                let Some(active) = self.active.as_mut() else {
                    return;
                };
                if new_rate != active.rate || new_channels != active.channels {
                    let position_ms = active.current_position_ms();
                    if let Some(old) = self.active.take() {
                        old.into_dropped();
                    }
                    self.clear_recovery();
                    self.emit(OutputEvent::FormatChanged {
                        rate: new_rate,
                        channels: new_channels,
                        position_ms,
                    });
                    return;
                }
                let Some(mixer) = active.take_mixer() else {
                    return;
                };
                active.rt.output_failed.store(false, Ordering::Release);
                match build_stream(
                    &device,
                    &supported,
                    mixer,
                    active.mixer_return.clone(),
                    active.rt.clone(),
                    on_error,
                )
                .and_then(|stream| {
                    stream
                        .play()
                        .map_err(|error| format!("恢复音频输出失败：{error}"))
                        .map(|()| stream)
                }) {
                    Ok(stream) => {
                        active.stream = Some(stream);
                        active.endpoint_id = endpoint_id;
                        self.clear_recovery();
                        self.emit(OutputEvent::Rebound);
                    }
                    Err(error) => {
                        if let Some(recovered) = active.mixer_return.pop() {
                            active.detached_mixer = Some(recovered);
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
            // Stay in recoverable waiting state: the next EndpointChanged notification will rebind.
            if !self.waiting_reported {
                self.waiting_reported = true;
                self.emit(OutputEvent::Waiting);
            }
            log::warn!(
                target: "nons::audio",
                "operation=playback.audio.output_waiting reason={error}"
            );
        } else if !self.unavailable_reported {
            // Report unavailability without overwriting the user's saved webAudioDevice setting.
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

    pub fn probe_format(&self, device_id: Option<String>) -> AppResult<OutputFormat> {
        let (reply, rx) = mpsc::channel();
        self.sender
            .send(Signal::ProbeFormat { device_id, reply })
            .map_err(|_| "音频输出线程不可用".to_string())?;
        rx.recv().map_err(|_| "读取音频设备配置失败".to_string())?
    }

    pub fn open(
        &self,
        device_id: Option<String>,
        mixer: Mixer,
        rt: Arc<RtState>,
    ) -> AppResult<OutputFormat> {
        let (reply, rx) = mpsc::channel();
        self.sender
            .send(Signal::Open {
                device_id,
                mixer,
                rt,
                reply,
            })
            .map_err(|_| "音频输出线程不可用".to_string())?;
        rx.recv().map_err(|_| "打开音频输出失败".to_string())?
    }

    pub fn switch_device(&self, device_id: Option<String>) -> AppResult<SwitchOutcome> {
        let (reply, rx) = mpsc::channel();
        self.sender
            .send(Signal::SwitchDevice { device_id, reply })
            .map_err(|_| "音频输出线程不可用".to_string())?;
        rx.recv().map_err(|_| "切换音频输出设备失败".to_string())?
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
                Signal::ProbeFormat { device_id, reply } => {
                    let _ = reply.send(sink.handle_probe(device_id));
                }
                Signal::Open {
                    device_id,
                    mixer,
                    rt,
                    reply,
                } => {
                    let _ = reply.send(sink.handle_open(device_id, mixer, rt));
                }
                Signal::SwitchDevice { device_id, reply } => {
                    let _ = reply.send(sink.handle_switch(device_id));
                }
                Signal::Rebind => {
                    sink.retry_attempt = 0;
                    sink.retry_at = None;
                    sink.handle_rebind(false);
                }
                Signal::Close { reply } => {
                    sink.handle_close();
                    let _ = reply.send(());
                }
                Signal::EndpointChanged => {
                    // Debounce bursty Bluetooth A2DP/HFP state transitions.
                    sink.debounce_until = Some(Instant::now() + ENDPOINT_DEBOUNCE);
                    sink.retry_attempt = 0;
                }
                Signal::StreamError => {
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
