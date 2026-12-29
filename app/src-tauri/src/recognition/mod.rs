//! 听歌识曲：系统音频采集 → 网易云 AFP / Shazam 双引擎识别 → 适配器元数据匹配。
//!
//! 采集最多 12 秒，在 3.5、6.5、9.5 秒渐进探测；9.5 秒起允许一次 Shazam 兜底；
//! 采集结束后用完整片段复测，仍未命中再以尾部 6 秒复测网易云。

mod afp;
mod capture;
mod dsp;
mod matching;
mod shazam;
mod types;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::model::{AppResult, PlaybackStatus};
use crate::music::identity::{EntityKind, EntityRef, OpaqueId, SourceId};
use crate::player::Command;

use types::{RecognitionResult, RecognizedMetadata};

const CAPTURE_MS: u64 = 12_000;
const SAMPLE_RATE: usize = 16_000;
/// 首轮探测阈值（3.5 秒，对应网易云 3/4 秒档位）。
const PROBE_START_SAMPLES: usize = SAMPLE_RATE * 3 + SAMPLE_RATE / 2;
/// 后续探测间隔（3 秒：3.5 → 6.5 → 9.5 秒）。
const PROBE_STEP_SAMPLES: usize = SAMPLE_RATE * 3;
const EVENT_NAME: &str = "recognition-event";
/// 用户取消识别时的错误文本，命令边界会转换为 `cancelled` 错误码。
pub(crate) const CANCELLED_MESSAGE: &str = "已取消识别";

/// 识别命令错误：取消归为 `cancelled`，其余失败保留原文。
#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecognitionError {
    code: &'static str,
    message: String,
}

impl From<String> for RecognitionError {
    fn from(message: String) -> Self {
        Self {
            code: if message == CANCELLED_MESSAGE {
                "cancelled"
            } else {
                "exception"
            },
            message,
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RecognitionEvent {
    phase: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    level: Option<f32>,
}

fn emit_event(app: &AppHandle, phase: &'static str, level: Option<f32>) {
    let _ = app
        .emit(EVENT_NAME, RecognitionEvent { phase, level })
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("recognition.emit", error);
        });
}

/// 识别会话状态：取消旧会话并推进代次。
pub(crate) struct RecognitionService {
    generation: AtomicU64,
    active: Mutex<Option<Arc<AtomicBool>>>,
    http: Arc<crate::infrastructure::http::Http>,
}

impl RecognitionService {
    pub(crate) fn new(http: Arc<crate::infrastructure::http::Http>) -> Self {
        Self {
            generation: AtomicU64::new(0),
            active: Mutex::new(None),
            http,
        }
    }

    fn begin(&self) -> (u64, Arc<AtomicBool>) {
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let stop = Arc::new(AtomicBool::new(false));
        match self.active.lock() {
            Ok(mut active) => {
                if let Some(previous) = active.replace(Arc::clone(&stop)) {
                    previous.store(true, Ordering::Release);
                }
            }
            Err(error) => {
                crate::infrastructure::diagnostics::warn("recognition.session.begin", error);
            }
        }
        (generation, stop)
    }

    pub(crate) fn cancel(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        match self.active.lock() {
            Ok(mut active) => {
                if let Some(flag) = active.take() {
                    flag.store(true, Ordering::Release);
                }
            }
            Err(error) => {
                crate::infrastructure::diagnostics::warn("recognition.session.cancel", error);
            }
        }
    }

    fn finish(&self, stop: &Arc<AtomicBool>) {
        if let Ok(mut active) = self.active.lock() {
            if active
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, stop))
            {
                *active = None;
            }
        }
    }
}

/// 会话期间暂停自身播放，结束（含取消与失败）后恢复。
struct PlaybackGuard {
    player: Arc<crate::player::Player>,
    resume: bool,
}

impl Drop for PlaybackGuard {
    fn drop(&mut self) {
        if !self.resume {
            return;
        }
        if let Err(error) = self.player.send(Command::Resume) {
            crate::infrastructure::diagnostics::warn("recognition.playback.resume", error);
        }
    }
}

struct EngineHit {
    meta: RecognizedMetadata,
    direct: Option<EntityRef>,
}

fn netease_reference(song_id: i64) -> Option<EntityRef> {
    let source = SourceId::try_from("netease".to_owned()).ok()?;
    let id = OpaqueId::try_from(song_id.to_string()).ok()?;
    Some(EntityRef {
        source,
        kind: EntityKind::Track,
        id,
    })
}

/// 当前平台是否支持听歌识曲。
#[tauri::command]
pub(crate) async fn recognize_supported() -> AppResult<bool> {
    tauri::async_runtime::spawn_blocking(capture::supported)
        .await
        .map_err(|error| {
            crate::infrastructure::diagnostics::warn("recognition.supported.join", error);
            "读取平台能力失败".to_string()
        })
}

/// 取消当前识别会话。
#[tauri::command]
pub(crate) fn recognize_cancel(backend: State<'_, crate::application::Backend>) -> AppResult<()> {
    backend.recognition.cancel();
    Ok(())
}

