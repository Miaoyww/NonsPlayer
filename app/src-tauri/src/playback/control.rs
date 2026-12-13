use serde::{Deserialize, Serialize};
#[cfg(target_os = "android")]
use tauri::Emitter;

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Control {
    pub serial: u64,
    pub source: Option<String>,
    pub seek_id: u64,
    pub position_ms: u64,
    pub start_ms: u64,
    pub end_ms: Option<u64>,
    pub playing: bool,
    pub volume: f64,
    pub fades: bool,
    pub crossfade_ms: u32,
    pub device_id: Option<String>,
    pub next: Option<NextSource>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NextSource {
    pub source: String,
    pub start_ms: u64,
    pub end_ms: Option<u64>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Feedback {
    pub serial: u64,
    pub sequence: u64,
    pub kind: FeedbackKind,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub error: Option<String>,
    #[serde(default)]
    pub retryable: bool,
    pub next_source: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum FeedbackKind {
    Playing,
    Paused,
    Buffering,
    Progress,
    Ended,
    Error,
    Stopped,
    Transition,
    TransitionEnd,
    HandoffReady,
    PreloadError,
    DeviceDefault,
    OutputStalled,
    #[cfg(not(target_os = "android"))]
    DeviceError,
}

#[cfg(target_os = "android")]
pub fn emit_web_audio(app: &tauri::AppHandle, control: &Control) -> crate::model::AppResult<()> {
    app.emit_to("main", "web-audio-control", control)
        .map_err(|e| e.to_string())
}
