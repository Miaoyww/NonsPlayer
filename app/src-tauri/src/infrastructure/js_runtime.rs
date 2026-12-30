//! Native QuickJS (QuickJS-NG via `rquickjs`) runtime for JS music adapters and functional plugins.
//!
//! Mirrors the WASM Component transport (`initialize`, `shutdown`, `call`) and bridges
//! `HostHandler` capabilities through `globalThis.nonsHost` plus standard pre-installed
//! Web/WinterCG APIs (`fetch`, `Headers`, `Request`, `Response`, `URL`, `URLSearchParams`,
//! `TextEncoder`, `TextDecoder`, `AbortController`, `AbortSignal`, `atob`, `btoa`,
//! `queueMicrotask`, `performance.now`, `crypto.getRandomValues`, `crypto.randomUUID`,
//! `setTimeout`/`setInterval`), with zero filesystem, process, environment, or raw socket access.
use crate::{
    infrastructure::wasm_runtime::{host_io, HostHandler, HttpRequestOptions},
    model::AppResult,
};
use rquickjs::{
    function::Async, prelude::Opt, Array, ArrayBuffer, AsyncContext, AsyncRuntime, CatchResultExt,
    Ctx, Exception, Function, Object, TypedArray, Value,
};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::sync::{Mutex as AsyncMutex, Notify};
use tokio_util::sync::CancellationToken;

const JS_MAX_STACK_BYTES: usize = 2 * 1024 * 1024;
const MAX_RANDOM_BYTES: usize = 65_536;
const MAX_TIMER_MS: f64 = 86_400_000.0;
const REUSE_DRAIN_TIMEOUT: Duration = Duration::from_millis(50);

const BOOTSTRAP_SCRIPT: &str = include_str!("js_bootstrap.js");

/// Execution lifecycle mode for a `JsRuntime` instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JsRuntimeMode {
    /// Request-scoped pooled adapter instance:
    /// - Pending timers are cleared after every `call()`.
    /// - Any thrown JS exception marks `faulted = true` so the instance is evicted from the pool.
    Pooled,
    /// Long-lived functional plugin instance:
    /// - Timers survive across `call()` invocations and are driven by a background Tokio task
    ///   until `shutdown()` or drop.
    /// - Ordinary thrown JS `Error` / Promise rejections are returned as business errors without
    ///   marking `faulted = true`; only invalid JSON, interrupt, stack overflow, or fatal runtime
    ///   failures mark `faulted = true`.
    Persistent,
}

struct TimerRegistry {
    next_id: AtomicU32,
    tokens: Mutex<HashMap<u32, CancellationToken>>,
    notify: Arc<Notify>,
}

impl TimerRegistry {
    fn new(notify: Arc<Notify>) -> Self {
        Self {
            next_id: AtomicU32::new(1),
            tokens: Mutex::new(HashMap::new()),
            notify,
        }
    }

    fn alloc(&self) -> (u32, CancellationToken) {
        let mut id = self.next_id.fetch_add(1, Ordering::Relaxed);
        if id == 0 {
            id = self.next_id.fetch_add(1, Ordering::Relaxed);
        }
        let token = CancellationToken::new();
        if let Ok(mut map) = self.tokens.lock() {
            map.insert(id, token.clone());
        }
        self.notify.notify_one();
        (id, token)
    }

    fn token(&self, id: u32) -> Option<CancellationToken> {
        self.tokens
            .lock()
            .ok()
            .and_then(|map| map.get(&id).cloned())
    }

    fn cancel(&self, id: u32) {
        if let Ok(mut map) = self.tokens.lock() {
            if let Some(token) = map.remove(&id) {
                token.cancel();
            }
        }
    }

    fn finish(&self, id: u32) {
        if let Ok(mut map) = self.tokens.lock() {
            map.remove(&id);
        }
    }

    fn cancel_all(&self) {
        let drained = match self.tokens.lock() {
            Ok(mut map) => std::mem::take(&mut *map),
            Err(_) => return,
        };
        for token in drained.into_values() {
            token.cancel();
        }
    }
}

#[derive(Default)]
struct HttpCancelRegistry {
    tokens: Mutex<HashMap<String, CancellationToken>>,
}

struct HttpCancelGuard {
    registry: Arc<HttpCancelRegistry>,
    id: String,
}

impl Drop for HttpCancelGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.registry.tokens.lock() {
            map.remove(&self.id);
        }
    }
}

impl HttpCancelRegistry {
    fn register(self: &Arc<Self>, id: &str) -> (CancellationToken, HttpCancelGuard) {
        let token = CancellationToken::new();
        if let Ok(mut map) = self.tokens.lock() {
            if let Some(previous) = map.insert(id.to_owned(), token.clone()) {
                previous.cancel();
            }
        }
        (
            token,
            HttpCancelGuard {
                registry: Arc::clone(self),
                id: id.to_owned(),
            },
        )
    }

    fn cancel(&self, id: &str) -> bool {
        let removed = self.tokens.lock().ok().and_then(|mut map| map.remove(id));
        if let Some(token) = removed {
            token.cancel();
            true
        } else {
            false
        }
    }

    fn cancel_all(&self) {
        let drained = match self.tokens.lock() {
            Ok(mut map) => std::mem::take(&mut *map),
            Err(_) => return,
        };
        for token in drained.into_values() {
            token.cancel();
        }
    }
}

fn clamp_timer_duration(ms: f64) -> Duration {
    if !ms.is_finite() || ms <= 0.0 {
        Duration::ZERO
    } else {
        Duration::from_secs_f64((ms.min(MAX_TIMER_MS)) / 1000.0)
    }
}

/// Maps host Rust error strings to stable machine-readable JS error codes.
pub(crate) fn classify_host_error_code(error: &str) -> &'static str {
    let trimmed = error.trim();
    match trimmed {
        "timeout" | "deadlineExceeded" => return "timeout",
        "cancelled" => return "cancelled",
        "network" => return "network",
        "permissionDenied" => return "permissionDenied",
        "rateLimited" => return "rateLimited",
        "staleContext" => return "staleContext",
        "invalidData" => return "invalidData",
        "unauthenticated" => return "unauthenticated",
        "notFound" => return "notFound",
        "regionRestricted" => return "regionRestricted",
        "unsupported" => return "unsupported",
        "sourceUnavailable" => return "sourceUnavailable",
        "internal" => return "internal",
        _ => {}
    }
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.contains("超时")
        || lower.contains("timeout")
        || lower.contains("timed out")
        || lower.contains("deadline")
    {
        return "timeout";
    }
    if trimmed.contains("取消")
        || trimmed.contains("已停止")
        || lower.contains("cancel")
        || lower.contains("abort")
    {
        return "cancelled";
    }
    if trimmed.contains("缺少权限")
        || trimmed.contains("未授权")
        || trimmed.contains("权限")
        || trimmed.contains("白名单")
        || trimmed.contains("不允许")
        || lower.contains("permission")
    {
        return "permissionDenied";
    }
    if trimmed.contains("频率")
        || trimmed.contains("限流")
        || trimmed.contains("过多")
        || lower.contains("rate limit")
    {
        return "rateLimited";
    }
    if trimmed.contains("代次")
        || trimmed.contains("已停用")
        || trimmed.contains("已卸载")
        || trimmed.contains("失效")
        || lower.contains("stale")
    {
        return "staleContext";
    }
    if trimmed.contains("无效")
        || trimmed.contains("非法")
        || trimmed.contains("过大")
        || trimmed.contains("超过")
        || trimmed.contains("格式")
        || trimmed.contains("不是有效")
        || lower.contains("invalid")
    {
        return "invalidData";
    }
    if trimmed.contains("网络")
        || trimmed.contains("HTTP")
        || trimmed.contains("WebSocket")
        || trimmed.contains("连接")
        || trimmed.contains("读取失败")
        || lower.contains("network")
        || lower.contains("dns")
    {
        return "network";
    }
    "internal"
}

