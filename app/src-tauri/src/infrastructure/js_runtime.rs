//! Native QuickJS (QuickJS-NG via `rquickjs`) runtime for JS music adapters.
//!
//! Mirrors the WASM Component transport (`initialize`, `shutdown`, `call`) and bridges
//! every `HostHandler` capability through `globalThis.nonsHost` with zero filesystem,
//! process, environment, or raw network access.
use crate::{
    infrastructure::wasm_runtime::{host_io, HostHandler},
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
use tokio_util::sync::CancellationToken;

const JS_MAX_STACK_BYTES: usize = 2 * 1024 * 1024;
const MAX_RANDOM_BYTES: usize = 65_536;
const MAX_TIMER_MS: f64 = 86_400_000.0;
const REUSE_DRAIN_TIMEOUT: Duration = Duration::from_millis(50);

struct TimerRegistry {
    next_id: AtomicU32,
    tokens: Mutex<HashMap<u32, CancellationToken>>,
}

impl Default for TimerRegistry {
    fn default() -> Self {
        Self {
            next_id: AtomicU32::new(1),
            tokens: Mutex::new(HashMap::new()),
        }
    }
}

impl TimerRegistry {
    fn alloc(&self) -> (u32, CancellationToken) {
        let mut id = self.next_id.fetch_add(1, Ordering::Relaxed);
        if id == 0 {
            id = self.next_id.fetch_add(1, Ordering::Relaxed);
        }
        let token = CancellationToken::new();
        if let Ok(mut map) = self.tokens.lock() {
            map.insert(id, token.clone());
        }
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

fn clamp_timer_duration(ms: f64) -> Duration {
    if !ms.is_finite() || ms <= 0.0 {
        Duration::ZERO
    } else {
        Duration::from_secs_f64((ms.min(MAX_TIMER_MS)) / 1000.0)
    }
}

/// Minimal bootstrap: provides CommonJS `module`/`exports`, a safe no-op `console`,
/// `TextEncoder`/`TextDecoder` backed by native UTF-8 helpers, and resolves adapter exports.
const BOOTSTRAP_PRELUDE: &str = r#"
globalThis.module = { exports: {} };
globalThis.exports = globalThis.module.exports;
if (typeof globalThis.console === 'undefined') {
  const noop = () => {};
  globalThis.console = { log: noop, info: noop, warn: noop, error: noop, debug: noop };
}
if (typeof globalThis.TextEncoder === 'undefined') {
  globalThis.TextEncoder = class TextEncoder {
    encode(input = '') {
      return globalThis.nonsHost.utf8Encode(String(input));
    }
  };
}
if (typeof globalThis.TextDecoder === 'undefined') {
  globalThis.TextDecoder = class TextDecoder {
    decode(input) {
      if (input == null) return '';
      if (input instanceof Uint8Array) return globalThis.nonsHost.utf8Decode(input);
      if (ArrayBuffer.isView(input)) {
        return globalThis.nonsHost.utf8Decode(new Uint8Array(input.buffer, input.byteOffset, input.byteLength));
      }
      if (input instanceof ArrayBuffer) {
        return globalThis.nonsHost.utf8Decode(new Uint8Array(input));
      }
      return globalThis.nonsHost.utf8Decode(new Uint8Array(input));
    }
  };
}
(function () {
  const activeTimers = new Map();
  globalThis.setTimeout = function setTimeout(fn, delay, ...args) {
    if (typeof fn !== 'function') {
      throw new TypeError('setTimeout callback must be a function');
    }
    const ms = Number(delay);
    const id = globalThis.nonsHost.__timerAlloc();
    activeTimers.set(id, true);
    globalThis.nonsHost.__timerWait(id, Number.isFinite(ms) ? ms : 0).then((fired) => {
      if (!fired || !activeTimers.has(id)) return;
      activeTimers.delete(id);
      globalThis.nonsHost.__timerClear(id);
      fn(...args);
    });
    return id;
  };
  globalThis.clearTimeout = function clearTimeout(id) {
    if (id == null) return;
    const num = Number(id);
    if (!Number.isFinite(num)) return;
    activeTimers.delete(num);
    globalThis.nonsHost.__timerClear(num);
  };
  globalThis.setInterval = function setInterval(fn, delay, ...args) {
    if (typeof fn !== 'function') {
      throw new TypeError('setInterval callback must be a function');
    }
    const ms = Number(delay);
    const safeMs = Number.isFinite(ms) && ms > 0 ? ms : 1;
    const id = globalThis.nonsHost.__timerAlloc();
    activeTimers.set(id, true);
    const step = () => {
      globalThis.nonsHost.__timerWait(id, safeMs).then((fired) => {
        if (!fired || !activeTimers.has(id)) return;
        fn(...args);
        if (activeTimers.has(id)) {
          step();
        }
      });
    };
    step();
    return id;
  };
  globalThis.clearInterval = globalThis.clearTimeout;
  globalThis.__nonsClearAllTimers = function __nonsClearAllTimers() {
    for (const id of activeTimers.keys()) {
      globalThis.nonsHost.__timerClear(id);
    }
    activeTimers.clear();
  };
})();
"#;

const RESOLVE_EXPORTS_SCRIPT: &str = r#"
(function () {
  const candidate =
    (globalThis.module && globalThis.module.exports && typeof globalThis.module.exports.call === 'function')
      ? globalThis.module.exports
      : (globalThis.nonsAdapter && typeof globalThis.nonsAdapter.call === 'function')
        ? globalThis.nonsAdapter
        : (typeof globalThis.call === 'function')
          ? { initialize: globalThis.initialize, shutdown: globalThis.shutdown, call: globalThis.call }
          : null;
  if (!candidate || typeof candidate.call !== 'function') {
    throw new Error('JS 适配器必须导出 call(method, args)');
  }
  globalThis.__nonsAdapterResolved = {
    initialize: typeof candidate.initialize === 'function' ? candidate.initialize.bind(candidate) : null,
    shutdown: typeof candidate.shutdown === 'function' ? candidate.shutdown.bind(candidate) : null,
    call: candidate.call.bind(candidate),
  };
})();
"#;

pub(crate) struct JsRuntime {
    runtime: AsyncRuntime,
    context: AsyncContext,
    interrupt: Arc<AtomicBool>,
    timers: Arc<TimerRegistry>,
    pub faulted: bool,
}

impl Drop for JsRuntime {
    fn drop(&mut self) {
        self.timers.cancel_all();
    }
}

impl JsRuntime {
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
        let timers = Arc::new(TimerRegistry::default());

        let source_owned = source.to_owned();
        let init_result: AppResult<()> = context
            .async_with(async |ctx| {
                install_host(&ctx, Arc::clone(&host), Arc::clone(&timers))
                    .map_err(|error| format_js_error(&ctx, error, "注入 nonsHost 失败"))?;
                ctx.eval::<(), _>(BOOTSTRAP_PRELUDE)
                    .catch(&ctx)
                    .map_err(|error| format!("JS 运行时预置脚本失败: {error}"))?;
                ctx.eval::<(), _>(source_owned)
                    .catch(&ctx)
                    .map_err(|error| format!("JS 适配器脚本加载失败: {error}"))?;
                ctx.eval::<(), _>(RESOLVE_EXPORTS_SCRIPT)
                    .catch(&ctx)
                    .map_err(|error| format!("JS 适配器导出解析失败: {error}"))?;
                invoke_optional_hook(&ctx, "initialize").await
            })
            .await
            .map_err(|error| format!("JS 初始化任务失败: {error:?}"))?;
        timers.cancel_all();
        init_result?;

        Ok(Self {
            runtime,
            context,
            interrupt,
            timers,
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
            "JS 适配器返回了无效 JSON".into()
        })
    }

    pub(crate) async fn call(&mut self, method: &str, args: &str) -> AppResult<String> {
        let text = self.call_raw(method, args).await?;
        if let Err(error) = serde_json::from_str::<serde_json::Value>(&text) {
            crate::infrastructure::diagnostics::warn("js.response.decode", error);
            self.faulted = true;
            return Err("JS 适配器返回了无效 JSON".into());
        }
        Ok(text)
    }

    async fn call_raw(&mut self, method: &str, args: &str) -> AppResult<String> {
        let method_owned = method.to_owned();
        let args_owned = args.to_owned();
        let result: AppResult<String> = self
            .context
            .async_with(async |ctx| {
                let resolved: Object<'_> =
                    ctx.globals()
                        .get("__nonsAdapterResolved")
                        .catch(&ctx)
                        .map_err(|error| format!("JS 适配器导出缺失: {error}"))?;
                let call_fn: Function<'_> = resolved
                    .get("call")
                    .catch(&ctx)
                    .map_err(|error| format!("JS 适配器缺少 call 方法: {error}"))?;
                let value: Value<'_> = call_fn
                    .call((method_owned, args_owned))
                    .catch(&ctx)
                    .map_err(|error| format!("JS 执行失败: {error}"))?;
                let resolved_value = await_if_promise(&ctx, value).await?;
                let call_output = if let Some(text) = resolved_value.as_string() {
                    text.to_string()
                        .map_err(|error| format!("JS 字符串转换失败: {error}"))
                } else {
                    match ctx.json_stringify(resolved_value).catch(&ctx) {
                        Ok(Some(json)) => json
                            .to_string()
                            .map_err(|error| format!("JS JSON 序列化失败: {error}")),
                        Ok(None) => Err("JS 适配器未返回有效结果".into()),
                        Err(error) => Err(format!("JS JSON 序列化失败: {error}")),
                    }
                };
                // Cancel any timers left behind by completed calls (e.g. Promise.race)
                // so they can never fire during a later pooled invocation.
                let _ = ctx.eval::<(), _>(
                    "if (typeof globalThis.__nonsClearAllTimers === 'function') globalThis.__nonsClearAllTimers();",
                );
                call_output
            })
            .await
            .map_err(|error| format!("JS 异步任务失败: {error:?}"))
            .and_then(|inner| inner);
        self.timers.cancel_all();
        if result.is_err() {
            self.faulted = true;
        }
        result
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

    #[allow(dead_code)]
    pub(crate) async fn shutdown(&mut self) {
        self.interrupt.store(false, Ordering::Release);
        let result: AppResult<()> = self
            .context
            .async_with(async |ctx| invoke_optional_hook(&ctx, "shutdown").await)
            .await
            .map_err(|error| format!("JS shutdown 任务失败: {error:?}"))
            .and_then(|inner| inner);
        if let Err(error) = result {
            crate::infrastructure::diagnostics::warn("js.shutdown.guest", error);
        }
    }
}

async fn invoke_optional_hook<'js>(ctx: &Ctx<'js>, name: &str) -> AppResult<()> {
    let resolved: Object<'js> = ctx
        .globals()
        .get("__nonsAdapterResolved")
        .catch(ctx)
        .map_err(|error| format!("JS 适配器导出缺失: {error}"))?;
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
            .map_err(|error| format!("JS 异步执行失败: {error}"))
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

fn install_host<'js>(
    ctx: &Ctx<'js>,
    host: Arc<dyn HostHandler>,
    timers: Arc<TimerRegistry>,
) -> rquickjs::Result<()> {
    let ns = Object::new(ctx.clone())?;

    // Timers (backed by Tokio sleep with per-timer cancellation tokens)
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

    let alloc_timers = Arc::clone(&timers);
    ns.set(
        "__timerAlloc",
        Function::new(ctx.clone(), move || -> u32 { alloc_timers.alloc().0 })?,
    )?;

    let wait_timers = Arc::clone(&timers);
    ns.set(
        "__timerWait",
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
    ns.set(
        "__timerClear",
        Function::new(ctx.clone(), move |id: u32| {
            clear_timers.cancel(id);
        })?,
    )?;

    // UTF-8 helpers (always pure, no host capability required)
    ns.set(
        "utf8Encode",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, text: String| -> rquickjs::Result<TypedArray<'js, u8>> {
                TypedArray::<u8>::new(ctx, text.into_bytes())
            },
        )?,
    )?;
    ns.set(
        "utf8Decode",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, value: Value<'js>| -> rquickjs::Result<String> {
                let bytes = value_to_bytes(&ctx, Some(value))?;
                Ok(String::from_utf8_lossy(&bytes).into_owned())
            },
        )?,
    )?;

    // randomBytes (gated by permissions.system, capped at 64 KiB like WASI)
    let random_host = Arc::clone(&host);
    ns.set(
        "randomBytes",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, len: usize| -> rquickjs::Result<TypedArray<'js, u8>> {
                if !random_host.system_capabilities() {
                    return Err(throw_host_error(&ctx, "permissionDenied".into()));
                }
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
        )?,
    )?;

    // monotonicMs (gated by permissions.system)
    let clock_host = Arc::clone(&host);
    let clock_origin = Instant::now();
    ns.set(
        "monotonicMs",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>| -> rquickjs::Result<f64> {
            if !clock_host.system_capabilities() {
                return Err(throw_host_error(&ctx, "permissionDenied".into()));
            }
            Ok(clock_origin.elapsed().as_secs_f64() * 1000.0)
        })?,
    )?;

    // host.call(operation, args)
    let call_host = Arc::clone(&host);
    ns.set(
        "call",
        Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, operation: String, args: Opt<String>| {
                let host = Arc::clone(&call_host);
                async move {
                    let args = args.0.unwrap_or_else(|| "{}".into());
                    host.call(&operation, &args)
                        .await
                        .map_err(|error| throw_host_error(&ctx, error))
                }
            }),
        )?,
    )?;

    // host.httpRequest(request)
    let http_host = Arc::clone(&host);
    ns.set(
        "httpRequest",
        Function::new(
            ctx.clone(),
            Async(move |ctx: Ctx<'js>, req: Object<'js>| {
                let host = Arc::clone(&http_host);
                let parsed = (|| -> rquickjs::Result<host_io::Request> {
                    let url: String = req.get("url")?;
                    let method: String = req
                        .get::<_, Option<String>>("method")?
                        .unwrap_or_else(|| "GET".into());
                    let headers =
                        parse_headers(&ctx, req.get::<_, Option<Value<'js>>>("headers")?)?;
                    let body = value_to_bytes(&ctx, req.get::<_, Option<Value<'js>>>("body")?)?;
                    let follow_redirects = req
                        .get::<_, Option<bool>>("followRedirects")?
                        .unwrap_or(true);
                    let timeout_ms = req.get::<_, Option<u32>>("timeoutMs")?.unwrap_or(0);
                    Ok(host_io::Request {
                        url,
                        method,
                        headers,
                        body,
                        follow_redirects,
                        timeout_ms,
                    })
                })();
                async move {
                    let request = parsed?;
                    let response = host
                        .http_request(request)
                        .await
                        .map_err(|error| throw_host_error(&ctx, error))?;
                    let out = Object::new(ctx.clone())?;
                    out.set("status", response.status)?;
                    out.set("url", response.url)?;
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
        )?,
    )?;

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
    Ok(())
}
