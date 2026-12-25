//! Android 系统音频采集桥：调用 Kotlin 插件完成授权、采集与结果轮询。

use crate::model::AppResult;

fn call(method: &str, args: serde_json::Value) -> AppResult<serde_json::Value> {
    super::HANDLE
        .get()
        .ok_or("Android 识别能力未初始化")?
        .run_mobile_plugin::<serde_json::Value>(method, args)
        .map_err(|error| error.to_string())
}

pub(crate) fn supported() -> bool {
    call("recognitionSupported", serde_json::json!({}))
        .ok()
        .and_then(|value| value["supported"].as_bool())
        .unwrap_or(false)
}

pub(crate) fn start(duration_ms: u64) -> AppResult<()> {
    call(
        "recognitionStart",
        serde_json::json!({ "durationMs": duration_ms }),
    )
    .map(|_| ())
}

pub(crate) struct PollStatus {
    pub(crate) done: bool,
    pub(crate) level: Option<f32>,
    pub(crate) cancelled: bool,
    pub(crate) error: Option<String>,
    pub(crate) sample_rate: Option<u32>,
}

pub(crate) fn poll() -> AppResult<PollStatus> {
    let value = call("recognitionPoll", serde_json::json!({}))?;
    Ok(PollStatus {
        done: value["done"].as_bool().unwrap_or(false),
        level: value["level"].as_f64().map(|level| level as f32),
        cancelled: value["cancelled"].as_bool().unwrap_or(false),
        error: value["error"].as_str().map(str::to_owned),
        sample_rate: value["sampleRate"].as_u64().map(|rate| rate as u32),
    })
}

/// 读取自上次调用以来新增的 PCM（16-bit LE），返回 Base64 文本。
pub(crate) fn read() -> AppResult<String> {
    let value = call("recognitionRead", serde_json::json!({}))?;
    Ok(value["data"].as_str().unwrap_or("").to_owned())
}

pub(crate) fn stop() -> AppResult<()> {
    call("recognitionStop", serde_json::json!({})).map(|_| ())
}
