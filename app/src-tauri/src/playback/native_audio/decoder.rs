use super::buffer::{Buffer, CHUNK_FRAMES};
use super::http_stream::{
    BufferedHttpAudioSource, HttpStreamContext, StreamError, StreamErrorSlot,
};
use super::Resource;
use crate::model::{AppResult, ResolvedTrack};
use ffmpeg_audio::{AudioReader, ResampleOptions, Resampler, SeekMode};
use std::{
    fs::File,
    sync::{atomic::Ordering, mpsc, Arc, Mutex},
    thread::{self, JoinHandle},
    time::Duration,
};

use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SourceAudioFormat {
    pub rate: u32,
    pub channels: usize,
}

/// A decoder thread that has already opened its underlying file/HTTP `AudioReader`
/// and probed `source_format`, parked waiting for the negotiated output `(rate, channels)`.
pub(crate) struct PendingDecoder {
    pub source_format: SourceAudioFormat,
    resolved: ResolvedTrack,
    cancel: CancellationToken,
    target_tx: Option<mpsc::SyncSender<(Arc<Buffer>, u64)>>,
    thread: Option<JoinHandle<()>>,
}

impl PendingDecoder {
    /// Opens the media header once on a dedicated decoder thread and reports its native
    /// sample rate and channel count before any output stream is opened.
    pub(crate) fn open(
        resolved: ResolvedTrack,
        resource: Resource,
        generation: u64,
        http_context: HttpStreamContext,
        cancel: CancellationToken,
    ) -> AppResult<Self> {
        let thread_cancel = cancel.clone();
        let (header_tx, header_rx) = mpsc::sync_channel::<AppResult<SourceAudioFormat>>(1);
        let (target_tx, target_rx) = mpsc::sync_channel::<(Arc<Buffer>, u64)>(1);
        let thread_resolved = resolved.clone();
        let thread = thread::Builder::new()
            .name("nons-ffmpeg".into())
            .spawn(move || {
                let mut stats = DecodeStats::default();
                let stream_error = StreamErrorSlot::default();
                let reader = match open_reader(
                    &thread_resolved,
                    &resource,
                    generation,
                    &http_context,
                    &stream_error,
                    &thread_cancel,
                ) {
                    Ok(reader) => reader,
                    Err(error) => {
                        let msg = stream_error.take().map_or(error, |s| s.message);
                        let _ = header_tx.send(Err(msg));
                        return;
                    }
                };
                let info = reader.source_info();
                let source_rate = u32::try_from(info.sample_rate).unwrap_or(48_000).max(8_000);
                let source_channels = usize::try_from(info.channels).unwrap_or(2).clamp(1, 32);
                if header_tx
                    .send(Ok(SourceAudioFormat {
                        rate: source_rate,
                        channels: source_channels,
                    }))
                    .is_err()
                {
                    return;
                }
                let Ok((shared, start_ms)) = target_rx.recv() else {
                    return;
                };
                let cue = thread_resolved.track.cue();
                let end_ms = cue.map(|c| c.end_ms);
                let res = decode_with_reader(reader, &shared, start_ms, end_ms, &mut stats);
                finish_decode_result(
                    res,
                    &thread_resolved,
                    &resource,
                    &stream_error,
                    &shared,
                    start_ms,
                    &stats,
                );
            })
            .map_err(|error| format!("启动音频解码失败：{error}"))?;

        match header_rx.recv() {
            Ok(Ok(source_format)) => Ok(Self {
                source_format,
                resolved,
                cancel,
                target_tx: Some(target_tx),
                thread: Some(thread),
            }),
            Ok(Err(error)) => {
                cancel.cancel();
                let _ = thread.join();
                Err(error)
            }
            Err(_) => {
                cancel.cancel();
                let _ = thread.join();
                Err("读取音频格式信息中断".into())
            }
        }
    }

