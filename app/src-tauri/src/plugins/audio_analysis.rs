//! Controlled offline audio analysis streaming for desktop functional plugins (`audio:analyze`).
//!
//! Resolves only tracks in the current playback queue, never exposes local file paths,
//! stream URLs, or upstream HTTP headers, enforces global (2) and per-plugin (2) session limits,
//! and cancels/cleans temporary files on close or plugin deactivation.

use super::capability::Context;
use crate::{
    infrastructure::{
        http::Http,
        storage::Store,
        transfer::{self, DownloadOptions, PartFileGuard},
    },
    model::{AppResult, Track, TrackSource},
    music::service::MusicService,
    playback::song_cache::SongCache,
};
use base64::Engine;
use ffmpeg_audio::{AudioReader, ResampleOptions, Resampler, SeekMode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs::File,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

pub(super) const MAX_GLOBAL_SESSIONS: usize = 2;
pub(super) const MAX_PER_PLUGIN_SESSIONS: usize = 2;
pub(super) const MAX_READ_BYTES: usize = 64 * 1024;
const MAX_TEMP_DOWNLOAD_BYTES: u64 = 256 * 1024 * 1024;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);
const CHUNK_TIMEOUT: Duration = Duration::from_secs(20);
const ALLOWED_SAMPLE_RATES: [u32; 4] = [16_000, 22_050, 44_100, 48_000];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum PcmFormat {
    F32,
    I16,
}

impl PcmFormat {
    fn bytes_per_sample(self) -> usize {
        match self {
            Self::F32 => 4,
            Self::I16 => 2,
        }
    }
}

#[derive(Clone, Debug)]
struct OpenArgs {
    key: Option<String>,
    sample_rate: u32,
    channels: usize,
    format: PcmFormat,
    start_ms: u64,
    end_ms: Option<u64>,
    quality: Option<String>,
}

struct ReaderState {
    reader: AudioReader,
    resampler: Resampler,
    channels: usize,
    format: PcmFormat,
    pending: Vec<f32>,
    pending_offset: usize,
    remaining_frames: Option<u64>,
    eof: bool,
    // Keeps temporary decoded/downloaded files alive until session closes.
    _temp_file: Option<tempfile::NamedTempFile>,
    _decoded: Option<Arc<tempfile::NamedTempFile>>,
}

// `AudioReader` and `AudioResampler` are only accessed behind `tokio::sync::Mutex` on blocking tasks.
unsafe impl Send for ReaderState {}

struct AnalysisSession {
    plugin_id: String,
    generation: u64,
    cancel: CancellationToken,
    state: Arc<tokio::sync::Mutex<Option<ReaderState>>>,
    _permit: OwnedSemaphorePermit,
}

pub struct AudioAnalysis {
    next_id: AtomicU64,
    slots: Arc<Semaphore>,
    sessions: Mutex<BTreeMap<u64, Arc<AnalysisSession>>>,
    store: Arc<Store>,
    song_cache: Arc<SongCache>,
    music: Arc<MusicService>,
    http: Arc<Http>,
}

impl AudioAnalysis {
    pub(crate) fn new(
        store: Arc<Store>,
        song_cache: Arc<SongCache>,
        music: Arc<MusicService>,
        http: Arc<Http>,
    ) -> Self {
        Self {
            next_id: AtomicU64::new(1),
            slots: Arc::new(Semaphore::new(MAX_GLOBAL_SESSIONS)),
            sessions: Mutex::new(BTreeMap::new()),
            store,
            song_cache,
            music,
            http,
        }
    }

    pub fn revoke(&self, plugin_id: &str, generation: u64) {
        let removed: Vec<Arc<AnalysisSession>> = {
            let Ok(mut sessions) = self.sessions.lock() else {
                return;
            };
            let ids: Vec<u64> = sessions
                .iter()
                .filter(|(_, s)| s.plugin_id == plugin_id && s.generation == generation)
                .map(|(id, _)| *id)
                .collect();
            ids.into_iter()
                .filter_map(|id| sessions.remove(&id))
                .collect()
        };
        for session in removed {
            session.cancel.cancel();
            if let Ok(mut guard) = session.state.try_lock() {
                *guard = None;
            }
        }
    }

    pub fn revoke_all(&self) {
        let removed: Vec<Arc<AnalysisSession>> = {
            let Ok(mut sessions) = self.sessions.lock() else {
                return;
            };
            let all = std::mem::take(&mut *sessions);
            all.into_values().collect()
        };
        for session in removed {
            session.cancel.cancel();
            if let Ok(mut guard) = session.state.try_lock() {
                *guard = None;
            }
        }
    }

