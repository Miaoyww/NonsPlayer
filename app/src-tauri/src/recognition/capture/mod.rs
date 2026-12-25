//! 系统播放音频采集（仅机内录制），各平台后端统一返回单声道 f32 与采样率。

use std::sync::atomic::{AtomicBool, Ordering};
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
pub(crate) const SAMPLE_RATE_16K: u32 = 16_000;
/// 认定为静音的最大 RMS。
const SILENCE_RMS: f32 = 0.002;
/// 音量事件的推送间隔（毫秒）。
#[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
const LEVEL_INTERVAL_MS: u32 = 100;

pub(crate) struct CapturedAudio {
    pub(crate) samples_16k: Vec<i16>,
}

pub(crate) fn supported() -> bool {
    platform::supported()
}

/// 采集 `duration` 时长的系统播放音频并重采样到 16kHz 单声道 i16。
pub(crate) fn capture_system_audio(
    duration: Duration,
    stop: &AtomicBool,
    mut on_level: impl FnMut(f32),
) -> Result<CapturedAudio, String> {
    let (mono, sample_rate) = platform::capture_mono(duration, stop, &mut on_level)?;
    if stop.load(Ordering::Acquire) {
        return Err("已取消识别".into());
    }
    if mono.is_empty() {
        return Err("未采集到系统播放声音".into());
    }
    if raw_rms(&mono) < SILENCE_RMS {
        log::info!(
            target: "nons::recognition",
            "operation=capture result=silent samples={} rate={sample_rate}",
            mono.len()
        );
        return Err("未检测到系统播放声音，请先播放歌曲后再试".into());
    }
    let mut samples_16k = Vec::with_capacity(
        ((mono.len() as f64) * f64::from(SAMPLE_RATE_16K) / f64::from(sample_rate.max(1))).ceil()
            as usize
            + 1,
    );
    resample_mono_to_16k(&mono, sample_rate, &mut samples_16k);
    Ok(CapturedAudio { samples_16k })
}

fn raw_rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let energy: f64 = samples
        .iter()
        .map(|&sample| {
            let value = f64::from(sample);
            value * value
        })
        .sum();
    (energy / samples.len() as f64).sqrt() as f32
}

#[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
fn normalized_level(rms: f32) -> f32 {
    (rms * 4.5).sqrt().clamp(0.0, 1.0)
}

/// 累计单声道样本，按固定间隔推送归一化音量。
#[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
pub(super) struct CaptureSink<'a> {
    target_samples: usize,
    mono: Vec<f32>,
    level_energy: f64,
    level_count: usize,
    level_interval: usize,
    level_pending: usize,
    on_level: &'a mut dyn FnMut(f32),
}

#[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
impl<'a> CaptureSink<'a> {
    pub(super) fn new(
        sample_rate: u32,
        duration: Duration,
        on_level: &'a mut dyn FnMut(f32),
    ) -> Self {
        let rate = sample_rate.max(1);
        let target_samples = (u64::from(rate) * duration.as_millis() as u64 / 1000) as usize;
        let level_interval =
            (u64::from(rate) * u64::from(LEVEL_INTERVAL_MS) / 1000).max(1) as usize;
        Self {
            target_samples,
            mono: Vec::with_capacity(target_samples),
            level_energy: 0.0,
            level_count: 0,
            level_interval,
            level_pending: 0,
            on_level,
        }
    }

    pub(super) fn push(&mut self, samples: &[f32]) {
        for &sample in samples {
            let value = f64::from(sample);
            self.level_energy += value * value;
            self.level_count += 1;
            self.level_pending += 1;
            if self.level_pending >= self.level_interval {
                self.emit_level();
            }
        }
        self.mono.extend_from_slice(samples);
    }

    pub(super) fn ready(&self) -> bool {
        self.mono.len() >= self.target_samples
    }

    pub(super) fn into_mono(self) -> Vec<f32> {
        self.mono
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
        (self.on_level)(normalized_level(rms));
    }
}

/// 单声道 f32 重采样到 16kHz i16（降采样时带汉宁窗 sinc 抗混叠低通）。
fn resample_mono_to_16k(mono: &[f32], source_rate: u32, out: &mut Vec<i16>) {
    if mono.is_empty() || source_rate == 0 {
        return;
    }
    if source_rate == SAMPLE_RATE_16K {
        for &sample in mono {
            out.push((sample.clamp(-1.0, 1.0) * 32767.0).round() as i16);
        }
        return;
    }
    let step = f64::from(source_rate) / f64::from(SAMPLE_RATE_16K);
    let len = mono.len();
    let mut position = 0.0f64;
    if step > 1.05 {
        let half_width = ((step * 2.5).ceil() as isize).clamp(3, 16);
        let cutoff = 0.45 / step;
        while position < len as f64 {
            let center = position;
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
            position += step;
        }
    } else {
        while position < len as f64 {
            let index = position as usize;
            let fraction = position - index as f64;
            let s0 = mono[index];
            let s1 = if index + 1 < len { mono[index + 1] } else { s0 };
            let value = s0 + (s1 - s0) * fraction as f32;
            out.push((value.clamp(-1.0, 1.0) * 32767.0).round() as i16);
            position += step;
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
pub(super) fn build_cpal_input_stream(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    sample_format: cpal::SampleFormat,
    sender: std::sync::mpsc::SyncSender<Vec<f32>>,
    failed: std::sync::Arc<AtomicBool>,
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
pub(super) fn collect_cpal_audio(
    stream: cpal::Stream,
    receiver: &std::sync::mpsc::Receiver<Vec<f32>>,
    sink: &mut CaptureSink<'_>,
    stop: &AtomicBool,
    failed: &AtomicBool,
    duration: Duration,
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
        match receiver.recv_timeout(Duration::from_millis(100)) {
            Ok(chunk) => sink.push(&chunk),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if std::time::Instant::now() >= deadline {
                    return Err("音频设备未提供足够的采集数据".into());
                }
            }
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
        resample_mono_to_16k(&source, 48_000, &mut out);
        assert!((out.len() as i64 - 16_000).abs() <= 4, "len={}", out.len());
    }

    #[test]
    fn capture_sink_pushes_levels_and_tracks_ready() {
        let mut levels = Vec::new();
        let (ready_before, total) = {
            let mut on_level = |level: f32| levels.push(level);
            let mut sink = CaptureSink::new(8_000, Duration::from_millis(300), &mut on_level);
            sink.push(&vec![0.25f32; 1_600]);
            let ready_before = sink.ready();
            sink.push(&vec![0.0f32; 1_000]);
            (ready_before, sink.into_mono().len())
        };
        assert!(!ready_before);
        assert_eq!(total, 2_600);
        assert_eq!(levels.len(), 3);
        assert!(levels[0] > 0.0 && levels[1] > 0.0);
    }
}