    /// Binds the already-open reader to the negotiated output format and starts decoding.
    pub(super) fn activate(
        mut self,
        rate: u32,
        channels: usize,
        position_ms: u64,
    ) -> AppResult<Decoder> {
        let cue = self.resolved.track.cue();
        let start_ms = cue.map_or(0, |c| c.start_ms).saturating_add(position_ms);
        let duration_ms = crate::audio::track_duration(
            Some(&self.resolved.track),
            self.resolved.track.duration_ms,
        );
        let buffer =
            Buffer::new_with_cancel(rate, channels, duration_ms, start_ms, self.cancel.clone());
        let tx = self.target_tx.take().ok_or("音频解码器状态无效")?;
        if tx.send((buffer.clone(), start_ms)).is_err() {
            return Err("音频解码线程已退出".into());
        }
        let thread = self.thread.take();
        Ok(Decoder { buffer, thread })
    }
}

impl Drop for PendingDecoder {
    fn drop(&mut self) {
        // Only cancel and join when abandoned before `activate()` transfers ownership to `Decoder`.
        if let Some(thread) = self.thread.take() {
            self.cancel.cancel();
            self.target_tx.take();
            let _ = thread.join();
        }
    }
}

/// Background thread that tears down stopped `Decoder` instances (`thread.join()`)
/// so `stop()` / `load()` / `retire()` never stall the playback Actor.
pub(super) struct DecoderReaper {
    sender: Mutex<Option<mpsc::Sender<Decoder>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl DecoderReaper {
    pub fn start() -> Self {
        let (sender, receiver) = mpsc::channel::<Decoder>();
        let thread = thread::Builder::new()
            .name("nons-decoder-reaper".into())
            .spawn(move || {
                while let Ok(decoder) = receiver.recv() {
                    drop(decoder);
                }
            })
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("playback.reaper.spawn", error);
            })
            .ok();
        Self {
            sender: Mutex::new(Some(sender)),
            thread: Mutex::new(thread),
        }
    }

    /// Immediately signals the decoder to stop and hands its join off to the reaper thread.
    pub fn reap(&self, decoder: Decoder) {
        decoder.buffer.stop();
        if let Ok(guard) = self.sender.lock() {
            if let Some(sender) = guard.as_ref() {
                if let Err(returned) = sender.send(decoder) {
                    drop(returned.0);
                }
                return;
            }
        }
        drop(decoder);
    }

    pub fn shutdown(&self) {
        if let Ok(mut guard) = self.sender.lock() {
            guard.take();
        }
        if let Ok(mut guard) = self.thread.lock() {
            if let Some(thread) = guard.take() {
                let _ = thread.join();
            }
        }
    }
}

impl Drop for DecoderReaper {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub(super) struct Decoder {
    pub buffer: Arc<Buffer>,
    thread: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct DecodeStats {
    decoded_samples: u64,
    source_rate: u64,
    declared_end_ms: Option<u64>,
}

enum PushOutcome {
    Written(u64),
    Interrupted,
}

impl Decoder {
    #[cfg(test)]
    pub fn spawn(
        resolved: ResolvedTrack,
        rate: u32,
        channels: usize,
        position_ms: u64,
    ) -> AppResult<Self> {
        Self::spawn_with_resource(
            resolved,
            rate,
            channels,
            position_ms,
            None,
            0,
            HttpStreamContext::fallback(true),
        )
    }

