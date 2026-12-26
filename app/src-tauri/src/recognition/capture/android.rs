//! Android：通过 MediaProjection 前台服务采集系统播放音频（增量读取 PCM 并重采样）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use base64::Engine as _;

use super::{CaptureOutcome, CaptureSink};
use crate::recognition::CANCELLED_MESSAGE;

pub(super) fn supported() -> bool {
    crate::platform::android::recognition::supported()
}

pub(super) fn capture(
    duration: Duration,
    stop: &AtomicBool,
    on_level: &mut dyn FnMut(f32),
    on_chunk: &mut dyn FnMut(&[i16]) -> bool,
) -> Result<CaptureOutcome, String> {
    if !supported() {
        return Err("当前系统不支持听歌识曲".into());
    }
    crate::platform::android::recognition::start(duration.as_millis() as u64)?;

    let deadline = Instant::now() + duration + Duration::from_secs(10);
    let mut sink: Option<CaptureSink> = None;
    let mut stop_early = false;
    loop {
        if stop.load(Ordering::Acquire) {
            let _ = crate::platform::android::recognition::stop();
            return Err(CANCELLED_MESSAGE.into());
        }
        let status = match crate::platform::android::recognition::poll() {
            Ok(status) => status,
            Err(error) => {
                let _ = crate::platform::android::recognition::stop();
                return Err(error);
            }
        };
        if let Some(level) = status.level {
            on_level(level.clamp(0.0, 1.0));
        }
        if let Some(rate) = status.sample_rate {
            if sink.is_none() {
                sink = Some(CaptureSink::new(rate, duration));
            }
        }
        if let Some(current) = sink.as_mut() {
            let encoded = match crate::platform::android::recognition::read() {
                Ok(data) => data,
                Err(error) => {
                    let _ = crate::platform::android::recognition::stop();
                    return Err(error);
                }
            };
            if !encoded.is_empty() {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(encoded.as_bytes())
                    .map_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "recognition.capture.android.decode",
                            &error,
                        );
                        "系统音频数据解码失败".to_string()
                    })?;
                let mono: Vec<f32> = bytes
                    .chunks_exact(2)
                    .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]) as f32 / 32768.0)
                    .collect();
                if let Some(level) = current.push(&mono) {
                    on_level(level);
                }
                if on_chunk(current.samples_16k()) {
                    stop_early = true;
                }
            }
        }
        if stop_early {
            let _ = crate::platform::android::recognition::stop();
            break;
        }
        if status.done {
            if let Some(error) = status.error {
                return Err(error);
            }
            if status.cancelled {
                return Err(CANCELLED_MESSAGE.into());
            }
            break;
        }
        if Instant::now() >= deadline {
            let _ = crate::platform::android::recognition::stop();
            return Err("系统音频采集超时".into());
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    let sink = sink.ok_or_else(|| "未采集到系统播放声音".to_string())?;
    Ok(sink.finish())
}