fn is_fatal_js_exception(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("stack overflow")
        || lower.contains("out of memory")
        || lower.contains("interrupted")
}

struct BackgroundDriver {
    cancel: CancellationToken,
    paused: Arc<AtomicBool>,
    pause_notify: Arc<Notify>,
    timer_notify: Arc<Notify>,
    idle_lock: Arc<AsyncMutex<()>>,
}

struct DriverPauseGuard<'a> {
    driver: &'a BackgroundDriver,
    _lock: tokio::sync::MutexGuard<'a, ()>,
}

impl Drop for DriverPauseGuard<'_> {
    fn drop(&mut self) {
        self.driver.paused.store(false, Ordering::Release);
        self.driver.timer_notify.notify_one();
    }
}

impl BackgroundDriver {
    fn spawn(runtime: AsyncRuntime, timer_notify: Arc<Notify>) -> Self {
        let cancel = CancellationToken::new();
        let paused = Arc::new(AtomicBool::new(false));
        let pause_notify = Arc::new(Notify::new());
        let idle_lock = Arc::new(AsyncMutex::new(()));

        let bg_cancel = cancel.clone();
        let bg_paused = Arc::clone(&paused);
        let bg_pause_notify = Arc::clone(&pause_notify);
        let bg_timer_notify = Arc::clone(&timer_notify);
        let bg_idle_lock = Arc::clone(&idle_lock);

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = bg_cancel.cancelled() => break,
                    _ = bg_timer_notify.notified() => {}
                }
                if bg_cancel.is_cancelled() || bg_paused.load(Ordering::Acquire) {
                    continue;
                }
                let _guard = bg_idle_lock.lock().await;
                if bg_cancel.is_cancelled() || bg_paused.load(Ordering::Acquire) {
                    continue;
                }
                tokio::select! {
                    biased;
                    _ = bg_cancel.cancelled() => break,
                    _ = bg_pause_notify.notified() => {}
                    res = runtime.idle() => {
                        if let Err(error) = res {
                            crate::infrastructure::diagnostics::warn(
                                "js.persistent_idle_job",
                                format!("{error:?}"),
                            );
                        }
                    }
                }
            }
        });

        Self {
            cancel,
            paused,
            pause_notify,
            timer_notify,
            idle_lock,
        }
    }

    async fn pause(&self) -> DriverPauseGuard<'_> {
        self.paused.store(true, Ordering::Release);
        self.pause_notify.notify_waiters();
        let lock = self.idle_lock.lock().await;
        DriverPauseGuard {
            driver: self,
            _lock: lock,
        }
    }

    fn stop(&self) {
        self.paused.store(true, Ordering::Release);
        self.cancel.cancel();
        self.pause_notify.notify_waiters();
        self.timer_notify.notify_waiters();
    }
}

pub(crate) struct JsRuntime {
    runtime: AsyncRuntime,
    context: AsyncContext,
    interrupt: Arc<AtomicBool>,
    timers: Arc<TimerRegistry>,
    http_cancels: Arc<HttpCancelRegistry>,
    mode: JsRuntimeMode,
    slot_key: String,
    driver: Option<BackgroundDriver>,
    pub faulted: bool,
}

impl Drop for JsRuntime {
    fn drop(&mut self) {
        if let Some(driver) = &self.driver {
            driver.stop();
        }
        self.http_cancels.cancel_all();
        self.timers.cancel_all();
    }
}

impl JsRuntime {
    pub(crate) async fn from_script(
        source: &str,
        host: Arc<dyn HostHandler>,
        interrupt: Arc<AtomicBool>,
    ) -> AppResult<Self> {
        Self::from_script_with_mode(source, host, interrupt, JsRuntimeMode::Pooled).await
    }

    pub(crate) async fn from_script_with_mode(
        source: &str,
        host: Arc<dyn HostHandler>,
        interrupt: Arc<AtomicBool>,
        mode: JsRuntimeMode,
    ) -> AppResult<Self> {
        let runtime =
            AsyncRuntime::new().map_err(|error| format!("QuickJS 初始化失败: {error}"))?;
        runtime.set_max_stack_size(JS_MAX_STACK_BYTES).await;
        let interrupt_check = Arc::clone(&interrupt);
        runtime
            .set_interrupt_handler(Some(Box::new(move || {
                interrupt_check.load(Ordering::Acquire)
            })))
            .await;
        let context = AsyncContext::full(&runtime)
            .await
            .map_err(|error| format!("QuickJS 上下文创建失败: {error}"))?;
        let timer_notify = Arc::new(Notify::new());
        let timers = Arc::new(TimerRegistry::new(Arc::clone(&timer_notify)));
        let http_cancels = Arc::new(HttpCancelRegistry::default());

        let source_owned = source.to_owned();
        let slot_key = format!("__nons_slot_{}", uuid::Uuid::new_v4().simple());
        let slot_for_init = slot_key.clone();
        let init_result: AppResult<()> = context
            .async_with(async |ctx| {
                let internal = install_host(
                    &ctx,
                    Arc::clone(&host),
                    Arc::clone(&timers),
                    Arc::clone(&http_cancels),
                )
                .map_err(|error| format_js_error(&ctx, error, "注入 nonsHost 失败"))?;
                let bootstrap_fn: Function<'_> = ctx
                    .eval(BOOTSTRAP_SCRIPT)
                    .catch(&ctx)
                    .map_err(|error| format!("JS 运行时预置脚本失败: {error}"))?;
                let seal_fn: Function<'_> = bootstrap_fn
                    .call((internal,))
                    .catch(&ctx)
                    .map_err(|error| format!("JS 运行时预置初始化失败: {error}"))?;

                ctx.eval::<(), _>(source_owned)
                    .catch(&ctx)
                    .map_err(|error| format!("JS 脚本加载失败: {error}"))?;
                let resolved: Object<'_> = seal_fn
                    .call((slot_for_init,))
                    .catch(&ctx)
                    .map_err(|error| format!("JS 导出解析失败: {error}"))?;

                invoke_optional_hook(&ctx, &resolved, "initialize").await
            })
            .await
            .map_err(|error| format!("JS 初始化任务失败: {error:?}"))?;

        if mode == JsRuntimeMode::Pooled {
            timers.cancel_all();
        }
        init_result?;

        let driver = if mode == JsRuntimeMode::Persistent {
            let driver = BackgroundDriver::spawn(runtime.clone(), Arc::clone(&timer_notify));
            timer_notify.notify_one();
            Some(driver)
        } else {
            None
        };

        Ok(Self {
            runtime,
            context,
            interrupt,
            timers,
            http_cancels,
            mode,
            slot_key,
            driver,
            faulted: false,
        })
    }

    pub(crate) async fn call_typed<T: serde::de::DeserializeOwned>(
        &mut self,
        method: &str,
        args: &str,
    ) -> AppResult<T> {
        let text = self.call_raw(method, args).await?;
        serde_json::from_str::<T>(&text).map_err(|error| {
            crate::infrastructure::diagnostics::warn("js.response.decode", &error);
            self.faulted = true;
            "JS 返回了无效 JSON".into()
        })
    }

    pub(crate) async fn call(&mut self, method: &str, args: &str) -> AppResult<String> {
        let text = self.call_raw(method, args).await?;
        if let Err(error) = serde_json::from_str::<serde_json::Value>(&text) {
            crate::infrastructure::diagnostics::warn("js.response.decode", error);
            self.faulted = true;
            return Err("JS 返回了无效 JSON".into());
        }
        Ok(text)
    }

