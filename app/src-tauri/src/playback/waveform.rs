//! Full-track peak waveform extraction and bounded SQLite caching.
//! Only local files (library, downloaded mappings, decoded NCM, and SongCache hits) are decoded;
//! uncached online tracks return `Unavailable` without triggering extra network transfers.
use crate::{
    infrastructure::storage::Store,
    model::{AppResult, Track, TrackSource},
    playback::song_cache::SongCache,
};
use ffmpeg_audio::{AudioReader, ResampleOptions, SeekMode};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, UNIX_EPOCH},
};
use tokio_util::sync::CancellationToken;

pub(crate) const BUCKET_COUNT: usize = 160;
pub(crate) const MAX_CACHE_ENTRIES: i64 = 4096;
const ANALYSIS_SAMPLE_RATE: u32 = 4000;
const SILENCE_THRESHOLD: f32 = 1e-4;
const MAX_UNKNOWN_CHUNKS: usize = 8192;
const CACHE_VERSION: &str = "v2";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename = "WaveformStatus", rename_all = "camelCase")]
pub(crate) enum WaveformStatus {
    Ready,
    Unavailable,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename = "WaveformResult", rename_all = "camelCase")]
pub(crate) struct WaveformResult {
    pub key: String,
    pub status: WaveformStatus,
    pub peaks: Vec<u8>,
}

impl WaveformResult {
    fn unavailable(key: String) -> Self {
        Self {
            key,
            status: WaveformStatus::Unavailable,
            peaks: Vec::new(),
        }
    }

    fn ready(key: String, peaks: Vec<u8>) -> Self {
        Self {
            key,
            status: WaveformStatus::Ready,
            peaks,
        }
    }
}

struct ActiveJob {
    id: u64,
    cancel: CancellationToken,
}

pub(crate) struct WaveformService {
    store: Arc<Store>,
    song_cache: Arc<SongCache>,
    active: Mutex<Option<ActiveJob>>,
    next_id: AtomicU64,
    cache_generation: AtomicU64,
}

struct ResolvedSource {
    cache_key: String,
    /// Keeps any decoded temporary file (e.g. NCM) alive for the duration of peak extraction.
    _decoded: Option<Arc<tempfile::NamedTempFile>>,
    path: PathBuf,
    is_local_source: bool,
    start_ms: u64,
    end_ms: Option<u64>,
}

impl WaveformService {
    pub(crate) fn new(store: Arc<Store>, song_cache: Arc<SongCache>) -> Self {
        Self {
            store,
            song_cache,
            active: Mutex::new(None),
            next_id: AtomicU64::new(1),
            cache_generation: AtomicU64::new(0),
        }
    }

    pub(crate) fn clear_cache(&self) -> AppResult<()> {
        self.cache_generation.fetch_add(1, Ordering::AcqRel);
        self.store.clear_waveform_cache()
    }

    pub(crate) fn usage(&self) -> AppResult<crate::infrastructure::other_cache::Usage> {
        let (used_bytes, entries) = self.store.waveform_cache_usage()?;
        Ok(crate::infrastructure::other_cache::Usage {
            used_bytes,
            entries,
        })
    }

    fn begin_job(&self) -> (u64, CancellationToken) {
        let id = self.next_id.fetch_add(1, Ordering::AcqRel);
        let cancel = CancellationToken::new();
        if let Ok(mut guard) = self.active.lock() {
            if let Some(previous) = guard.take() {
                previous.cancel.cancel();
            }
            *guard = Some(ActiveJob {
                id,
                cancel: cancel.clone(),
            });
        } else {
            crate::infrastructure::diagnostics::warn(
                "playback.waveform.active_lock",
                "active job mutex poisoned",
            );
        }
        (id, cancel)
    }

    fn finish_job(&self, id: u64) {
        if let Ok(mut guard) = self.active.lock() {
            if guard.as_ref().is_some_and(|job| job.id == id) {
                guard.take();
            }
        }
    }

