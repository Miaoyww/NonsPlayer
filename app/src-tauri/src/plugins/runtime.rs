//! Functional-plugin capability binding to both WASM Component and native QuickJS runtimes.
use super::capability::Context;
pub(crate) use crate::wasm_runtime::engine;
use crate::{
    infrastructure::{
        http::BinaryRequest,
        js_runtime::{JsRuntime, JsRuntimeMode},
    },
    model::AppResult,
    wasm_runtime::{self, host_io, HostHandler},
};
use std::{
    future::Future,
    path::Path,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Instant,
};
use wasmtime::Engine;

impl HostHandler for Context {
    fn http_request(
        &self,
        value: host_io::Request,
    ) -> Pin<Box<dyn Future<Output = AppResult<host_io::Response>> + Send + '_>> {
        Box::pin(async move {
            self.check(None)?;
            let started = Instant::now();
            let result = self
                .http
                .binary_request(
                    BinaryRequest {
                        url: value.url,
                        method: value.method,
                        headers: value
                            .headers
                            .into_iter()
                            .map(|h| (h.name, h.value))
                            .collect(),
                        body: value.body,
                        follow_redirects: value.follow_redirects,
                        timeout_ms: value.timeout_ms,
                        max_bytes: None,
                        truncate: false,
                    },
                    &self.cancel,
                )
                .await;
            let elapsed_ms = started.elapsed().as_millis() as u64;
            match result {
                Ok(response) => {
                    self.check(None)?;
                    self.diagnostics.record(
                        &self.id,
                        "host",
                        "info",
                        "http.request",
                        Some(elapsed_ms),
                        true,
                        "",
                    );
                    Ok(host_io::Response {
                        status: response.status,
                        headers: response
                            .headers
                            .into_iter()
                            .map(|(name, value)| host_io::Header { name, value })
                            .collect(),
                        body: response.body,
                        url: response.url,
                    })
                }
                Err(error) => {
                    self.diagnostics.record(
                        &self.id,
                        "host",
                        "warn",
                        "http.request",
                        Some(elapsed_ms),
                        false,
                        &error,
                    );
                    Err(error)
                }
            }
        })
    }

    fn call<'a>(
        &'a self,
        operation: &'a str,
        args: &'a str,
    ) -> Pin<Box<dyn Future<Output = AppResult<String>> + Send + 'a>> {
        Box::pin(Context::call(self, operation, args))
    }
}

pub(crate) enum Runtime {
    Wasm(wasm_runtime::Runtime),
    Js(JsRuntime),
}

impl Runtime {
    pub fn is_js_entry(path: &Path) -> bool {
        path.extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("js"))
    }

    pub fn is_faulted(&self) -> bool {
        match self {
            Self::Wasm(runtime) => runtime.faulted,
            Self::Js(runtime) => runtime.faulted,
        }
    }

    pub async fn load(engine: Option<Engine>, path: &Path, context: Context) -> AppResult<Self> {
        if Self::is_js_entry(path) {
            let script_path = path.to_owned();
            let source = tauri::async_runtime::spawn_blocking(move || {
                std::fs::read_to_string(&script_path)
                    .map_err(|error| format!("读取 JS 插件后端失败：{error}"))
            })
            .await
            .map_err(|error| format!("读取 JS 插件后端任务失败：{error}"))??;
            let interrupt = Arc::new(AtomicBool::new(false));
            let cancel = context.cancel.clone();
            let interrupt_on_cancel = Arc::clone(&interrupt);
            tokio::spawn(async move {
                cancel.cancelled().await;
                interrupt_on_cancel.store(true, Ordering::Release);
            });
            let runtime = JsRuntime::from_script_with_mode(
                &source,
                Arc::new(context),
                interrupt,
                JsRuntimeMode::Persistent,
            )
            .await?;
            Ok(Self::Js(runtime))
        } else {
            let engine = engine.ok_or_else(|| "WASM Engine 不可用".to_owned())?;
            let runtime = wasm_runtime::Runtime::load_host(engine, path, Arc::new(context)).await?;
            Ok(Self::Wasm(runtime))
        }
    }

    pub async fn call(&mut self, method: &str, args: &str) -> AppResult<String> {
        match self {
            Self::Wasm(runtime) => runtime.call(method, args).await,
            Self::Js(runtime) => runtime.call(method, args).await,
        }
    }

    pub async fn shutdown(&mut self) {
        match self {
            Self::Wasm(runtime) => runtime.shutdown().await,
            Self::Js(runtime) => runtime.shutdown().await,
        }
    }
}