    async fn call_raw(&mut self, method: &str, args: &str) -> AppResult<String> {
        let _pause_guard = match &self.driver {
            Some(driver) => Some(driver.pause().await),
            None => None,
        };
        let method_owned = method.to_owned();
        let args_owned = args.to_owned();
        let slot_key = self.slot_key.clone();
        let pooled = self.mode == JsRuntimeMode::Pooled;

        enum CallOutcome {
            Ok(String),
            GuestError(String),
            Fatal(String),
        }

        let outcome: CallOutcome = match self
            .context
            .async_with(async |ctx| {
                let slot: Object<'_> = match ctx.globals().get(slot_key.as_str()).catch(&ctx) {
                    Ok(obj) => obj,
                    Err(error) => return CallOutcome::Fatal(format!("JS 运行时槽位缺失: {error}")),
                };
                let resolved: Object<'_> = match slot.get("resolved").catch(&ctx) {
                    Ok(obj) => obj,
                    Err(error) => return CallOutcome::Fatal(format!("JS 导出恢复失败: {error}")),
                };
                let call_fn: Function<'_> = match resolved.get("call").catch(&ctx) {
                    Ok(func) => func,
                    Err(error) => return CallOutcome::Fatal(format!("JS 缺少 call 方法: {error}")),
                };
                let value: Value<'_> = match call_fn.call((method_owned, args_owned)).catch(&ctx) {
                    Ok(val) => val,
                    Err(error) => {
                        let msg = format!("{error}");
                        return if is_fatal_js_exception(&msg) {
                            CallOutcome::Fatal(format!("JS 执行失败: {msg}"))
                        } else {
                            CallOutcome::GuestError(msg)
                        };
                    }
                };
                let resolved_value = match await_if_promise(&ctx, value).await {
                    Ok(val) => val,
                    Err(msg) => {
                        return if is_fatal_js_exception(&msg) {
                            CallOutcome::Fatal(format!("JS 异步执行失败: {msg}"))
                        } else {
                            CallOutcome::GuestError(msg)
                        };
                    }
                };
                let call_output = if let Some(text) = resolved_value.as_string() {
                    match text.to_string() {
                        Ok(s) => CallOutcome::Ok(s),
                        Err(error) => CallOutcome::Fatal(format!("JS 字符串转换失败: {error}")),
                    }
                } else {
                    match ctx.json_stringify(resolved_value).catch(&ctx) {
                        Ok(Some(json)) => match json.to_string() {
                            Ok(s) => CallOutcome::Ok(s),
                            Err(error) => {
                                CallOutcome::Fatal(format!("JS JSON 序列化失败: {error}"))
                            }
                        },
                        Ok(None) => CallOutcome::Fatal("JS 未返回有效结果".into()),
                        Err(error) => CallOutcome::Fatal(format!("JS JSON 序列化失败: {error}")),
                    }
                };
                if pooled {
                    if let Ok(clear_fn) = slot.get::<_, Function<'_>>("clearAllTimers") {
                        let _ = clear_fn.call::<_, ()>(());
                    }
                }
                call_output
            })
            .await
        {
            Ok(outcome) => outcome,
            Err(error) => CallOutcome::Fatal(format!("JS 异步任务失败: {error:?}")),
        };

        if pooled {
            self.http_cancels.cancel_all();
            self.timers.cancel_all();
        }
        if self.interrupt.load(Ordering::Acquire) {
            self.faulted = true;
            return Err("JS 执行已中断".into());
        }

        match outcome {
            CallOutcome::Ok(text) => Ok(text),
            CallOutcome::GuestError(message) => {
                if pooled {
                    self.faulted = true;
                }
                Err(message)
            }
            CallOutcome::Fatal(message) => {
                self.faulted = true;
                Err(message)
            }
        }
    }

    /// Drains any cancelled timers/futures after the per-call HostHandler has been
    /// unbound and deactivated. Returns `false` if background jobs remain stuck or fail.
    pub(crate) async fn prepare_for_reuse(&mut self) -> bool {
        if self.faulted {
            return false;
        }
        self.timers.cancel_all();
        if !self.runtime.is_job_pending().await {
            return true;
        }
        self.interrupt.store(false, Ordering::Release);
        let drained = tokio::time::timeout(REUSE_DRAIN_TIMEOUT, self.runtime.idle()).await;
        self.interrupt.store(true, Ordering::Release);
        match drained {
            Ok(Ok(())) => !self.runtime.is_job_pending().await,
            Ok(Err(error)) => {
                crate::infrastructure::diagnostics::warn(
                    "js.reuse_drain_job",
                    format!("{error:?}"),
                );
                self.faulted = true;
                false
            }
            Err(_) => {
                crate::infrastructure::diagnostics::warn(
                    "js.reuse_drain_timeout",
                    "QuickJS runtime still had pending background jobs after call completion",
                );
                self.faulted = true;
                false
            }
        }
    }

    pub(crate) async fn shutdown(&mut self) {
        if let Some(driver) = &self.driver {
            driver.stop();
        }
        self.http_cancels.cancel_all();
        self.timers.cancel_all();
        self.interrupt.store(false, Ordering::Release);
        let slot_key = self.slot_key.clone();
        let result: AppResult<()> = self
            .context
            .async_with(async |ctx| {
                let slot: Object<'_> = ctx
                    .globals()
                    .get(slot_key.as_str())
                    .catch(&ctx)
                    .map_err(|error| format!("JS 运行时槽位缺失: {error}"))?;
                if let Ok(clear_fn) = slot.get::<_, Function<'_>>("clearAllTimers") {
                    let _ = clear_fn.call::<_, ()>(());
                }
                let resolved: Object<'_> = slot
                    .get("resolved")
                    .catch(&ctx)
                    .map_err(|error| format!("JS 导出恢复失败: {error}"))?;
                invoke_optional_hook(&ctx, &resolved, "shutdown").await
            })
            .await
            .map_err(|error| format!("JS shutdown 任务失败: {error:?}"))
            .and_then(|inner| inner);
        self.timers.cancel_all();
        if let Err(error) = result {
            crate::infrastructure::diagnostics::warn("js.shutdown.guest", error);
        }
    }
}

/// Long-lived concurrent QuickJS runtime driven by a single event-loop task.
/// Multiple `call()` invocations share the same `AsyncRuntime` scheduler via `ctx.spawn`,
/// so slow I/O in one call (e.g. audio resolve) never blocks fast concurrent calls (e.g. search).
pub(crate) struct ConcurrentJsRuntime {
    cmd_tx: tokio::sync::mpsc::UnboundedSender<ConcurrentCall>,
    cancel: CancellationToken,
    timers: Arc<TimerRegistry>,
    http_cancels: Arc<HttpCancelRegistry>,
    faulted: Arc<AtomicBool>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

struct ConcurrentCall {
    method: String,
    args: String,
    reply: tokio::sync::oneshot::Sender<AppResult<String>>,
}

impl Drop for ConcurrentJsRuntime {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.http_cancels.cancel_all();
        self.timers.cancel_all();
    }
}

