//! Tag-first loudness inspection (ReplayGain / R128) and background EBU R128 measurement
//! with bounded SQLite caching. Never triggers extra downloads for uncached online tracks.

use crate::{
    infrastructure::storage::Store,
    model::{AppResult, Track, TrackSource},
    playback::{
        native_audio::dsp::{compute_loudness_gain, LoudnessMode, LoudnessOptions},
        song_cache::SongCache,
    },
};
use ebur128::{EbuR128, Mode};
use ffmpeg_audio::{AudioReader, ResampleOptions, SeekMode};
use lofty::{file::TaggedFileExt, probe::Probe, tag::ItemKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, UNIX_EPOCH},
};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

pub(crate) const MAX_CACHE_ENTRIES: i64 = 4096;
const MAX_UNKNOWN_CHUNKS: usize = 8192;
const ANALYSIS_MAX_FRAMES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) enum LoudnessStatus {
    Ready,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) enum LoudnessSource {
    Tag,
    Ebur128,
    Provider,
    None,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LoudnessMetadata {
    pub key: String,
    pub status: LoudnessStatus,
    pub source: LoudnessSource,
    pub lufs: Option<f32>,
    pub true_peak_db: Option<f32>,
    pub replay_gain_db: Option<f32>,
    #[serde(default)]
    pub reference_lufs: Option<f32>,
    pub album_gain_db: Option<f32>,
    pub track_peak: Option<f32>,
    pub album_peak: Option<f32>,
}

impl LoudnessMetadata {
    pub fn unavailable(key: String) -> Self {
        Self {
            key,
            status: LoudnessStatus::Unavailable,
            source: LoudnessSource::None,
            lufs: None,
            true_peak_db: None,
            replay_gain_db: None,
            reference_lufs: None,
            album_gain_db: None,
            track_peak: None,
            album_peak: None,
        }
    }

    pub fn from_provider(
        key: String,
        loudness: &nons_music_adapter_sdk::resource::ResourceLoudness,
    ) -> Option<Self> {
        let sanitized = loudness.sanitized()?;
        if sanitized.integrated_lufs.is_none()
            && sanitized.gain_db.is_none()
            && sanitized.album_gain_db.is_none()
        {
            return None;
        }
        Some(Self {
            key,
            status: LoudnessStatus::Ready,
            source: LoudnessSource::Provider,
            lufs: sanitized.integrated_lufs,
            true_peak_db: sanitized.true_peak_db,
            replay_gain_db: sanitized.gain_db,
            reference_lufs: sanitized.reference_lufs,
            album_gain_db: sanitized.album_gain_db,
            track_peak: sanitized.peak,
            album_peak: sanitized.album_peak,
        })
    }

    pub fn effective_gain(&self, options: LoudnessOptions) -> f32 {
        if options.mode == LoudnessMode::Off || self.status != LoudnessStatus::Ready {
            return 1.0;
        }
        let (tag_gain, tag_peak) = match options.mode {
            LoudnessMode::Album => (
                self.album_gain_db.or(self.replay_gain_db),
                self.album_peak.or(self.track_peak),
            ),
            LoudnessMode::Track => (self.replay_gain_db, self.track_peak),
            LoudnessMode::Off => return 1.0,
        };
        compute_loudness_gain(
            options,
            if options.mode == LoudnessMode::Album && self.album_gain_db.is_some() {
                None
            } else {
                self.lufs
            },
            self.true_peak_db,
            tag_gain,
            self.reference_lufs,
            tag_peak,
        )
    }
}

pub(crate) struct LoudnessService {
    store: Arc<Store>,
    song_cache: Arc<SongCache>,
    scan_permit: Semaphore,
    cache_generation: AtomicU64,
}

struct ResolvedAudio {
    cache_key: String,
    path: PathBuf,
    is_local_source: bool,
    start_ms: u64,
    end_ms: Option<u64>,
    _decoded: Option<Arc<tempfile::NamedTempFile>>,
}

impl LoudnessService {
    pub(crate) fn new(store: Arc<Store>, song_cache: Arc<SongCache>) -> Self {
        Self {
            store,
            song_cache,
            scan_permit: Semaphore::new(1),
            cache_generation: AtomicU64::new(0),
        }
    }

    pub(crate) fn clear_cache(&self) -> AppResult<()> {
        self.cache_generation.fetch_add(1, Ordering::AcqRel);
        self.store.clear_loudness_cache()
    }

    pub(crate) fn usage(&self) -> AppResult<crate::infrastructure::other_cache::Usage> {
        let (used_bytes, entries) = self.store.loudness_cache_usage()?;
        Ok(crate::infrastructure::other_cache::Usage {
            used_bytes,
            entries,
        })
    }

    pub(crate) fn cached_for_track(&self, track_key: &str) -> Option<LoudnessMetadata> {
        let raw = self
            .store
            .loudness_cache_lookup(&track_lookup_key(track_key))
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("playback.loudness.lookup", error);
            })
            .ok()
            .flatten()?;
        serde_json::from_str::<LoudnessMetadata>(&raw).ok()
    }

    /// Reads cached loudness or measures a local/cached track using tags first, then EBU R128.
    /// Returns `Unavailable` for uncached online tracks without triggering any network transfer.
    pub(crate) async fn resolve_and_measure(
        &self,
        track: Track,
        quality: Option<String>,
        cancel: CancellationToken,
    ) -> AppResult<LoudnessMetadata> {
        let track_key = track.key.clone();
        if let Some(cached) = self.cached_for_track(&track_key) {
            if cached.status == LoudnessStatus::Ready {
                return Ok(cached);
            }
        }
        let Some(source) = self
            .resolve_local_source(&track, quality.as_deref())
            .await?
        else {
            return Ok(LoudnessMetadata::unavailable(track_key));
        };
        let cache_generation = self.cache_generation.load(Ordering::Acquire);
        let store = self.store.clone();
        let file_cache_key = source.cache_key.clone();
        if let Some(raw) =
            tokio::task::spawn_blocking(move || store.loudness_cache_lookup(&file_cache_key))
                .await
                .map_err(|e| e.to_string())??
        {
            if let Ok(mut meta) = serde_json::from_str::<LoudnessMetadata>(&raw) {
                meta.key = track_key.clone();
                if !cancel.is_cancelled()
                    && self.cache_generation.load(Ordering::Acquire) == cache_generation
                {
                    if let Ok(serialized) = serde_json::to_string(&meta) {
                        let store = self.store.clone();
                        let track_alias = track_lookup_key(&track_key);
                        let _ = tokio::task::spawn_blocking(move || {
                            store.loudness_cache_upsert(
                                &track_alias,
                                &serialized,
                                MAX_CACHE_ENTRIES,
                            )
                        })
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|r| r)
                        .inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "playback.loudness.store_alias",
                                error,
                            );
                        });
                    }
                }
                return Ok(meta);
            }
        }
        let _permit = tokio::select! {
            res = self.scan_permit.acquire() => res.map_err(|_| "响度分析信号量已关闭")?,
            _ = cancel.cancelled() => return Ok(LoudnessMetadata::unavailable(track_key)),
        };
        if cancel.is_cancelled() {
            return Ok(LoudnessMetadata::unavailable(track_key));
        }

        let track_key_for_job = track_key.clone();
        let decode_cancel = cancel.clone();
        let measured =
            tokio::task::spawn_blocking(move || -> AppResult<Option<LoudnessMetadata>> {
                let mut tag_meta = if source.start_ms == 0 && source.end_ms.is_none() {
                    read_loudness_tags(&source.path, &track_key_for_job)
                } else {
                    None
                };
                if let Some(meta) = &tag_meta {
                    // Full tag metadata with track gain and peak is immediately usable without decoding.
                    if meta.replay_gain_db.is_some() && meta.track_peak.is_some() {
                        return Ok(Some(meta.clone()));
                    }
                }
                if decode_cancel.is_cancelled() {
                    return Ok(None);
                }
                let file = if source.is_local_source && source._decoded.is_none() {
                    crate::local::source::open(&source.path)
                } else {
                    File::open(&source.path)
                }
                .map_err(|error| format!("打开音频文件失败：{error}"))?;
                let scanned =
                    measure_file_ebur128(file, source.start_ms, source.end_ms, &decode_cancel)?;
                match (scanned, tag_meta.take()) {
                    (Some((lufs, true_peak_db)), Some(mut tags)) => {
                        tags.lufs = Some(lufs);
                        tags.true_peak_db = Some(true_peak_db);
                        tags.status = LoudnessStatus::Ready;
                        Ok(Some(tags))
                    }
                    (Some((lufs, true_peak_db)), None) => Ok(Some(LoudnessMetadata {
                        key: track_key_for_job,
                        status: LoudnessStatus::Ready,
                        source: LoudnessSource::Ebur128,
                        lufs: Some(lufs),
                        true_peak_db: Some(true_peak_db),
                        replay_gain_db: None,
                        reference_lufs: None,
                        album_gain_db: None,
                        track_peak: None,
                        album_peak: None,
                    })),
                    (None, tags) => Ok(tags),
                }
            })
            .await
            .map_err(|e| e.to_string())??;

        let Some(meta) = measured else {
            return Ok(LoudnessMetadata::unavailable(track_key));
        };
        if !cancel.is_cancelled()
            && self.cache_generation.load(Ordering::Acquire) == cache_generation
        {
            if let Ok(serialized) = serde_json::to_string(&meta) {
                let store = self.store.clone();
                let file_cache_key = source.cache_key.clone();
                let track_alias = track_lookup_key(&track_key);
                let _ = tokio::task::spawn_blocking(move || -> AppResult<()> {
                    store.loudness_cache_upsert(&file_cache_key, &serialized, MAX_CACHE_ENTRIES)?;
                    store.loudness_cache_upsert(&track_alias, &serialized, MAX_CACHE_ENTRIES)?;
                    Ok(())
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r)
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("playback.loudness.store", error);
                });
            }
        }
        Ok(meta)
    }

    async fn resolve_local_source(
        &self,
        track: &Track,
        quality: Option<&str>,
    ) -> AppResult<Option<ResolvedAudio>> {
        let store = self.store.clone();
        let track_key = track.key.clone();
        let (saved_quality, downloaded) = tokio::task::spawn_blocking(move || {
            let saved_quality = store
                .setting("quality")
                .ok()
                .flatten()
                .unwrap_or_else(|| "exhigh".into());
            let downloaded = store.download_local(&track_key).ok().flatten();
            (saved_quality, downloaded)
        })
        .await
        .map_err(|e| e.to_string())?;

        match &track.source {
            TrackSource::Local { path, cue, .. } => {
                let original_path = PathBuf::from(path);
                if !original_path.is_file() {
                    return Ok(None);
                }
                let (start_ms, end_ms) = cue
                    .as_ref()
                    .map_or((0, None), |c| (c.start_ms, Some(c.end_ms)));
                let cache_key = file_cache_key(&original_path, start_ms, end_ms);
                let resolved = crate::playback_resource::resolve(track.clone()).await?;
                let effective_path = resolved
                    .decoded_audio
                    .as_ref()
                    .map_or_else(|| original_path.clone(), |tmp| tmp.path().to_path_buf());
                Ok(Some(ResolvedAudio {
                    cache_key,
                    path: effective_path,
                    is_local_source: true,
                    start_ms,
                    end_ms,
                    _decoded: resolved.decoded_audio,
                }))
            }
            TrackSource::Online { .. } => {
                if let Some(local) = downloaded {
                    let path = PathBuf::from(&local.path);
                    if path.is_file() {
                        let cache_key = file_cache_key(&path, 0, None);
                        return Ok(Some(ResolvedAudio {
                            cache_key,
                            path,
                            is_local_source: false,
                            start_ms: 0,
                            end_ms: None,
                            _decoded: None,
                        }));
                    }
                }
                let q = quality.unwrap_or(&saved_quality);
                if let Some(path) = self.song_cache.lookup(track, q)? {
                    if path.is_file() {
                        let cache_key = file_cache_key(&path, 0, None);
                        return Ok(Some(ResolvedAudio {
                            cache_key,
                            path,
                            is_local_source: false,
                            start_ms: 0,
                            end_ms: None,
                            _decoded: None,
                        }));
                    }
                }
                Ok(None)
            }
        }
    }
}

