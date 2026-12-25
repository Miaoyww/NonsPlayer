//! Android：通过 MediaProjection 前台服务采集系统播放音频。

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub(super) fn supported() -> bool {
    crate::platform::android::recognition::supported()
}

pub(super) fn capture_mono(
    duration: Duration,
    stop: &AtomicBool,
    on_level: &mut dyn FnMut(f32),
) -> Result<(Vec<f32>, u32), String> {
    if !supported() {
        return Err("当前系统不支持听歌识曲".into());
    }
    crate::platform::android::recognition::start(duration.as_millis() as u64)?;

    let deadline = Instant::now() + duration + Duration::from_secs(10);
    loop {
        if stop.load(Ordering::Acquire) {
            let _ = crate::platform::android::recognition::stop();
            return Err("已取消识别".into());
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
        if status.done {
            if let Some(error) = status.error {
                return Err(error);
            }
            if status.cancelled {
                return Err("已取消识别".into());
            }
            let path = status
                .path
                .ok_or_else(|| "未采集到系统播放声音".to_string())?;
            let sample_rate = status.sample_rate.unwrap_or(0);
            if sample_rate == 0 {
                return Err("采集到的系统音频格式无效".into());
            }
            let bytes = std::fs::read(&path).map_err(|error| {
                crate::infrastructure::diagnostics::warn(
                    "recognition.capture.android.read",
                    &error,
                );
                "读取系统音频数据失败".to_string()
            })?;
            let _ = std::fs::remove_file(&path);
            let mono: Vec<f32> = bytes
                .chunks_exact(2)
                .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]) as f32 / 32768.0)
                .collect();
            return Ok((mono, sample_rate));
        }
        if Instant::now() >= deadline {
            let _ = crate::platform::android::recognition::stop();
            return Err("系统音频采集超时".into());
        }
        std::thread::sleep(Duration::from_millis(60));
    }
}
