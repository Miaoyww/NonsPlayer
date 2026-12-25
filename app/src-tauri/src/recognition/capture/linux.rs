//! Linux：CPAL 优先从默认输出设备做 capture sink（PipeWire），
//! 回退到默认 sink 对应的 PulseAudio monitor source。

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
    let output = host
        .default_output_device()
        .ok_or_else(|| "没有可用的音频输出设备".to_string())?;

    if let Ok(supported) = output.default_output_config() {
        let config = supported.config();
        let sample_rate = config.sample_rate;
        let (sender, receiver) = std::sync::mpsc::sync_channel::<Vec<f32>>(128);
        let failed = Arc::new(AtomicBool::new(false));
        let recoverable = Arc::new(AtomicU32::new(0));
        if let Ok(stream) = build_cpal_input_stream(
            &output,
            &config,
            supported.sample_format(),
            sender,
            failed.clone(),
            recoverable.clone(),
        ) {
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
            return Ok(sink.finish());
        }
    }

    let sink_name = output.id().map(|id| id.id().to_owned()).unwrap_or_default();
    let monitor_name = format!("{sink_name}.monitor");
    let monitor = host
        .input_devices()
        .map_err(|error| format!("枚举音频输入设备失败：{error}"))?
        .find(|device| {
            device
                .id()
                .map(|id| {
                    let id = id.id();
                    id == monitor_name || id.ends_with(".monitor")
                })
                .unwrap_or(false)
        })
        .ok_or_else(|| "无法找到系统音频监听设备".to_string())?;
    let supported = monitor
        .default_input_config()
        .map_err(|error| format!("读取系统音频监听格式失败：{error}"))?;
    let config = supported.config();
    let sample_rate = config.sample_rate;
    let (sender, receiver) = std::sync::mpsc::sync_channel::<Vec<f32>>(128);
    let failed = Arc::new(AtomicBool::new(false));
    let recoverable = Arc::new(AtomicU32::new(0));
    let stream = build_cpal_input_stream(
        &monitor,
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
