//! Bounded per-scope hot Store pool for external WASM adapters.
//!
//! Each pooled Store retains only its compiled instance and WASI context; per-request
//! `HostHandler` / `host::Context` bindings are attached via `SwappableHost` for the
//! duration of a single call and cleared immediately on completion or cancellation.
use super::host;
use crate::{
    infrastructure::js_runtime::JsRuntime,
    model::AppResult,
    music::account::SessionContext,
    wasm_runtime::{host_io, HostHandler, Runtime},
};
use serde::de::DeserializeOwned;
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, RwLock, Weak,
    },
    time::{Duration, Instant},
};

pub(super) const POOL_MAX_IDLE: usize = 4;
pub(super) const POOL_IDLE_TTL: Duration = Duration::from_secs(300);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct InstanceScope {
    pub(super) session: SessionContext,
    pub(super) adapter_generation: u64,
}

pub(super) enum AdapterRuntime {
    Wasm(Runtime),
    Js(JsRuntime),
}

impl AdapterRuntime {
    pub(super) fn is_faulted(&self) -> bool {
        match self {
            Self::Wasm(runtime) => runtime.faulted,
            Self::Js(runtime) => runtime.faulted,
        }
    }

    pub(super) async fn call_typed<T: DeserializeOwned>(
        &mut self,
        method: &str,
        args: &str,
    ) -> AppResult<T> {
        match self {
            Self::Wasm(runtime) => runtime.call_typed(method, args).await,
            Self::Js(runtime) => runtime.call_typed(method, args).await,
        }
    }

    pub(super) async fn call(&mut self, method: &str, args: &str) -> AppResult<String> {
        match self {
            Self::Wasm(runtime) => runtime.call(method, args).await,
            Self::Js(runtime) => runtime.call(method, args).await,
        }
    }

    pub(super) async fn prepare_for_reuse(&mut self) -> bool {
        match self {
            Self::Wasm(runtime) => !runtime.faulted,
            Self::Js(runtime) => runtime.prepare_for_reuse().await,
        }
    }
}

pub(super) struct SwappableHost {
    interrupt: Arc<AtomicBool>,
    current: RwLock<Option<Arc<dyn HostHandler>>>,
}

impl SwappableHost {
    pub(super) fn new() -> Self {
        Self {
            interrupt: Arc::new(AtomicBool::new(false)),
            current: RwLock::new(None),
        }
    }

    pub(super) fn interrupt_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.interrupt)
    }

    pub(super) fn bind(
        self: &Arc<Self>,
        handler: Arc<dyn HostHandler>,
        context: Option<Arc<host::Context>>,
    ) -> HostBinding {
        self.interrupt.store(false, Ordering::Release);
        match self.current.write() {
            Ok(mut slot) => *slot = Some(handler),
            Err(error) => {
                crate::infrastructure::diagnostics::warn("adapter.pool_host_bind_lock", error);
            }
        }
        HostBinding {
            host: Arc::clone(self),
            context,
        }
    }

    fn clear(&self) {
        self.interrupt.store(true, Ordering::Release);
        match self.current.write() {
            Ok(mut slot) => *slot = None,
            Err(error) => {
                crate::infrastructure::diagnostics::warn("adapter.pool_host_clear_lock", error);
            }
        }
    }

    fn active(&self) -> AppResult<Arc<dyn HostHandler>> {
        let slot = self
            .current
            .read()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("adapter.pool_host_read_lock", error);
            })
            .map_err(|_| "internal")?;
        slot.clone().ok_or_else(|| "staleContext".into())
    }
}

pub(super) struct HostBinding {
    host: Arc<SwappableHost>,
    context: Option<Arc<host::Context>>,
}

impl HostBinding {
    pub(super) fn interrupt_flag(&self) -> Arc<AtomicBool> {
        self.host.interrupt_flag()
    }
}

impl Drop for HostBinding {
    fn drop(&mut self) {
        self.host.clear();
        if let Some(context) = &self.context {
            context.deactivate();
        }
    }
}

