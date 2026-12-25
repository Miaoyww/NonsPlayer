//! macOS：Core Audio 进程 tap（macOS 14.2+）采集系统输出。
//!
//! tap 符号在运行时解析，旧版 macOS 不会在加载时因缺少符号失败。

use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use coreaudio::audio_unit::audio_format::LinearPcmFlags;
use coreaudio::audio_unit::macos_helpers::audio_unit_from_device_id_uninitialized;
use coreaudio::audio_unit::render_callback::{data::Interleaved, Args};
use coreaudio::audio_unit::{Element, SampleFormat, Scope, StreamFormat};
use objc2::rc::autoreleasepool;
use objc2::AnyThread;
use objc2_core_audio::{
    AudioHardwareCreateAggregateDevice, AudioHardwareDestroyAggregateDevice, AudioObjectID,
    CATapDescription,
};
use objc2_core_foundation::CFDictionary;
use objc2_foundation::{ns_string, NSArray, NSDictionary, NSNumber, NSObject, NSString, NSUUID};

use super::{CaptureOutcome, CaptureSink};

type CreateProcessTap =
    unsafe extern "C-unwind" fn(Option<&CATapDescription>, *mut AudioObjectID) -> i32;
type DestroyProcessTap = unsafe extern "C-unwind" fn(AudioObjectID) -> i32;

pub(super) fn supported() -> bool {
    objc2::available!(macos = 14.2)
}

/// `NSDictionary` 与 `CFDictionary` 为 toll-free bridged，指向同一对象。
fn bridged_dictionary<Key, Value>(dictionary: &NSDictionary<Key, Value>) -> &CFDictionary {
    unsafe { &*(dictionary as *const NSDictionary<Key, Value> as *const CFDictionary) }
}

/// 一个私有的全局 tap 及其聚合设备。
struct ProcessTap {
    tap: AudioObjectID,
    device: AudioObjectID,
    destroy_tap: DestroyProcessTap,
    _framework: libloading::Library,
}

impl ProcessTap {
    fn open() -> Result<Self, String> {
        unsafe {
            let framework = libloading::Library::new(
                "/System/Library/Frameworks/CoreAudio.framework/CoreAudio",
            )
            .map_err(|error| format!("无法加载 CoreAudio：{error}"))?;
            let create = *framework
                .get::<CreateProcessTap>(b"AudioHardwareCreateProcessTap\0")
                .map_err(|_| "当前系统不支持系统音频采集".to_string())?;
            let destroy = *framework
                .get::<DestroyProcessTap>(b"AudioHardwareDestroyProcessTap\0")
                .map_err(|_| "当前系统不支持系统音频采集".to_string())?;

            let description = CATapDescription::initMonoGlobalTapButExcludeProcesses(
                CATapDescription::alloc(),
                &NSArray::new(),
            );
            description.setPrivate(true);
            description.setName(ns_string!("Nons Recognition"));

            let mut tap: AudioObjectID = 0;
            let status = create(Some(&description), &mut tap);
            if status != 0 {
                return Err(format!("创建系统音频监听失败：OSStatus {status}"));
            }

            let tap_uid = description.UUID().UUIDString();
            let tap_entry = NSDictionary::from_slices(&[ns_string!("uid")], &[&*tap_uid]);
            let taps = NSArray::from_slice(&[&*tap_entry]);
            let enabled = NSNumber::new_bool(true);
            let device_uid = NSUUID::UUID().UUIDString();
            let properties = NSDictionary::<NSString, NSObject>::from_slices(
                &[
                    ns_string!("name"),
                    ns_string!("uid"),
                    ns_string!("private"),
                    ns_string!("tapautostart"),
                    ns_string!("taps"),
                ],
                &[
                    ns_string!("Nons Recognition"),
                    &device_uid,
                    &enabled,
                    &enabled,
                    &taps,
                ],
            );
            let mut device: AudioObjectID = 0;
            let status = AudioHardwareCreateAggregateDevice(
                bridged_dictionary(&properties),
                NonNull::from(&mut device),
            );
            if status != 0 {
                destroy(tap);
                return Err(format!("创建系统音频聚合设备失败：OSStatus {status}"));
            }

            Ok(Self {
                tap,
                device,
                destroy_tap: destroy,
                _framework: framework,
            })
        }
    }
}

impl Drop for ProcessTap {
    fn drop(&mut self) {
        unsafe {
            if self.device != 0 {
                AudioHardwareDestroyAggregateDevice(self.device);
            }
            (self.destroy_tap)(self.tap);
        }
    }
}

pub(super) fn capture(
    duration: Duration,
    stop: &AtomicBool,
    on_level: &mut dyn FnMut(f32),
    on_chunk: &mut dyn FnMut(&[i16]) -> bool,
) -> Result<CaptureOutcome, String> {
    if !supported() {
        return Err("系统音频采集需要 macOS 14.2 或更高版本".into());
    }

    let tap = autoreleasepool(|_| ProcessTap::open())?;
    let mut unit = autoreleasepool(|_| {
        audio_unit_from_device_id_uninitialized(tap.device, true)
            .map_err(|error| format!("打开系统音频采集失败：{error}"))
    })?;

    let source_rate = unit
        .stream_format(Scope::Input, Element::Input)
        .map_err(|error| format!("读取系统音频格式失败：{error}"))?
        .sample_rate;
    if !source_rate.is_finite() || source_rate < 8_000.0 {
        return Err("系统音频采样率不受支持".into());
    }
    let sample_rate = source_rate.round() as u32;

    let format = StreamFormat {
        sample_rate: f64::from(sample_rate),
        sample_format: SampleFormat::F32,
        flags: LinearPcmFlags::IS_FLOAT | LinearPcmFlags::IS_PACKED,
        channels: 1,
    };
    unit.set_stream_format(format, Scope::Output, Element::Input)
        .map_err(|error| format!("设置系统音频采集格式失败：{error}"))?;

    let (sender, receiver) = sync_channel::<Vec<f32>>(128);
    unit.set_input_callback(move |args: Args<Interleaved<f32>>| {
        let _ = sender.try_send(args.data.buffer.to_vec());
        Ok(())
    })
    .map_err(|error| format!("注册系统音频采集回调失败：{error}"))?;

    let mut sink = CaptureSink::new(sample_rate, duration);
    unit.initialize()
        .map_err(|error| format!("初始化系统音频采集失败：{error}"))?;
    unit.start()
        .map_err(|error| format!("启动系统音频采集失败：{error}"))?;

    let deadline = Instant::now() + duration + Duration::from_secs(2);
    let result = loop {
        if sink.ready() {
            break Ok(());
        }
        if stop.load(Ordering::Acquire) {
            break Ok(());
        }
        match receiver.recv_timeout(Duration::from_millis(100)) {
            Ok(chunk) => {
                if let Some(level) = sink.push(&chunk) {
                    on_level(level);
                }
                if on_chunk(sink.samples_16k()) {
                    break Ok(());
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                if Instant::now() >= deadline {
                    break Err("系统音频设备未提供足够的采集数据".to_string());
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                break Err("系统音频采集已断开".to_string());
            }
        }
    };

    let _ = unit.stop();
    drop(unit);
    result?;
    Ok(sink.finish())
}
