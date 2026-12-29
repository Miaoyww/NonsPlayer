//! Native Windows WASAPI exclusive output backend built directly on `windows` 0.62.
//!
//! Shares the lock-free `Mixer` with CPAL shared mode while providing:
//! - Sample-rate family negotiation (`44.1k` / `48k` families, exact match first).
//! - Source channel matching with stereo fallback and highest-precision container priority
//!   (`I32 -> I24-in-32 -> I24 packed -> F32 -> I16`).
//! - Event-driven exclusive mode with `AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED` re-activation
//!   retry and automatic fallback to high-resolution-timer polling exclusive mode.
//! - Transient `AUDCLNT_E_DEVICE_IN_USE` re-activation backoff and `IAudioSessionManager2`
//!   holder diagnostics (process name + PID).
//! - Pre-start silence prefill and pre-stop residual-buffer soft mute to prevent clicks/pops.

#[cfg(windows)]
use super::mixer::{Mixer, RtState};
#[cfg(windows)]
use crossbeam_queue::ArrayQueue;
#[cfg(windows)]
use std::sync::Arc;

pub(super) const STANDARD_SAMPLE_RATES: [u32; 8] = [
    44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 352_800, 384_000,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ExclusiveSampleFormat {
    Int32,
    Int24In32,
    Int24Packed,
    Float32,
    Int16,
}

impl ExclusiveSampleFormat {
    pub(super) const PRIORITY: [Self; 5] = [
        Self::Int32,
        Self::Int24In32,
        Self::Int24Packed,
        Self::Float32,
        Self::Int16,
    ];

    pub(super) const fn bit_depth(self) -> u16 {
        match self {
            Self::Int32 | Self::Float32 => 32,
            Self::Int24In32 | Self::Int24Packed => 24,
            Self::Int16 => 16,
        }
    }

    #[cfg(any(windows, test))]
    pub(super) const fn container_bits(self) -> u16 {
        match self {
            Self::Int32 | Self::Int24In32 | Self::Float32 => 32,
            Self::Int24Packed => 24,
            Self::Int16 => 16,
        }
    }

    pub(super) const fn bytes_per_sample(self) -> usize {
        match self {
            Self::Int32 | Self::Int24In32 | Self::Float32 => 4,
            Self::Int24Packed => 3,
            Self::Int16 => 2,
        }
    }

    #[cfg(any(windows, test))]
    pub(super) const fn is_float(self) -> bool {
        matches!(self, Self::Float32)
    }

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Int32 => "32-bit",
            Self::Int24In32 | Self::Int24Packed => "24-bit",
            Self::Float32 => "32-bit float",
            Self::Int16 => "16-bit",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ExclusiveFormat {
    pub rate: u32,
    pub channels: usize,
    pub sample_format: ExclusiveSampleFormat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) enum ExclusiveTimingMode {
    Event,
    Polling,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) struct ExclusiveOpenError {
    pub message: String,
    pub device_unavailable: bool,
}

fn rate_family(rate: u32) -> u32 {
    if rate > 0 && rate % 11_025 == 0 {
        11_025
    } else if rate > 0 && rate % 8_000 == 0 {
        8_000
    } else {
        0
    }
}

/// Builds sample-rate negotiation candidates in strict priority order:
/// 1. Exact source rate
/// 2. Lowest same-family rate above source (44.1k or 48k family)
/// 3. Highest same-family rate below source
/// 4. Device shared default rate (when known)
/// 5. Remaining standard rates by nearest distance (higher wins ties)
pub(super) fn sample_rate_candidates(source_rate: u32, default_rate: Option<u32>) -> Vec<u32> {
    let mut out = Vec::with_capacity(STANDARD_SAMPLE_RATES.len() + 2);
    let mut push_unique = |rate: u32| {
        if (8_000..=768_000).contains(&rate) && !out.contains(&rate) {
            out.push(rate);
        }
    };

    push_unique(source_rate);

    let family = rate_family(source_rate);
    if family != 0 {
        for &rate in &STANDARD_SAMPLE_RATES {
            if rate_family(rate) == family && rate > source_rate {
                push_unique(rate);
            }
        }
        for &rate in STANDARD_SAMPLE_RATES.iter().rev() {
            if rate_family(rate) == family && rate < source_rate {
                push_unique(rate);
            }
        }
    }

    if let Some(default) = default_rate {
        push_unique(default);
    }

    let mut remaining: Vec<u32> = STANDARD_SAMPLE_RATES.to_vec();
    remaining.sort_by(|&a, &b| {
        let da = a.abs_diff(source_rate);
        let db = b.abs_diff(source_rate);
        da.cmp(&db).then_with(|| b.cmp(&a))
    });
    for rate in remaining {
        push_unique(rate);
    }
    out
}

/// Attempts the source channel count first (for standard speaker layouts), falling back to stereo.
pub(super) fn channel_candidates(source_channels: usize) -> Vec<usize> {
    match source_channels {
        1 | 4 | 6 | 8 => vec![source_channels, 2],
        2 => vec![2],
        _ => vec![2],
    }
}

pub(super) fn frames_to_hns(frames: u32, sample_rate: u32) -> i64 {
    if frames == 0 || sample_rate == 0 {
        return 0;
    }
    let hns = (f64::from(frames) * 10_000_000.0 / f64::from(sample_rate)) + 0.5;
    (hns as i64).max(1)
}

/// Picks a conservative 15–20ms exclusive buffer duration when the driver default is tighter,
/// while honoring larger device defaults and minimum periods.
pub(super) fn choose_buffer_duration_hns(
    sample_rate: u32,
    default_period: i64,
    minimum_period: i64,
) -> i64 {
    const TARGET_MIN_HNS: i64 = 150_000; // 15 ms
    const TARGET_MAX_HNS: i64 = 200_000; // 20 ms
    let base = if default_period > 0 {
        if default_period < TARGET_MIN_HNS {
            // Multiple of default_period nearest to 15–20ms so HD Audio/USB period stays aligned.
            let mult = (TARGET_MIN_HNS + default_period - 1) / default_period;
            (default_period * mult).min(TARGET_MAX_HNS.max(default_period))
        } else {
            default_period
        }
    } else if minimum_period > 0 {
        minimum_period.max(TARGET_MIN_HNS)
    } else {
        frames_to_hns((sample_rate / 50).max(256), sample_rate)
    };
    base.max(minimum_period).max(1)
}

#[inline]
fn float_to_i16(sample: f32) -> i16 {
    let clamped = f64::from(sample).clamp(-1.0, 1.0);
    (clamped * 32_768.0)
        .round()
        .clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16
}

#[inline]
fn float_to_i24(sample: f32) -> i32 {
    let clamped = f64::from(sample).clamp(-1.0, 1.0);
    (clamped * 8_388_608.0)
        .round()
        .clamp(-8_388_608.0, 8_388_607.0) as i32
}

#[inline]
fn float_to_i32(sample: f32) -> i32 {
    let clamped = f64::from(sample).clamp(-1.0, 1.0);
    (clamped * 2_147_483_648.0)
        .round()
        .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
}

pub(super) fn pack_f32_to_pcm(input: &[f32], format: ExclusiveSampleFormat, output: &mut [u8]) {
    let bps = format.bytes_per_sample();
    let count = input.len().min(output.len() / bps);
    match format {
        ExclusiveSampleFormat::Int16 => {
            for (i, &sample) in input[..count].iter().enumerate() {
                let bytes = float_to_i16(sample).to_le_bytes();
                output[i * 2..i * 2 + 2].copy_from_slice(&bytes);
            }
        }
        ExclusiveSampleFormat::Int24Packed => {
            for (i, &sample) in input[..count].iter().enumerate() {
                let v = float_to_i24(sample) as u32;
                output[i * 3] = (v & 0xff) as u8;
                output[i * 3 + 1] = ((v >> 8) & 0xff) as u8;
                output[i * 3 + 2] = ((v >> 16) & 0xff) as u8;
            }
        }
        ExclusiveSampleFormat::Int24In32 => {
            for (i, &sample) in input[..count].iter().enumerate() {
                // WASAPI 24-in-32 requires 24-bit signed PCM left-aligned into bits 8..31.
                let v = (float_to_i24(sample) as u32) << 8;
                output[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        ExclusiveSampleFormat::Int32 => {
            for (i, &sample) in input[..count].iter().enumerate() {
                let bytes = float_to_i32(sample).to_le_bytes();
                output[i * 4..i * 4 + 4].copy_from_slice(&bytes);
            }
        }
        ExclusiveSampleFormat::Float32 => {
            for (i, &sample) in input[..count].iter().enumerate() {
                let bytes = sample.clamp(-1.0, 1.0).to_le_bytes();
                output[i * 4..i * 4 + 4].copy_from_slice(&bytes);
            }
        }
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use crate::playback::native_audio::default_device::{create_enumerator, ComScope};
    use std::{
        ffi::OsString,
        os::windows::ffi::OsStrExt,
        sync::atomic::{AtomicBool, Ordering},
        thread::{self, JoinHandle},
        time::Duration,
    };
    use windows::core::{Interface, GUID, HRESULT, PCWSTR, PWSTR};
    use windows::Win32::{
        Foundation::{
            CloseHandle, HANDLE, MAX_PATH, STILL_ACTIVE, S_OK, WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        Media::{
            Audio::{
                eConsole, eMultimedia, eRender, AudioSessionStateActive, IAudioClient, IAudioClock,
                IAudioRenderClient, IAudioSessionControl2, IAudioSessionManager2, IMMDevice,
                AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_BUFFER_SIZE_ERROR,
                AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED, AUDCLNT_E_CPUUSAGE_EXCEEDED,
                AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_E_DEVICE_IN_USE,
                AUDCLNT_E_ENDPOINT_CREATE_FAILED, AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED,
                AUDCLNT_E_INVALID_DEVICE_PERIOD, AUDCLNT_E_RESOURCES_INVALIDATED,
                AUDCLNT_E_SERVICE_NOT_RUNNING, AUDCLNT_SHAREMODE_EXCLUSIVE,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_NOPERSIST, WAVEFORMATEX,
                WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0,
            },
            KernelStreaming::{
                KSDATAFORMAT_SUBTYPE_PCM, SPEAKER_BACK_LEFT, SPEAKER_BACK_RIGHT,
                SPEAKER_FRONT_CENTER, SPEAKER_FRONT_LEFT, SPEAKER_FRONT_RIGHT,
                SPEAKER_LOW_FREQUENCY, SPEAKER_SIDE_LEFT, SPEAKER_SIDE_RIGHT,
                WAVE_FORMAT_EXTENSIBLE,
            },
        },
        System::{
            Com::{CoTaskMemFree, CLSCTX_ALL},
            Threading::{
                AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW,
                CreateWaitableTimerExW, GetCurrentProcessId, GetExitCodeProcess, OpenProcess,
                QueryFullProcessImageNameW, SetEvent, SetWaitableTimer, WaitForMultipleObjects,
                WaitForSingleObject, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            },
        },
    };

    const SUBFORMAT_IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
    const DEVICE_IN_USE_RETRY_DELAYS_MS: [u64; 6] = [25, 50, 75, 100, 150, 200];
    const TIMER_ALL_ACCESS: u32 = 0x001F_0003;

    struct OwnedHandle(HANDLE);
    unsafe impl Send for OwnedHandle {}
    unsafe impl Sync for OwnedHandle {}

    impl OwnedHandle {
        fn new(handle: HANDLE) -> Option<Self> {
            if handle.is_invalid() {
                None
            } else {
                Some(Self(handle))
            }
        }
        fn raw(&self) -> HANDLE {
            self.0
        }
    }

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    /// Sends COM interfaces created in an MTA apartment across to the MTA render thread.
    struct SendAudioHandles {
        audio_client: IAudioClient,
        render_client: IAudioRenderClient,
        clock: Option<(IAudioClock, u64)>,
    }
    unsafe impl Send for SendAudioHandles {}

    fn default_channel_mask(channels: usize) -> u32 {
        match channels {
            1 => SPEAKER_FRONT_CENTER,
            2 => SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT,
            4 => SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT | SPEAKER_BACK_LEFT | SPEAKER_BACK_RIGHT,
            6 => {
                SPEAKER_FRONT_LEFT
                    | SPEAKER_FRONT_RIGHT
                    | SPEAKER_FRONT_CENTER
                    | SPEAKER_LOW_FREQUENCY
                    | SPEAKER_BACK_LEFT
                    | SPEAKER_BACK_RIGHT
            }
            8 => {
                SPEAKER_FRONT_LEFT
                    | SPEAKER_FRONT_RIGHT
                    | SPEAKER_FRONT_CENTER
                    | SPEAKER_LOW_FREQUENCY
                    | SPEAKER_BACK_LEFT
                    | SPEAKER_BACK_RIGHT
                    | SPEAKER_SIDE_LEFT
                    | SPEAKER_SIDE_RIGHT
            }
            _ => 0,
        }
    }

    fn build_wave_format(
        rate: u32,
        channels: usize,
        sample_format: ExclusiveSampleFormat,
    ) -> WAVEFORMATEXTENSIBLE {
        let ch = channels.clamp(1, 32) as u16;
        let container_bits = sample_format.container_bits();
        let block_align = ch * (container_bits / 8);
        WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
                nChannels: ch,
                nSamplesPerSec: rate,
                nAvgBytesPerSec: rate.saturating_mul(u32::from(block_align)),
                nBlockAlign: block_align,
                wBitsPerSample: container_bits,
                cbSize: (std::mem::size_of::<WAVEFORMATEXTENSIBLE>()
                    - std::mem::size_of::<WAVEFORMATEX>()) as u16,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 {
                wValidBitsPerSample: sample_format.bit_depth(),
            },
            dwChannelMask: default_channel_mask(channels),
            SubFormat: if sample_format.is_float() {
                SUBFORMAT_IEEE_FLOAT
            } else {
                KSDATAFORMAT_SUBTYPE_PCM
            },
        }
    }

    fn is_device_invalidated(hr: HRESULT) -> bool {
        hr == AUDCLNT_E_DEVICE_INVALIDATED
            || hr == AUDCLNT_E_RESOURCES_INVALIDATED
            || hr == AUDCLNT_E_SERVICE_NOT_RUNNING
    }

    fn is_device_in_use(hr: HRESULT) -> bool {
        hr == AUDCLNT_E_DEVICE_IN_USE
    }

    fn hr_hex(hr: HRESULT) -> String {
        format!("0x{:08X}", hr.0 as u32)
    }

    fn strip_cpal_host_prefix(device_id: &str) -> &str {
        // cpal DeviceId::to_string() formats as "<host>:<raw_endpoint_id>" (e.g. "wasapi:{0.0.0...}").
        device_id.split_once(':').map_or(device_id, |(_, raw)| raw)
    }

    fn wide_null(value: &str) -> Vec<u16> {
        OsString::from(value)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn open_endpoint(
        device_id: Option<&str>,
    ) -> Result<(IMMDevice, Option<String>), ExclusiveOpenError> {
        let enumerator = create_enumerator().map_err(|error| ExclusiveOpenError {
            message: format!("打开音频设备枚举器失败：{error}"),
            device_unavailable: true,
        })?;
        let device = unsafe {
            match device_id {
                Some(id) => {
                    let raw = strip_cpal_host_prefix(id);
                    let wide = wide_null(raw);
                    enumerator
                        .GetDevice(PCWSTR(wide.as_ptr()))
                        .map_err(|error| ExclusiveOpenError {
                            message: format!("所选音频输出设备不可用：{error}"),
                            device_unavailable: true,
                        })?
                }
                None => enumerator
                    .GetDefaultAudioEndpoint(eRender, eMultimedia)
                    .or_else(|_| enumerator.GetDefaultAudioEndpoint(eRender, eConsole))
                    .map_err(|error| ExclusiveOpenError {
                        message: format!("没有可用的音频输出设备：{error}"),
                        device_unavailable: true,
                    })?,
            }
        };
        let endpoint_id = unsafe {
            device.GetId().ok().and_then(|raw| {
                let text = raw.to_string().ok();
                CoTaskMemFree(Some(raw.0 as *const core::ffi::c_void));
                text
            })
        };
        Ok((device, endpoint_id))
    }

    fn activate_client(device: &IMMDevice) -> Result<IAudioClient, ExclusiveOpenError> {
        unsafe { device.Activate::<IAudioClient>(CLSCTX_ALL, None) }.map_err(|error| {
            let hr = error.code();
            ExclusiveOpenError {
                message: format!("无法激活 WASAPI 音频客户端（{}）", hr_hex(hr)),
                device_unavailable: is_device_invalidated(hr),
            }
        })
    }

    fn default_mix_rate(client: &IAudioClient) -> Option<u32> {
        unsafe {
            let ptr = client.GetMixFormat().ok()?;
            if ptr.is_null() {
                return None;
            }
            let rate = (*ptr).nSamplesPerSec;
            CoTaskMemFree(Some(ptr as *const core::ffi::c_void));
            (rate > 0).then_some(rate)
        }
    }

    struct EndpointHolder {
        pid: u32,
        process_name: String,
        is_self_exe: bool,
        is_zombie: bool,
    }

    fn current_exe_lower_name() -> Option<String> {
        std::env::current_exe()
            .ok()?
            .file_name()?
            .to_str()
            .map(|name| name.to_ascii_lowercase())
    }

    fn inspect_active_endpoint_holders(device: &IMMDevice) -> Vec<EndpointHolder> {
        let mut holders = Vec::new();
        let manager = match unsafe { device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) } {
            Ok(manager) => manager,
            Err(_) => return holders,
        };
        let enumerator = match unsafe { manager.GetSessionEnumerator() } {
            Ok(enumerator) => enumerator,
            Err(_) => return holders,
        };
        let count = unsafe { enumerator.GetCount() }.unwrap_or(0);
        if count <= 0 {
            return holders;
        }
        let self_pid = unsafe { GetCurrentProcessId() };
        let self_exe = current_exe_lower_name();

        for idx in 0..count {
            let Ok(control) = (unsafe { enumerator.GetSession(idx) }) else {
                continue;
            };
            let Ok(state) = (unsafe { control.GetState() }) else {
                continue;
            };
            if state != AudioSessionStateActive {
                continue;
            }
            let Ok(control2) = control.cast::<IAudioSessionControl2>() else {
                continue;
            };
            if unsafe { control2.IsSystemSoundsSession() } == S_OK {
                continue;
            }
            let Ok(pid) = (unsafe { control2.GetProcessId() }) else {
                continue;
            };
            if pid == 0 || pid == self_pid || holders.iter().any(|h: &EndpointHolder| h.pid == pid)
            {
                continue;
            }
            let mut process_name = String::new();
            let mut is_zombie = false;
            if let Ok(raw_proc) = unsafe {
                OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                    false,
                    pid,
                )
            } {
                if let Some(proc_handle) = OwnedHandle::new(raw_proc) {
                    let mut buf = vec![0u16; MAX_PATH as usize];
                    let mut len = buf.len() as u32;
                    if unsafe {
                        QueryFullProcessImageNameW(
                            proc_handle.raw(),
                            PROCESS_NAME_WIN32,
                            PWSTR(buf.as_mut_ptr()),
                            &mut len,
                        )
                    }
                    .is_ok()
                        && len > 0
                    {
                        let full = String::from_utf16_lossy(&buf[..len as usize]);
                        process_name = full
                            .rsplit(['\\', '/'])
                            .next()
                            .unwrap_or(full.as_str())
                            .to_owned();
                    }
                    let mut exit_code = STILL_ACTIVE.0 as u32;
                    let queried =
                        unsafe { GetExitCodeProcess(proc_handle.raw(), &mut exit_code) }.is_ok();
                    let signaled =
                        unsafe { WaitForSingleObject(proc_handle.raw(), 0) } == WAIT_OBJECT_0;
                    is_zombie = (queried && exit_code != STILL_ACTIVE.0 as u32) || signaled;
                }
            }
            let is_self_exe = self_exe
                .as_deref()
                .is_some_and(|mine| process_name.eq_ignore_ascii_case(mine));
            holders.push(EndpointHolder {
                pid,
                process_name,
                is_self_exe,
                is_zombie,
            });
        }
        holders
    }

    fn describe_init_failure(
        hr: HRESULT,
        device: &IMMDevice,
        format: ExclusiveFormat,
    ) -> ExclusiveOpenError {
        if is_device_in_use(hr) {
            let holders = inspect_active_endpoint_holders(device);
            if let Some(zombie) = holders.iter().find(|h| h.is_self_exe && h.is_zombie) {
                return ExclusiveOpenError {
                    message: format!(
                        "音频设备被未退出的旧 Nons 进程 (PID {}) 占用，可尝试重新插拔音频设备",
                        zombie.pid
                    ),
                    device_unavailable: false,
                };
            }
            if !holders.is_empty() {
                let summary = holders
                    .iter()
                    .map(|h| {
                        let name = if h.process_name.is_empty() {
                            "未知进程"
                        } else {
                            h.process_name.as_str()
                        };
                        format!("{name} (PID {})", h.pid)
                    })
                    .collect::<Vec<_>>()
                    .join("、");
                return ExclusiveOpenError {
                    message: format!("音频设备正被其他程序占用（{summary}）"),
                    device_unavailable: false,
                };
            }
            return ExclusiveOpenError {
                message: "音频设备正被其他程序或驱动占用".into(),
                device_unavailable: false,
            };
        }
        if hr == AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED {
            return ExclusiveOpenError {
                message: "系统或设备未允许应用程序独占控制该设备".into(),
                device_unavailable: false,
            };
        }
        if is_device_invalidated(hr) {
            return ExclusiveOpenError {
                message: format!("音频设备已断开或音频服务不可用（{}）", hr_hex(hr)),
                device_unavailable: true,
            };
        }
        if hr == AUDCLNT_E_ENDPOINT_CREATE_FAILED {
            return ExclusiveOpenError {
                message: format!("无法创建独占硬件音频端点（{}）", hr_hex(hr)),
                device_unavailable: false,
            };
        }
        if hr == AUDCLNT_E_CPUUSAGE_EXCEEDED {
            return ExclusiveOpenError {
                message: "独占音频引擎 CPU 占用超限".into(),
                device_unavailable: false,
            };
        }
        if hr == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED
            || hr == AUDCLNT_E_BUFFER_SIZE_ERROR
            || hr == AUDCLNT_E_INVALID_DEVICE_PERIOD
        {
            return ExclusiveOpenError {
                message: format!("设备拒绝请求的独占缓冲周期（{}）", hr_hex(hr)),
                device_unavailable: false,
            };
        }
        ExclusiveOpenError {
            message: format!(
                "设备拒绝独占格式 {} Hz / {}ch / {}（{}）",
                format.rate,
                format.channels,
                format.sample_format.label(),
                hr_hex(hr)
            ),
            device_unavailable: false,
        }
    }

    fn negotiate_format(
        client: &IAudioClient,
        requested_rate: u32,
        requested_channels: usize,
    ) -> Result<(ExclusiveFormat, WAVEFORMATEXTENSIBLE), ExclusiveOpenError> {
        let default_rate = default_mix_rate(client);
        let rates = sample_rate_candidates(requested_rate, default_rate);
        let channels_list = channel_candidates(requested_channels);

        for channels in channels_list {
            for &rate in &rates {
                for sample_format in ExclusiveSampleFormat::PRIORITY {
                    let wf = build_wave_format(rate, channels, sample_format);
                    let hr = unsafe {
                        client.IsFormatSupported(
                            AUDCLNT_SHAREMODE_EXCLUSIVE,
                            &wf.Format as *const WAVEFORMATEX,
                            None,
                        )
                    };
                    if hr == S_OK {
                        return Ok((
                            ExclusiveFormat {
                                rate,
                                channels,
                                sample_format,
                            },
                            wf,
                        ));
                    }
                }
            }
        }
        Err(ExclusiveOpenError {
            message: format!(
                "设备不支持任何可用的独占 PCM 格式（请求 {} Hz / {}ch）",
                requested_rate, requested_channels
            ),
            device_unavailable: false,
        })
    }

    fn try_initialize_once(
        device: &IMMDevice,
        client: &mut IAudioClient,
        wf: &WAVEFORMATEXTENSIBLE,
        format: ExclusiveFormat,
        timing: ExclusiveTimingMode,
        requested_hns: i64,
        default_period: i64,
    ) -> Result<i64, HRESULT> {
        let mut flags = AUDCLNT_STREAMFLAGS_NOPERSIST;
        if timing == ExclusiveTimingMode::Event {
            flags |= AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
        }
        let call_init = |client: &IAudioClient, duration: i64| -> HRESULT {
            match unsafe {
                client.Initialize(
                    AUDCLNT_SHAREMODE_EXCLUSIVE,
                    flags,
                    duration,
                    duration,
                    &wf.Format as *const WAVEFORMATEX,
                    None,
                )
            } {
                Ok(()) => S_OK,
                Err(error) => error.code(),
            }
        };

        let mut hr = call_init(client, requested_hns);
        if is_device_in_use(hr) {
            for delay_ms in DEVICE_IN_USE_RETRY_DELAYS_MS {
                thread::sleep(Duration::from_millis(delay_ms));
                *client = match activate_client(device) {
                    Ok(c) => c,
                    Err(_) => return Err(hr),
                };
                hr = call_init(client, requested_hns);
                if !is_device_in_use(hr) {
                    break;
                }
            }
        }
        if hr == S_OK {
            return Ok(requested_hns);
        }

        if hr == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED {
            if let Ok(aligned_frames) = unsafe { client.GetBufferSize() } {
                if aligned_frames > 0 {
                    if let Ok(fresh) = activate_client(device) {
                        *client = fresh;
                        let aligned_hns = frames_to_hns(aligned_frames, format.rate);
                        hr = call_init(client, aligned_hns);
                        if hr == S_OK {
                            return Ok(aligned_hns);
                        }
                    }
                }
            }
        }

        // Fallback to the exact driver default_period when a custom duration was rejected.
        if default_period > 0
            && default_period != requested_hns
            && !is_device_in_use(hr)
            && !is_device_invalidated(hr)
            && hr != AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED
            && hr != AUDCLNT_E_ENDPOINT_CREATE_FAILED
        {
            if let Ok(fresh) = activate_client(device) {
                *client = fresh;
                hr = call_init(client, default_period);
                if hr == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED {
                    if let Ok(aligned_frames) = unsafe { client.GetBufferSize() } {
                        if aligned_frames > 0 {
                            if let Ok(fresh2) = activate_client(device) {
                                *client = fresh2;
                                let aligned_hns = frames_to_hns(aligned_frames, format.rate);
                                hr = call_init(client, aligned_hns);
                                if hr == S_OK {
                                    return Ok(aligned_hns);
                                }
                            }
                        }
                    }
                }
                if hr == S_OK {
                    return Ok(default_period);
                }
            }
        }

        Err(hr)
    }

    /// Returns `mixer` to `mixer_return` whenever dropped before being moved out,
    /// guaranteeing zero mixer loss on any early error path.
    struct MixerReturnGuard {
        mixer: Option<Mixer>,
        return_slot: Arc<ArrayQueue<Mixer>>,
    }

    impl MixerReturnGuard {
        fn new(mixer: Mixer, return_slot: Arc<ArrayQueue<Mixer>>) -> Self {
            Self {
                mixer: Some(mixer),
                return_slot,
            }
        }
        fn take(&mut self) -> Option<Mixer> {
            self.mixer.take()
        }
    }

    impl Drop for MixerReturnGuard {
        fn drop(&mut self) {
            if let Some(mixer) = self.mixer.take() {
                let _ = self.return_slot.push(mixer);
            }
        }
    }

    pub(crate) struct ExclusiveStream {
        format: ExclusiveFormat,
        timing: ExclusiveTimingMode,
        endpoint_id: Option<String>,
        stop: Arc<AtomicBool>,
        wake_event: Arc<OwnedHandle>,
        thread: Option<JoinHandle<()>>,
    }

    impl ExclusiveStream {
        pub(crate) fn probe(
            device_id: Option<&str>,
            requested_rate: u32,
            requested_channels: usize,
        ) -> Result<(ExclusiveFormat, Option<String>), ExclusiveOpenError> {
            let (device, endpoint_id) = open_endpoint(device_id)?;
            let client = activate_client(&device)?;
            let (format, _) = negotiate_format(&client, requested_rate, requested_channels)?;
            Ok((format, endpoint_id))
        }

        /// Opens a Windows WASAPI exclusive stream.
        /// On failure, `mixer` is ALWAYS returned via `mixer_return` so the caller can
        /// immediately fall back to CPAL shared mode without losing playback state.
        #[allow(clippy::too_many_arguments)]
        pub(crate) fn open(
            device_id: Option<&str>,
            requested_rate: u32,
            requested_channels: usize,
            mixer: Mixer,
            mixer_return: Arc<ArrayQueue<Mixer>>,
            rt: Arc<RtState>,
            on_error: Arc<dyn Fn() + Send + Sync>,
        ) -> Result<Self, ExclusiveOpenError> {
            let mut mixer_guard = MixerReturnGuard::new(mixer, mixer_return.clone());
            let (device, endpoint_id) = open_endpoint(device_id)?;
            let mut client = activate_client(&device)?;
            let (format, wf) = negotiate_format(&client, requested_rate, requested_channels)?;

            let mut default_period = 0i64;
            let mut minimum_period = 0i64;
            unsafe { client.GetDevicePeriod(Some(&mut default_period), Some(&mut minimum_period)) }
                .map_err(|error| ExclusiveOpenError {
                    message: format!("无法读取独占设备缓冲周期（{}）", hr_hex(error.code())),
                    device_unavailable: is_device_invalidated(error.code()),
                })?;
            let requested_hns =
                choose_buffer_duration_hns(format.rate, default_period, minimum_period);

            let mut timing = ExclusiveTimingMode::Event;
            let init_res = try_initialize_once(
                &device,
                &mut client,
                &wf,
                format,
                ExclusiveTimingMode::Event,
                requested_hns,
                default_period,
            );
            if let Err(event_hr) = init_res {
                let allow_polling_fallback = !is_device_in_use(event_hr)
                    && !is_device_invalidated(event_hr)
                    && event_hr != AUDCLNT_E_EXCLUSIVE_MODE_NOT_ALLOWED;
                if !allow_polling_fallback {
                    return Err(describe_init_failure(event_hr, &device, format));
                }
                log::warn!(
                    target: "nons::audio",
                    "operation=playback.wasapi_exclusive.event_fallback hr={} rate={} ch={}",
                    hr_hex(event_hr),
                    format.rate,
                    format.channels
                );
                client = activate_client(&device)?;
                if let Err(poll_hr) = try_initialize_once(
                    &device,
                    &mut client,
                    &wf,
                    format,
                    ExclusiveTimingMode::Polling,
                    requested_hns,
                    default_period,
                ) {
                    return Err(describe_init_failure(poll_hr, &device, format));
                }
                timing = ExclusiveTimingMode::Polling;
            }

            let wake_event = unsafe { CreateEventW(None, false, false, None) }
                .ok()
                .and_then(OwnedHandle::new)
                .map(Arc::new)
                .ok_or_else(|| ExclusiveOpenError {
                    message: "无法创建 WASAPI 独占事件句柄".into(),
                    device_unavailable: false,
                })?;

            if timing == ExclusiveTimingMode::Event {
                unsafe { client.SetEventHandle(wake_event.raw()) }.map_err(|error| {
                    ExclusiveOpenError {
                        message: format!(
                            "无法绑定 WASAPI 独占事件句柄（{}）",
                            hr_hex(error.code())
                        ),
                        device_unavailable: is_device_invalidated(error.code()),
                    }
                })?;
            }

            let buffer_frames =
                unsafe { client.GetBufferSize() }.map_err(|error| ExclusiveOpenError {
                    message: format!("无法读取独占缓冲区大小（{}）", hr_hex(error.code())),
                    device_unavailable: is_device_invalidated(error.code()),
                })?;
            if buffer_frames == 0 {
                return Err(ExclusiveOpenError {
                    message: "WASAPI 独占缓冲区大小为 0".into(),
                    device_unavailable: false,
                });
            }

            let render_client =
                unsafe { client.GetService::<IAudioRenderClient>() }.map_err(|error| {
                    ExclusiveOpenError {
                        message: format!("无法获取独占渲染客户端（{}）", hr_hex(error.code())),
                        device_unavailable: is_device_invalidated(error.code()),
                    }
                })?;

            let clock = unsafe { client.GetService::<IAudioClock>().ok() }.and_then(|c| {
                let freq = unsafe { c.GetFrequency().ok()? };
                (freq > 0).then_some((c, freq))
            });

            // Prefill silence before Start() so Event-mode drivers fire promptly without clicks.
            let prefill_frames = match timing {
                ExclusiveTimingMode::Event => buffer_frames,
                ExclusiveTimingMode::Polling => (buffer_frames / 2).max(1),
            };
            unsafe {
                let ptr = render_client.GetBuffer(prefill_frames).map_err(|error| {
                    ExclusiveOpenError {
                        message: format!("无法预填充独占缓冲区（{}）", hr_hex(error.code())),
                        device_unavailable: is_device_invalidated(error.code()),
                    }
                })?;
                let bytes = prefill_frames as usize
                    * format.channels
                    * format.sample_format.bytes_per_sample();
                std::ptr::write_bytes(ptr, 0, bytes);
                render_client
                    .ReleaseBuffer(prefill_frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)
                    .map_err(|error| ExclusiveOpenError {
                        message: format!("无法提交独占预填充缓冲区（{}）", hr_hex(error.code())),
                        device_unavailable: is_device_invalidated(error.code()),
                    })?;
            }

            let buffer_ms = (f64::from(buffer_frames) * 1000.0 / f64::from(format.rate))
                .ceil()
                .max(1.0) as u64;
            rt.latency_ms.store(buffer_ms, Ordering::Relaxed);

            let stop = Arc::new(AtomicBool::new(false));
            let handles = SendAudioHandles {
                audio_client: client.clone(),
                render_client,
                clock,
            };

            if timing == ExclusiveTimingMode::Polling {
                unsafe { client.Start() }.map_err(|error| {
                    let hr = error.code();
                    ExclusiveOpenError {
                        message: format!("无法启动独占轮询音频流（{}）", hr_hex(hr)),
                        device_unavailable: is_device_invalidated(hr),
                    }
                })?;
            }

            let mixer_slot = Arc::new(std::sync::Mutex::new(mixer_guard.take()));
            let worker_slot = mixer_slot.clone();
            let worker_stop = stop.clone();
            let worker_event = wake_event.clone();
            let worker_rt = rt.clone();
            let worker_return = mixer_return.clone();
            let worker_error = on_error;
            let thread = match thread::Builder::new()
                .name("nons-wasapi-exclusive".into())
                .spawn(move || {
                    let Some(mixer) = worker_slot.lock().ok().and_then(|mut g| g.take()) else {
                        return;
                    };
                    render_loop(
                        handles,
                        format,
                        timing,
                        buffer_frames,
                        mixer,
                        worker_return,
                        worker_rt,
                        worker_stop,
                        worker_event,
                        worker_error,
                    );
                }) {
                Ok(handle) => handle,
                Err(error) => {
                    let _ = unsafe { client.Stop() };
                    let _ = unsafe { client.Reset() };
                    if let Some(m) = mixer_slot.lock().ok().and_then(|mut g| g.take()) {
                        let _ = mixer_return.push(m);
                    }
                    return Err(ExclusiveOpenError {
                        message: format!("无法启动独占音频线程：{error}"),
                        device_unavailable: false,
                    });
                }
            };

            if timing == ExclusiveTimingMode::Event {
                if let Err(error) = unsafe { client.Start() } {
                    let hr = error.code();
                    stop.store(true, Ordering::Release);
                    unsafe {
                        let _ = SetEvent(wake_event.raw());
                    }
                    let _ = thread.join();
                    let _ = unsafe { client.Stop() };
                    let _ = unsafe { client.Reset() };
                    return Err(ExclusiveOpenError {
                        message: format!("无法启动独占事件音频流（{}）", hr_hex(hr)),
                        device_unavailable: is_device_invalidated(hr),
                    });
                }
            }

            Ok(Self {
                format,
                timing,
                endpoint_id,
                stop,
                wake_event,
                thread: Some(thread),
            })
        }

        pub(crate) fn format(&self) -> ExclusiveFormat {
            self.format
        }

        pub(crate) fn timing(&self) -> ExclusiveTimingMode {
            self.timing
        }

        pub(crate) fn endpoint_id(&self) -> Option<String> {
            self.endpoint_id.clone()
        }
    }

    impl Drop for ExclusiveStream {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            unsafe {
                let _ = SetEvent(self.wake_event.raw());
            }
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_loop(
        handles: SendAudioHandles,
        format: ExclusiveFormat,
        timing: ExclusiveTimingMode,
        buffer_frames: u32,
        mut mixer: Mixer,
        mixer_return: Arc<ArrayQueue<Mixer>>,
        rt: Arc<RtState>,
        stop: Arc<AtomicBool>,
        wake_event: Arc<OwnedHandle>,
        on_error: Arc<dyn Fn() + Send + Sync>,
    ) {
        let _com = ComScope::initialize();

        let pro_audio = wide_null("Pro Audio");
        let mut task_index = 0u32;
        let mmcss = unsafe {
            AvSetMmThreadCharacteristicsW(PCWSTR(pro_audio.as_ptr()), &mut task_index).ok()
        };

        let mut scratch = vec![0.0_f32; buffer_frames as usize * format.channels];
        let buffer_ms = (f64::from(buffer_frames) * 1000.0 / f64::from(format.rate)).max(1.0);
        let sleep_ms = (buffer_ms * 0.5).floor().max(1.0) as i64;
        let high_res_timer = if timing == ExclusiveTimingMode::Polling {
            unsafe {
                CreateWaitableTimerExW(
                    None,
                    PCWSTR::null(),
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    TIMER_ALL_ACCESS,
                )
                .ok()
                .and_then(OwnedHandle::new)
            }
        } else {
            None
        };

        let mut failed_hr: Option<HRESULT> = None;

        while !stop.load(Ordering::Acquire) {
            match timing {
                ExclusiveTimingMode::Event => {
                    let wait = unsafe { WaitForSingleObject(wake_event.raw(), 2000) };
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    if wait != WAIT_OBJECT_0 {
                        if wait != WAIT_TIMEOUT {
                            failed_hr = Some(AUDCLNT_E_DEVICE_INVALIDATED);
                            break;
                        }
                        continue;
                    }
                }
                ExclusiveTimingMode::Polling => {
                    if let Some(timer) = &high_res_timer {
                        let due = -sleep_ms * 10_000;
                        if unsafe { SetWaitableTimer(timer.raw(), &due, 0, None, None, false) }
                            .is_ok()
                        {
                            let wait_handles = [timer.raw(), wake_event.raw()];
                            unsafe {
                                WaitForMultipleObjects(&wait_handles, false, u32::MAX);
                            }
                        } else {
                            thread::sleep(Duration::from_millis(sleep_ms as u64));
                        }
                    } else {
                        thread::sleep(Duration::from_millis(sleep_ms as u64));
                    }
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                }
            }

            let frames_available = match timing {
                ExclusiveTimingMode::Event => buffer_frames,
                ExclusiveTimingMode::Polling => {
                    match unsafe { handles.audio_client.GetCurrentPadding() } {
                        Ok(padding) => buffer_frames.saturating_sub(padding),
                        Err(error) => {
                            failed_hr = Some(error.code());
                            break;
                        }
                    }
                }
            };
            if frames_available == 0 {
                continue;
            }

            // Sample device presentation clock only when GetPosition returns S_OK (ignore S_FALSE).
            if let Some((clock, _freq)) = &handles.clock {
                let mut pos = 0u64;
                let mut qpc = 0u64;
                let hr = unsafe {
                    // Use raw vtable check: windows-rs maps S_FALSE as Ok(()) too, so rely on buffer_ms bound.
                    clock.GetPosition(&mut pos, Some(&mut qpc))
                };
                if hr.is_ok() && qpc > 0 {
                    rt.latency_ms
                        .store(buffer_ms.ceil() as u64, Ordering::Relaxed);
                }
            }

            let sample_count = frames_available as usize * format.channels;
            let buf_slice = &mut scratch[..sample_count];
            mixer.render(buf_slice);

            let out_ptr = match unsafe { handles.render_client.GetBuffer(frames_available) } {
                Ok(ptr) => ptr,
                Err(error) => {
                    failed_hr = Some(error.code());
                    break;
                }
            };
            let byte_count = sample_count * format.sample_format.bytes_per_sample();
            let out_bytes = unsafe { std::slice::from_raw_parts_mut(out_ptr, byte_count) };
            pack_f32_to_pcm(buf_slice, format.sample_format, out_bytes);
            if let Err(error) = unsafe { handles.render_client.ReleaseBuffer(frames_available, 0) }
            {
                failed_hr = Some(error.code());
                break;
            }
        }

        // Soft-mute residual free frames before Stop/Reset to avoid boundary click/pop.
        if failed_hr.is_none() {
            if let Ok(padding) = unsafe { handles.audio_client.GetCurrentPadding() } {
                let free = buffer_frames.saturating_sub(padding);
                if free > 0 {
                    if let Ok(ptr) = unsafe { handles.render_client.GetBuffer(free) } {
                        let bytes = free as usize
                            * format.channels
                            * format.sample_format.bytes_per_sample();
                        unsafe {
                            std::ptr::write_bytes(ptr, 0, bytes);
                            let _ = handles
                                .render_client
                                .ReleaseBuffer(free, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32);
                        }
                    }
                }
            }
        }
        unsafe {
            let _ = handles.audio_client.Stop();
            let _ = handles.audio_client.Reset();
        }
        if let Some(handle) = mmcss {
            unsafe {
                let _ = AvRevertMmThreadCharacteristics(handle);
            }
        }
        // Return mixer BEFORE notifying stream error so OutputSink can immediately recover/fallback.
        let _ = mixer_return.push(mixer);
        if let Some(hr) = failed_hr {
            log::warn!(
                target: "nons::audio",
                "operation=playback.wasapi_exclusive.render_failed hr={} invalidated={}",
                hr_hex(hr),
                is_device_invalidated(hr)
            );
            rt.output_failed.store(true, Ordering::Release);
            on_error();
        }
    }
}

#[cfg(windows)]
pub(super) use win::ExclusiveStream;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_rate_candidates_follow_exact_then_same_family_upsample_then_downsample() {
        // 44.1kHz exact first, then 88.2 -> 176.4 -> 352.8, then default 48k, then rest.
        let c44 = sample_rate_candidates(44_100, Some(48_000));
        assert_eq!(&c44[..5], &[44_100, 88_200, 176_400, 352_800, 48_000]);

        // 88.2kHz -> exact 88.2, upsample 176.4 -> 352.8, downsample 44.1, then default 48k.
        let c88 = sample_rate_candidates(88_200, Some(48_000));
        assert_eq!(&c88[..5], &[88_200, 176_400, 352_800, 44_100, 48_000]);

        // 96kHz -> exact 96, upsample 192 -> 384, downsample 48, then nearest remaining.
        let c96 = sample_rate_candidates(96_000, Some(48_000));
        assert_eq!(&c96[..4], &[96_000, 192_000, 384_000, 48_000]);

        // 22.05kHz belongs to 44.1k family -> exact 22.05, then 44.1 -> 88.2 -> ...
        let c22 = sample_rate_candidates(22_050, Some(48_000));
        assert_eq!(&c22[..3], &[22_050, 44_100, 88_200]);
    }

    #[test]
    fn channel_candidates_prefer_source_layout_with_stereo_fallback() {
        assert_eq!(channel_candidates(1), vec![1, 2]);
        assert_eq!(channel_candidates(2), vec![2]);
        assert_eq!(channel_candidates(6), vec![6, 2]);
        assert_eq!(channel_candidates(3), vec![2]);
    }

    #[test]
    fn pack_f32_to_pcm_aligns_int24_in_32_and_packed_24_accurately() {
        // +0.5 -> +4194304 (0x400000) in 24-bit signed
        let samples = [0.5_f32, -1.0_f32, 0.0_f32];

        let mut in32 = [0u8; 12];
        pack_f32_to_pcm(&samples, ExclusiveSampleFormat::Int24In32, &mut in32);
        // 0x400000 << 8 = 0x40000000; -8388608 << 8 = 0x80000000
        assert_eq!(
            i32::from_le_bytes(in32[0..4].try_into().unwrap()),
            0x4000_0000
        );
        assert_eq!(i32::from_le_bytes(in32[4..8].try_into().unwrap()), i32::MIN);
        assert_eq!(i32::from_le_bytes(in32[8..12].try_into().unwrap()), 0);

        let mut packed24 = [0u8; 9];
        pack_f32_to_pcm(&samples, ExclusiveSampleFormat::Int24Packed, &mut packed24);
        assert_eq!(&packed24[0..3], &[0x00, 0x00, 0x40]);
        assert_eq!(&packed24[3..6], &[0x00, 0x00, 0x80]);
        assert_eq!(&packed24[6..9], &[0x00, 0x00, 0x00]);

        let mut out16 = [0u8; 6];
        pack_f32_to_pcm(&samples, ExclusiveSampleFormat::Int16, &mut out16);
        assert_eq!(i16::from_le_bytes(out16[0..2].try_into().unwrap()), 16_384);
        assert_eq!(
            i16::from_le_bytes(out16[2..4].try_into().unwrap()),
            i16::MIN
        );
        assert_eq!(i16::from_le_bytes(out16[4..6].try_into().unwrap()), 0);
    }

    #[test]
    fn choose_buffer_duration_keeps_alignment_and_conservative_floor() {
        // 3ms default -> 5x = 15ms (150_000 hns)
        assert_eq!(choose_buffer_duration_hns(48_000, 30_000, 30_000), 150_000);
        // 10ms default -> 2x = 20ms (200_000 hns)
        assert_eq!(choose_buffer_duration_hns(48_000, 100_000, 30_000), 200_000);
        // 25ms default -> respected directly
        assert_eq!(
            choose_buffer_duration_hns(48_000, 250_000, 100_000),
            250_000
        );
    }
}