impl HostHandler for SwappableHost {
    fn http_request(
        &self,
        value: host_io::Request,
    ) -> Pin<Box<dyn Future<Output = AppResult<host_io::Response>> + Send + '_>> {
        Box::pin(async move {
            let handler = self.active()?;
            handler.http_request(value).await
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
            let handler = self.active()?;
            handler.http_request_with_options(value, options).await
        })
    }
    fn websocket_open(
        &self,
        url: String,
        protocol: String,
        timeout: u32,
    ) -> Pin<Box<dyn Future<Output = AppResult<u32>> + Send + '_>> {
        Box::pin(async move {
            let handler = self.active()?;
            handler.websocket_open(url, protocol, timeout).await
        })
    }
    fn websocket_send(
        &self,
        socket: u32,
        data: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = AppResult<()>> + Send + '_>> {
        Box::pin(async move {
            let handler = self.active()?;
            handler.websocket_send(socket, data).await
        })
    }
    fn websocket_close(
        &self,
        socket: u32,
    ) -> Pin<Box<dyn Future<Output = AppResult<()>> + Send + '_>> {
        Box::pin(async move {
            let handler = self.active()?;
            handler.websocket_close(socket).await
        })
    }
    fn next_event(
        &self,
        timeout: u32,
    ) -> Pin<Box<dyn Future<Output = AppResult<Option<host_io::Event>>> + Send + '_>> {
        Box::pin(async move {
            let handler = self.active()?;
            handler.next_event(timeout).await
        })
    }
    fn credential_read(&self) -> Pin<Box<dyn Future<Output = AppResult<Vec<u8>>> + Send + '_>> {
        Box::pin(async move {
            let handler = self.active()?;
            handler.credential_read().await
        })
    }
    fn credential_invalidate(&self) -> Pin<Box<dyn Future<Output = AppResult<()>> + Send + '_>> {
        Box::pin(async move {
            let handler = self.active()?;
            handler.credential_invalidate().await
        })
    }
    fn credential_replace(
        &self,
        data: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = AppResult<()>> + Send + '_>> {
        Box::pin(async move {
            let handler = self.active()?;
            handler.credential_replace(data).await
        })
    }
    fn credential_publish(
        &self,
        record: String,
        data: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = AppResult<()>> + Send + '_>> {
        Box::pin(async move {
            let handler = self.active()?;
            handler.credential_publish(record, data).await
        })
    }
    fn state_get(
        &self,
        key: String,
    ) -> Pin<Box<dyn Future<Output = AppResult<Option<String>>> + Send + '_>> {
        Box::pin(async move {
            let handler = self.active()?;
            handler.state_get(key).await
        })
    }
    fn state_set(
        &self,
        key: String,
        value: String,
    ) -> Pin<Box<dyn Future<Output = AppResult<()>> + Send + '_>> {
        Box::pin(async move {
            let handler = self.active()?;
            handler.state_set(key, value).await
        })
    }
    fn call<'a>(
        &'a self,
        operation: &'a str,
        args: &'a str,
    ) -> Pin<Box<dyn Future<Output = AppResult<String>> + Send + 'a>> {
        Box::pin(async move {
            let handler = self.active()?;
            handler.call(operation, args).await
        })
    }
}

pub(super) struct PooledInstance {
    pub(super) runtime: AdapterRuntime,
    pub(super) host: Arc<SwappableHost>,
    scope: InstanceScope,
    checkout_epoch: u64,
}

impl PooledInstance {
    pub(super) fn new(
        runtime: AdapterRuntime,
        host: Arc<SwappableHost>,
        scope: InstanceScope,
        checkout_epoch: u64,
    ) -> Self {
        Self {
            runtime,
            host,
            scope,
            checkout_epoch,
        }
    }
}

struct IdleEntry {
    runtime: AdapterRuntime,
    host: Arc<SwappableHost>,
    scope: InstanceScope,
    returned_at: Instant,
}

struct PoolState {
    epoch: u64,
    idle: Vec<IdleEntry>,
    idle_ttl: Duration,
    max_idle: usize,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PoolStats {
    pub(super) hits: u64,
    pub(super) misses: u64,
    pub(super) discards: u64,
    pub(super) idle: usize,
}

pub(super) struct InstancePool {
    state: Mutex<PoolState>,
    eviction_scheduled: AtomicBool,
    hits: AtomicU64,
    misses: AtomicU64,
    discards: AtomicU64,
}

impl Default for InstancePool {
    fn default() -> Self {
        Self::new(POOL_MAX_IDLE, POOL_IDLE_TTL)
    }
}

impl InstancePool {
    pub(super) fn new(max_idle: usize, idle_ttl: Duration) -> Self {
        Self {
            state: Mutex::new(PoolState {
                epoch: 1,
                idle: Vec::new(),
                idle_ttl,
                max_idle,
            }),
            eviction_scheduled: AtomicBool::new(false),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            discards: AtomicU64::new(0),
        }
    }

    pub(super) fn checkout(&self, scope: &InstanceScope) -> (Option<PooledInstance>, u64) {
        let mut dropped = Vec::new();
        let result = {
            let mut state = match self.state.lock() {
                Ok(state) => state,
                Err(error) => {
                    crate::infrastructure::diagnostics::warn("adapter.pool_checkout_lock", error);
                    self.misses.fetch_add(1, Ordering::Relaxed);
                    return (None, 0);
                }
            };
            let epoch = state.epoch;
            let now = Instant::now();
            let idle_ttl = state.idle_ttl;
            let mut retained = Vec::with_capacity(state.idle.len());
            for entry in state.idle.drain(..) {
                if entry.scope == *scope
                    && now.saturating_duration_since(entry.returned_at) < idle_ttl
                {
                    retained.push(entry);
                } else {
                    dropped.push(entry);
                }
            }
            let selected = retained.pop();
            state.idle = retained;
            (selected, epoch)
        };
        drop(dropped);
        match result.0 {
            Some(entry) => {
                self.hits.fetch_add(1, Ordering::Relaxed);
                (
                    Some(PooledInstance {
                        runtime: entry.runtime,
                        host: entry.host,
                        scope: entry.scope,
                        checkout_epoch: result.1,
                    }),
                    result.1,
                )
            }
            None => {
                self.misses.fetch_add(1, Ordering::Relaxed);
                (None, result.1)
            }
        }
    }

