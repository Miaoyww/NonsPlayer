//! 其他平台：不支持系统音频采集。

use std::sync::atomic::AtomicBool;
use std::time::Duration;

pub(super) fn supported() -> bool {
    false
}

pub(super) fn capture_mono(
    _duration: Duration,
    _stop: &AtomicBool,
    _on_level: &mut dyn FnMut(f32),
) -> Result<(Vec<f32>, u32), String> {
    Err("当前系统不支持听歌识曲".into())
}
