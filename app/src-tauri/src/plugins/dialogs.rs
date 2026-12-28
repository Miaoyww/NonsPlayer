//! Lightweight plugin UI capabilities (`ui.toast`, `ui.dialog`, `ui.open-url`)
//! requiring no separate frontend bundle and always attributing plugin source identity.
use super::capability::Context;
use crate::model::AppResult;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
};
use tauri::Emitter;
use tokio::sync::oneshot;

const MAX_TOAST_CHARS: usize = 256;
const MAX_TITLE_CHARS: usize = 80;
const MAX_MESSAGE_CHARS: usize = 1000;
const MAX_BUTTON_CHARS: usize = 24;
const MAX_URL_CHARS: usize = 2048;
const PER_PLUGIN_QUEUED: usize = 2;
const GLOBAL_QUEUED: usize = 5;

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PluginDialogView {
    pub id: u64,
    pub plugin_id: String,
    pub plugin_name: String,
    pub title: String,
    pub message: Option<String>,
    pub confirm_text: Option<String>,
    pub cancel_text: Option<String>,
    pub danger: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ToastArgs {
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct DialogArgs {
    title: String,
    message: Option<String>,
    confirm_text: Option<String>,
    cancel_text: Option<String>,
    #[serde(default)]
    danger: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenUrlArgs {
    url: String,
}

struct PendingDialog {
    generation: u64,
    view: PluginDialogView,
    responder: Option<oneshot::Sender<bool>>,
}

impl PendingDialog {
    fn resolve(&mut self, confirmed: bool) {
        if let Some(tx) = self.responder.take() {
            let _ = tx.send(confirmed);
        }
    }
}

#[derive(Default)]
struct QueueState {
    active: Option<PendingDialog>,
    queued: VecDeque<PendingDialog>,
}

impl QueueState {
    fn promote_next(&mut self) -> bool {
        if self.active.is_none() {
            self.active = self.queued.pop_front();
            return self.active.is_some();
        }
        false
    }
}

pub struct Dialogs {
    next_id: AtomicU64,
    state: Mutex<QueueState>,
}

impl Default for Dialogs {
    fn default() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            state: Mutex::new(QueueState::default()),
        }
    }
}

pub(crate) fn validate_external_url(raw: &str) -> AppResult<url::Url> {
    if raw.is_empty()
        || raw.chars().count() > MAX_URL_CHARS
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("外部链接无效或超过长度限制".into());
    }
    let parsed = url::Url::parse(raw).map_err(|_| "外部链接格式无效")?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err("仅支持打开 http 或 https 外部链接".into());
    }
    Ok(parsed)
}

fn validate_dialog_args(args: &Value) -> AppResult<DialogArgs> {
    let parsed: DialogArgs = serde_json::from_value(args.clone())
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("plugins.ui.dialog.parse", error);
        })
        .map_err(|_| "确认弹窗参数无效")?;
    if parsed.title.trim().is_empty() || parsed.title.chars().count() > MAX_TITLE_CHARS {
        return Err("确认弹窗标题须为 1 至 80 个字符的非空文本".into());
    }
    if let Some(message) = &parsed.message {
        if message.chars().count() > MAX_MESSAGE_CHARS {
            return Err("确认弹窗正文超过 1000 个字符上限".into());
        }
    }
    for (field, label) in [
        (&parsed.confirm_text, "确认按钮文字"),
        (&parsed.cancel_text, "取消按钮文字"),
    ] {
        if let Some(text) = field {
            if text.trim().is_empty() || text.chars().count() > MAX_BUTTON_CHARS {
                return Err(format!("{label}须为 1 至 24 个字符的非空文本"));
            }
        }
    }
    Ok(parsed)
}