    pub(crate) async fn peaks(
        self: &Arc<Self>,
        track_key: String,
        quality: Option<String>,
    ) -> AppResult<WaveformResult> {
        let (job_id, cancel) = self.begin_job();
        let result = self.peaks_inner(track_key, quality, cancel).await;
        self.finish_job(job_id);
        result
    }

    /// Computes or reads cached waveform peaks using the caller's cancellation token
    /// without cancelling the main player bar's active waveform extraction job.
    pub(crate) async fn peaks_scoped(
        &self,
        track_key: String,
        quality: Option<String>,
        cancel: CancellationToken,
    ) -> AppResult<WaveformResult> {
        self.peaks_inner(track_key, quality, cancel).await
    }

    async fn peaks_inner(
        &self,
        track_key: String,
        quality: Option<String>,
        cancel: CancellationToken,
    ) -> AppResult<WaveformResult> {
        let cache_generation = self.cache_generation.load(Ordering::Acquire);
        let store = self.store.clone();
        let lookup_key = track_key.clone();
        let (track, saved_quality, downloaded) = tokio::task::spawn_blocking(move || {
            let map = store.tracks_by_keys(&[lookup_key.clone()])?;
            let track = map.get(&lookup_key).cloned();
            let saved_quality = store
                .setting("quality")
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "playback.waveform.quality_setting",
                        error,
                    );
                })
                .ok()
                .flatten()
                .unwrap_or_else(|| "exhigh".into());
            let downloaded = track
                .as_ref()
                .filter(|t| !matches!(t.source, TrackSource::Local { .. }))
                .and_then(|t| {
                    store
                        .download_local(&t.key)
                        .inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "playback.waveform.download_lookup",
                                error,
                            );
                        })
                        .ok()
                        .flatten()
                });
            Ok::<_, String>((track, saved_quality, downloaded))
        })
        .await
        .map_err(|error| error.to_string())??;

        let Some(track) = track else {
            return Ok(WaveformResult::unavailable(track_key));
        };
        if cancel.is_cancelled() {
            return Ok(WaveformResult::unavailable(track_key));
        }

        let Some(source) = self
            .resolve_local_source(&track, quality.as_deref(), &saved_quality, downloaded)
            .await?
        else {
            return Ok(WaveformResult::unavailable(track_key));
        };

        if cancel.is_cancelled() {
            return Ok(WaveformResult::unavailable(track_key));
        }

        let store = self.store.clone();
        let cache_key = source.cache_key.clone();
        if let Some(cached) =
            tokio::task::spawn_blocking(move || store.waveform_cache_lookup(&cache_key))
                .await
                .map_err(|error| error.to_string())??
        {
            if cached.len() == BUCKET_COUNT {
                return Ok(WaveformResult::ready(track_key, cached));
            }
            crate::infrastructure::diagnostics::warn(
                "playback.waveform.cache_invalid_len",
                format!("key={} len={}", source.cache_key, cached.len()),
            );
        }

        let decode_cancel = cancel.clone();
        let log_key = track_key.clone();
        let peaks = tokio::task::spawn_blocking(move || {
            let file = if source.is_local_source && source._decoded.is_none() {
                crate::local::source::open(&source.path)
            } else {
                File::open(&source.path)
            }
            .map_err(|error| format!("打开音频文件失败：{error}"))?;
            extract_peaks_from_file(file, source.start_ms, source.end_ms, &decode_cancel)
        })
        .await
        .map_err(|error| error.to_string())?;

        match peaks {
            Ok(Some(peaks)) => {
                if !cancel.is_cancelled()
                    && self.cache_generation.load(Ordering::Acquire) == cache_generation
                {
                    let store = self.store.clone();
                    let cache_key = source.cache_key.clone();
                    let to_store = peaks.clone();
                    if let Err(error) = tokio::task::spawn_blocking(move || {
                        store.waveform_cache_upsert(&cache_key, &to_store, MAX_CACHE_ENTRIES)
                    })
                    .await
                    .map_err(|error| error.to_string())
                    .and_then(|res| res)
                    {
                        log::warn!(
                            target: "nons::playback",
                            "operation=waveform_cache_write stage=failed key={} reason={}",
                            crate::infrastructure::diagnostics::field(&log_key),
                            crate::infrastructure::diagnostics::field(&error)
                        );
                    }
                }
                Ok(WaveformResult::ready(track_key, peaks))
            }
            Ok(None) => Ok(WaveformResult::unavailable(track_key)),
            Err(error) => {
                log::warn!(
                    target: "nons::playback",
                    "operation=waveform_extract stage=failed key={} reason={}",
                    crate::infrastructure::diagnostics::field(&log_key),
                    crate::infrastructure::diagnostics::field(&error)
                );
                Ok(WaveformResult::unavailable(track_key))
            }
        }
    }

    async fn resolve_local_source(
        &self,
        track: &Track,
        actual_quality: Option<&str>,
        saved_quality: &str,
        downloaded: Option<crate::infrastructure::storage::DownloadedLocal>,
    ) -> AppResult<Option<ResolvedSource>> {
        let cue = track.cue();
        let start_ms = cue.map_or(0, |c| c.start_ms);
        let end_ms = cue.map(|c| c.end_ms);

        match &track.source {
            TrackSource::Local { path, .. } => {
                let original_path = path.clone();
                let resolved = crate::playback_resource::resolve(track.clone()).await?;
                let file_stat = file_fingerprint(&original_path, true).await;
                let playable = resolved
                    .decoded_audio
                    .as_ref()
                    .map(|f| f.path().to_path_buf())
                    .unwrap_or_else(|| PathBuf::from(&original_path));
                let cache_key =
                    build_cache_key(&track.key, &original_path, file_stat, start_ms, end_ms);
                Ok(Some(ResolvedSource {
                    cache_key,
                    _decoded: resolved.decoded_audio,
                    path: playable,
                    is_local_source: true,
                    start_ms,
                    end_ms,
                }))
            }
            TrackSource::Online { .. } => {
                if let Some(local) = downloaded {
                    let local_path = PathBuf::from(&local.path);
                    if local_path.is_file() {
                        let local_track = Track {
                            source: TrackSource::Local {
                                path: local.path.clone(),
                                netease_id: None,
                                cue: None,
                            },
                            ..track.clone()
                        };
                        match crate::playback_resource::resolve(local_track).await {
                            Ok(resolved) => {
                                let file_stat = file_fingerprint(&local.path, true).await;
                                let playable = resolved
                                    .decoded_audio
                                    .as_ref()
                                    .map(|f| f.path().to_path_buf())
                                    .unwrap_or(local_path);
                                let cache_key = build_cache_key(
                                    &track.key,
                                    &local.path,
                                    file_stat,
                                    start_ms,
                                    end_ms,
                                );
                                return Ok(Some(ResolvedSource {
                                    cache_key,
                                    _decoded: resolved.decoded_audio,
                                    path: playable,
                                    is_local_source: true,
                                    start_ms,
                                    end_ms,
                                }));
                            }
                            Err(error) => {
                                log::warn!(
                                    target: "nons::playback",
                                    "operation=waveform_resolve stage=download_failed key={} reason={}",
                                    crate::infrastructure::diagnostics::field(&track.key),
                                    crate::infrastructure::diagnostics::field(&error)
                                );
                            }
                        }
                    }
                }

                let mut candidates = Vec::with_capacity(2);
                if let Some(q) = actual_quality.map(str::trim).filter(|q| !q.is_empty()) {
                    candidates.push(q.to_owned());
                }
                let saved = saved_quality.trim();
                if !saved.is_empty() && !candidates.iter().any(|q| q == saved) {
                    candidates.push(saved.to_owned());
                }

                for quality in candidates {
                    match self.song_cache.lookup_async(track.clone(), quality).await {
                        Ok(Some(path)) => {
                            let path_str = path.to_string_lossy().into_owned();
                            let file_stat = file_fingerprint(&path_str, false).await;
                            let cache_key =
                                build_cache_key(&track.key, &path_str, file_stat, start_ms, end_ms);
                            return Ok(Some(ResolvedSource {
                                cache_key,
                                _decoded: None,
                                path,
                                is_local_source: false,
                                start_ms,
                                end_ms,
                            }));
                        }
                        Ok(None) => {}
                        Err(error) => {
                            log::warn!(
                                target: "nons::playback",
                                "operation=waveform_resolve stage=song_cache_error key={} reason={}",
                                crate::infrastructure::diagnostics::field(&track.key),
                                crate::infrastructure::diagnostics::field(&error)
                            );
                        }
                    }
                }

                Ok(None)
            }
        }
    }
}

