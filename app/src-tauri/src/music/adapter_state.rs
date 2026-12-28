//! Shared non-credential key/value state store for music adapters (`musicAdapterStateV1:<source>`).
use crate::{
    model::AppResult,
    music::{identity::SourceId, ErrorCode, MusicResult},
    storage::Store,
};
use std::collections::BTreeMap;

pub(crate) const MAX_KEY_BYTES: usize = 64;
pub(crate) const MAX_VALUE_BYTES: usize = 8192;
pub(crate) const MAX_KEYS: usize = 16;
pub(crate) const MAX_TOTAL_BYTES: usize = 65536;

pub(crate) fn setting_name(source: &SourceId) -> String {
    format!("musicAdapterStateV1:{}", source.as_str())
}

pub(crate) fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= MAX_KEY_BYTES
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

pub(crate) fn read(store: &Store, source: &SourceId, key: &str) -> AppResult<Option<String>> {
    if !valid_key(key) {
        return Err("permissionDenied".into());
    }
    let map = load_map(store, source, "adapter.state_read_decode")?;
    Ok(map.get(key).cloned())
}

pub(crate) fn write(
    store: &Store,
    source: &SourceId,
    key: &str,
    value: &str,
    check: impl Fn() -> AppResult<()>,
) -> AppResult<()> {
    if !valid_key(key) || value.len() > MAX_VALUE_BYTES {
        return Err("permissionDenied".into());
    }
    check()?;
    let name = setting_name(source);
    let previous = store.setting(&name)?;
    let mut map = decode_map(previous.as_deref(), "adapter.state_write_decode")?;
    map.insert(key.to_owned(), value.to_owned());
    let encoded = serde_json::to_string(&map)
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("adapter.state_write_encode", error);
        })
        .map_err(|_| "状态编码失败")?;
    if map.len() > MAX_KEYS || encoded.len() > MAX_TOTAL_BYTES {
        return Err("适配器状态超过额度".into());
    }
    store.set_setting(&name, &encoded)?;
    if let Err(error) = check() {
        let _ = store
            .set_setting(&name, previous.as_deref().unwrap_or("{}"))
            .inspect_err(|rollback| {
                crate::infrastructure::diagnostics::warn("adapter.state_write_rollback", rollback);
            });
        return Err(error);
    }
    Ok(())
}

fn load_map(
    store: &Store,
    source: &SourceId,
    operation: &'static str,
) -> AppResult<BTreeMap<String, String>> {
    let raw = store.setting(&setting_name(source))?;
    decode_map(raw.as_deref(), operation)
}

fn decode_map(raw: Option<&str>, operation: &'static str) -> AppResult<BTreeMap<String, String>> {
    raw.map(|text| {
        serde_json::from_str(text)
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn(operation, error);
            })
            .map_err(|_| String::from("适配器状态损坏"))
    })
    .transpose()
    .map(Option::unwrap_or_default)
}

pub(crate) fn map_error(error: &str) -> ErrorCode {
    match error {
        "permissionDenied" => ErrorCode::PermissionDenied,
        "sourceUnavailable" => ErrorCode::SourceUnavailable,
        "staleContext" => ErrorCode::StaleContext,
        "invalidData" => ErrorCode::InvalidData,
        _ => ErrorCode::Internal,
    }
}

pub(crate) fn to_music_result<T>(result: AppResult<T>) -> MusicResult<T> {
    result.map_err(|error| map_error(&error).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> SourceId {
        SourceId::try_from("netease".to_owned()).unwrap()
    }

    #[test]
    fn enforces_key_value_and_quota_limits() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("state.sqlite3")).unwrap();
        let s = source();

        assert!(read(&store, &s, "bad_key").is_err());
        assert!(write(&store, &s, "bad_key", "v", || Ok(())).is_err());
        assert!(write(
            &store,
            &s,
            "device-id",
            &"x".repeat(MAX_VALUE_BYTES + 1),
            || Ok(())
        )
        .is_err());

        write(&store, &s, "device-id", "abc-123", || Ok(())).unwrap();
        assert_eq!(
            read(&store, &s, "device-id").unwrap().as_deref(),
            Some("abc-123")
        );

        for i in 1..MAX_KEYS {
            write(&store, &s, &format!("k-{i}"), "ok", || Ok(())).unwrap();
        }
        assert!(write(&store, &s, "k-overflow", "nope", || Ok(())).is_err());
    }

    #[test]
    fn rolls_back_write_when_context_becomes_stale() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("state.sqlite3")).unwrap();
        let s = source();
        write(&store, &s, "device-id", "old", || Ok(())).unwrap();

        let calls = std::sync::atomic::AtomicUsize::new(0);
        let result = write(&store, &s, "device-id", "new", || {
            if calls.fetch_add(1, std::sync::atomic::Ordering::AcqRel) == 0 {
                Ok(())
            } else {
                Err("staleContext".into())
            }
        });
        assert!(result.is_err());
        assert_eq!(
            read(&store, &s, "device-id").unwrap().as_deref(),
            Some("old")
        );
    }
}