impl ConcurrentJsRuntime {
    pub(crate) async fn from_script(
        source: &str,
        host: Arc<dyn HostHandler>,
        interrupt: Arc<AtomicBool>,
    ) -> AppResult<Self> {
        let runtime =
            AsyncRuntime::new().map_err(|error| format!("QuickJS 初始化失败: {error}"))?;
        runtime.set_max_stack_size(JS_MAX_STACK_BYTES).await;
        let interrupt_check = Arc::clone(&interrupt);
        runtime
            .set_interrupt_handler(Some(Box::new(move || {
                interrupt_check.load(Ordering::Acquire)
            })))
            .await;
        let context = AsyncContext::full(&runtime)
            .await
            .map_err(|error| format!("QuickJS 上下文创建失败: {error}"))?;
        let timer_notify = Arc::new(Notify::new());
        let timers = Arc::new(TimerRegistry::new(Arc::clone(&timer_notify)));
        let http_cancels = Arc::new(HttpCancelRegistry::default());

        let source_owned = source.to_owned();
        let slot_key = format!("__nons_slot_{}", uuid::Uuid::new_v4().simple());
        let slot_for_init = slot_key.clone();
        let init_result: AppResult<()> = context
            .async_with(async |ctx| {
                let internal = install_host(
                    &ctx,
                    Arc::clone(&host),
                    Arc::clone(&timers),
                    Arc::clone(&http_cancels),
                )
                .map_err(|error| format_js_error(&ctx, error, "注入 nonsHost 失败"))?;
                let bootstrap_fn: Function<'_> = ctx
                    .eval(BOOTSTRAP_SCRIPT)
                    .catch(&ctx)
                    .map_err(|error| format!("JS 运行时预置脚本失败: {error}"))?;
                let seal_fn: Function<'_> = bootstrap_fn
                    .call((internal,))
                    .catch(&ctx)
                    .map_err(|error| format!("JS 运行时预置初始化失败: {error}"))?;
                ctx.eval::<(), _>(source_owned)
                    .catch(&ctx)
                    .map_err(|error| format!("JS 脚本加载失败: {error}"))?;
                let resolved: Object<'_> = seal_fn
                    .call((slot_for_init,))
                    .catch(&ctx)
                    .map_err(|error| format!("JS 导出解析失败: {error}"))?;
                invoke_optional_hook(&ctx, &resolved, "initialize").await
            })
            .await
            .map_err(|error| format!("JS 初始化任务失败: {error:?}"))?;
        init_result?;

        let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::unbounded_channel::<ConcurrentCall>();
        let cancel = CancellationToken::new();
        let faulted = Arc::new(AtomicBool::new(false));
        let task_cancel = cancel.clone();
        let task_timers = Arc::clone(&timers);
        let task_http_cancels = Arc::clone(&http_cancels);
        let task_faulted = Arc::clone(&faulted);
        let task = tokio::spawn(async move {
            let outcome = context
                .async_with(async |ctx| {
                    let slot: Object<'_> = match ctx.globals().get(slot_key.as_str()).catch(&ctx) {
                        Ok(obj) => obj,
                        Err(error) => {
                            crate::infrastructure::diagnostics::warn(
                                "js.concurrent_slot_missing",
                                format!("{error}"),
                            );
                            task_faulted.store(true, Ordering::Release);
                            return;
                        }
                    };
                    let resolved: Object<'_> = match slot.get("resolved").catch(&ctx) {
                        Ok(obj) => obj,
                        Err(error) => {
                            crate::infrastructure::diagnostics::warn(
                                "js.concurrent_resolved_missing",
                                format!("{error}"),
                            );
                            task_faulted.store(true, Ordering::Release);
                            return;
                        }
                    };
                    let call_fn: Function<'_> = match resolved.get("call").catch(&ctx) {
                        Ok(func) => func,
                        Err(error) => {
                            crate::infrastructure::diagnostics::warn(
                                "js.concurrent_call_missing",
                                format!("{error}"),
                            );
                            task_faulted.store(true, Ordering::Release);
                            return;
                        }
                    };
                    loop {
                        let cmd = tokio::select! {
                            biased;
                            _ = task_cancel.cancelled() => break,
                            next = cmd_rx.recv() => match next {
                                Some(cmd) => cmd,
                                None => break,
                            }
                        };
                        let value: Value<'_> =
                            match call_fn.call((cmd.method, cmd.args)).catch(&ctx) {
                                Ok(val) => val,
                                Err(error) => {
                                    let msg = format!("{error}");
                                    if is_fatal_js_exception(&msg) {
                                        task_faulted.store(true, Ordering::Release);
                                        let _ = cmd.reply.send(Err(format!("JS 执行失败: {msg}")));
                                        break;
                                    }
                                    let _ = cmd.reply.send(Err(msg));
                                    continue;
                                }
                            };
                        let ctx_spawn = ctx.clone();
                        let reply = cmd.reply;
                        let faulted_flag = Arc::clone(&task_faulted);
                        if let Some(promise) = value.as_promise().cloned() {
                            ctx.spawn(async move {
                                let result = match promise
                                    .into_future::<Value<'_>>()
                                    .await
                                    .catch(&ctx_spawn)
                                {
                                    Ok(val) => value_to_output(&ctx_spawn, val),
                                    Err(error) => {
                                        let msg = format!("{error}");
                                        if is_fatal_js_exception(&msg) {
                                            faulted_flag.store(true, Ordering::Release);
                                            Err(format!("JS 异步执行失败: {msg}"))
                                        } else {
                                            Err(msg)
                                        }
                                    }
                                };
                                let _ = reply.send(result);
                            });
                        } else {
                            let _ = reply.send(value_to_output(&ctx, value));
                        }
                    }
                    task_http_cancels.cancel_all();
                    task_timers.cancel_all();
                    if let Ok(clear_fn) = slot.get::<_, Function<'_>>("clearAllTimers") {
                        let _ = clear_fn.call::<_, ()>(());
                    }
                    if let Err(error) = invoke_optional_hook(&ctx, &resolved, "shutdown").await {
                        crate::infrastructure::diagnostics::warn("js.shutdown.guest", error);
                    }
                })
                .await;
            if let Err(error) = outcome {
                task_faulted.store(true, Ordering::Release);
                crate::infrastructure::diagnostics::warn(
                    "js.concurrent_driver_error",
                    format!("{error:?}"),
                );
            }
            task_http_cancels.cancel_all();
            task_timers.cancel_all();
        });

        Ok(Self {
            cmd_tx,
            cancel,
            timers,
            http_cancels,
            faulted,
            task: Mutex::new(Some(task)),
        })
    }

    pub(crate) fn is_alive(&self) -> bool {
        !self.faulted.load(Ordering::Acquire)
            && !self.cancel.is_cancelled()
            && !self.cmd_tx.is_closed()
    }

    pub(crate) async fn call_typed<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        args: &str,
    ) -> AppResult<T> {
        let text = self.call(method, args).await?;
        serde_json::from_str::<T>(&text).map_err(|error| {
            crate::infrastructure::diagnostics::warn("js.response.decode", &error);
            "JS 返回了无效 JSON".into()
        })
    }

    pub(crate) async fn call(&self, method: &str, args: &str) -> AppResult<String> {
        if !self.is_alive() {
            return Err("JS 运行时已关闭".into());
        }
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        self.cmd_tx
            .send(ConcurrentCall {
                method: method.to_owned(),
                args: args.to_owned(),
                reply: reply_tx,
            })
            .map_err(|_| "JS 运行时已关闭".to_owned())?;
        let text = reply_rx
            .await
            .map_err(|_| "JS 运行时任务已终止".to_owned())??;
        if let Err(error) = serde_json::from_str::<serde_json::Value>(&text) {
            crate::infrastructure::diagnostics::warn("js.response.decode", error);
            return Err("JS 返回了无效 JSON".into());
        }
        Ok(text)
    }

    pub(crate) async fn shutdown(&self) {
        self.cancel.cancel();
        self.http_cancels.cancel_all();
        self.timers.cancel_all();
        let handle = self.task.lock().ok().and_then(|mut slot| slot.take());
        if let Some(handle) = handle {
            let _ = tokio::time::timeout(Duration::from_millis(500), handle).await;
        }
    }
}

fn value_to_output<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> AppResult<String> {
    if let Some(text) = value.as_string() {
        text.to_string()
            .map_err(|error| format!("JS 字符串转换失败: {error}"))
    } else {
        match ctx.json_stringify(value).catch(ctx) {
            Ok(Some(json)) => json
                .to_string()
                .map_err(|error| format!("JS JSON 序列化失败: {error}")),
            Ok(None) => Err("JS 未返回有效结果".into()),
            Err(error) => Err(format!("JS JSON 序列化失败: {error}")),
        }
    }
}