async fn file_fingerprint(path: &str, use_local_source: bool) -> (u64, i128) {
    let owned = path.to_owned();
    tokio::task::spawn_blocking(move || {
        let metadata = if use_local_source {
            crate::local::source::metadata(&owned).ok().map(|m| {
                let modified = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0i128, |d| d.as_millis() as i128);
                (m.len(), modified)
            })
        } else {
            std::fs::metadata(Path::new(&owned)).ok().map(|m| {
                let modified = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0i128, |d| d.as_millis() as i128);
                (m.len(), modified)
            })
        };
        metadata.unwrap_or((0, 0))
    })
    .await
    .unwrap_or((0, 0))
}

fn build_cache_key(
    track_key: &str,
    source_path: &str,
    (len, modified_ms): (u64, i128),
    start_ms: u64,
    end_ms: Option<u64>,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(track_key.as_bytes());
    hasher.update(b"|");
    hasher.update(source_path.as_bytes());
    hasher.update(b"|");
    hasher.update(len.to_le_bytes());
    hasher.update(modified_ms.to_le_bytes());
    hasher.update(start_ms.to_le_bytes());
    hasher.update(end_ms.unwrap_or(0).to_le_bytes());
    format!(
        "wf:{CACHE_VERSION}:{BUCKET_COUNT}:{}",
        hex::encode(hasher.finalize())
    )
}