fn track_lookup_key(track_key: &str) -> String {
    format!("track:{track_key}")
}

fn file_cache_key(path: &Path, start_ms: u64, end_ms: Option<u64>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"loudness:v1:");
    hasher.update(path.to_string_lossy().as_bytes());
    if let Ok(meta) = std::fs::metadata(path) {
        hasher.update(meta.len().to_le_bytes());
        if let Ok(modified) = meta.modified() {
            if let Ok(dur) = modified.duration_since(UNIX_EPOCH) {
                hasher.update(dur.as_millis().to_le_bytes());
            }
        }
    }
    hasher.update(start_ms.to_le_bytes());
    hasher.update(end_ms.unwrap_or(0).to_le_bytes());
    format!("file:{:x}", hasher.finalize())
}

fn parse_gain_db(raw: &str) -> Option<f32> {
    let trimmed = raw.trim();
    let numeric = trimmed
        .strip_suffix("dB")
        .or_else(|| trimmed.strip_suffix("db"))
        .or_else(|| trimmed.strip_suffix("DB"))
        .unwrap_or(trimmed)
        .trim();
    let value = numeric.parse::<f32>().ok()?;
    value.is_finite().then_some(value)
}

fn parse_r128_q78_db(raw: &str) -> Option<f32> {
    let q78 = raw.trim().parse::<i32>().ok()?;
    // R128 Q7.8 is relative to -23 LUFS; shift +5 dB to align with ReplayGain's -18 LUFS reference.
    Some(q78 as f32 / 256.0 + 5.0)
}