impl Dialogs {
    pub fn toast(&self, context: &Context, args: &Value) -> AppResult<Value> {
        context.check(None)?;
        let parsed: ToastArgs = serde_json::from_value(args.clone())
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("plugins.ui.toast.parse", error);
            })
            .map_err(|_| "提示参数无效")?;
        let trimmed = parsed.text.trim();
        if trimmed.is_empty() || trimmed.chars().count() > MAX_TOAST_CHARS {
            return Err("提示文本须为 1 至 256 个字符的非空文本".into());
        }
        let attributed = format!("{} · {}", context.name, trimmed);
        context
            .app
            .emit("playback-notice", attributed)
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("plugins.ui.toast.emit", error);
            })
            .map_err(|e| e.to_string())?;
        Ok(Value::Null)
    }

    pub fn open_url(&self, context: &Context, args: &Value) -> AppResult<Value> {
        context.check(None)?;
        let parsed: OpenUrlArgs = serde_json::from_value(args.clone())
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("plugins.ui.open_url.parse", error);
            })
            .map_err(|_| "外部链接参数无效")?;
        let url = validate_external_url(&parsed.url)?;
        tauri_plugin_opener::OpenerExt::opener(&context.app)
            .open_url(url.as_str(), None::<&str>)
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("plugins.ui.open_url.open", error);
            })
            .map_err(|e| format!("打开外部链接失败：{e}"))?;
        Ok(Value::Null)
    }

    pub async fn dialog(&self, context: &Context, args: &Value) -> AppResult<Value> {
        context.check(None)?;
        let parsed = validate_dialog_args(args)?;
        let (id, rx) = self.enqueue(&context.id, &context.name, context.generation, parsed)?;
        let _ = context
            .app
            .emit("plugin-dialog-changed", ())
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("plugins.ui.dialog.emit", error);
            });
        let confirmed = tokio::select! {
            _ = context.cancel.cancelled() => {
                self.cancel_id(id);
                let _ = context.app.emit("plugin-dialog-changed", ());
                false
            }
            result = rx => result.unwrap_or(false),
        };
        Ok(Value::Bool(confirmed))
    }

    fn enqueue(
        &self,
        plugin_id: &str,
        plugin_name: &str,
        generation: u64,
        args: DialogArgs,
    ) -> AppResult<(u64, oneshot::Receiver<bool>)> {
        let mut state = self
            .state
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("plugins.ui.dialog.lock", error);
            })
            .map_err(|_| "插件弹窗队列不可用")?;
        if state.active.is_some() {
            if state.queued.len() >= GLOBAL_QUEUED {
                return Err("插件确认弹窗排队已达全局上限".into());
            }
            let plugin_queued = state
                .queued
                .iter()
                .filter(|item| item.view.plugin_id == plugin_id)
                .count();
            if plugin_queued >= PER_PLUGIN_QUEUED {
                return Err("该插件的确认弹窗排队已达上限".into());
            }
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        let entry = PendingDialog {
            generation,
            view: PluginDialogView {
                id,
                plugin_id: plugin_id.to_owned(),
                plugin_name: plugin_name.to_owned(),
                title: args.title.trim().to_owned(),
                message: args.message.filter(|m| !m.is_empty()),
                confirm_text: args.confirm_text.map(|s| s.trim().to_owned()),
                cancel_text: args.cancel_text.map(|s| s.trim().to_owned()),
                danger: args.danger,
            },
            responder: Some(tx),
        };
        if state.active.is_none() {
            state.active = Some(entry);
        } else {
            state.queued.push_back(entry);
        }
        Ok((id, rx))
    }

    pub fn current(&self) -> Option<PluginDialogView> {
        self.state
            .lock()
            .ok()
            .and_then(|state| state.active.as_ref().map(|item| item.view.clone()))
    }

    pub fn respond(&self, id: u64, confirmed: bool) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state.active.as_ref().is_some_and(|item| item.view.id == id) {
            if let Some(mut active) = state.active.take() {
                active.resolve(confirmed);
            }
            state.promote_next();
            return true;
        }
        false
    }

    fn cancel_id(&self, id: u64) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.active.as_ref().is_some_and(|item| item.view.id == id) {
            if let Some(mut active) = state.active.take() {
                active.resolve(false);
            }
            state.promote_next();
            return;
        }
        if let Some(pos) = state.queued.iter().position(|item| item.view.id == id) {
            if let Some(mut removed) = state.queued.remove(pos) {
                removed.resolve(false);
            }
        }
    }

    pub fn revoke(&self, plugin: &str, generation: u64) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        let mut changed = false;
        if state
            .active
            .as_ref()
            .is_some_and(|item| item.view.plugin_id == plugin && item.generation == generation)
        {
            if let Some(mut active) = state.active.take() {
                active.resolve(false);
            }
            changed = true;
        }
        let mut remaining = VecDeque::with_capacity(state.queued.len());
        while let Some(mut item) = state.queued.pop_front() {
            if item.view.plugin_id == plugin && item.generation == generation {
                item.resolve(false);
                changed = true;
            } else {
                remaining.push_back(item);
            }
        }
        state.queued = remaining;
        if state.promote_next() {
            changed = true;
        }
        changed
    }

    pub fn shutdown(&self) {
        if let Ok(mut state) = self.state.lock() {
            if let Some(mut active) = state.active.take() {
                active.resolve(false);
            }
            while let Some(mut item) = state.queued.pop_front() {
                item.resolve(false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_external_urls_strictly() {
        assert!(validate_external_url("https://example.com/path?a=1").is_ok());
        assert!(validate_external_url("http://127.0.0.1:8080/test").is_ok());
        for bad in [
            "",
            "file:///C:/Windows/System32/calc.exe",
            "javascript:alert(1)",
            "data:text/html,hi",
            "https://example.com/with space",
            "https://",
        ] {
            assert!(validate_external_url(bad).is_err(), "should reject: {bad}");
        }
    }

    #[test]
    fn dialog_queue_enforces_limits_fifo_and_generation_revocation() {
        let dialogs = Dialogs::default();
        assert!(validate_dialog_args(&json!({"title": ""})).is_err());
        assert!(validate_dialog_args(&json!({"title": "a".repeat(81)})).is_err());
        assert!(
            validate_dialog_args(&json!({"title": "ok", "message": "x".repeat(1001)})).is_err()
        );
        assert!(
            validate_dialog_args(&json!({"title": "ok", "confirmText": "x".repeat(25)})).is_err()
        );

        let (id1, mut rx1) = dialogs
            .enqueue(
                "alpha",
                "Alpha",
                1,
                validate_dialog_args(&json!({"title": "First"})).unwrap(),
            )
            .unwrap();
        let (id2, mut rx2) = dialogs
            .enqueue(
                "alpha",
                "Alpha",
                1,
                validate_dialog_args(&json!({"title": "Second"})).unwrap(),
            )
            .unwrap();
        let (_id3, mut rx3) = dialogs
            .enqueue(
                "alpha",
                "Alpha",
                1,
                validate_dialog_args(&json!({"title": "Third"})).unwrap(),
            )
            .unwrap();
        // Per-plugin queue limit (2 queued beyond active) rejects the 4th.
        assert!(dialogs
            .enqueue(
                "alpha",
                "Alpha",
                1,
                validate_dialog_args(&json!({"title": "Fourth"})).unwrap(),
            )
            .is_err());

        let (id_beta, mut rx_beta) = dialogs
            .enqueue(
                "beta",
                "Beta",
                1,
                validate_dialog_args(&json!({"title": "Beta Dialog"})).unwrap(),
            )
            .unwrap();

        assert_eq!(dialogs.current().unwrap().id, id1);
        assert!(dialogs.respond(id1, true));
        assert_eq!(rx1.try_recv().unwrap(), true);
        assert_eq!(dialogs.current().unwrap().id, id2);

        // Revoking alpha resolves remaining alpha dialogs with false and promotes beta.
        assert!(dialogs.revoke("alpha", 1));
        assert_eq!(rx2.try_recv().unwrap(), false);
        assert_eq!(rx3.try_recv().unwrap(), false);
        assert_eq!(dialogs.current().unwrap().id, id_beta);

        assert!(dialogs.respond(id_beta, false));
        assert_eq!(rx_beta.try_recv().unwrap(), false);
        assert!(dialogs.current().is_none());
    }
}