fn extract_peaks_from_file(
    file: File,
    start_ms: u64,
    end_ms: Option<u64>,
    cancel: &CancellationToken,
) -> AppResult<Option<Vec<u8>>> {
    let mut reader = AudioReader::new(file).map_err(|error| format!("解析音频失败：{error}"))?;
    if start_ms > 0 {
        reader
            .seek(Duration::from_millis(start_ms), SeekMode::Accurate)
            .map_err(|error| format!("音频定位失败：{error}"))?;
    }
    let mut resampler = reader
        .build_resampler(
            ResampleOptions::new()
                .sample_rate(ANALYSIS_SAMPLE_RATE as i32)
                .channels(1)
                .format::<f32>(),
        )
        .map_err(|error| format!("构建波形重采样失败：{error}"))?;

    let duration_ms = match end_ms {
        Some(end) => Some(end.saturating_sub(start_ms)),
        None => reader
            .duration()
            .map(|d| d.as_millis().min(u64::MAX as u128) as u64)
            .filter(|ms| *ms > 0),
    };
    let expected_samples =
        duration_ms.map(|ms| ms.saturating_mul(u64::from(ANALYSIS_SAMPLE_RATE)) / 1000);
    let sample_limit = end_ms.and_then(|_| expected_samples);

    let mut accumulator = PeakAccumulator::new(expected_samples);
    let mut read_samples = 0u64;
    let mut frame_index = 0u64;

    loop {
        if frame_index.is_multiple_of(16) && cancel.is_cancelled() {
            return Ok(None);
        }
        frame_index += 1;
        if let Some(limit) = sample_limit {
            if read_samples >= limit {
                break;
            }
        }
        match reader.receive_frame() {
            Ok(Some(frame)) => {
                resampler
                    .process::<f32>(Some(&frame))
                    .map_err(|error| format!("波形重采样失败：{error}"))?;
                let samples = resampler.output_as::<f32>();
                let take = sample_limit
                    .map(|limit| {
                        samples
                            .len()
                            .min(limit.saturating_sub(read_samples) as usize)
                    })
                    .unwrap_or(samples.len());
                accumulator.push(&samples[..take]);
                read_samples += take as u64;
            }
            Ok(None) => {
                resampler
                    .process::<f32>(None)
                    .map_err(|error| format!("结束波形重采样失败：{error}"))?;
                let samples = resampler.output_as::<f32>();
                let take = sample_limit
                    .map(|limit| {
                        samples
                            .len()
                            .min(limit.saturating_sub(read_samples) as usize)
                    })
                    .unwrap_or(samples.len());
                accumulator.push(&samples[..take]);
                break;
            }
            Err(error) => {
                if let Some(expected) = expected_samples {
                    if read_samples.saturating_mul(100) >= expected.saturating_mul(95) {
                        crate::infrastructure::diagnostics::warn(
                            "playback.waveform.trailing_decode_error",
                            error,
                        );
                        break;
                    }
                }
                return Err(format!("波形解码失败：{error}"));
            }
        }
    }

    if cancel.is_cancelled() {
        return Ok(None);
    }
    Ok(Some(accumulator.finish()))
}