fn parse_peak_linear(raw: &str) -> Option<f32> {
    let value = raw.trim().parse::<f32>().ok()?;
    (value.is_finite() && value > 0.0).then_some(value)
}

fn read_loudness_tags(path: &Path, key: &str) -> Option<LoudnessMetadata> {
    let tagged = Probe::open(path).ok()?.read().ok()?;
    let mut replay_gain_db = None;
    let mut album_gain_db = None;
    let mut track_peak = None;
    let mut album_peak = None;
    for tag in tagged.tags() {
        if replay_gain_db.is_none() {
            replay_gain_db = tag
                .get_string(ItemKey::ReplayGainTrackGain)
                .and_then(parse_gain_db)
                .or_else(|| {
                    ItemKey::from_key(tag.tag_type(), "R128_TRACK_GAIN")
                        .and_then(|key| tag.get_string(key))
                        .and_then(parse_r128_q78_db)
                });
        }
        if album_gain_db.is_none() {
            album_gain_db = tag
                .get_string(ItemKey::ReplayGainAlbumGain)
                .and_then(parse_gain_db)
                .or_else(|| {
                    ItemKey::from_key(tag.tag_type(), "R128_ALBUM_GAIN")
                        .and_then(|key| tag.get_string(key))
                        .and_then(parse_r128_q78_db)
                });
        }
        if track_peak.is_none() {
            track_peak = tag
                .get_string(ItemKey::ReplayGainTrackPeak)
                .and_then(parse_peak_linear);
        }
        if album_peak.is_none() {
            album_peak = tag
                .get_string(ItemKey::ReplayGainAlbumPeak)
                .and_then(parse_peak_linear);
        }
    }
    if replay_gain_db.is_none() && album_gain_db.is_none() {
        return None;
    }
    Some(LoudnessMetadata {
        key: key.to_owned(),
        status: LoudnessStatus::Ready,
        source: LoudnessSource::Tag,
        lufs: None,
        true_peak_db: None,
        replay_gain_db,
        reference_lufs: Some(-18.0),
        album_gain_db,
        track_peak,
        album_peak,
    })
}