    pub async fn call(&self, context: &Context, operation: &str, args: &Value) -> AppResult<Value> {
        context.check(Some("audio:analyze"))?;
        match operation {
            "audio.open-analysis" => self.open(context, args).await,
            "audio.read-analysis" => self.read(context, args).await,
            "audio.close-analysis" => self.close(context, args).await,
            _ => Err("未知音频分析操作".into()),
        }
    }

    async fn open(&self, context: &Context, args: &Value) -> AppResult<Value> {
        let parsed = parse_open_args(args)?;
        {
            let sessions = self.sessions.lock().map_err(|_| "音频分析会话不可用")?;
            let count = sessions
                .values()
                .filter(|s| s.plugin_id == context.id && s.generation == context.generation)
                .count();
            if count >= MAX_PER_PLUGIN_SESSIONS {
                return Err(format!(
                    "每个插件最多同时打开 {MAX_PER_PLUGIN_SESSIONS} 个分析会话"
                ));
            }
        }
        let permit = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| "全局音频分析并发已满（最多 2 路）")?;

        let bootstrap = context.player.bootstrap()?;
        let track = match &parsed.key {
            Some(key) => bootstrap
                .queue
                .queue
                .iter()
                .find(|t| &t.key == key)
                .cloned()
                .ok_or("只能分析当前播放队列中的曲目")?,
            None => bootstrap
                .state
                .index
                .and_then(|i| bootstrap.queue.queue.get(i))
                .cloned()
                .ok_or("当前没有正在播放的曲目")?,
        };
        let cancel = context.cancel.child_token();
        let (path, source_label, is_local_source, temp_file, decoded) = self
            .resolve_audio_file(&track, parsed.quality.as_deref(), &cancel)
            .await?;
        context.check(Some("audio:analyze"))?;

        let track_cue_start = track.cue().map_or(0, |c| c.start_ms);
        let track_cue_end = track.cue().map(|c| c.end_ms);
        let effective_start_ms = track_cue_start.saturating_add(parsed.start_ms);
        let effective_end_ms = match (parsed.end_ms, track_cue_end) {
            (Some(rel), Some(cue_end)) => Some(track_cue_start.saturating_add(rel).min(cue_end)),
            (Some(rel), None) => Some(track_cue_start.saturating_add(rel)),
            (None, cue_end) => cue_end,
        };
        if let Some(end) = effective_end_ms {
            if end < effective_start_ms {
                return Err("endMs 不能小于 startMs".into());
            }
        }

        let sample_rate = parsed.sample_rate;
        let channels = parsed.channels;
        let format = parsed.format;
        let duration_ms = track.duration_ms;
        let track_key = track.key.clone();

        let reader_state = tokio::task::spawn_blocking(move || -> AppResult<ReaderState> {
            let file = if is_local_source && decoded.is_none() {
                crate::local::source::open(&path)
            } else {
                File::open(&path)
            }
            .map_err(|_| "无法打开待分析音频")?;
            let mut reader = AudioReader::new(file).map_err(|_| "无法解析待分析音频容器")?;
            if effective_start_ms > 0 {
                let _ = reader.seek(
                    Duration::from_millis(effective_start_ms),
                    SeekMode::Accurate,
                );
            }
            let resampler = reader
                .build_resampler(
                    ResampleOptions::new()
                        .sample_rate(sample_rate as i32)
                        .channels(channels as i32)
                        .format::<f32>(),
                )
                .map_err(|_| "无法初始化音频重采样器")?;
            let remaining_frames = effective_end_ms.map(|end| {
                ((end.saturating_sub(effective_start_ms)) as u128 * u128::from(sample_rate) / 1000)
                    as u64
            });
            Ok(ReaderState {
                reader,
                resampler,
                channels,
                format,
                pending: Vec::new(),
                pending_offset: 0,
                remaining_frames,
                eof: false,
                _temp_file: temp_file,
                _decoded: decoded,
            })
        })
        .await
        .map_err(|_| "音频分析初始化失败")??;