enum PeakAccumulator {
    Fixed {
        sum_sq: [f64; BUCKET_COUNT],
        counts: [u64; BUCKET_COUNT],
        total_samples: u64,
        seen: u64,
    },
    Dynamic {
        chunks: Vec<(f64, u64)>,
        chunk_sum_sq: f64,
        chunk_count: u64,
        chunk_size: u64,
    },
}

impl PeakAccumulator {
    fn new(expected_samples: Option<u64>) -> Self {
        match expected_samples.filter(|&n| n >= BUCKET_COUNT as u64) {
            Some(total_samples) => Self::Fixed {
                sum_sq: [0.0; BUCKET_COUNT],
                counts: [0; BUCKET_COUNT],
                total_samples,
                seen: 0,
            },
            None => Self::Dynamic {
                chunks: Vec::with_capacity(BUCKET_COUNT * 2),
                chunk_sum_sq: 0.0,
                chunk_count: 0,
                chunk_size: 256,
            },
        }
    }

    fn push(&mut self, samples: &[f32]) {
        match self {
            Self::Fixed {
                sum_sq,
                counts,
                total_samples,
                seen,
            } => {
                let total = (*total_samples).max(1) as u128;
                for &sample in samples {
                    let idx = ((*seen as u128 * BUCKET_COUNT as u128) / total)
                        .min((BUCKET_COUNT - 1) as u128) as usize;
                    if sample.is_finite() {
                        let s = f64::from(sample);
                        sum_sq[idx] += s * s;
                        counts[idx] += 1;
                    }
                    *seen += 1;
                }
            }
            Self::Dynamic {
                chunks,
                chunk_sum_sq,
                chunk_count,
                chunk_size,
            } => {
                for &sample in samples {
                    if sample.is_finite() {
                        let s = f64::from(sample);
                        *chunk_sum_sq += s * s;
                    }
                    *chunk_count += 1;
                    if *chunk_count >= *chunk_size {
                        chunks.push((*chunk_sum_sq, *chunk_count));
                        *chunk_sum_sq = 0.0;
                        *chunk_count = 0;
                        if chunks.len() >= MAX_UNKNOWN_CHUNKS {
                            let mut folded = Vec::with_capacity(chunks.len() / 2);
                            for pair in chunks.chunks(2) {
                                let sq: f64 = pair.iter().map(|&(s, _)| s).sum();
                                let cnt: u64 = pair.iter().map(|&(_, c)| c).sum();
                                folded.push((sq, cnt));
                            }
                            *chunks = folded;
                            *chunk_size = chunk_size.saturating_mul(2);
                        }
                    }
                }
            }
        }
    }