fn measure_file_ebur128(
    file: File,
    start_ms: u64,
    end_ms: Option<u64>,
    cancel: &CancellationToken,
) -> AppResult<Option<(f32, f32)>> {
    let mut reader =
        AudioReader::new(file).map_err(|error| format!("打开音频解码器失败：{error}"))?;
    let sample_rate = 48_000_u32;
    let channels = 2_u32;
    if start_ms > 0 {
        let _ = reader.seek(Duration::from_millis(start_ms), SeekMode::Accurate);
    }
    let mut resampler = reader
        .build_resampler(
            ResampleOptions::new()
                .sample_rate(sample_rate as i32)
                .channels(channels as i32)
                .format::<f32>(),
        )
        .map_err(|error| format!("初始化重采样器失败：{error}"))?;
    let mut meter = EbuR128::new(channels, sample_rate, Mode::I | Mode::TRUE_PEAK)
        .map_err(|error| format!("初始化 EBU R128 分析器失败：{error}"))?;
    let max_frames = end_ms
        .filter(|end| *end > start_ms)
        .map(|end| ((end - start_ms) as u128 * u128::from(sample_rate) / 1000) as usize);
    let mut seen_frames = 0usize;
    let mut chunks = 0usize;
    let mut buf = vec![0.0_f32; ANALYSIS_MAX_FRAMES * channels as usize];

    loop {
        if cancel.is_cancelled() {
            return Ok(None);
        }
        chunks += 1;
        if max_frames.is_none() && chunks > MAX_UNKNOWN_CHUNKS {
            break;
        }
        let pcm = match reader
            .receive_frame()
            .map_err(|error| format!("读取音频帧失败：{error}"))?
        {
            Some(frame) => {
                resampler
                    .process::<f32>(Some(&frame))
                    .map_err(|error| format!("重采样音频帧失败：{error}"))?;
                resampler.output_as::<f32>()
            }
            None => {
                resampler
                    .process::<f32>(None)
                    .map_err(|error| format!("重采样尾部失败：{error}"))?;
                let tail = resampler.output_as::<f32>();
                if tail.is_empty() {
                    break;
                }
                tail
            }
        };
        if pcm.is_empty() {
            continue;
        }
        let ch = channels as usize;
        let avail_frames = pcm.len() / ch;
        let take_frames = match max_frames {
            Some(limit) => avail_frames.min(limit.saturating_sub(seen_frames)),
            None => avail_frames,
        };
        if take_frames == 0 {
            break;
        }
        let take_samples = take_frames * ch;
        if buf.len() < take_samples {
            buf.resize(take_samples, 0.0);
        }
        buf[..take_samples].copy_from_slice(&pcm[..take_samples]);
        meter
            .add_frames_f32(&buf[..take_samples])
            .map_err(|error| format!("EBU R128 计算失败：{error}"))?;
        seen_frames += take_frames;
        if max_frames.is_some_and(|limit| seen_frames >= limit) {
            break;
        }
    }
    if seen_frames == 0 {
        return Ok(None);
    }
    let lufs = meter
        .loudness_global()
        .map_err(|error| format!("读取响度结果失败：{error}"))?;
    if !lufs.is_finite() || lufs <= -70.0 {
        return Ok(None);
    }
    let mut max_tp = 0.0_f64;
    for ch in 0..channels {
        if let Ok(tp) = meter.true_peak(ch) {
            if tp.is_finite() && tp > max_tp {
                max_tp = tp;
            }
        }
    }
    let true_peak_db = if max_tp > 1e-6 {
        (20.0 * max_tp.log10()) as f32
    } else {
        -60.0
    };
    Ok(Some((lufs as f32, true_peak_db)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_replaygain_and_r128_tag_values() {
        assert_eq!(parse_gain_db("-6.5 dB"), Some(-6.5));
        assert_eq!(parse_gain_db("+2.25DB"), Some(2.25));
        assert_eq!(parse_gain_db("invalid"), None);
        // -256 in Q7.8 is -1 dB relative to -23 LUFS -> +4 dB relative to -18 LUFS.
        assert_eq!(parse_r128_q78_db("-256"), Some(4.0));
        assert_eq!(parse_peak_linear("0.985"), Some(0.985));
        assert_eq!(parse_peak_linear("0"), None);
    }

    #[test]
    fn effective_gain_prefers_album_gain_in_album_mode() {
        let meta = LoudnessMetadata {
            key: "k".into(),
            status: LoudnessStatus::Ready,
            source: LoudnessSource::Tag,
            lufs: None,
            true_peak_db: None,
            replay_gain_db: Some(-6.0),
            reference_lufs: Some(-18.0),
            album_gain_db: Some(-3.0),
            track_peak: Some(1.0),
            album_peak: Some(1.0),
        };
        let track_gain = meta.effective_gain(LoudnessOptions {
            mode: LoudnessMode::Track,
            target_lufs: -18.0,
            preamp_db: 0.0,
            prevent_clipping: true,
        });
        let album_gain = meta.effective_gain(LoudnessOptions {
            mode: LoudnessMode::Album,
            target_lufs: -18.0,
            preamp_db: 0.0,
            prevent_clipping: true,
        });
        assert!(album_gain > track_gain);
    }

    #[test]
    fn provider_loudness_honors_explicit_reference_lufs() {
        let provider = nons_music_adapter_sdk::resource::ResourceLoudness {
            gain_db: Some(-4.0),
            reference_lufs: Some(-23.0),
            peak: Some(1.0),
            ..Default::default()
        };
        let meta = LoudnessMetadata::from_provider("k".into(), &provider).unwrap();
        assert_eq!(meta.source, LoudnessSource::Provider);
        let gain = meta.effective_gain(LoudnessOptions {
            mode: LoudnessMode::Track,
            target_lufs: -14.0,
            preamp_db: 0.0,
            prevent_clipping: false,
        });
        // -4.0 + (-14.0 - (-23.0)) = +5.0 dB
        assert!((gain - crate::playback::native_audio::dsp::db_to_linear(5.0)).abs() < 1e-3);
    }
}