async fn invoke_optional_hook<'js>(
    ctx: &Ctx<'js>,
    resolved: &Object<'js>,
    name: &str,
) -> AppResult<()> {
    let hook: Value<'js> = resolved
        .get(name)
        .catch(ctx)
        .map_err(|error| format!("读取 JS {name} 钩子失败: {error}"))?;
    let Some(func) = hook.into_function() else {
        return Ok(());
    };
    let value: Value<'js> = func
        .call(())
        .catch(ctx)
        .map_err(|error| format!("JS {name} 执行失败: {error}"))?;
    let _ = await_if_promise(ctx, value).await?;
    Ok(())
}

async fn await_if_promise<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> AppResult<Value<'js>> {
    if let Some(promise) = value.as_promise().cloned() {
        promise
            .into_future::<Value<'js>>()
            .await
            .catch(ctx)
            .map_err(|error| format!("{error}"))
    } else {
        Ok(value)
    }
}

fn format_js_error(ctx: &Ctx<'_>, error: rquickjs::Error, label: &str) -> String {
    let caught = ctx.catch();
    if !caught.is_undefined() && !caught.is_null() {
        if let Some(exception) = caught.as_exception() {
            return format!("{label}: {exception}");
        }
    }
    format!("{label}: {error}")
}

fn throw_host_error(ctx: &Ctx<'_>, error: String) -> rquickjs::Error {
    let code = classify_host_error_code(&error);
    if let Ok(ctor) = ctx.globals().get::<_, Function<'_>>("NonsHostError") {
        if let Ok(instance) = ctor.call::<_, Value<'_>>((code, error.as_str())) {
            return ctx.throw(instance);
        }
    }
    if let Ok(err_obj) = Exception::from_message(ctx.clone(), &error) {
        let obj = err_obj.as_object();
        let _ = obj.set("name", "NonsHostError");
        let _ = obj.set("code", code);
        return ctx.throw(err_obj.into_value());
    }
    Exception::throw_message(ctx, &error)
}

fn value_to_bytes(ctx: &Ctx<'_>, value: Option<Value<'_>>) -> rquickjs::Result<Vec<u8>> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_undefined() || value.is_null() {
        return Ok(Vec::new());
    }
    if let Some(text) = value.as_string() {
        return Ok(text.to_string()?.into_bytes());
    }
    if let Ok(typed) = TypedArray::<u8>::from_value(value.clone()) {
        // SAFETY: We immediately copy the slice into an owned Vec without invoking JS.
        return Ok(unsafe { typed.as_bytes() }
            .map(|slice| slice.to_vec())
            .unwrap_or_default());
    }
    if let Some(array_buffer) = ArrayBuffer::from_value(value) {
        // SAFETY: We immediately copy the slice into an owned Vec without invoking JS.
        return Ok(unsafe { array_buffer.as_bytes() }
            .map(|slice| slice.to_vec())
            .unwrap_or_default());
    }
    Err(Exception::throw_type(
        ctx,
        "expected Uint8Array, ArrayBuffer, or string",
    ))
}

fn parse_headers(
    ctx: &Ctx<'_>,
    value: Option<Value<'_>>,
) -> rquickjs::Result<Vec<host_io::Header>> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_undefined() || value.is_null() {
        return Ok(Vec::new());
    }
    let mut headers = Vec::new();
    if let Some(array) = value.as_array() {
        for item in array.iter::<Value<'_>>() {
            let item = item?;
            if let Some(pair) = item.as_array() {
                let name: String = pair.get(0)?;
                let value: String = pair.get(1)?;
                headers.push(host_io::Header { name, value });
            } else if let Some(object) = item.as_object() {
                let name: String = object.get("name")?;
                let value: String = object.get("value")?;
                headers.push(host_io::Header { name, value });
            } else {
                return Err(Exception::throw_type(ctx, "invalid header entry"));
            }
        }
        return Ok(headers);
    }
    if let Some(object) = value.as_object() {
        for entry in object.props::<String, String>() {
            let (name, value) = entry?;
            headers.push(host_io::Header { name, value });
        }
        return Ok(headers);
    }
    Err(Exception::throw_type(
        ctx,
        "headers must be an array or object",
    ))
}