        context.check(Some("audio:analyze"))?;
        let id = self.next_id.fetch_add(1, Ordering::AcqRel);
        let session = Arc::new(AnalysisSession {
            plugin_id: context.id.clone(),
            generation: context.generation,
            cancel,
            state: Arc::new(tokio::sync::Mutex::new(Some(reader_state))),
            _permit: permit,
        });
        {
            let mut sessions = self.sessions.lock().map_err(|_| "音频分析会话不可用")?;
            sessions.insert(id, session);
        }
        Ok(json!({
            "id": id,
            "key": track_key,
            "sampleRate": sample_rate,
            "channels": channels,
            "format": format,
            "durationMs": duration_ms,
            "source": source_label,
        }))
    }

    async fn read(&self, context: &Context, args: &Value) -> AppResult<Value> {
        let id = args
            .get("id")
            .and_then(Value::as_u64)
            .ok_or("缺少有效的会话 id")?;
        let max_bytes = match args.get("maxBytes") {
            None | Some(Value::Null) => MAX_READ_BYTES,
            Some(v) => v
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or("maxBytes 必须为正整数")?,
        };
        if max_bytes == 0 || max_bytes > MAX_READ_BYTES {
            return Err(format!("maxBytes 必须介于 1 和 {MAX_READ_BYTES}"));
        }
        let session = self.get_session(context, id)?;
        if session.cancel.is_cancelled() {
            return Err("音频分析会话已取消".into());
        }
        let state_arc = session.state.clone();
        let cancel = session.cancel.clone();
        let result = tokio::task::spawn_blocking(move || -> AppResult<(Vec<u8>, usize, bool)> {
            let mut guard = state_arc.blocking_lock();
            let Some(state) = guard.as_mut() else {
                return Err("音频分析会话已关闭".into());
            };
            read_pcm_chunk(state, max_bytes, &cancel)
        })
        .await
        .map_err(|_| "读取音频分析数据失败")??;
        context.check(Some("audio:analyze"))?;
        let (bytes, frames, eof) = result;
        let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
        Ok(json!({
            "id": id,
            "data": data,
            "frames": frames,
            "eof": eof,
        }))
    }

    async fn close(&self, context: &Context, args: &Value) -> AppResult<Value> {
        let id = args
            .get("id")
            .and_then(Value::as_u64)
            .ok_or("缺少有效的会话 id")?;
        let removed = {
            let mut sessions = self.sessions.lock().map_err(|_| "音频分析会话不可用")?;
            let owns = sessions
                .get(&id)
                .is_some_and(|s| s.plugin_id == context.id && s.generation == context.generation);
            if !owns {
                return Err("音频分析会话不存在或已失效".into());
            }
            sessions.remove(&id)
        };
        if let Some(session) = removed {
            session.cancel.cancel();
            let mut guard = session.state.lock().await;
            *guard = None;
        }
        Ok(Value::Null)
    }

    fn get_session(&self, context: &Context, id: u64) -> AppResult<Arc<AnalysisSession>> {
        let sessions = self.sessions.lock().map_err(|_| "音频分析会话不可用")?;
        let session = sessions.get(&id).ok_or("音频分析会话不存在或已关闭")?;
        if session.plugin_id != context.id || session.generation != context.generation {
            return Err("音频分析会话不属于当前插件实例".into());
        }
        Ok(session.clone())
    }

    async fn resolve_audio_file(
        &self,
        track: &Track,
        quality: Option<&str>,
        cancel: &CancellationToken,
    ) -> AppResult<(
        PathBuf,
        &'static str,
        bool,
        Option<tempfile::NamedTempFile>,
        Option<Arc<tempfile::NamedTempFile>>,
    )> {
        let store = self.store.clone();
        let track_key = track.key.clone();
        let (saved_quality, allow_downgrade, downloaded) = tokio::task::spawn_blocking(move || {
            let saved_quality = store
                .setting("quality")
                .ok()
                .flatten()
                .unwrap_or_else(|| "exhigh".into());
            let allow_downgrade =
                store.setting("allowDowngrade").ok().flatten().as_deref() != Some("false");
            let downloaded = store.download_local(&track_key).ok().flatten();
            (saved_quality, allow_downgrade, downloaded)
        })
        .await
        .map_err(|_| "读取音频分析配置失败")?;

        match &track.source {
            TrackSource::Local { path, .. } => {
                let original = PathBuf::from(path);
                if !original.is_file() {
                    return Err("本地音频文件不可用".into());
                }
                let resolved = crate::playback_resource::resolve(track.clone()).await?;
                let effective = resolved
                    .decoded_audio
                    .as_ref()
                    .map_or_else(|| original.clone(), |t| t.path().to_path_buf());
                Ok((effective, "local", true, None, resolved.decoded_audio))
            }
            TrackSource::Online { .. } => {
                if let Some(local) = downloaded {
                    let path = PathBuf::from(&local.path);
                    if path.is_file() {
                        return Ok((path, "local", false, None, None));
                    }
                }
                let requested_quality = quality.unwrap_or(&saved_quality);
                if let Some(cached_path) = self.song_cache.lookup(track, requested_quality)? {
                    if cached_path.is_file() {
                        return Ok((cached_path, "cache", false, None, None));
                    }
                }
                // Uncached online track: resolve playback resource without exposing URL or headers.
                let (resolved, ticket, _) = self
                    .music
                    .resolve_selected_notifying(
                        track.clone(),
                        requested_quality,
                        allow_downgrade,
                        0,
                        None,
                        &|_| {},
                    )
                    .await
                    .map_err(|_| "解析在线音频资源失败")?;
                let effective_quality = resolved
                    .quality
                    .clone()
                    .filter(|q| !q.trim().is_empty())
                    .unwrap_or_else(|| requested_quality.to_owned());
                if let Some(cached_path) = self.song_cache.lookup(track, &effective_quality)? {
                    if cached_path.is_file() {
                        return Ok((cached_path, "cache", false, None, None));
                    }
                }
                let (urls, headers): (Vec<String>, Vec<(String, String)>) = match &ticket {
                    Some(ticket) => (
                        ticket.urls().into_iter().map(str::to_owned).collect(),
                        ticket.headers().to_vec(),
                    ),
                    None => (vec![resolved.uri.clone()], Vec::new()),
                };
                if urls
                    .first()
                    .is_none_or(|u| !u.starts_with("http://") && !u.starts_with("https://"))
                {
                    return Err("不支持的音频流协议".into());
                }
                if self.song_cache.is_enabled().unwrap_or(false) {
                    if let Some(ticket) = ticket {
                        match self
                            .song_cache
                            .cache_resource(track, &effective_quality, ticket, 0, cancel)
                            .await
                        {
                            Ok(Some(cached_path)) if cached_path.is_file() => {
                                return Ok((cached_path, "cache", false, None, None));
                            }
                            Ok(_) => {}
                            Err(error) => {
                                crate::infrastructure::diagnostics::warn(
                                    "plugins.audio_analysis.song_cache",
                                    error,
                                );
                            }
                        }
                    }
                }
                // Cache disabled or unavailable: stream into a bounded temporary file deleted on close.
                let temp = tempfile::NamedTempFile::new().map_err(|_| "无法创建临时分析文件")?;
                let part_path = temp.path().with_extension("part");
                let mut guard = PartFileGuard::new(part_path.clone());
                let options = DownloadOptions {
                    headers: &headers,
                    max_bytes: MAX_TEMP_DOWNLOAD_BYTES,
                    connect_timeout: DOWNLOAD_TIMEOUT,
                    chunk_timeout: CHUNK_TIMEOUT,
                    max_network_wait: Some(DOWNLOAD_TIMEOUT),
                    follow_redirects: true,
                    require_exact_length: false,
                    cancel: Some(cancel),
                    allow: None,
                    log_target: "plugins.audio_analysis.http",
                };
                let url_refs: Vec<&str> = urls.iter().map(String::as_str).collect();
                transfer::download_with_fallback(
                    &self.http,
                    &url_refs,
                    &part_path,
                    &options,
                    |_, _| {},
                    |_| true,
                )
                .await
                .map_err(|_| "下载待分析音频失败")?;
                let temp_path = temp.path().to_path_buf();
                std::fs::rename(&part_path, &temp_path).map_err(|_| "写入临时分析文件失败")?;
                guard.disarm();
                Ok((temp_path, "stream", false, Some(temp), None))
            }
        }
    }
}

