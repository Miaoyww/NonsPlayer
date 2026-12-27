//! Unified structured application error contract for Tauri IPC and internal boundaries.

use serde::Serialize;

/// Domain-structured application error serialized with `{ "code": "...", "detail": ... }`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type, thiserror::Error)]
#[serde(tag = "code", content = "detail", rename_all = "camelCase")]
pub enum AppError {
    #[error("{0}")]
    QueueChanged(String),
    #[error("{0}")]
    TrackNotInQueue(String),
    #[error("{0}")]
    Busy(String),
    #[error("{0}")]
    Unavailable(String),
    #[error("{0}")]
    Unsupported(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    InvalidInput(String),
    #[error("{0}")]
    PermissionDenied(String),
    #[error("{0}")]
    Storage(String),
    #[error("{0}")]
    Network(String),
    #[error("{0}")]
    Music(#[from] crate::music::MusicError),
    #[error("{0}")]
    Playback(String),
    #[error("{0}")]
    Internal(String),
}

pub type TypedResult<T> = Result<T, AppError>;

impl From<String> for AppError {
    fn from(message: String) -> Self {
        Self::Internal(message)
    }
}

impl From<&str> for AppError {
    fn from(message: &str) -> Self {
        Self::Internal(message.to_owned())
    }
}

impl From<crate::music::ErrorCode> for AppError {
    fn from(code: crate::music::ErrorCode) -> Self {
        Self::Music(code.into())
    }
}

impl From<rusqlite::Error> for AppError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error.to_string())
    }
}

impl From<std::io::Error> for AppError {
    fn from(error: std::io::Error) -> Self {
        Self::Storage(error.to_string())
    }
}

impl From<serde_json::Error> for AppError {
    fn from(error: serde_json::Error) -> Self {
        Self::InvalidInput(error.to_string())
    }
}

impl From<AppError> for String {
    fn from(error: AppError) -> Self {
        error.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_tagged_variants_and_music_errors_consistently() {
        let queue_changed = serde_json::to_value(AppError::QueueChanged("stale".into())).unwrap();
        assert_eq!(
            queue_changed,
            serde_json::json!({"code": "queueChanged", "detail": "stale"})
        );

        let music =
            serde_json::to_value(AppError::from(crate::music::ErrorCode::NotFound)).unwrap();
        assert_eq!(
            music,
            serde_json::json!({
                "code": "music",
                "detail": {"code": "notFound", "retryAfterMs": null}
            })
        );

        let bridge = AppError::from("legacy failure");
        assert_eq!(bridge, AppError::Internal("legacy failure".into()));
        assert_eq!(String::from(bridge), "legacy failure");
    }
}