/// Installs `globalThis.nonsHost` and returns a private internal primitives object passed
/// exclusively to `BOOTSTRAP_SCRIPT` (never exposed on `globalThis`).
fn install_host<'js>(
    ctx: &Ctx<'js>,
    host: Arc<dyn HostHandler>,
    timers: Arc<TimerRegistry>,
    http_cancels: Arc<HttpCancelRegistry>,
) -> rquickjs::Result<Object<'js>> {
    let ns = Object::new(ctx.clone())?;
    let internal = Object::new(ctx.clone())?;

    // Private timer primitives (never attached to nonsHost or globalThis)
    let alloc_timers = Arc::clone(&timers);
    internal.set(
        "timerAlloc",
        Function::new(ctx.clone(), move || -> u32 { alloc_timers.alloc().0 })?,
    )?;

    let wait_timers = Arc::clone(&timers);
    internal.set(
        "timerWait",
        Function::new(
            ctx.clone(),
            Async(move |_ctx: Ctx<'js>, id: u32, ms: Opt<f64>| {
                let timers = Arc::clone(&wait_timers);
                let duration = clamp_timer_duration(ms.0.unwrap_or(0.0));
                async move {
                    let Some(token) = timers.token(id) else {
                        return Ok::<bool, rquickjs::Error>(false);
                    };
                    let fired = tokio::select! {
                        biased;
                        _ = token.cancelled() => false,
                        _ = tokio::time::sleep(duration) => true,
                    };
                    Ok::<bool, rquickjs::Error>(fired)
                }
            }),
        )?,
    )?;

    let clear_timers = Arc::clone(&timers);
    internal.set(
        "timerClear",
        Function::new(ctx.clone(), move |id: u32| {
            clear_timers.cancel(id);
        })?,
    )?;

    // Public sleep (Tokio-backed with cancellation)
    let sleep_timers = Arc::clone(&timers);
    ns.set(
        "sleep",
        Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, ms: Opt<f64>| {
                let timers = Arc::clone(&sleep_timers);
                let duration = clamp_timer_duration(ms.0.unwrap_or(0.0));
                async move {
                    let (id, token) = timers.alloc();
                    let completed = tokio::select! {
                        biased;
                        _ = token.cancelled() => false,
                        _ = tokio::time::sleep(duration) => true,
                    };
                    timers.finish(id);
                    if completed {
                        Ok(())
                    } else {
                        Err(throw_host_error(&ctx, "cancelled".into()))
                    }
                }
            }),
        )?,
    )?;

    // UTF-8 helpers
    let utf8_encode = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, text: String| -> rquickjs::Result<TypedArray<'js, u8>> {
            TypedArray::<u8>::new(ctx, text.into_bytes())
        },
    )?;
    let utf8_decode = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, value: Value<'js>| -> rquickjs::Result<String> {
            let bytes = value_to_bytes(&ctx, Some(value))?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        },
    )?;
    ns.set("utf8Encode", utf8_encode.clone())?;
    ns.set("utf8Decode", utf8_decode.clone())?;
    internal.set("utf8Encode", utf8_encode)?;
    internal.set("utf8Decode", utf8_decode)?;

    // Secure random bytes (always available; capped at 64 KiB like WASI)
    let random_bytes = Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, len: usize| -> rquickjs::Result<TypedArray<'js, u8>> {
            if len > MAX_RANDOM_BYTES {
                return Err(throw_host_error(&ctx, "invalidData".into()));
            }
            let mut bytes = Vec::with_capacity(len);
            while bytes.len() < len {
                let chunk = uuid::Uuid::new_v4().into_bytes();
                let take = (len - bytes.len()).min(chunk.len());
                bytes.extend_from_slice(&chunk[..take]);
            }
            TypedArray::<u8>::new(ctx, bytes)
        },
    )?;
    ns.set("randomBytes", random_bytes.clone())?;
    internal.set("randomBytes", random_bytes)?;

    // Monotonic clock (always available)
    let clock_origin = Instant::now();
    let monotonic_ms = Function::new(
        ctx.clone(),
        move |_ctx: Ctx<'js>| -> rquickjs::Result<f64> {
            Ok(clock_origin.elapsed().as_secs_f64() * 1000.0)
        },
    )?;
    ns.set("monotonicMs", monotonic_ms.clone())?;
    internal.set("monotonicMs", monotonic_ms)?;

    // host.call(operation, args?) — accepts JSON string or plain JS object
    let call_host = Arc::clone(&host);
    ns.set(
        "call",
        Function::new(
            ctx.clone(),
            Async(
                move |ctx: Ctx<'js>, operation: String, args: Opt<Value<'js>>| {
                    let host = Arc::clone(&call_host);
                    let serialized: rquickjs::Result<String> = match args.0 {
                        None => Ok("{}".into()),
                        Some(val) if val.is_undefined() || val.is_null() => Ok("{}".into()),
                        Some(val) => {
                            if let Some(text) = val.as_string() {
                                text.to_string()
                            } else {
                                match ctx.json_stringify(val) {
                                    Ok(Some(json)) => json.to_string(),
                                    Ok(None) => Ok("{}".into()),
                                    Err(err) => Err(err),
                                }
                            }
                        }
                    };
                    async move {
                        let args_json = serialized?;
                        host.call(&operation, &args_json)
                            .await
                            .map_err(|error| throw_host_error(&ctx, error))
                    }
                },
            ),
        )?,
    )?;

    // host.httpRequest(request)
    let http_host = Arc::clone(&host);
    let http_cancel_reg = Arc::clone(&http_cancels);
    let http_request = Function::new(
        ctx.clone(),
        Async(move |ctx: Ctx<'js>, req: Object<'js>| {
            let host = Arc::clone(&http_host);
            let cancel_reg = Arc::clone(&http_cancel_reg);
            let parsed = (|| -> rquickjs::Result<(host_io::Request, HttpRequestOptions, Option<HttpCancelGuard>)> {
                let url: String = req.get("url")?;
                let method: String = req
                    .get::<_, Option<String>>("method")?
                    .unwrap_or_else(|| "GET".into());
                let headers = parse_headers(&ctx, req.get::<_, Option<Value<'js>>>("headers")?)?;
                let body = value_to_bytes(&ctx, req.get::<_, Option<Value<'js>>>("body")?)?;
                let follow_redirects = req
                    .get::<_, Option<bool>>("followRedirects")?
                    .unwrap_or(true);
                let timeout_ms = req.get::<_, Option<u32>>("timeoutMs")?.unwrap_or(0);
                let max_bytes = req
                    .get::<_, Option<f64>>("maxBytes")?
                    .and_then(|v| (v.is_finite() && v > 0.0).then_some(v as u64));
                let truncate = req.get::<_, Option<bool>>("truncate")?.unwrap_or(false);
                let request_id = req
                    .get::<_, Option<String>>("requestId")?
                    .filter(|s| !s.is_empty() && s.len() <= 128);
                let (cancel, guard) = match request_id {
                    Some(id) => {
                        let (token, guard) = cancel_reg.register(&id);
                        (Some(token), Some(guard))
                    }
                    None => (None, None),
                };
                Ok((
                    host_io::Request {
                        url,
                        method,
                        headers,
                        body,
                        follow_redirects,
                        timeout_ms,
                    },
                    HttpRequestOptions {
                        max_bytes,
                        truncate,
                        cancel,
                    },
                    guard,
                ))
            })();
            async move {
                let (request, options, _guard) = parsed?;
                let meta = host
                    .http_request_with_options(request, options)
                    .await
                    .map_err(|error| throw_host_error(&ctx, error))?;
                let response = meta.response;
                let out = Object::new(ctx.clone())?;
                out.set("status", response.status)?;
                out.set("url", response.url)?;
                out.set("truncated", meta.truncated)?;
                let headers = Array::new(ctx.clone())?;
                for (index, header) in response.headers.into_iter().enumerate() {
                    let pair = Array::new(ctx.clone())?;
                    pair.set(0, header.name)?;
                    pair.set(1, header.value)?;
                    headers.set(index, pair)?;
                }
                out.set("headers", headers)?;
                out.set("body", TypedArray::<u8>::new(ctx.clone(), response.body)?)?;
                Ok::<Object<'js>, rquickjs::Error>(out)
            }
        }),
    )?;
    ns.set("httpRequest", http_request.clone())?;
    internal.set("httpRequest", http_request)?;

    // host.httpCancel(requestId)
    let cancel_reg = Arc::clone(&http_cancels);
    let http_cancel = Function::new(ctx.clone(), move |request_id: String| -> bool {
        cancel_reg.cancel(&request_id)
    })?;
    ns.set("httpCancel", http_cancel.clone())?;
    internal.set("httpCancel", http_cancel)?;

    // host.websocketOpen(url, protocol?, timeoutMs?)
    let ws_open_host = Arc::clone(&host);
    ns.set(
        "websocketOpen",
        Function::new(
            ctx.clone(),
            Async(
                move |ctx: Ctx<'js>, url: String, protocol: Opt<String>, timeout_ms: Opt<u32>| {
                    let host = Arc::clone(&ws_open_host);
                    async move {
                        host.websocket_open(
                            url,
                            protocol.0.unwrap_or_default(),
                            timeout_ms.0.unwrap_or(0),
                        )
                        .await
                        .map_err(|error| throw_host_error(&ctx, error))
                    }
                },
            ),
        )?,
    )?;

    // host.websocketSend(socket, data)
    let ws_send_host = Arc::clone(&host);
    ns.set(
        "websocketSend",
        Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, socket: u32, data: Value<'js>| {
                let host = Arc::clone(&ws_send_host);
                let bytes = value_to_bytes(&ctx, Some(data));
                async move {
                    host.websocket_send(socket, bytes?)
                        .await
                        .map_err(|error| throw_host_error(&ctx, error))
                }
            }),
        )?,
    )?;

    // host.websocketClose(socket)
    let ws_close_host = Arc::clone(&host);
    ns.set(
        "websocketClose",
        Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, socket: u32| {
                let host = Arc::clone(&ws_close_host);
                async move {
                    host.websocket_close(socket)
                        .await
                        .map_err(|error| throw_host_error(&ctx, error))
                }
            }),
        )?,
    )?;

    // host.nextEvent(timeoutMs?)
    let ws_event_host = Arc::clone(&host);
    ns.set(
        "nextEvent",
        Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, timeout_ms: Opt<u32>| {
                let host = Arc::clone(&ws_event_host);
                async move {
                    let event = host
                        .next_event(timeout_ms.0.unwrap_or(0))
                        .await
                        .map_err(|error| throw_host_error(&ctx, error))?;
                    match event {
                        None => Ok::<Value<'js>, rquickjs::Error>(Value::new_null(ctx.clone())),
                        Some(host_io::Event::Binary(message)) => {
                            let out = Object::new(ctx.clone())?;
                            out.set("kind", "binary")?;
                            out.set("socket", message.socket)?;
                            out.set("data", TypedArray::<u8>::new(ctx.clone(), message.data)?)?;
                            Ok(out.into_value())
                        }
                        Some(host_io::Event::Closed(socket)) => {
                            let out = Object::new(ctx.clone())?;
                            out.set("kind", "closed")?;
                            out.set("socket", socket)?;
                            Ok(out.into_value())
                        }
                    }
                }
            }),
        )?,
    )?;

    // host.credentialRead()
    let cred_read_host = Arc::clone(&host);
    ns.set(
        "credentialRead",
        Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>| {
                let host = Arc::clone(&cred_read_host);
                async move {
                    let bytes = host
                        .credential_read()
                        .await
                        .map_err(|error| throw_host_error(&ctx, error))?;
                    TypedArray::<u8>::new(ctx, bytes)
                }
            }),
        )?,
    )?;

    // host.credentialInvalidate()
    let cred_inv_host = Arc::clone(&host);
    ns.set(
        "credentialInvalidate",
        Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>| {
                let host = Arc::clone(&cred_inv_host);
                async move {
                    host.credential_invalidate()
                        .await
                        .map_err(|error| throw_host_error(&ctx, error))
                }
            }),
        )?,
    )?;

    // host.credentialReplace(data)
    let cred_rep_host = Arc::clone(&host);
    ns.set(
        "credentialReplace",
        Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, data: Value<'js>| {
                let host = Arc::clone(&cred_rep_host);
                let bytes = value_to_bytes(&ctx, Some(data));
                async move {
                    host.credential_replace(bytes?)
                        .await
                        .map_err(|error| throw_host_error(&ctx, error))
                }
            }),
        )?,
    )?;

    // host.credentialPublish(metadata, data)
    let cred_pub_host = Arc::clone(&host);
    ns.set(
        "credentialPublish",
        Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, metadata: String, data: Value<'js>| {
                let host = Arc::clone(&cred_pub_host);
                let bytes = value_to_bytes(&ctx, Some(data));
                async move {
                    host.credential_publish(metadata, bytes?)
                        .await
                        .map_err(|error| throw_host_error(&ctx, error))
                }
            }),
        )?,
    )?;

    // host.stateGet(key)
    let state_get_host = Arc::clone(&host);
    ns.set(
        "stateGet",
        Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, key: String| {
                let host = Arc::clone(&state_get_host);
                async move {
                    host.state_get(key)
                        .await
                        .map_err(|error| throw_host_error(&ctx, error))
                }
            }),
        )?,
    )?;

    // host.stateSet(key, value)
    let state_set_host = Arc::clone(&host);
    ns.set(
        "stateSet",
        Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, key: String, value: String| {
                let host = Arc::clone(&state_set_host);
                async move {
                    host.state_set(key, value)
                        .await
                        .map_err(|error| throw_host_error(&ctx, error))
                }
            }),
        )?,
    )?;

    ctx.globals().set("nonsHost", ns)?;
    Ok(internal)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::pin::Pin;

    #[derive(Default)]
    struct MockHost {
        http_delay_ms: u64,
        http_error: Option<&'static str>,
    }

    impl HostHandler for MockHost {
        fn http_request(
            &self,
            value: host_io::Request,
        ) -> Pin<Box<dyn Future<Output = AppResult<host_io::Response>> + Send + '_>> {
            let delay = self.http_delay_ms;
            let err = self.http_error;
            Box::pin(async move {
                if delay > 0 {
                    tokio::time::sleep(Duration::from_millis(delay)).await;
                }
                if let Some(msg) = err {
                    return Err(msg.into());
                }
                let body = serde_json::json!({
                    "method": value.method,
                    "url": value.url,
                    "headers": value.headers.iter().map(|h| (&h.name, &h.value)).collect::<Vec<_>>(),
                    "body": String::from_utf8_lossy(&value.body),
                })
                .to_string()
                .into_bytes();
                Ok(host_io::Response {
                    status: 200,
                    headers: vec![
                        host_io::Header {
                            name: "Content-Type".into(),
                            value: "application/json".into(),
                        },
                        host_io::Header {
                            name: "Set-Cookie".into(),
                            value: "a=1; Path=/".into(),
                        },
                        host_io::Header {
                            name: "Set-Cookie".into(),
                            value: "b=2; Path=/".into(),
                        },
                    ],
                    body,
                    url: value.url,
                })
            })
        }

        fn call<'a>(
            &'a self,
            operation: &'a str,
            args: &'a str,
        ) -> Pin<Box<dyn Future<Output = AppResult<String>> + Send + 'a>> {
            Box::pin(async move {
                if operation == "fail.denied" {
                    return Err("缺少权限: demo".into());
                }
                Ok(serde_json::json!({ "op": operation, "args": serde_json::from_str::<serde_json::Value>(args).unwrap_or(serde_json::Value::Null) }).to_string())
            })
        }
    }

    #[tokio::test]
    async fn web_globals_fetch_structured_errors_and_hidden_internals() {
        let script = r#"
        module.exports = {
          async call(method) {
            if (method === 'globals') {
              const u = new URL('/path?x=1&y=2', 'https://example.com:8443/base/');
              u.searchParams.append('z', 'hello world');
              const rand = crypto.getRandomValues(new Uint8Array(8));
              const uuid = crypto.randomUUID();
              const encoded = btoa('Nons123');
              const decoded = atob(encoded);
              const t0 = performance.now();
              let microRan = false;
              await new Promise((resolve) => queueMicrotask(() => { microRan = true; resolve(); }));
              const callReply = JSON.parse(await nonsHost.call('echo', { hello: 'world' }));
              let deniedCode = null;
              try {
                await nonsHost.call('fail.denied', {});
              } catch (e) {
                deniedCode = e && e.code;
              }
              return {
                href: u.href,
                origin: u.origin,
                randLen: rand.length,
                uuidValid: /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(uuid),
                decoded,
                perfOk: typeof t0 === 'number' && t0 >= 0,
                microRan,
                callReply,
                deniedCode,
                noInternalTimer: typeof nonsHost.__timerAlloc === 'undefined',
                noInternalGlobal: typeof globalThis.__nonsClearAllTimers === 'undefined' && typeof globalThis.__nonsAdapterResolved === 'undefined',
                noBuffer: typeof globalThis.Buffer === 'undefined',
              };
            }
            if (method === 'fetch') {
              const res = await fetch('https://api.example.com/test', {
                method: 'POST',
                headers: { 'X-Custom': 'yes' },
                body: new URLSearchParams({ k: 'v' }),
              });
              const data = await res.json();
              return {
                ok: res.ok,
                status: res.status,
                cookies: res.headers.getSetCookie(),
                data,
              };
            }
            if (method === 'abort') {
              const ac = new AbortController();
              setTimeout(() => ac.abort(), 15);
              try {
                await fetch('https://slow.example.com/wait', { signal: ac.signal });
                return { aborted: false };
              } catch (e) {
                return { aborted: true, name: e.name, code: e.code };
              }
            }
            return {};
          }
        };
        "#;

        let mut rt = JsRuntime::from_script(
            script,
            Arc::new(MockHost {
                http_delay_ms: 80,
                http_error: None,
            }),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .unwrap();

        let globals: serde_json::Value = rt.call_typed("globals", "null").await.unwrap();
        assert_eq!(globals["origin"], "https://example.com:8443");
        assert_eq!(globals["decoded"], "Nons123");
        assert_eq!(globals["uuidValid"], true);
        assert_eq!(globals["perfOk"], true);
        assert_eq!(globals["microRan"], true);
        assert_eq!(globals["callReply"]["args"]["hello"], "world");
        assert_eq!(globals["deniedCode"], "permissionDenied");
        assert_eq!(globals["noInternalTimer"], true);
        assert_eq!(globals["noInternalGlobal"], true);
        assert_eq!(globals["noBuffer"], true);

        let fetched: serde_json::Value = rt.call_typed("fetch", "null").await.unwrap();
        assert_eq!(fetched["ok"], true);
        assert_eq!(fetched["status"], 200);
        assert_eq!(
            fetched["cookies"],
            serde_json::json!(["a=1; Path=/", "b=2; Path=/"])
        );
        assert_eq!(fetched["data"]["method"], "POST");
        assert_eq!(fetched["data"]["body"], "k=v");

        let aborted: serde_json::Value = rt.call_typed("abort", "null").await.unwrap();
        assert_eq!(aborted["aborted"], true);
        assert_eq!(aborted["name"], "AbortError");
        assert_eq!(aborted["code"], "cancelled");
    }

    #[tokio::test]
    async fn http_error_attaches_stable_code() {
        let script = r#"
        module.exports = {
          async call() {
            try {
              await fetch('https://timeout.example.com/');
              return { ok: true };
            } catch (e) {
              return { name: e.name, code: e.code, hasMessage: Boolean(e.message) };
            }
          }
        };
        "#;
        let mut rt = JsRuntime::from_script(
            script,
            Arc::new(MockHost {
                http_delay_ms: 0,
                http_error: Some("HTTP 请求超时"),
            }),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .unwrap();
        let res: serde_json::Value = rt.call_typed("run", "null").await.unwrap();
        assert_eq!(res["name"], "NonsHostError");
        assert_eq!(res["code"], "timeout");
        assert_eq!(res["hasMessage"], true);
    }

    #[tokio::test]
    async fn persistent_mode_drives_timers_across_calls_and_preserves_instance_on_guest_error() {
        let script = r#"
        let ticks = 0;
        let timerId = null;
        module.exports = {
          initialize() {
            timerId = setInterval(() => { ticks += 1; }, 25);
          },
          shutdown() {
            if (timerId != null) clearInterval(timerId);
          },
          call(method) {
            if (method === 'fail') {
              throw new Error('business validation failed');
            }
            if (method === 'invalid-json') {
              return 'not valid json {';
            }
            return { ticks };
          }
        };
        "#;

        let mut rt = JsRuntime::from_script_with_mode(
            script,
            Arc::new(MockHost::default()),
            Arc::new(AtomicBool::new(false)),
            JsRuntimeMode::Persistent,
        )
        .await
        .unwrap();

        tokio::time::sleep(Duration::from_millis(95)).await;
        let first: serde_json::Value = rt.call_typed("status", "null").await.unwrap();
        assert!(
            first["ticks"].as_u64().unwrap_or(0) >= 2,
            "expected persistent interval to tick in background, got {first}"
        );

        // Business error in Persistent mode must NOT fault the runtime
        let err = rt.call("fail", "null").await.unwrap_err();
        assert!(err.contains("business validation failed"), "err={err}");
        assert!(
            !rt.faulted,
            "business error must not mark persistent runtime faulted"
        );

        // Runtime still works and timers keep ticking after a business error
        let before = first["ticks"].as_u64().unwrap();
        tokio::time::sleep(Duration::from_millis(75)).await;
        let second: serde_json::Value = rt.call_typed("status", "null").await.unwrap();
        assert!(second["ticks"].as_u64().unwrap() > before);

        // Invalid JSON DOES fault the runtime
        assert!(rt.call("invalid-json", "null").await.is_err());
        assert!(rt.faulted);

        rt.shutdown().await;
    }

    #[tokio::test]
    async fn concurrent_runtime_overlaps_io_and_cancels_http_and_truncates() {
        struct RichMockHost {
            cancelled: Arc<AtomicBool>,
        }
        impl HostHandler for RichMockHost {
            fn call<'a>(
                &'a self,
                _operation: &'a str,
                _args: &'a str,
            ) -> Pin<Box<dyn Future<Output = AppResult<String>> + Send + 'a>> {
                Box::pin(async { Ok("null".into()) })
            }
            fn http_request_with_options(
                &self,
                value: host_io::Request,
                options: HttpRequestOptions,
            ) -> Pin<
                Box<
                    dyn Future<Output = AppResult<crate::wasm_runtime::HttpResponseWithMeta>>
                        + Send
                        + '_,
                >,
            > {
                let cancelled_flag = Arc::clone(&self.cancelled);
                Box::pin(async move {
                    if value.url.contains("slow") {
                        let token = options.cancel.unwrap_or_default();
                        tokio::select! {
                            biased;
                            _ = token.cancelled() => {
                                cancelled_flag.store(true, Ordering::Release);
                                return Err("cancelled".into());
                            }
                            _ = tokio::time::sleep(Duration::from_millis(500)) => {}
                        }
                    }
                    if value.url.contains("prefix") {
                        let full = vec![b'A'; 4096];
                        let limit = options.max_bytes.unwrap_or(full.len() as u64) as usize;
                        let truncated = options.truncate && full.len() > limit;
                        let body = full[..limit.min(full.len())].to_vec();
                        return Ok(crate::wasm_runtime::HttpResponseWithMeta {
                            response: host_io::Response {
                                status: 200,
                                headers: vec![],
                                body,
                                url: value.url,
                            },
                            truncated,
                        });
                    }
                    Ok(crate::wasm_runtime::HttpResponseWithMeta {
                        response: host_io::Response {
                            status: 200,
                            headers: vec![],
                            body: b"fast-ok".to_vec(),
                            url: value.url,
                        },
                        truncated: false,
                    })
                })
            }
        }

        let script = r#"
        module.exports = {
          async call(method) {
            if (method === 'slow') {
              const res = await nonsHost.httpRequest({ url: 'https://example.com/slow', method: 'GET', requestId: 'req-slow' });
              return { status: res.status };
            }
            if (method === 'fast') {
              const res = await nonsHost.httpRequest({ url: 'https://example.com/fast', method: 'GET' });
              return { status: res.status, text: new TextDecoder().decode(res.body) };
            }
            if (method === 'cancel-slow') {
              const p = nonsHost.httpRequest({ url: 'https://example.com/slow', method: 'GET', requestId: 'req-cancel' });
              setTimeout(() => nonsHost.httpCancel('req-cancel'), 20);
              try {
                await p;
                return { cancelled: false };
              } catch (e) {
                return { cancelled: true, code: e && e.code };
              }
            }
            if (method === 'prefix') {
              const res = await nonsHost.httpRequest({ url: 'https://example.com/prefix', method: 'GET', maxBytes: 128, truncate: true });
              return { status: res.status, len: res.body.length, truncated: res.truncated };
            }
            if (method === 'error') {
              throw new Error('non-fatal');
            }
            return {};
          }
        };
        "#;

        let cancelled = Arc::new(AtomicBool::new(false));
        let rt = Arc::new(
            ConcurrentJsRuntime::from_script(
                script,
                Arc::new(RichMockHost {
                    cancelled: Arc::clone(&cancelled),
                }),
                Arc::new(AtomicBool::new(false)),
            )
            .await
            .unwrap(),
        );

        // True concurrency: fast call finishes while slow call is still in-flight.
        let rt_slow = Arc::clone(&rt);
        let slow_task = tokio::spawn(async move {
            rt_slow
                .call_typed::<serde_json::Value>("slow", "null")
                .await
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        let fast_started = Instant::now();
        let fast: serde_json::Value = rt.call_typed("fast", "null").await.unwrap();
        assert_eq!(fast["text"], "fast-ok");
        assert!(
            fast_started.elapsed() < Duration::from_millis(250),
            "fast call blocked behind slow call: {:?}",
            fast_started.elapsed()
        );
        let _ = slow_task.await.unwrap().unwrap();

        // Guest error must not kill the persistent runtime.
        assert!(rt.call("error", "null").await.is_err());
        assert!(rt.is_alive());

        // Real HTTP cancellation triggers host cancellation token immediately.
        let cancel_res: serde_json::Value = rt.call_typed("cancel-slow", "null").await.unwrap();
        assert_eq!(cancel_res["cancelled"], true);
        assert_eq!(cancel_res["code"], "cancelled");
        assert!(cancelled.load(Ordering::Acquire));

        // Prefix truncation returns partial body with truncated=true.
        let prefix: serde_json::Value = rt.call_typed("prefix", "null").await.unwrap();
        assert_eq!(prefix["status"], 200);
        assert_eq!(prefix["len"], 128);
        assert_eq!(prefix["truncated"], true);

        rt.shutdown().await;
    }
}