/// 开始一次听歌识曲：最多采集 12 秒，在 3.5、6.5、9.5 秒渐进探测；9.5 秒起允许一次
/// Shazam 兜底；采集结束后用完整片段复测，仍未命中再以尾部 6 秒复测网易云。
#[tauri::command]
pub(crate) async fn recognize_start(
    app: AppHandle,
    backend: State<'_, crate::application::Backend>,
) -> Result<RecognitionResult, RecognitionError> {
    start_recognition(app, backend.inner())
        .await
        .map_err(RecognitionError::from)
}

async fn start_recognition(
    app: AppHandle,
    backend: &crate::application::Backend,
) -> AppResult<RecognitionResult> {
    let supported = tauri::async_runtime::spawn_blocking(capture::supported)
        .await
        .map_err(|error| {
            crate::infrastructure::diagnostics::warn("recognition.supported.join", error);
            "读取平台能力失败".to_string()
        })?;
    if !supported {
        return Err("当前系统不支持听歌识曲".into());
    }
    let (generation, stop) = backend.recognition.begin();
    let player = backend.player.clone();
    let was_playing = player
        .snapshot()
        .map(|snapshot| snapshot.status == PlaybackStatus::Playing)
        .unwrap_or(false);
    // Always synchronously pause and release any active WASAPI exclusive handle
    // before opening the Windows WASAPI loopback capture stream.
    if let Err(error) = player.pause_and_release_async().await {
        crate::infrastructure::diagnostics::warn("recognition.playback.pause_release", error);
    }
    let _guard = PlaybackGuard {
        player: player.clone(),
        resume: was_playing,
    };

    let adapters = backend.music.adapters.clone();
    let service = backend.recognition.clone();
    let http = service.http.clone();

    let matched: Arc<Mutex<Option<EngineHit>>> = Arc::new(Mutex::new(None));
    let probe_busy = Arc::new(AtomicBool::new(false));
    let probe_done = Arc::new(tokio::sync::Notify::new());
    let shazam_tried = Arc::new(AtomicBool::new(false));
    let probe_err: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    let capture = {
        let app = app.clone();
        let stop = Arc::clone(&stop);
        let http = http.clone();
        let matched = Arc::clone(&matched);
        let probe_busy = Arc::clone(&probe_busy);
        let probe_done = Arc::clone(&probe_done);
        let shazam_tried = Arc::clone(&shazam_tried);
        let probe_err = Arc::clone(&probe_err);
        tauri::async_runtime::spawn_blocking(move || {
            emit_event(&app, "capturing", None);
            let mut next_probe = PROBE_START_SAMPLES;
            let mut probe_round = 0u32;
            capture::capture_system_audio(
                Duration::from_millis(CAPTURE_MS),
                &stop,
                |level| emit_event(&app, "capturing", Some(level)),
                |samples| {
                    if matched.lock().is_ok_and(|slot| slot.is_some()) {
                        return true;
                    }
                    if samples.len() >= next_probe && !probe_busy.swap(true, Ordering::AcqRel) {
                        probe_round += 1;
                        next_probe += PROBE_STEP_SAMPLES;
                        let allow_shazam =
                            probe_round >= 3 && !shazam_tried.swap(true, Ordering::AcqRel);
                        let snapshot = samples.to_vec();
                        let http = http.clone();
                        let matched = Arc::clone(&matched);
                        let probe_busy = Arc::clone(&probe_busy);
                        let probe_done = Arc::clone(&probe_done);
                        let probe_err = Arc::clone(&probe_err);
                        tauri::async_runtime::spawn(async move {
                            match probe_recognize(&http, &snapshot, allow_shazam).await {
                                Ok(Some(hit)) => {
                                    if let Ok(mut slot) = matched.lock() {
                                        *slot = Some(hit);
                                    }
                                }
                                Ok(None) => {}
                                Err(error) => {
                                    if let Ok(mut slot) = probe_err.lock() {
                                        *slot = Some(error);
                                    }
                                }
                            }
                            probe_busy.store(false, Ordering::Release);
                            probe_done.notify_waiters();
                        });
                    }
                    false
                },
            )
        })
        .await
    };

    let outcome = match capture {
        Ok(Ok(captured)) => {
            finish_recognition(
                &app,
                &adapters,
                &http,
                &matched,
                &probe_busy,
                &probe_done,
                &shazam_tried,
                &probe_err,
                captured,
                &stop,
            )
            .await
        }
        Ok(Err(error)) => Err(error),
        Err(error) => {
            crate::infrastructure::diagnostics::warn("recognition.session.join", error);
            Err("识别任务失败".to_string())
        }
    };
    service.finish(&stop);

    if service.generation.load(Ordering::SeqCst) != generation {
        return Err(CANCELLED_MESSAGE.into());
    }
    outcome
}

