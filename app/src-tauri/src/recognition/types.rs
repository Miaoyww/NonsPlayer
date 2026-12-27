//! 听歌识曲共享数据类型。

use serde::Serialize;

use crate::music::identity::MusicTrack;

/// 识别出的曲目元数据。
#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecognizedMetadata {
    pub title: String,
    pub artist: String,
    pub album: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
}

/// 单个音乐来源的候选曲目。
#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecognitionGroup {
    pub source: String,
    pub display_name: String,
    pub tracks: Vec<MusicTrack>,
}

/// 一次识别的最终结果。
#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecognitionResult {
    pub recognized: RecognizedMetadata,
    pub groups: Vec<RecognitionGroup>,
}
