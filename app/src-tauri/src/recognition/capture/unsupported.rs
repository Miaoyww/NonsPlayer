//! 其他平台：不支持系统音频采集。

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use super::CaptureOutcome;

pub(super) fn supported() -> bool {
    false
}

pub(super) fn capture(
    _duration: Duration,
    _stop: &AtomicBool,
    _on_level: &mut dyn FnMut(f32),
    _on_chunk: &mut dyn FnMut(&[i16]) -> bool,
) -> Result<CaptureOutcome, String> {
    Err("当前系统不支持听歌识曲".into())
}