#[allow(clippy::too_many_arguments)]
async fn finish_recognition(
    app: &AppHandle,
    adapters: &Arc<crate::music::manager::AdapterManager>,
    http: &crate::infrastructure::http::Http,
    matched: &Arc<Mutex<Option<EngineHit>>>,
    probe_busy: &Arc<AtomicBool>,
    probe_done: &Arc<tokio::sync::Notify>,
    shazam_tried: &Arc<AtomicBool>,
    probe_err: &Arc<Mutex<Option<String>>>,
    captured: capture::CaptureOutcome,
    stop: &Arc<AtomicBool>,
) -> AppResult<RecognitionResult> {
    if stop.load(Ordering::Acquire) && matched.lock().is_ok_and(|slot| slot.is_none()) {
        return Err(CANCELLED_MESSAGE.into());
    }

    let wait_deadline = tokio::time::Instant::now() + Duration::from_millis(2500);
    while probe_busy.load(Ordering::Acquire) {
        if matched.lock().is_ok_and(|slot| slot.is_some()) || stop.load(Ordering::Acquire) {
            break;
        }
        let notified = probe_done.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if !probe_busy.load(Ordering::Acquire) {
            break;
        }
        if tokio::time::timeout_at(wait_deadline, notified)
            .await
            .is_err()
        {
            break;
        }
    }

    let mut last_error = probe_err.lock().ok().and_then(|mut slot| slot.take());
    let mut hit = matched.lock().ok().and_then(|mut slot| slot.take());
    let capture::CaptureOutcome {
        samples_16k: pcm,
        active_ms,
    } = captured;

    if hit.is_none() {
        if stop.load(Ordering::Acquire) {
            return Err(CANCELLED_MESSAGE.into());
        }
        if pcm.len() < SAMPLE_RATE * 2 || active_ms < 800 {
            return Err("未检测到本机播放声音，请先播放歌曲后再试".into());
        }
        emit_event(app, "fingerprinting", None);
        let allow_shazam = !shazam_tried.swap(true, Ordering::AcqRel);
        match probe_recognize(http, &pcm, allow_shazam).await {
            Ok(Some(found)) => hit = Some(found),
            Ok(None) => {}
            Err(error) => last_error = Some(error),
        }
        // 完整片段仍未命中且片段足够长时，用尾部 6 秒（官方 6 秒黄金窗口）复测网易云
        if hit.is_none() && pcm.len() > SAMPLE_RATE * 7 {
            let tail = &pcm[pcm.len() - SAMPLE_RATE * 6..];
            if let Ok(Some(found)) = probe_recognize(http, tail, false).await {
                hit = Some(found);
            }
        }
    }
    if stop.load(Ordering::Acquire) {
        return Err(CANCELLED_MESSAGE.into());
    }
    let hit = match hit {
        Some(hit) => hit,
        None => {
            return Err(last_error.unwrap_or_else(|| {
                "未能识别当前片段，建议换到副歌或人声较清晰的段落再试".to_string()
            }))
        }
    };
    emit_event(app, "matching", None);
    let groups =
        matching::match_sources(Arc::clone(adapters), &hit.meta, hit.direct.as_ref()).await;
    if stop.load(Ordering::Acquire) {
        return Err(CANCELLED_MESSAGE.into());
    }
    Ok(RecognitionResult {
        recognized: hit.meta,
        groups,
    })
}

/// 网易云 AFP 为主引擎，未命中且允许时以 Shazam 兜底。
async fn probe_recognize(
    http: &crate::infrastructure::http::Http,
    samples: &[i16],
    allow_shazam: bool,
) -> Result<Option<EngineHit>, String> {
    let mut afp_error: Option<String> = None;
    match afp::recognize_pcm_16k(http, samples).await {
        Ok(Some(found)) => {
            return Ok(Some(EngineHit {
                direct: found.song_id.and_then(netease_reference),
                meta: found.meta,
            }));
        }
        Ok(None) => {}
        Err(error) => {
            crate::infrastructure::diagnostics::warn("recognition.afp.probe", &error);
            afp_error = Some(error);
        }
    }
    if allow_shazam && !shazam::is_rate_limited() {
        match shazam::recognize_pcm_16k(http, samples).await {
            Ok(Some(meta)) => return Ok(Some(EngineHit { meta, direct: None })),
            Ok(None) => {}
            Err(error) => {
                crate::infrastructure::diagnostics::warn("recognition.shazam.probe", &error);
                if afp_error.is_none() {
                    return Err(error);
                }
            }
        }
    }
    match afp_error {
        Some(error) => Err(error),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_errors_classify_cancellation() {
        let cancelled =
            serde_json::to_value(RecognitionError::from(CANCELLED_MESSAGE.to_string())).unwrap();
        assert_eq!(cancelled["code"], "cancelled");
        assert_eq!(cancelled["message"], CANCELLED_MESSAGE);

        let failed = serde_json::to_value(RecognitionError::from(
            "未能识别当前片段，建议换到副歌或人声较清晰的段落再试".to_string(),
        ))
        .unwrap();
        assert_eq!(failed["code"], "exception");
        assert_eq!(
            failed["message"],
            "未能识别当前片段，建议换到副歌或人声较清晰的段落再试"
        );
    }
}