    pub(super) fn checkin(self: &Arc<Self>, instance: PooledInstance) {
        if instance.runtime.is_faulted() || instance.checkout_epoch == 0 {
            self.record_discard();
            drop(instance);
            return;
        }
        let mut dropped = Vec::new();
        let mut rejected = None;
        let should_schedule = {
            let mut state = match self.state.lock() {
                Ok(state) => state,
                Err(error) => {
                    crate::infrastructure::diagnostics::warn("adapter.pool_checkin_lock", error);
                    self.record_discard();
                    drop(instance);
                    return;
                }
            };
            if state.epoch != instance.checkout_epoch || state.max_idle == 0 {
                rejected = Some(instance);
                false
            } else {
                let now = Instant::now();
                let idle_ttl = state.idle_ttl;
                let mut retained = Vec::with_capacity(state.idle.len() + 1);
                for entry in state.idle.drain(..) {
                    if entry.scope == instance.scope
                        && now.saturating_duration_since(entry.returned_at) < idle_ttl
                    {
                        retained.push(entry);
                    } else {
                        dropped.push(entry);
                    }
                }
                while retained.len() >= state.max_idle {
                    dropped.push(retained.remove(0));
                }
                retained.push(IdleEntry {
                    runtime: instance.runtime,
                    host: instance.host,
                    scope: instance.scope,
                    returned_at: now,
                });
                state.idle = retained;
                !self.eviction_scheduled.swap(true, Ordering::AcqRel)
            }
        };
        drop(dropped);
        if let Some(instance) = rejected {
            self.record_discard();
            drop(instance);
            return;
        }
        if should_schedule {
            self.spawn_eviction();
        }
    }

    fn spawn_eviction(self: &Arc<Self>) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            self.eviction_scheduled.store(false, Ordering::Release);
            return;
        };
        let weak: Weak<Self> = Arc::downgrade(self);
        handle.spawn(async move {
            loop {
                let Some(pool) = weak.upgrade() else {
                    break;
                };
                let mut dropped = Vec::new();
                let next_deadline = {
                    let mut state = match pool.state.lock() {
                        Ok(state) => state,
                        Err(error) => {
                            crate::infrastructure::diagnostics::warn(
                                "adapter.pool_evict_lock",
                                error,
                            );
                            pool.eviction_scheduled.store(false, Ordering::Release);
                            break;
                        }
                    };
                    let now = Instant::now();
                    let idle_ttl = state.idle_ttl;
                    let mut retained = Vec::with_capacity(state.idle.len());
                    for entry in state.idle.drain(..) {
                        if now.saturating_duration_since(entry.returned_at) < idle_ttl {
                            retained.push(entry);
                        } else {
                            dropped.push(entry);
                        }
                    }
                    let earliest = retained
                        .iter()
                        .map(|entry| entry.returned_at + idle_ttl)
                        .min();
                    state.idle = retained;
                    if earliest.is_none() {
                        pool.eviction_scheduled.store(false, Ordering::Release);
                    }
                    earliest
                };
                drop(dropped);
                drop(pool);
                let Some(deadline) = next_deadline else {
                    break;
                };
                tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await;
            }
        });
    }

    pub(super) fn clear(&self) {
        let dropped = {
            let mut state = match self.state.lock() {
                Ok(state) => state,
                Err(error) => {
                    crate::infrastructure::diagnostics::warn("adapter.pool_clear_lock", error);
                    return;
                }
            };
            state.epoch = state.epoch.wrapping_add(1).max(1);
            std::mem::take(&mut state.idle)
        };
        drop(dropped);
    }

    pub(super) fn record_discard(&self) {
        self.discards.fetch_add(1, Ordering::Relaxed);
    }

    #[cfg(test)]
    pub(super) fn stats(&self) -> PoolStats {
        let idle = self.state.lock().map(|state| state.idle.len()).unwrap_or(0);
        PoolStats {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            discards: self.discards.load(Ordering::Relaxed),
            idle,
        }
    }

    #[cfg(test)]
    pub(super) fn set_idle_ttl(&self, ttl: Duration) {
        if let Ok(mut state) = self.state.lock() {
            state.idle_ttl = ttl;
        }
    }
}
