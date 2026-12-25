//! Windows：CPAL WASAPI 环回采集（把默认输出设备当输入设备）。

use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::Arc;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait};

use super::{build_cpal_input_stream, collect_cpal_audio, CaptureOutcome, CaptureSink};

pub(super) fn supported() -> bool {
    true
}

pub(super) fn capture(
    duration: Duration,
    stop: &AtomicBool,
    on_level: &mut dyn FnMut(f32),
    on_chunk: &mut dyn FnMut(&[i16]) -> bool,
) -> Result<CaptureOutcome, String> {
    let host = cpal::default_host();
    let device = default_output_device(&host)?;
    let supported = device
        .default_output_config()
        .map_err(|error| format!("读取系统音频格式失败：{error}"))?;
    let config = supported.config();
    let sample_rate = config.sample_rate;
    let (sender, receiver) = std::sync::mpsc::sync_channel::<Vec<f32>>(128);
    let failed = Arc::new(AtomicBool::new(false));
    let recoverable = Arc::new(AtomicU32::new(0));
    let stream = build_cpal_input_stream(
        &device,
        &config,
        supported.sample_format(),
        sender,
        failed.clone(),
        recoverable.clone(),
    )?;
    let mut sink = CaptureSink::new(sample_rate, duration);
    collect_cpal_audio(
        stream,
        &receiver,
        &mut sink,
        stop,
        &failed,
        &recoverable,
        duration,
        on_level,
        on_chunk,
    )?;
    Ok(sink.finish())
}

/// 按端点 ID 解析默认输出设备，避开 cpal 默认设备的 STA/ActivateAudioInterfaceAsync 限制。
fn default_output_device(host: &cpal::Host) -> Result<cpal::Device, String> {
    let default_id = crate::playback::default_output_device_id()?;
    host.output_devices()
        .map_err(|error| format!("枚举音频设备失败：{error}"))?
        .find(|device| device.id().map(|id| id.id() == default_id).unwrap_or(false))
        .ok_or_else(|| "没有可用的音频输出设备".into())
}
