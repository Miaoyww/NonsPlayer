//! 系统播放音频采集（仅机内录制），统一输出 16kHz 单声道 i16。
//!
//! 边采集边重采样，供上层按时间点做渐进探测；前置静音会被丢弃，
//! 并记录累计有效声音时长。

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

#[cfg(target_os = "android")]
#[path = "android.rs"]
mod platform;
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;
#[cfg(target_os = "windows")]
#[path = "windows.rs"]
mod platform;
#[cfg(not(any(
    target_os = "windows",
    target_os = "linux",
    target_os = "macos",
    target_os = "android"
)))]
#[path = "unsupported.rs"]
mod platform;

/// 指纹输入的采样率。
pub(crate) const SAMPLE_RATE_16K: usize = 16_000;
/// 判定为有效声音的归一化电平阈值。
const SIGNAL_THRESHOLD: f32 = 0.025;
/// 音量事件的推送间隔（毫秒）。
const LEVEL_INTERVAL_MS: u32 = 100;

pub(crate) struct CaptureOutcome {
    pub(crate) samples_16k: Vec<i16>,
    pub(crate) active_ms: u64,
}

pub(crate) fn supported() -> bool {
    platform::supported()
}

/// 采集系统播放音频（最多 `duration`），通过 `on_chunk` 回传当前已采集的 16k 样本；
/// 回调返回 `true` 时提前结束采集。
pub(crate) fn capture_system_audio(
    duration: Duration,
    stop: &AtomicBool,
    mut on_level: impl FnMut(f32),
    mut on_chunk: impl FnMut(&[i16]) -> bool,
) -> Result<CaptureOutcome, String> {
    platform::capture(duration, stop, &mut on_level, &mut on_chunk)
}

fn normalized_level(rms: f32) -> f32 {
    (rms * 4.5).sqrt().clamp(0.0, 1.0)
}

fn normalized_level_i16(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let energy: f64 = samples
        .iter()
        .map(|&sample| {
            let value = f64::from(sample) / 32768.0;
            value * value
        })
        .sum();
    let rms = (energy / samples.len() as f64).sqrt() as f32;
    normalized_level(rms)
}

/// 状态化重采样器：把任意采样率的单声道 f32 增量重采样为 16kHz i16。
/// 降采样时带汉宁窗 sinc 抗混叠低通。
pub(super) struct Resampler {
    source_rate: u32,
    frac_pos: f64,
}

impl Resampler {
    pub(super) fn new(source_rate: u32) -> Self {
        Self {
            source_rate: source_rate.max(1),
            frac_pos: 0.0,
        }
    }

    pub(super) fn push(&mut self, mono: &[f32], out: &mut Vec<i16>) {
        if mono.is_empty() {
            return;
        }
        if self.source_rate == SAMPLE_RATE_16K as u32 {
            out.reserve(mono.len());
            for &sample in mono {
                out.push((sample.clamp(-1.0, 1.0) * 32767.0).round() as i16);
            }
            return;
        }
        let step = f64::from(self.source_rate) / SAMPLE_RATE_16K as f64;
        let len = mono.len();
        out.reserve(((len as f64) / step).ceil() as usize + 1);
        if step > 1.05 {
            let half_width = ((step * 2.5).ceil() as isize).clamp(3, 16);
            let cutoff = 0.45 / step;
            while self.frac_pos < len as f64 {
                let center = self.frac_pos;
                let center_index = center.floor() as isize;
                let mut acc = 0.0f64;
                let mut weight_sum = 0.0f64;
                for delta in -half_width..=half_width {
                    let idx = (center_index + delta).clamp(0, (len - 1) as isize) as usize;
                    let x = (center_index + delta) as f64 - center;
                    let norm = x / (half_width as f64 + 1.0);
                    if norm.abs() >= 1.0 {
                        continue;
                    }
                    let sinc = if x.abs() < 1e-9 {
                        2.0 * cutoff
                    } else {
                        (2.0 * std::f64::consts::PI * cutoff * x).sin() / (std::f64::consts::PI * x)
                    };
                    let window = 0.5 * (1.0 + (std::f64::consts::PI * norm).cos());
                    let weight = sinc * window;
                    acc += f64::from(mono[idx]) * weight;
                    weight_sum += weight;
                }
                let value = if weight_sum.abs() > 1e-9 {
                    acc / weight_sum
                } else {
                    0.0
                };
                out.push((value.clamp(-1.0, 1.0) * 32767.0).round() as i16);
                self.frac_pos += step;
            }
        } else {
            while self.frac_pos < len as f64 {
                let index = self.frac_pos as usize;
                let fraction = self.frac_pos - index as f64;
                let s0 = mono[index];
                let s1 = if index + 1 < len { mono[index + 1] } else { s0 };
                let value = s0 + (s1 - s0) * fraction as f32;
                out.push((value.clamp(-1.0, 1.0) * 32767.0).round() as i16);
                self.frac_pos += step;
            }
        }
        self.frac_pos -= len as f64;
    }
}

