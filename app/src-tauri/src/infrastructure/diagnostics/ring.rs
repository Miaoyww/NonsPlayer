//! Bounded, redacted per-extension in-memory diagnostic ring buffers.
use crate::model::AppResult;
use serde::Serialize;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_ENTRIES_PER_ITEM: usize = 300;
const MAX_BYTES_PER_ITEM: usize = 256 * 1024;
const MAX_MESSAGE_CHARS: usize = 2048;

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticEntry {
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

impl DiagnosticEntry {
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
struct DiagnosticRing {
    entries: VecDeque<DiagnosticEntry>,
    bytes: usize,
}

impl DiagnosticRing {
    fn push(&mut self, entry: DiagnosticEntry) {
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
        while self.entries.len() > MAX_ENTRIES_PER_ITEM
            || (self.bytes > MAX_BYTES_PER_ITEM && self.entries.len() > 1)
        {
            if let Some(removed) = self.entries.pop_front() {
                self.bytes = self.bytes.saturating_sub(removed.approx_bytes());
            }
        }
    }
}

#[derive(Default)]
pub struct DiagnosticStore {
    rings: Mutex<BTreeMap<String, DiagnosticRing>>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn sanitize_message(raw: &str) -> String {
    let redacted = super::redact(raw);
    if redacted.chars().count() > MAX_MESSAGE_CHARS {
        let mut trimmed: String = redacted.chars().take(MAX_MESSAGE_CHARS).collect();
        trimmed.push('…');
        trimmed
    } else {
        redacted
    }
}

impl DiagnosticStore {
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &self,
        id: &str,
        kind: &str,
        level: &str,
        operation: &str,
        duration_ms: Option<u64>,
        ok: bool,
        message: &str,
    ) {
        let entry = DiagnosticEntry {
            timestamp_ms: now_ms(),
            kind: kind.to_owned(),
            level: level.to_owned(),
            operation: super::redact(operation),
            duration_ms,
            ok,
            message: sanitize_message(message),
            count: 1,
        };
        if let Ok(mut rings) = self.rings.lock() {
            rings.entry(id.to_owned()).or_default().push(entry);
        }
    }

    pub fn list(&self, id: &str) -> AppResult<Vec<DiagnosticEntry>> {
        let rings = self.rings.lock().map_err(|_| "诊断日志不可用".to_owned())?;
        Ok(rings
            .get(id)
            .map(|ring| ring.entries.iter().cloned().collect())
            .unwrap_or_default())
    }

    pub fn clear(&self, id: &str) -> AppResult<()> {
        let mut rings = self.rings.lock().map_err(|_| "诊断日志不可用".to_owned())?;
        rings.remove(id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_enforces_entry_cap_coalesces_duplicates_and_clears_independently() {
        let store = DiagnosticStore::default();
        for index in 0..(MAX_ENTRIES_PER_ITEM + 40) {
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
        store.record("beta", "lifecycle", "info", "load", Some(8), true, "ok");

        let alpha = store.list("alpha").unwrap();
        assert_eq!(alpha.len(), MAX_ENTRIES_PER_ITEM);
        assert_eq!(alpha.first().unwrap().operation, "op-40");
        assert_eq!(alpha.last().unwrap().operation, "op-339");

        let beta = store.list("beta").unwrap();
        assert_eq!(beta.len(), 1);
        assert_eq!(beta[0].count, 2);
        assert_eq!(beta[0].duration_ms, Some(8));

        store.clear("alpha").unwrap();
        assert!(store.list("alpha").unwrap().is_empty());
        assert_eq!(store.list("beta").unwrap().len(), 1);
    }

    #[test]
    fn ring_redacts_urls_and_bounds_long_messages() {
        let store = DiagnosticStore::default();
        let long = format!("https://example.com/secret?token=abc {}", "x".repeat(3000));
        store.record(
            "alpha",
            "host",
            "warn",
            "http.request",
            Some(12),
            false,
            &long,
        );
        let entry = store.list("alpha").unwrap().pop().unwrap();
        assert!(!entry.message.contains("token=abc"));
        assert!(entry.message.chars().count() <= MAX_MESSAGE_CHARS + 1);
    }
}
