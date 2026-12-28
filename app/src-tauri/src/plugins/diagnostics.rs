//! Diagnostics from recovered guest failures share the host's bounded, redacted sink
//! and per-plugin in-memory diagnostic ring buffers.
use crate::model::AppResult;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MAX_ENTRIES_PER_PLUGIN: usize = 300;
const MAX_BYTES_PER_PLUGIN: usize = 256 * 1024;
const MAX_MESSAGE_CHARS: usize = 2048;

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PluginDiagnosticEntry {
    pub timestamp_ms: i64,
    pub kind: String,
    pub level: String,
    pub operation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub ok: bool,
    pub message: String,
    pub count: u32,
}

impl PluginDiagnosticEntry {
    fn approx_bytes(&self) -> usize {
        self.kind.len() + self.level.len() + self.operation.len() + self.message.len() + 48
    }

    fn same_signature(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.level == other.level
            && self.operation == other.operation
            && self.ok == other.ok
            && self.message == other.message
    }
}

#[derive(Default)]
struct PluginLogRing {
    entries: VecDeque<PluginDiagnosticEntry>,
    bytes: usize,
}

impl PluginLogRing {
    fn push(&mut self, entry: PluginDiagnosticEntry) {
        if let Some(last) = self.entries.back_mut() {
            if last.same_signature(&entry) {
                last.count = last.count.saturating_add(1);
                last.timestamp_ms = entry.timestamp_ms;
                last.duration_ms = entry.duration_ms;
                return;
            }
        }
        let size = entry.approx_bytes();
        self.entries.push_back(entry);
        self.bytes = self.bytes.saturating_add(size);
        while self.entries.len() > MAX_ENTRIES_PER_PLUGIN
            || (self.bytes > MAX_BYTES_PER_PLUGIN && self.entries.len() > 1)
        {
            if let Some(removed) = self.entries.pop_front() {
                self.bytes = self.bytes.saturating_sub(removed.approx_bytes());
            }
        }
    }
}

#[derive(Default)]
pub struct PluginDiagnostics {
    rings: Mutex<BTreeMap<String, PluginLogRing>>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn sanitize_message(raw: &str) -> String {
    let redacted = crate::infrastructure::diagnostics::redact(raw);
    if redacted.chars().count() > MAX_MESSAGE_CHARS {
        let mut trimmed: String = redacted.chars().take(MAX_MESSAGE_CHARS).collect();
        trimmed.push('…');
        trimmed
    } else {
        redacted
    }
}

impl PluginDiagnostics {
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &self,
        plugin_id: &str,
        kind: &str,
        level: &str,
        operation: &str,
        duration_ms: Option<u64>,
        ok: bool,
        message: &str,
    ) {
        let entry = PluginDiagnosticEntry {
            timestamp_ms: now_ms(),
            kind: kind.to_owned(),
            level: level.to_owned(),
            operation: crate::infrastructure::diagnostics::redact(operation),
            duration_ms,
            ok,
            message: sanitize_message(message),
            count: 1,
        };
        if let Ok(mut rings) = self.rings.lock() {
            rings.entry(plugin_id.to_owned()).or_default().push(entry);
        }
    }

    pub fn list(&self, plugin_id: &str) -> AppResult<Vec<PluginDiagnosticEntry>> {
        let rings = self
            .rings
            .lock()
            .map_err(|_| "插件诊断日志不可用".to_owned())?;
        Ok(rings
            .get(plugin_id)
            .map(|ring| ring.entries.iter().cloned().collect())
            .unwrap_or_default())
    }

    pub fn clear(&self, plugin_id: &str) -> AppResult<()> {
        let mut rings = self
            .rings
            .lock()
            .map_err(|_| "插件诊断日志不可用".to_owned())?;
        rings.remove(plugin_id);
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    operation: String,
    message: String,
}

pub(super) fn report(
    id: &str,
    budget: &Mutex<(Instant, usize)>,
    store: &PluginDiagnostics,
    args: serde_json::Value,
) -> AppResult<()> {
    let entry: Entry = serde_json::from_value(args).map_err(|_| "invalidData")?;
    if entry.operation.is_empty()
        || entry.operation.len() > 64
        || !entry
            .operation
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        || entry.message.len() > 4096
    {
        return Err("invalidData".into());
    }
    let mut budget = budget.lock().map_err(|_| "internal")?;
    if budget.0.elapsed() >= Duration::from_secs(1) {
        *budget = (Instant::now(), 0);
    }
    if budget.1 >= 16 {
        return Err("rateLimited".into());
    }
    budget.1 += 1;
    let redacted = crate::infrastructure::diagnostics::redact(&entry.message);
    log::warn!(target: "nons::plugin", "plugin={id} operation={} reason={redacted}", entry.operation);
    store.record(
        id,
        "report",
        "warn",
        &entry.operation,
        None,
        false,
        &redacted,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn guest_diagnostics_enforce_payload_and_rate_limits() {
        let budget = Mutex::new((Instant::now(), 0));
        let store = PluginDiagnostics::default();
        for args in [
            json!({"operation":"parse", "message":"x".repeat(4097)}),
            json!({"operation":"parse\nforged", "message":"failed"}),
            json!({"operation":"parse", "message":"failed", "payload":"private"}),
        ] {
            assert_eq!(
                report("fixture", &budget, &store, args).unwrap_err(),
                "invalidData"
            );
        }
        for _ in 0..16 {
            report(
                "fixture",
                &budget,
                &store,
                json!({"operation":"parse", "message":"invalid response at line 1"}),
            )
            .unwrap();
        }
        assert_eq!(
            report(
                "fixture",
                &budget,
                &store,
                json!({"operation":"parse", "message":"failed"})
            )
            .unwrap_err(),
            "rateLimited"
        );
        // 16 consecutive identical reports coalesce into a single entry with count = 16.
        let entries = store.list("fixture").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].count, 16);

        *budget.lock().unwrap() = (Instant::now() - Duration::from_secs(2), 16);
        report(
            "fixture",
            &budget,
            &store,
            json!({"operation":"parse", "message":"recovered"}),
        )
        .unwrap();
        assert_eq!(store.list("fixture").unwrap().len(), 2);
    }

    #[test]
    fn per_plugin_ring_enforces_entry_and_byte_caps_and_clears_independently() {
        let store = PluginDiagnostics::default();
        for index in 0..(MAX_ENTRIES_PER_PLUGIN + 40) {
            store.record(
                "alpha",
                "call",
                "info",
                &format!("op-{index}"),
                Some(index as u64),
                true,
                "",
            );
        }
        store.record("beta", "lifecycle", "info", "load", Some(5), true, "ok");

        let alpha = store.list("alpha").unwrap();
        assert_eq!(alpha.len(), MAX_ENTRIES_PER_PLUGIN);
        assert_eq!(alpha.first().unwrap().operation, "op-40");
        assert_eq!(alpha.last().unwrap().operation, "op-339");

        store.clear("alpha").unwrap();
        assert!(store.list("alpha").unwrap().is_empty());
        assert_eq!(store.list("beta").unwrap().len(), 1);
    }
}