    pub(super) fn spawn_with_resource(
        resolved: ResolvedTrack,
        rate: u32,
        channels: usize,
        position_ms: u64,
        resource: Resource,
        generation: u64,
        http_context: HttpStreamContext,
    ) -> AppResult<Self> {
        let cue = resolved.track.cue();
        let start_ms = cue
            .map_or(0, |cue| cue.start_ms)
            .saturating_add(position_ms);
        let end_ms = cue.map(|cue| cue.end_ms);
        let duration_ms =
            crate::audio::track_duration(Some(&resolved.track), resolved.track.duration_ms);
        let buffer = Buffer::new(rate, channels, duration_ms, start_ms);
        let shared = buffer.clone();
        let thread = thread::Builder::new()
            .name("nons-ffmpeg".into())
            .spawn(move || {
                let mut stats = DecodeStats::default();
                let stream_error = StreamErrorSlot::default();
                let res = decode(
                    &resolved,
                    &resource,
                    generation,
                    &http_context,
                    &stream_error,
                    &shared,
                    start_ms,
                    end_ms,
                    &mut stats,
                );
                finish_decode_result(
                    res,
                    &resolved,
                    &resource,
                    &stream_error,
                    &shared,
                    start_ms,
                    &stats,
                );
            })
            .map_err(|error| format!("启动音频解码失败：{error}"))?;
        Ok(Self {
            buffer,
            thread: Some(thread),
        })
    }