fn read_pcm_chunk(
    state: &mut ReaderState,
    max_bytes: usize,
    cancel: &CancellationToken,
) -> AppResult<(Vec<u8>, usize, bool)> {
    let bytes_per_frame = state.channels * state.format.bytes_per_sample();
    let max_frames = (max_bytes / bytes_per_frame).max(1);
    let mut out = Vec::with_capacity(max_frames * bytes_per_frame);
    let mut frames_written = 0usize;

    while frames_written < max_frames {
        if cancel.is_cancelled() {
            return Err("音频分析已取消".into());
        }
        if state.remaining_frames == Some(0) {
            state.eof = true;
            break;
        }
        if state.pending_offset >= state.pending.len() {
            if state.eof {
                break;
            }
            let pcm = match state
                .reader
                .receive_frame()
                .map_err(|_| "读取待分析音频帧失败")?
            {
                Some(frame) => {
                    state
                        .resampler
                        .process::<f32>(Some(&frame))
                        .map_err(|_| "重采样待分析音频失败")?;
                    state.resampler.output_as::<f32>()
                }
                None => {
                    state
                        .resampler
                        .process::<f32>(None)
                        .map_err(|_| "重采样待分析音频失败")?;
                    let tail = state.resampler.output_as::<f32>();
                    if tail.is_empty() {
                        state.eof = true;
                        break;
                    }
                    tail
                }
            };
            if pcm.is_empty() {
                continue;
            }
            state.pending = pcm.to_vec();
            state.pending_offset = 0;
        }
        let avail_samples = state.pending.len().saturating_sub(state.pending_offset);
        let avail_frames = avail_samples / state.channels;
        if avail_frames == 0 {
            state.pending_offset = state.pending.len();
            continue;
        }
        let mut take_frames = (max_frames - frames_written).min(avail_frames);
        if let Some(rem) = state.remaining_frames {
            take_frames = take_frames.min(rem as usize);
        }
        if take_frames == 0 {
            state.eof = true;
            break;
        }
        let take_samples = take_frames * state.channels;
        let slice = &state.pending[state.pending_offset..state.pending_offset + take_samples];
        match state.format {
            PcmFormat::F32 => {
                for &sample in slice {
                    out.extend_from_slice(&sample.to_le_bytes());
                }
            }
            PcmFormat::I16 => {
                for &sample in slice {
                    let clamped = sample.clamp(-1.0, 1.0);
                    let q = (clamped * i16::MAX as f32).round() as i16;
                    out.extend_from_slice(&q.to_le_bytes());
                }
            }
        }
        state.pending_offset += take_samples;
        frames_written += take_frames;
        if let Some(rem) = state.remaining_frames.as_mut() {
            *rem = rem.saturating_sub(take_frames as u64);
        }
    }

    let eof = state.eof && state.pending_offset >= state.pending.len()
        || state.remaining_frames == Some(0);
    Ok((out, frames_written, eof))
}