    fn finish(self) -> Vec<u8> {
        let raw: Vec<f32> = match self {
            Self::Fixed { sum_sq, counts, .. } => sum_sq
                .iter()
                .zip(counts.iter())
                .map(|(&sq, &cnt)| {
                    if cnt == 0 {
                        0.0
                    } else {
                        (sq / cnt as f64).sqrt() as f32
                    }
                })
                .collect(),
            Self::Dynamic {
                mut chunks,
                chunk_sum_sq,
                chunk_count,
                ..
            } => {
                if chunk_count > 0 {
                    chunks.push((chunk_sum_sq, chunk_count));
                }
                resample_rms(&chunks, BUCKET_COUNT)
            }
        };
        normalize_peaks(&raw)
    }
}

fn resample_rms(input: &[(f64, u64)], target_len: usize) -> Vec<f32> {
    if input.is_empty() || target_len == 0 {
        return vec![0.0; target_len];
    }
    let mut out = vec![0.0f32; target_len];
    for (i, slot) in out.iter_mut().enumerate() {
        let start = i * input.len() / target_len;
        let end = ((i + 1) * input.len() / target_len)
            .max(start + 1)
            .min(input.len());
        let sq: f64 = input[start..end].iter().map(|&(s, _)| s).sum();
        let cnt: u64 = input[start..end].iter().map(|&(_, c)| c).sum();
        *slot = if cnt == 0 {
            0.0
        } else {
            (sq / cnt as f64).sqrt() as f32
        };
    }
    out
}

fn normalize_peaks(raw: &[f32]) -> Vec<u8> {
    let max_peak = raw.iter().copied().fold(0.0f32, f32::max);
    if !max_peak.is_finite() || max_peak < SILENCE_THRESHOLD {
        return vec![0u8; BUCKET_COUNT];
    }
    raw.iter()
        .map(|&value| {
            let ratio = (value.max(0.0) / max_peak).clamp(0.0, 1.0);
            (ratio * 255.0).round() as u8
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_stays_flat_zero() {
        let raw = vec![0.00001; BUCKET_COUNT];
        assert_eq!(normalize_peaks(&raw), vec![0u8; BUCKET_COUNT]);
    }

    #[test]
    fn normalize_scales_loudest_bucket_to_255() {
        let mut raw = vec![0.25f32; BUCKET_COUNT];
        raw[0] = 0.0;
        raw[BUCKET_COUNT / 2] = 0.5;
        let normalized = normalize_peaks(&raw);
        assert_eq!(normalized[0], 0);
        assert_eq!(normalized[1], 128);
        assert_eq!(normalized[BUCKET_COUNT / 2], 255);
    }

    #[test]
    fn dynamic_accumulator_handles_unknown_duration() {
        let mut acc = PeakAccumulator::new(None);
        let mut samples = vec![0.1f32; 4096];
        samples[2048] = 1.0;
        acc.push(&samples);
        let peaks = acc.finish();
        assert_eq!(peaks.len(), BUCKET_COUNT);
        assert_eq!(*peaks.iter().max().unwrap(), 255);
    }

    #[test]
    fn fixed_accumulator_buckets_track_rms_loudness_without_transient_brickwall() {
        let bucket_len = 100usize;
        let total = (BUCKET_COUNT * bucket_len) as u64;
        let mut acc = PeakAccumulator::new(Some(total));
        let mut samples = vec![0.1f32; total as usize];
        // A single 1.0 transient in a quiet bucket must not brickwall it to chorus height.
        samples[0] = 1.0;
        // Sustained loud section in the final bucket.
        for s in &mut samples[(BUCKET_COUNT - 1) * bucket_len..] {
            *s = 0.6;
        }
        acc.push(&samples);
        let peaks = acc.finish();
        assert_eq!(peaks.len(), BUCKET_COUNT);
        assert_eq!(peaks[BUCKET_COUNT - 1], 255);
        assert!(peaks[0] < 90);
    }
}