/// 累计单声道样本：增量重采样到 16k、丢弃前置静音、按固定间隔给出归一化音量。
pub(super) struct CaptureSink {
    target_samples: usize,
    native_samples: usize,
    resampler: Resampler,
    samples: Vec<i16>,
    active_samples: usize,
    level_energy: f64,
    level_count: usize,
    level_interval: usize,
    level_pending: usize,
    last_level: Option<f32>,
}

impl CaptureSink {
    pub(super) fn new(sample_rate: u32, duration: Duration) -> Self {
        let rate = sample_rate.max(1);
        let target_samples = (u64::from(rate) * duration.as_millis() as u64 / 1000) as usize;
        let level_interval =
            (u64::from(rate) * u64::from(LEVEL_INTERVAL_MS) / 1000).max(1) as usize;
        Self {
            target_samples,
            native_samples: 0,
            resampler: Resampler::new(rate),
            samples: Vec::with_capacity(SAMPLE_RATE_16K * 12),
            active_samples: 0,
            level_energy: 0.0,
            level_count: 0,
            level_interval,
            level_pending: 0,
            last_level: None,
        }
    }

    /// 推入一段单声道 f32；若本次推入期间产生音量事件则返回最新归一化音量。
    pub(super) fn push(&mut self, mono: &[f32]) -> Option<f32> {
        for &sample in mono {
            let value = f64::from(sample);
            self.level_energy += value * value;
            self.level_count += 1;
            self.level_pending += 1;
            if self.level_pending >= self.level_interval {
                self.emit_level();
            }
        }
        self.native_samples += mono.len();
        let before = self.samples.len();
        self.resampler.push(mono, &mut self.samples);
        let added = &self.samples[before..];
        if !added.is_empty() {
            let has_signal = normalized_level_i16(added) > SIGNAL_THRESHOLD;
            if self.active_samples == 0 && !has_signal {
                self.samples.truncate(before);
            } else if has_signal {
                self.active_samples += added.len();
            }
        }
        self.last_level.take()
    }

    pub(super) fn samples_16k(&self) -> &[i16] {
        &self.samples
    }

    pub(super) fn ready(&self) -> bool {
        self.native_samples >= self.target_samples
    }

    #[cfg(test)]
    pub(super) fn active_ms(&self) -> u64 {
        (self.active_samples as u64) * 1000 / (SAMPLE_RATE_16K as u64)
    }

    pub(super) fn finish(self) -> CaptureOutcome {
        CaptureOutcome {
            active_ms: (self.active_samples as u64) * 1000 / (SAMPLE_RATE_16K as u64),
            samples_16k: self.samples,
        }
    }

