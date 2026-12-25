//! 听歌识曲：系统音频采集 → 网易云 AFP / Shazam 双引擎识别 → 适配器元数据匹配。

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

const CAPTURE_MS: u64 = 8_000;
const WINDOW_SECONDS: usize = 3;
const STEP_SECONDS: usize = 1;
const SAMPLE_RATE: usize = 16_000;
const EVENT_NAME: &str = "recognition-event";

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
}

impl RecognitionService {
    pub(crate) fn new() -> Self {
        Self {
            generation: AtomicU64::new(0),
            active: Mutex::new(None),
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

/// 开始一次听歌识曲：采集 8 秒，3 秒窗口 / 1 秒步长滑窗，命中首个有候选的窗口即停。
#[tauri::command]
pub(crate) async fn recognize_start(
    app: AppHandle,
    backend: State<'_, crate::application::Backend>,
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
    if was_playing {
        if let Err(error) = player.send(Command::Pause) {
            crate::infrastructure::diagnostics::warn("recognition.playback.pause", error);
        }
    }
    let _guard = PlaybackGuard {
        player: player.clone(),
        resume: was_playing,
    };

    let adapters = backend.music.adapters.clone();
    let service = backend.recognition.clone();
    let capture_app = app.clone();
    let stop_flag = Arc::clone(&stop);
    let joined =
        tauri::async_runtime::spawn_blocking(move || capture_samples(&capture_app, &stop_flag))
            .await;
    let outcome = match joined {
        Ok(Ok(_)) if stop.load(Ordering::Acquire) => Err("已取消识别".to_string()),
        Ok(Ok(samples)) => identify_and_match(&app, &adapters, samples, &stop).await,
        Ok(Err(error)) => Err(error),
        Err(error) => {
            crate::infrastructure::diagnostics::warn("recognition.session.join", error);
            Err("识别任务失败".to_string())
        }
    };
    service.finish(&stop);

    if service.generation.load(Ordering::SeqCst) != generation {
        return Err("已取消识别".into());
    }
    outcome
}

fn capture_samples(app: &AppHandle, stop: &Arc<AtomicBool>) -> AppResult<Vec<i16>> {
    emit_event(app, "capturing", None);
    let captured =
        capture::capture_system_audio(Duration::from_millis(CAPTURE_MS), stop, |level| {
            emit_event(app, "capturing", Some(level))
        })?;
    Ok(captured.samples_16k)
}

async fn identify_and_match(
    app: &AppHandle,
    adapters: &Arc<crate::music::manager::AdapterManager>,
    samples: Vec<i16>,
    stop: &Arc<AtomicBool>,
) -> AppResult<RecognitionResult> {
    let window_samples = SAMPLE_RATE * WINDOW_SECONDS;
    let step_samples = SAMPLE_RATE * STEP_SECONDS;
    if samples.len() < window_samples {
        return Err("采集到的音频过短".into());
    }

    emit_event(app, "fingerprinting", None);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|error| {
            crate::infrastructure::diagnostics::warn("recognition.http.client", error);
            "无法初始化识别网络客户端".to_string()
        })?;

    let mut hit: Option<EngineHit> = None;
    let mut start = 0usize;
    while start + window_samples <= samples.len() {
        if stop.load(Ordering::Acquire) {
            return Err("已取消识别".into());
        }
        let window = &samples[start..start + window_samples];
        match afp::recognize_pcm_16k(&client, window).await {
            Ok(Some(found)) => {
                hit = Some(EngineHit {
                    direct: found.song_id.and_then(netease_reference),
                    meta: found.meta,
                });
                break;
            }
            Ok(None) => {}
            Err(error) => {
                crate::infrastructure::diagnostics::warn("recognition.afp.window", error);
            }
        }
        start += step_samples;
    }

    if hit.is_none() && !stop.load(Ordering::Acquire) && !shazam::is_rate_limited() {
        emit_event(app, "fingerprinting", None);
        match shazam::recognize_pcm_16k(&client, &samples).await {
            Ok(Some(meta)) => hit = Some(EngineHit { meta, direct: None }),
            Ok(None) => {}
            Err(error) => {
                crate::infrastructure::diagnostics::warn("recognition.shazam", error);
            }
        }
    }
    if stop.load(Ordering::Acquire) {
        return Err("已取消识别".into());
    }

    let hit =
        hit.ok_or_else(|| "未能识别当前片段，建议换到副歌或人声较清晰的段落再试".to_string())?;
    emit_event(app, "matching", None);
    let groups =
        matching::match_sources(Arc::clone(adapters), &hit.meta, hit.direct.as_ref()).await;
    if stop.load(Ordering::Acquire) {
        return Err("已取消识别".into());
    }
    Ok(RecognitionResult {
        recognized: hit.meta,
        groups,
    })
}