fn parse_open_args(args: &Value) -> AppResult<OpenArgs> {
    let key = match args.get("key") {
        None | Some(Value::Null) => None,
        Some(Value::String(k)) if !k.trim().is_empty() && k.len() <= 512 => Some(k.clone()),
        Some(_) => return Err("曲目标识无效".into()),
    };
    let sample_rate = match args.get("sampleRate") {
        None | Some(Value::Null) => 16_000,
        Some(v) => v
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or("sampleRate 必须为正整数")?,
    };
    if !ALLOWED_SAMPLE_RATES.contains(&sample_rate) {
        return Err("sampleRate 仅支持 16000 / 22050 / 44100 / 48000".into());
    }
    let channels = match args.get("channels") {
        None | Some(Value::Null) => 1,
        Some(v) => v
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("channels 必须为 1 或 2")?,
    };
    if channels != 1 && channels != 2 {
        return Err("channels 仅支持 1 或 2".into());
    }
    let format = match args.get("format") {
        None | Some(Value::Null) => PcmFormat::F32,
        Some(Value::String(s)) if s == "f32" => PcmFormat::F32,
        Some(Value::String(s)) if s == "i16" => PcmFormat::I16,
        Some(_) => return Err("format 仅支持 f32 或 i16".into()),
    };
    let start_ms = match args.get("startMs") {
        None | Some(Value::Null) => 0,
        Some(v) => v.as_u64().ok_or("startMs 必须为非负整数")?,
    };
    let end_ms = match args.get("endMs") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_u64().ok_or("endMs 必须为非负整数")?),
    };
    if let Some(end) = end_ms {
        if end < start_ms {
            return Err("endMs 不能小于 startMs".into());
        }
    }
    let quality = match args.get("quality") {
        None | Some(Value::Null) => None,
        Some(Value::String(q)) if !q.trim().is_empty() && q.len() <= 64 => Some(q.clone()),
        Some(_) => return Err("音质参数无效".into()),
    };
    Ok(OpenArgs {
        key,
        sample_rate,
        channels,
        format,
        start_ms,
        end_ms,
        quality,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_open_analysis_arguments() {
        let parsed = parse_open_args(&json!({})).expect("defaults");
        assert_eq!(parsed.sample_rate, 16_000);
        assert_eq!(parsed.channels, 1);
        assert_eq!(parsed.format, PcmFormat::F32);
        assert!(parse_open_args(&json!({ "sampleRate": 96_000 })).is_err());
        assert!(parse_open_args(&json!({ "channels": 6 })).is_err());
        assert!(parse_open_args(&json!({ "format": "u8" })).is_err());
        assert!(parse_open_args(&json!({ "startMs": 10_000, "endMs": 5_000 })).is_err());
    }
}