    /// Requests an in-place seek without stopping or recreating the decoder thread.
    pub(super) fn seek(&self, target_source_ms: u64) -> u64 {
        self.buffer.request_seek(target_source_ms)
    }
}

fn finish_decode_result(
    res: AppResult<()>,
    resolved: &ResolvedTrack,
    resource: &Resource,
    stream_error: &StreamErrorSlot,
    shared: &Arc<Buffer>,
    start_ms: u64,
    stats: &DecodeStats,
) {
    if let Err(error) = res {
        if !shared.stop.load(Ordering::Acquire) {
            let upstream = stream_error.take();
            let (error, retryable) = if let Some(upstream) = upstream {
                let online = resolved.decoded_audio.is_none()
                    && matches!(
                        resolved.track.source,
                        crate::model::TrackSource::Online { .. }
                    );
                (upstream.message, online && upstream.retryable)
            } else {
                let retryable = resolved.decoded_audio.is_none()
                    && matches!(
                        resolved.track.source,
                        crate::model::TrackSource::Online { .. }
                    )
                    && is_retryable_playback_error(&error);
                (error, retryable)
            };
            let source = crate::infrastructure::diagnostics::field(resolved.track.source_id());
            let track_id = match &resolved.track.source {
                crate::model::TrackSource::Online { track } => {
                    crate::infrastructure::diagnostics::field(track.reference.id.as_str())
                }
                crate::model::TrackSource::Local { .. } => "local".into(),
            };
            let decoded_ms = stats
                .decoded_samples
                .saturating_mul(1000)
                .checked_div(stats.source_rate)
                .unwrap_or(0);
            let resource_age_ms = resource.as_ref().map_or(0, |resource| resource.age_ms());
            crate::infrastructure::diagnostics::warn(
                "playback.decoder",
                format_args!(
                    "source={source} track_id={track_id} position_ms={start_ms} decoded_samples={} decoded_ms={decoded_ms} source_rate={} declared_end_ms={} resource_age_ms={resource_age_ms} retryable={retryable} {error}",
                    stats.decoded_samples,
                    stats.source_rate,
                    stats
                        .declared_end_ms
                        .map_or_else(|| "-".to_owned(), |value| value.to_string()),
                ),
            );
            shared.fail(error, retryable);
        }
    }
    shared.done.store(true, Ordering::Release);
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.buffer.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn open_reader(
    resolved: &ResolvedTrack,
    resource: &Resource,
    generation: u64,
    http_context: &HttpStreamContext,
    stream_error: &StreamErrorSlot,
    cancel: &CancellationToken,
) -> AppResult<AudioReader> {
    if let Some(file) = &resolved.decoded_audio {
        AudioReader::new(
            File::open(file.path()).map_err(|error| format!("打开本地音频失败：{error}"))?,
        )
    } else if let crate::model::TrackSource::Local { path, .. } = &resolved.track.source {
        AudioReader::new(
            crate::local::source::open(std::path::PathBuf::from(path))
                .map_err(|error| format!("打开本地音频失败：{error}"))?,
        )
    } else if resolved.uri.starts_with("file:") {
        let path = url::Url::parse(&resolved.uri)
            .ok()
            .and_then(|uri| uri.to_file_path().ok())
            .ok_or("打开缓存音频失败：路径无效")?;
        AudioReader::new(File::open(path).map_err(|error| format!("打开缓存音频失败：{error}"))?)
    } else {
        AudioReader::new(open_http(
            resolved,
            resource,
            generation,
            http_context,
            stream_error,
            cancel,
        )?)
    }
    .map_err(|error| format!("解析音频失败：{error}"))
}

#[allow(clippy::too_many_arguments)]
fn decode(
    resolved: &ResolvedTrack,
    resource: &Resource,
    generation: u64,
    http_context: &HttpStreamContext,
    stream_error: &StreamErrorSlot,
    shared: &Arc<Buffer>,
    initial_start_ms: u64,
    end_ms: Option<u64>,
    stats: &mut DecodeStats,
) -> AppResult<()> {
    let reader = open_reader(
        resolved,
        resource,
        generation,
        http_context,
        stream_error,
        &shared.cancel,
    )?;
    decode_with_reader(reader, shared, initial_start_ms, end_ms, stats)
}

fn decode_with_reader(
    mut reader: AudioReader,
    shared: &Arc<Buffer>,
    initial_start_ms: u64,
    end_ms: Option<u64>,
    stats: &mut DecodeStats,
) -> AppResult<()> {
    if end_ms.is_none() {
        if let Some(duration) = reader.duration() {
            shared.duration_ms.store(
                duration.as_millis().min(u64::MAX as u128) as u64,
                Ordering::Release,
            );
        }
    }

    let mut current_epoch = shared.seek_epoch.load(Ordering::Acquire);
    let mut current_start_ms = if current_epoch > 0 {
        shared.seek_target_ms.load(Ordering::Acquire)
    } else {
        initial_start_ms
    };
    if current_start_ms > 0 {
        reader
            .seek(Duration::from_millis(current_start_ms), SeekMode::Accurate)
            .map_err(|error| format!("音频定位失败：{error}"))?;
    }

    let mut resampler = reader
        .build_resampler(
            ResampleOptions::new()
                .sample_rate(shared.rate as i32)
                .channels(shared.channels as i32)
                .format::<f32>(),
        )
        .map_err(|error| format!("构建音频重采样失败：{error}"))?;

    let declared_end_ms = reader
        .duration()
        .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64);
    let source_rate = u64::try_from(reader.source_info().sample_rate).unwrap_or(0);
    stats.declared_end_ms = declared_end_ms;
    stats.source_rate = source_rate;
    shared.applied_epoch.store(current_epoch, Ordering::Release);

    let compute_limit = |start_ms: u64| -> u64 {
        end_ms
            .map(|end| {
                end.saturating_sub(start_ms)
                    .saturating_mul(u64::from(shared.rate))
                    / 1000
                    * shared.channels as u64
            })
            .unwrap_or(u64::MAX)
    };
    let mut limit = compute_limit(current_start_ms);
    let mut written = 0u64;

    loop {
        if shared.stop.load(Ordering::Acquire) {
            break;
        }

        // Handle any pending in-place seek without tearing down the reader or stream.
        let requested_epoch = shared.seek_epoch.load(Ordering::Acquire);
        if requested_epoch != current_epoch {
            let target_ms = shared.seek_target_ms.load(Ordering::Acquire);
            shared.drain_stale(requested_epoch);
            reader
                .seek(Duration::from_millis(target_ms), SeekMode::Accurate)
                .map_err(|error| format!("音频定位失败：{error}"))?;
            resampler
                .flush()
                .map_err(|error| format!("重置音频重采样失败：{error}"))?;
            current_epoch = requested_epoch;
            current_start_ms = target_ms;
            stats.decoded_samples = 0;
            written = 0;
            limit = compute_limit(current_start_ms);
            shared.applied_epoch.store(current_epoch, Ordering::Release);
            shared.done.store(false, Ordering::Release);
            continue;
        }

        if written >= limit {
            shared.applied_epoch.store(current_epoch, Ordering::Release);
            shared.done.store(true, Ordering::Release);
            if !shared.wait_for_seek_or_stop(current_epoch) {
                break;
            }
            continue;
        }

        match reader.receive_frame() {
            Ok(Some(frame)) => {
                stats.decoded_samples += frame.samples() as u64;
                resampler
                    .process::<f32>(Some(&frame))
                    .map_err(|error| format!("音频重采样失败：{error}"))?;
                match push(
                    shared,
                    resampler.output_as::<f32>(),
                    limit - written,
                    current_epoch,
                    current_start_ms,
                ) {
                    PushOutcome::Written(n) => written += n,
                    PushOutcome::Interrupted => continue,
                }
            }
            Ok(None) => {
                drain(
                    &mut resampler,
                    shared,
                    &mut written,
                    limit,
                    current_epoch,
                    current_start_ms,
                )?;
                if shared.seek_epoch.load(Ordering::Acquire) != current_epoch {
                    continue;
                }
                shared.applied_epoch.store(current_epoch, Ordering::Release);
                shared.done.store(true, Ordering::Release);
                if !shared.wait_for_seek_or_stop(current_epoch) {
                    break;
                }
            }
            // Some formats leave non-audio tags at the end of the stream, which the
            // parser forwards as a junk frame. Once every declared sample is decoded,
            // a decode error can only come from those trailing bytes.
            Err(_)
                if reached_declared_end(
                    declared_end_ms,
                    current_start_ms,
                    source_rate,
                    stats.decoded_samples,
                ) =>
            {
                drain(
                    &mut resampler,
                    shared,
                    &mut written,
                    limit,
                    current_epoch,
                    current_start_ms,
                )?;
                if shared.seek_epoch.load(Ordering::Acquire) != current_epoch {
                    continue;
                }
                shared.applied_epoch.store(current_epoch, Ordering::Release);
                shared.done.store(true, Ordering::Release);
                if !shared.wait_for_seek_or_stop(current_epoch) {
                    break;
                }
            }
            Err(error) => return Err(format!("音频解码失败：{error}")),
        }
    }
    Ok(())
}

fn open_http(
    resolved: &ResolvedTrack,
    resource: &Resource,
    generation: u64,
    http_context: &HttpStreamContext,
    stream_error: &StreamErrorSlot,
    cancel: &CancellationToken,
) -> AppResult<BufferedHttpAudioSource> {
    let headers: &[(String, String)] = resource.as_ref().map_or(&[], |ticket| ticket.headers());
    let urls = resource
        .as_ref()
        .map_or_else(|| vec![resolved.uri.as_str()], |ticket| ticket.urls());
    let mut last_error: Option<StreamError> = None;
    for url in urls {
        let guard = resource.clone();
        let allow = move || {
            let Some(ticket) = guard.as_ref() else {
                return true;
            };
            match ticket.check(generation) {
                Ok(()) => true,
                Err(error) => {
                    let diag = ticket.diagnose(generation);
                    log::warn!(
                        target: "nons::audio",
                        "operation=playback.http.resource_check_failed code={:?} error={error} {diag}",
                        error.code,
                    );
                    false
                }
            }
        };
        match BufferedHttpAudioSource::open(
            url,
            headers,
            cancel.clone(),
            allow,
            http_context.clone(),
            stream_error.clone(),
        ) {
            Ok(source) => return Ok(source),
            Err(error) => {
                last_error = Some(error);
            }
        }
    }
    let error = last_error.unwrap_or_else(|| StreamError {
        message: "没有可用的音频地址".into(),
        retryable: false,
    });
    stream_error.set(
        format!("打开在线音频失败：{}", error.message),
        error.retryable,
    );
    Err(format!("打开在线音频失败：{}", error.message))
}

pub(super) fn is_retryable_playback_error(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    error.contains("http error status: 403")
        || error.contains("http error status: 410")
        || error.contains("invalid data found when processing input")
        || error.contains("ffmpeg error -5")
        || error.contains("i/o error")
        || error.contains("http reconnect timeout")
        || error.contains("stream read timeout")
        || error.contains("max network retries reached")
        || error.contains("server does not support range requests")
        || error.contains("transport error: http request failed")
        || error.contains("transport error: http request timeout")
        || error.contains("transport error: http connection failed")
}

fn drain(
    resampler: &mut Resampler,
    shared: &Buffer,
    written: &mut u64,
    limit: u64,
    epoch: u64,
    base_ms: u64,
) -> AppResult<()> {
    loop {
        if shared.stop.load(Ordering::Acquire) || shared.seek_epoch.load(Ordering::Acquire) != epoch
        {
            break;
        }
        resampler
            .process::<f32>(None)
            .map_err(|error| format!("排空音频重采样失败：{error}"))?;
        let samples = resampler.output_as::<f32>();
        if samples.is_empty() || *written >= limit {
            break;
        }
        match push(shared, samples, limit - *written, epoch, base_ms) {
            PushOutcome::Written(n) => *written += n,
            PushOutcome::Interrupted => break,
        }
    }
    Ok(())
}

pub(super) fn reached_declared_end(
    declared_end_ms: Option<u64>,
    start_ms: u64,
    source_rate: u64,
    decoded: u64,
) -> bool {
    if source_rate == 0 {
        return false;
    }
    declared_end_ms.is_some_and(|end| {
        decoded >= end.saturating_sub(start_ms).saturating_mul(source_rate) / 1000
    })
}

fn push(shared: &Buffer, samples: &[f32], limit: u64, epoch: u64, base_ms: u64) -> PushOutcome {
    let count = samples.len().min(limit.min(usize::MAX as u64) as usize);
    let count = count / shared.channels * shared.channels;
    let mut written = 0u64;
    for slice in samples[..count].chunks(CHUNK_FRAMES * shared.channels) {
        let mut chunk = loop {
            if shared.stop.load(Ordering::Acquire)
                || shared.seek_epoch.load(Ordering::Acquire) != epoch
            {
                return PushOutcome::Interrupted;
            }
            if let Some(chunk) = shared.take_chunk() {
                break chunk;
            }
            thread::sleep(Duration::from_millis(2));
        };
        chunk.epoch = epoch;
        chunk.base_ms = base_ms;
        chunk.samples.extend_from_slice(slice);
        let chunk_len = chunk.samples.len() as u64;
        loop {
            match shared.samples.push(chunk) {
                Ok(()) => {
                    shared.add_buffered(chunk_len);
                    break;
                }
                Err(returned) => chunk = returned,
            }
            if shared.stop.load(Ordering::Acquire)
                || shared.seek_epoch.load(Ordering::Acquire) != epoch
            {
                shared.recycle(chunk);
                return PushOutcome::Interrupted;
            }
            thread::sleep(Duration::from_millis(2));
        }
        written += slice.len() as u64;
    }
    PushOutcome::Written(written)
}

#[cfg(test)]
mod tests {
    use super::is_retryable_playback_error;

    #[test]
    fn retryable_playback_errors_cover_stale_and_invalid_streams() {
        assert!(is_retryable_playback_error(
            "打开在线音频失败：HTTP error: HTTP error status: 403"
        ));
        assert!(is_retryable_playback_error(
            "打开在线音频失败：HTTP error: HTTP error status: 410"
        ));
        assert!(is_retryable_playback_error(
            "音频解码失败：FFmpeg error -1094995529: Invalid data found when processing input"
        ));
        assert!(is_retryable_playback_error(
            "音频解码失败：FFmpeg error -5: I/O error"
        ));
        assert!(is_retryable_playback_error("HTTP reconnect timeout"));
        assert!(!is_retryable_playback_error(
            "打开在线音频失败：HTTP error: HTTP error status: 404"
        ));
    }
}
