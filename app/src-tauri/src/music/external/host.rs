//! Source-scoped bindings for generic Host capabilities. No platform protocol here.
use super::*;
use crate::infrastructure::{
    http::{BinaryRequest, Http},
    websocket::Sockets,
};
use crate::music::{
    account::{AccountAccess, AccountRecord, OpaqueCredential},
    accounts::AccountManager,
    manager::AdapterManager,
};
use crate::wasm_runtime::host_io;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex, Weak,
};
use tokio_util::sync::CancellationToken;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Permissions {
    #[serde(default)]
    pub system: bool,
    pub state: bool,
    pub credentials: bool,
}
pub(crate) struct Services {
    pub accounts: Arc<AccountManager>,
    pub adapters: Weak<AdapterManager>,
    pub store: Arc<crate::storage::Store>,
    pub http: Arc<Http>,
    pub permissions: Permissions,
    pub descriptor: SourceDescriptor,
    state_lock: Mutex<()>,
}
impl Services {
    pub fn new(
        accounts: Arc<AccountManager>,
        adapters: Weak<AdapterManager>,
        store: Arc<crate::storage::Store>,
        http: Arc<Http>,
        permissions: Permissions,
        descriptor: SourceDescriptor,
    ) -> AppResult<Self> {
        Ok(Self {
            accounts,
            adapters,
            store,
            http,
            permissions,
            descriptor,
            state_lock: Mutex::new(()),
        })
    }
}
pub(crate) struct Context {
    pub services: Arc<Services>,
    context: Mutex<RequestContext>,
    pub active: Arc<AtomicBool>,
    pub cancel: CancellationToken,
    sockets: Sockets,
    pub pending: Mutex<Option<(AccountRecord, OpaqueCredential)>>,
    login: bool,
    diagnostics: Mutex<(std::time::Instant, u32)>,
    cache_invalidation_budget: Mutex<(std::time::Instant, u32)>,
}
impl Context {
    pub fn new(services: Arc<Services>, context: RequestContext, login: bool) -> Arc<Self> {
        let active = Arc::new(AtomicBool::new(true));
        let cancel = CancellationToken::new();
        Arc::new(Self {
            services,
            context: Mutex::new(context),
            sockets: Sockets::new(cancel.clone()),
            active,
            cancel,
            pending: Mutex::new(None),
            login,
            diagnostics: Mutex::new((std::time::Instant::now(), 0)),
            cache_invalidation_budget: Mutex::new((std::time::Instant::now(), 0)),
        })
    }
    pub fn deactivate(&self) {
        self.active.store(false, Ordering::Release);
        self.cancel.cancel();
    }
    pub fn check(&self) -> AppResult<RequestContext> {
        if !self.active.load(Ordering::Acquire) {
            return Err("staleContext".into());
        }
        let context = self
            .context
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("adapter.host_context_check_lock", error);
            })
            .map_err(|_| "internal")?
            .clone();
        let manager = self
            .services
            .adapters
            .upgrade()
            .ok_or("sourceUnavailable")?;
        let (session, generation) = manager
            .stamp(&self.services.descriptor.source)
            .map_err(|e| e.to_string())?;
        context
            .check(&session, generation)
            .map_err(|e| e.to_string())?;
        Ok(context)
    }
    pub fn renew(&self, next: RequestContext) -> AppResult<()> {
        let mut current = self
            .context
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("adapter.host_context_renew_lock", error);
            })
            .map_err(|_| "internal")?;
        if current.session != next.session || current.adapter_generation != next.adapter_generation
        {
            return Err("staleContext".into());
        }
        *current = next;
        Ok(())
    }
    pub async fn has_open_sockets(&self) -> bool {
        self.sockets.has_connections().await
    }
    pub async fn release(&self) {
        self.deactivate();
        self.sockets.clear().await;
        if let Ok(mut pending) = (self.pending.lock()).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("adapter.host_pending_release_lock", error);
        }) {
            pending.take();
        }
    }
}
impl Drop for Context {
    fn drop(&mut self) {
        self.deactivate();
    }
}
impl HostHandler for Context {
    fn call<'a>(
        &'a self,
        operation: &'a str,
        args: &'a str,
    ) -> Pin<Box<dyn Future<Output = AppResult<String>> + Send + 'a>> {
        Box::pin(async move {
            self.check()?;
            if operation == "cache.invalidate" {
                if args.len() > 8192 {
                    return Err("invalidData".into());
                }
                let parsed: serde_json::Value = if args.trim().is_empty() {
                    serde_json::json!({})
                } else {
                    serde_json::from_str(args)
                        .inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "adapter.host_cache_invalidate_decode",
                                error,
                            );
                        })
                        .map_err(|_| "invalidData")?
                };
                if !parsed.is_object() {
                    return Err("invalidData".into());
                }
                let Some(paths) =
                    crate::music::events::parse_cache_invalidation_paths(parsed.get("paths"))?
                else {
                    return Ok("null".into());
                };
                {
                    let mut budget = self
                        .cache_invalidation_budget
                        .lock()
                        .inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "adapter.host_cache_invalidate_budget_lock",
                                error,
                            );
                        })
                        .map_err(|_| "internal")?;
                    if budget.0.elapsed() >= std::time::Duration::from_secs(1) {
                        *budget = (std::time::Instant::now(), 0);
                    }
                    if budget.1 >= 16 {
                        return Err("rateLimited".into());
                    }
                    budget.1 += 1;
                }
                if let Some(manager) = self.services.adapters.upgrade() {
                    manager.invalidate_source_cache(self.services.descriptor.source.clone(), paths);
                }
                return Ok("null".into());
            }
            if operation != "diagnostic.report" || args.len() > 8192 {
                return Err("permissionDenied".into());
            }
            let raw_value: serde_json::Value = serde_json::from_str(args)
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "adapter.host_diagnostic_decode",
                        error,
                    );
                })
                .map_err(|_| "invalidData")?;
            let Some(object) = raw_value.as_object() else {
                return Err("invalidData".into());
            };
            if object.contains_key("operation") {
                #[derive(serde::Deserialize)]
                #[serde(deny_unknown_fields)]
                struct StructuredDiagnostic {
                    #[serde(default)]
                    level: Option<String>,
                    operation: String,
                    #[serde(default)]
                    ok: Option<bool>,
                    #[serde(default)]
                    message: Option<String>,
                }
                let entry: StructuredDiagnostic =
                    serde_json::from_value(raw_value).map_err(|_| "invalidData")?;
                let ok = entry.ok.unwrap_or(false);
                let level = match entry.level.as_deref() {
                    Some("info") => log::Level::Info,
                    Some("warn") => log::Level::Warn,
                    Some("error") => log::Level::Error,
                    Some(_) => return Err("invalidData".into()),
                    None if ok => log::Level::Info,
                    None => log::Level::Warn,
                };
                if !valid_diagnostic_operation(&entry.operation)
                    || entry.message.as_ref().is_some_and(|m| m.len() > 4096)
                {
                    return Err("invalidData".into());
                }
                let mut budget = self
                    .diagnostics
                    .lock()
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "adapter.host_diagnostic_budget_lock",
                            error,
                        );
                    })
                    .map_err(|_| "internal")?;
                if budget.0.elapsed() >= std::time::Duration::from_secs(1) {
                    *budget = (std::time::Instant::now(), 0);
                }
                if budget.1 >= 16 {
                    return Err("rateLimited".into());
                }
                budget.1 += 1;
                let redacted = crate::infrastructure::diagnostics::redact(
                    entry.message.as_deref().unwrap_or(""),
                );
                let level_name = match level {
                    log::Level::Info => "info",
                    log::Level::Warn => "warn",
                    _ => "error",
                };
                log::log!(
                    target: "nons::adapter",
                    level,
                    "source={} operation={} ok={} reason={}",
                    self.services.descriptor.source.as_str(),
                    entry.operation,
                    ok,
                    redacted
                );
                if let Some(manager) = self.services.adapters.upgrade() {
                    manager.record_diagnostic(
                        self.services.descriptor.source.as_str(),
                        "report",
                        level_name,
                        &entry.operation,
                        None,
                        ok,
                        &redacted,
                    );
                }
                return Ok("null".into());
            }
            if args.len() > 1024 {
                return Err("permissionDenied".into());
            }
            let value: std::collections::BTreeMap<String, String> =
                serde_json::from_value(raw_value)
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "adapter.host_diagnostic_decode",
                            error,
                        );
                    })
                    .map_err(|_| "invalidData")?;
            if value.len() > 3
                || value.iter().any(|(key, value)| {
                    !matches!(key.as_str(), "stage" | "class" | "code")
                        || value.len() > 64
                        || !value
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
                })
            {
                return Err("invalidData".into());
            }
            let mut budget = self
                .diagnostics
                .lock()
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "adapter.host_diagnostic_budget_lock",
                        error,
                    );
                })
                .map_err(|_| "internal")?;
            if budget.0.elapsed() >= std::time::Duration::from_secs(1) {
                *budget = (std::time::Instant::now(), 0);
            }
            if budget.1 >= 16 {
                return Err("rateLimited".into());
            }
            budget.1 += 1;
            let stage = value.get("stage").map(String::as_str).unwrap_or("-");
            let class = value.get("class").map(String::as_str).unwrap_or("-");
            let code = value.get("code").map(String::as_str).unwrap_or("-");
            log::warn!(target: "nons::adapter", "source={} stage={} class={} code={}", self.services.descriptor.source.as_str(), stage, class, code);
            if let Some(manager) = self.services.adapters.upgrade() {
                manager.record_diagnostic(
                    self.services.descriptor.source.as_str(),
                    "report",
                    "warn",
                    stage,
                    None,
                    false,
                    &format!("class={class} code={code}"),
                );
            }
            Ok("null".into())
        })
    }
    fn http_request(
        &self,
        value: host_io::Request,
    ) -> Pin<Box<dyn Future<Output = AppResult<host_io::Response>> + Send + '_>> {
        Box::pin(async move {
            self.http_request_with_options(
                value,
                crate::wasm_runtime::HttpRequestOptions::default(),
            )
            .await
            .map(|meta| meta.response)
        })
    }
    fn http_request_with_options(
        &self,
        value: host_io::Request,
        options: crate::wasm_runtime::HttpRequestOptions,
    ) -> Pin<
        Box<dyn Future<Output = AppResult<crate::wasm_runtime::HttpResponseWithMeta>> + Send + '_>,
    > {
        Box::pin(async move {
            self.check()?;
            let started = std::time::Instant::now();
            let child = match options.cancel {
                Some(extra) => {
                    if extra.is_cancelled() {
                        return Err("cancelled".into());
                    }
                    let linked = self.cancel.child_token();
                    let child = linked.clone();
                    tokio::spawn(async move {
                        tokio::select! {
                            biased;
                            _ = extra.cancelled() => child.cancel(),
                            _ = child.cancelled() => {}
                        }
                    });
                    Some(linked)
                }
                None => None,
            };
            let cancel = child.as_ref().unwrap_or(&self.cancel);
            let result = self
                .services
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
                        max_bytes: options.max_bytes,
                        truncate: options.truncate,
                    },
                    cancel,
                )
                .await;
            if let Some(child) = child {
                child.cancel();
            }
            let elapsed_ms = started.elapsed().as_millis() as u64;
            match result {
                Ok(response) => {
                    self.check()?;
                    if let Some(manager) = self.services.adapters.upgrade() {
                        manager.record_diagnostic(
                            self.services.descriptor.source.as_str(),
                            "host",
                            "info",
                            "http.request",
                            Some(elapsed_ms),
                            true,
                            "",
                        );
                    }
                    Ok(crate::wasm_runtime::HttpResponseWithMeta {
                        response: host_io::Response {
                            status: response.status,
                            headers: response
                                .headers
                                .into_iter()
                                .map(|(name, value)| host_io::Header { name, value })
                                .collect(),
                            body: response.body,
                            url: response.url,
                        },
                        truncated: response.truncated,
                    })
                }
                Err(error) => {
                    if let Some(manager) = self.services.adapters.upgrade() {
                        manager.record_diagnostic(
                            self.services.descriptor.source.as_str(),
                            "host",
                            "warn",
                            "http.request",
                            Some(elapsed_ms),
                            false,
                            &error,
                        );
                    }
                    Err(error)
                }
            }
        })
    }
    fn websocket_open(
        &self,
        url: String,
        protocol: String,
        timeout: u32,
    ) -> Pin<Box<dyn Future<Output = AppResult<u32>> + Send + '_>> {
        Box::pin(async move {
            self.check()?;
            let id = self.sockets.open(url, protocol, timeout).await?;
            self.check()?;
            Ok(id)
        })
    }
    fn websocket_send(
        &self,
        socket: u32,
        data: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = AppResult<()>> + Send + '_>> {
        Box::pin(async move {
            self.check()?;
            self.sockets.send(socket, data).await
        })
    }
    fn websocket_close(
        &self,
        socket: u32,
    ) -> Pin<Box<dyn Future<Output = AppResult<()>> + Send + '_>> {
        Box::pin(async move {
            self.check()?;
            self.sockets.close(socket).await
        })
    }
    fn next_event(
        &self,
        timeout: u32,
    ) -> Pin<Box<dyn Future<Output = AppResult<Option<host_io::Event>>> + Send + '_>> {
        Box::pin(async move {
            self.check()?;
            let value = self.sockets.next_event(timeout).await?;
            self.check()?;
            Ok(value)
        })
    }
    fn credential_read(&self) -> Pin<Box<dyn Future<Output = AppResult<Vec<u8>>> + Send + '_>> {
        Box::pin(async move {
            let context = self.check()?;
            if !self.services.permissions.credentials {
                return Err("permissionDenied".into());
            }
            if context.session.account.is_none() {
                return Ok(Vec::new());
            }
            let accounts = self.services.accounts.clone();
            let bytes = accounts
                .blocking(move |a| {
                    a.scoped_access(&context)?
                        .read(&context)
                        .map(|c| c.expose().to_vec())
                })
                .await
                .map_err(|e| e.to_string())?;
            self.check()?;
            Ok(bytes)
        })
    }
    fn credential_invalidate(&self) -> Pin<Box<dyn Future<Output = AppResult<()>> + Send + '_>> {
        Box::pin(async move {
            let context = self.check()?;
            if !self.services.permissions.credentials
                || self.login
                || context.session.account.is_none()
            {
                return Err("permissionDenied".into());
            }
            self.services
                .accounts
                .clone()
                .blocking(move |accounts| {
                    accounts.scoped_access(&context)?;
                    accounts.invalidate(&context.session)
                })
                .await
                .map_err(|error| error.to_string())
        })
    }
    fn credential_replace(
        &self,
        data: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = AppResult<()>> + Send + '_>> {
        Box::pin(async move {
            let context = self.check()?;
            if !self.services.permissions.credentials {
                return Err("permissionDenied".into());
            }
            let credential = OpaqueCredential::new(data).map_err(|e| e.to_string())?;
            let accounts = self.services.accounts.clone();
            accounts
                .blocking(move |a| a.scoped_access(&context)?.replace(&context, credential))
                .await
                .map_err(|e| e.to_string())?;
            // AccountManager validated the write and advanced the session generation.
            // The caller's old business result is rejected by AdapterManager.
            Ok(())
        })
    }
    fn credential_publish(
        &self,
        metadata: String,
        data: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = AppResult<()>> + Send + '_>> {
        Box::pin(async move {
            let context = self.check()?;
            if !self.login || !self.services.permissions.credentials || metadata.len() > 16384 {
                return Err("permissionDenied".into());
            }
            let record: AccountRecord = serde_json::from_str(&metadata)
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "adapter.credential_metadata_decode",
                        error,
                    );
                })
                .map_err(|_| "invalidData")?;
            if record.reference.source != context.session.source || record.display_name.len() > 1024
            {
                return Err("invalidData".into());
            }
            record
                .avatar
                .validate_adapter()
                .map_err(|e| e.to_string())?;
            let credential = OpaqueCredential::new(data).map_err(|e| e.to_string())?;
            let mut pending = self
                .pending
                .lock()
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "adapter.credential_publish_lock",
                        error,
                    );
                })
                .map_err(|_| "internal")?;
            if pending.is_some() {
                return Err("invalidData".into());
            }
            *pending = Some((record, credential));
            Ok(())
        })
    }
    fn state_get(
        &self,
        key: String,
    ) -> Pin<Box<dyn Future<Output = AppResult<Option<String>>> + Send + '_>> {
        Box::pin(async move {
            self.check()?;
            if !self.services.permissions.state || !crate::music::adapter_state::valid_key(&key) {
                return Err("permissionDenied".into());
            }
            let services = self.services.clone();
            let value = tauri::async_runtime::spawn_blocking(move || {
                let _guard = services
                    .state_lock
                    .lock()
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn("adapter.state_read_lock", error);
                    })
                    .map_err(|_| "状态锁不可用")?;
                crate::music::adapter_state::read(
                    &services.store,
                    &services.descriptor.source,
                    &key,
                )
            })
            .await
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("adapter.state_read_task_join", error);
            })
            .map_err(|_| "状态读取失败")??;
            self.check()?;
            Ok(value)
        })
    }
    fn state_set(
        &self,
        key: String,
        value: String,
    ) -> Pin<Box<dyn Future<Output = AppResult<()>> + Send + '_>> {
        Box::pin(async move {
            let context = self.check()?;
            if !self.services.permissions.state
                || !crate::music::adapter_state::valid_key(&key)
                || value.len() > crate::music::adapter_state::MAX_VALUE_BYTES
            {
                return Err("permissionDenied".into());
            }
            let services = self.services.clone();
            let active = self.active.clone();
            tauri::async_runtime::spawn_blocking(move || {
                let _guard = services
                    .state_lock
                    .lock()
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn("adapter.state_write_lock", error);
                    })
                    .map_err(|_| "状态锁不可用")?;
                let check = || -> AppResult<()> {
                    if !active.load(Ordering::Acquire) {
                        return Err("staleContext".into());
                    }
                    let manager = services.adapters.upgrade().ok_or("sourceUnavailable")?;
                    let (session, generation) = manager
                        .stamp(&context.session.source)
                        .map_err(|e| e.to_string())?;
                    context
                        .check(&session, generation)
                        .map_err(|e| e.to_string())
                };
                crate::music::adapter_state::write(
                    &services.store,
                    &services.descriptor.source,
                    &key,
                    &value,
                    check,
                )
            })
            .await
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("adapter.state_write_task_join", error);
            })
            .map_err(|_| "状态保存失败")??;
            self.check()?;
            Ok(())
        })
    }
}

pub(crate) fn valid_diagnostic_operation(operation: &str) -> bool {
    !operation.is_empty()
        && operation.len() <= 64
        && operation
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removed_network_permissions_deserialize_without_policy() {
        let permissions: Permissions = serde_json::from_str(
            r#"{"http":false,"websocket":true,"httpHosts":["bad host"],"websocketHosts":["wss host"],"system":false,"state":false,"credentials":false}"#,
        )
        .unwrap();
        assert!(!permissions.system);
        assert!(!permissions.state);
        assert!(!permissions.credentials);
    }

    #[test]
    fn diagnostic_operation_validation_allows_dot_dash_underscore_only() {
        assert!(valid_diagnostic_operation("report.upload"));
        assert!(valid_diagnostic_operation("playback_report-v1"));
        assert!(!valid_diagnostic_operation(""));
        assert!(!valid_diagnostic_operation("bad\nline"));
        assert!(!valid_diagnostic_operation(&"a".repeat(65)));
    }
}