    fn emit_level(&mut self) {
        let rms = if self.level_count == 0 {
            0.0
        } else {
            (self.level_energy / self.level_count as f64).sqrt() as f32
        };
        self.level_energy = 0.0;
        self.level_count = 0;
        self.level_pending = 0;
        self.last_level = Some(normalized_level(rms));
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
pub(super) fn build_cpal_input_stream(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    sample_format: cpal::SampleFormat,
    sender: std::sync::mpsc::SyncSender<Vec<f32>>,
    failed: std::sync::Arc<AtomicBool>,
    recoverable: std::sync::Arc<AtomicU32>,
) -> Result<cpal::Stream, String> {
    use cpal::traits::DeviceTrait;
    use cpal::Sample;

    let channels = usize::from(config.channels);

    macro_rules! build {
        ($sample:ty) => {
            device
                .build_input_stream(
                    config.clone(),
                    move |data: &[$sample], _| {
                        let mono: Vec<f32> = if channels == 1 {
                            data.iter()
                                .map(|sample| sample.to_sample::<f32>())
                                .collect()
                        } else {
                            data.chunks(channels)
                                .map(|frame| {
                                    frame
                                        .iter()
                                        .map(|sample| sample.to_sample::<f32>())
                                        .sum::<f32>()
                                        / channels as f32
                                })
                                .collect()
                        };
                        let _ = sender.try_send(mono);
                    },
                    move |error| {
                        // Xrun（缓冲抖动）、线程优先级放开失败与默认设备切换都不是采集链路的
                        // 致命错误：音频回调线程只计数，采集结束后统一记录，避免在这里抓
                        // 堆栈写日志放大抖动。
                        if matches!(
                            error.kind(),
                            cpal::ErrorKind::Xrun
                                | cpal::ErrorKind::RealtimeDenied
                                | cpal::ErrorKind::DeviceChanged
                        ) {
                            recoverable.fetch_add(1, Ordering::Relaxed);
                            return;
                        }
                        crate::infrastructure::diagnostics::warn(
                            "recognition.capture.stream_error",
                            error,
                        );
                        failed.store(true, Ordering::Release);
                    },
                    None,
                )
                .map_err(|error| format!("无法打开系统音频监听：{error}"))
        };
    }

    match sample_format {
        cpal::SampleFormat::F32 => build!(f32),
        cpal::SampleFormat::F64 => build!(f64),
        cpal::SampleFormat::I16 => build!(i16),
        cpal::SampleFormat::I32 => build!(i32),
        cpal::SampleFormat::I64 => build!(i64),
        cpal::SampleFormat::U8 => build!(u8),
        cpal::SampleFormat::U16 => build!(u16),
        cpal::SampleFormat::U32 => build!(u32),
        cpal::SampleFormat::U64 => build!(u64),
        cpal::SampleFormat::I8 => build!(i8),
        _ => Err("不支持的系统音频采集格式".into()),
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
#[allow(clippy::too_many_arguments)]
pub(super) fn collect_cpal_audio(
    stream: cpal::Stream,
    receiver: &std::sync::mpsc::Receiver<Vec<f32>>,
    sink: &mut CaptureSink,
    stop: &AtomicBool,
    failed: &AtomicBool,
    recoverable: &AtomicU32,
    duration: Duration,
    on_level: &mut dyn FnMut(f32),
    on_chunk: &mut dyn FnMut(&[i16]) -> bool,
) -> Result<(), String> {
    let result = collect_cpal_audio_inner(
        stream, receiver, sink, stop, failed, duration, on_level, on_chunk,
    );
    let ignored = recoverable.load(Ordering::Relaxed);
    if ignored > 0 {
        log::warn!(
            target: "nons::recognition",
            "operation=recognition.capture.recoverable_errors count={ignored}"
        );
    }
    result
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
#[allow(clippy::too_many_arguments)]
fn collect_cpal_audio_inner(
    stream: cpal::Stream,
    receiver: &std::sync::mpsc::Receiver<Vec<f32>>,
    sink: &mut CaptureSink,
    stop: &AtomicBool,
    failed: &AtomicBool,
    duration: Duration,
    on_level: &mut dyn FnMut(f32),
    on_chunk: &mut dyn FnMut(&[i16]) -> bool,
) -> Result<(), String> {
    use cpal::traits::StreamTrait;

    stream
        .play()
        .map_err(|error| format!("无法启动系统音频监听：{error}"))?;
    let deadline = std::time::Instant::now() + duration + Duration::from_secs(2);
    while !sink.ready() {
        if stop.load(Ordering::Acquire) {
            return Ok(());
        }
        if failed.load(Ordering::Acquire) {
            return Err("系统音频监听中断".into());
        }
        if std::time::Instant::now() >= deadline {
            return Err("音频设备未提供足够的采集数据".into());
        }
        match receiver.recv_timeout(Duration::from_millis(100)) {
            Ok(chunk) => {
                if let Some(level) = sink.push(&chunk) {
                    on_level(level);
                }
                if on_chunk(sink.samples_16k()) {
                    return Ok(());
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err("系统音频监听已断开".into());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resample_preserves_duration() {
        let source: Vec<f32> = (0..48_000)
            .map(|i| (2.0 * std::f32::consts::PI * 440.0 * (i as f32) / 48_000.0).sin() * 0.5)
            .collect();
        let mut out = Vec::new();
        Resampler::new(48_000).push(&source, &mut out);
        assert!((out.len() as i64 - 16_000).abs() <= 4, "len={}", out.len());
    }

    #[test]
    fn resampler_keeps_state_across_chunks() {
        let source: Vec<f32> = (0..48_000)
            .map(|i| (2.0 * std::f32::consts::PI * 440.0 * (i as f32) / 48_000.0).sin() * 0.5)
            .collect();
        let mut whole = Vec::new();
        Resampler::new(48_000).push(&source, &mut whole);
        let mut chunks = Vec::new();
        let mut resampler = Resampler::new(48_000);
        for part in source.chunks(1_024) {
            resampler.push(part, &mut chunks);
        }
        assert!((whole.len() as i64 - chunks.len() as i64).abs() <= 2);
        assert!(chunks.iter().any(|&sample| sample != 0));
    }

    #[test]
    fn capture_sink_drops_leading_silence_and_tracks_activity() {
        let mut sink = CaptureSink::new(16_000, Duration::from_millis(500));
        sink.push(&vec![0.0f32; 3_200]);
        assert!(sink.samples_16k().is_empty());
        assert_eq!(sink.active_ms(), 0);

        let level = sink.push(&vec![0.25f32; 3_200]);
        assert!(level.is_some_and(|value| value > 0.0));
        assert_eq!(sink.samples_16k().len(), 3_200);
        assert_eq!(sink.active_ms(), 200);
        assert!(!sink.ready());

        let outcome = sink.finish();
        assert_eq!(outcome.samples_16k.len(), 3_200);
        assert_eq!(outcome.active_ms, 200);
    }

    #[test]
    fn capture_sink_reports_ready_at_duration() {
        let mut sink = CaptureSink::new(16_000, Duration::from_millis(200));
        sink.push(&vec![0.25f32; 3_200]);
        assert!(sink.ready());
    }
}
