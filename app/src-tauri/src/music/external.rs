//! Backend-only v1 adapter bridge. Reuses the Component transport, never PluginManager.
use super::{
    adapter::*, business::*, connection::*, identity::*, lyric::*, mv::*, resource::*, ErrorCode,
    MusicResult,
};
use crate::{
    infrastructure::js_runtime::{ConcurrentJsRuntime, JsRuntime},
    model::AppResult,
    wasm_runtime::{self as runtime, HostHandler, Runtime},
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    future::Future,
    path::Path,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
};
use wasmtime::{component::Component, Engine};
pub(crate) mod host;
mod pool;
mod sessions;

// Held inside the blocking closure, including when the loading future is dropped.
static COMPILATIONS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
struct NoCapabilities;
impl HostHandler for NoCapabilities {
    fn call<'a>(
        &'a self,
        _: &'a str,
        _: &'a str,
    ) -> Pin<Box<dyn Future<Output = AppResult<String>> + Send + 'a>> {
        Box::pin(async { Err("permissionDenied".into()) })
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "status",
    content = "data",
    rename_all = "camelCase",
    deny_unknown_fields
)]
enum Reply<T> {
    Ok(T),
    Error(super::MusicError),
}
// Transport DTO only: URLs never acquire Serialize on the domain resource type.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireResourceMetadata {
    #[serde(flatten)]
    metadata: ResourceMetadata,
    #[serde(default)]
    loudness: Option<super::resource::ResourceLoudness>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireResource {
    metadata: WireResourceMetadata,
    url: String,
    headers: Vec<(String, String)>,
    #[serde(default)]
    backup_urls: Vec<String>,
}
#[derive(Deserialize)]
struct WireCover {
    url: String,
    #[serde(default)]
    headers: Vec<(String, String)>,
}

enum AdapterBackend {
    Wasm {
        engine: Engine,
        component: Arc<tokio::sync::RwLock<Option<(Component, std::time::Instant)>>>,
    },
    Js {
        source: Arc<str>,
    },
}

fn is_js_entry(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("js"))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum AdapterLifecycle {
    #[default]
    Pooled,
    Persistent,
}

struct PersistentInstance {
    runtime: Arc<ConcurrentJsRuntime>,
    _binding: pool::HostBinding,
    context: Option<Arc<host::Context>>,
    scope: pool::InstanceScope,
}

impl Drop for PersistentInstance {
    fn drop(&mut self) {
        if let Some(context) = &self.context {
            context.deactivate();
        }
    }
}

pub struct ExternalAdapter {
    descriptor: SourceDescriptor,
    path: std::path::PathBuf,
    backend: AdapterBackend,
    lifecycle: AdapterLifecycle,
    services: Option<Arc<host::Services>>,
    sessions: Arc<sessions::Sessions>,
    pool: Arc<pool::InstancePool>,
    persistent: Mutex<Option<PersistentInstance>>,
    persistent_epoch: AtomicU64,
    persistent_init: tokio::sync::Mutex<()>,
    configuration: std::sync::RwLock<serde_json::Map<String, serde_json::Value>>,
    settings: Option<super::settings::AdapterSettingsDefinition>,
    connection_methods: Vec<LoginMethod>,
    lyric_platforms: std::collections::BTreeSet<String>,
}
const ADAPTER_IDLE_TTL: std::time::Duration = std::time::Duration::from_secs(300);

impl ExternalAdapter {
    fn schedule_idle_eviction(&self) {
        let AdapterBackend::Wasm { component, .. } = &self.backend else {
            return;
        };
        let component = Arc::downgrade(component);
        let sessions = Arc::downgrade(&self.sessions);
        tokio::spawn(async move {
            tokio::time::sleep(ADAPTER_IDLE_TTL).await;
            let (Some(component), Some(sessions)) = (component.upgrade(), sessions.upgrade())
            else {
                return;
            };
            if !sessions.is_empty() {
                return;
            }
            let mut slot = component.write().await;
            if slot
                .as_ref()
                .is_some_and(|(_, used)| used.elapsed() >= ADAPTER_IDLE_TTL)
            {
                *slot = None;
            }
        });
    }
    async fn ensure_wasm_component(
        &self,
        engine: &Engine,
        component_slot: &Arc<tokio::sync::RwLock<Option<(Component, std::time::Instant)>>>,
    ) -> MusicResult<Component> {
        {
            let guard = component_slot.read().await;
            if let Some((component, _)) = guard.as_ref() {
                return Ok(component.clone());
            }
        }
        let mut guard = component_slot.write().await;
        if let Some((component, used)) = guard.as_mut() {
            *used = std::time::Instant::now();
            return Ok(component.clone());
        }
        let permit = COMPILATIONS.acquire().await.map_err(|error| {
            crate::infrastructure::diagnostics::warn("adapter.compile_admission", error);
            ErrorCode::RateLimited
        })?;
        let compile_engine = engine.clone();
        let path = self.path.clone();
        let compile_source = self.descriptor.source.clone();
        let component = tauri::async_runtime::spawn_blocking(move || {
            let _permit = permit;
            let bytes = std::fs::read(&path).inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("adapter.component_read", error);
            }).map_err(|_| ErrorCode::InvalidData)?;
            runtime::compile_component(&compile_engine, &bytes)
                .map(|compiled| {
                    log::info!(target: "nons::adapter", "source={} stage=lazy_compile cache={} elapsed_ms={}", compile_source.as_str(), compiled.cache, compiled.elapsed.as_millis());
                    compiled.component
                })
                .map_err(|error| {
                    log::error!(target: "nons::adapter", "stage=compile_component reason={error:#}");
                    ErrorCode::InvalidData
                })
        })
        .await
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("adapter.compile_join", error);
        })
        .map_err(|_| ErrorCode::Internal)??;
        *guard = Some((component.clone(), std::time::Instant::now()));
        drop(guard);
        self.schedule_idle_eviction();
        Ok(component)
    }

    async fn instantiate(
        &self,
        handler: Arc<dyn HostHandler>,
        interrupt: Arc<AtomicBool>,
    ) -> MusicResult<pool::AdapterRuntime> {
        match &self.backend {
            AdapterBackend::Wasm { engine, component } => {
                let component = self.ensure_wasm_component(engine, component).await?;
                let runtime = Runtime::from_component(engine.clone(), &component, handler)
                    .await
                    .map_err(|error| {
                        log::error!(target: "nons::adapter", "runtime_failure reason={error}");
                        ErrorCode::Internal
                    })?;
                Ok(pool::AdapterRuntime::Wasm(runtime))
            }
            AdapterBackend::Js { source } => {
                let runtime = JsRuntime::from_script(source, handler, interrupt)
                    .await
                    .map_err(|error| {
                        log::error!(target: "nons::adapter", "js_runtime_failure reason={error}");
                        ErrorCode::Internal
                    })?;
                Ok(pool::AdapterRuntime::Js(runtime))
            }
        }
    }
    /// Explicit backend loading only. No auto-discovery, frontend, WASI or credential access.
    #[cfg(test)]
    pub async fn load(path: &Path, expected: SourceDescriptor) -> MusicResult<Self> {
        Self::load_inner(
            path,
            expected,
            None,
            None,
            None,
            vec![],
            AdapterLifecycle::Pooled,
            Default::default(),
        )
        .await
    }
    #[cfg(test)]
    pub(crate) async fn load_with_host(
        path: &Path,
        services: Arc<host::Services>,
    ) -> MusicResult<Self> {
        Self::load_with_host_configured(path, services, None, Vec::new()).await
    }
    pub(crate) async fn load_with_host_configured(
        path: &Path,
        services: Arc<host::Services>,
        settings: Option<super::settings::AdapterSettingsDefinition>,
        connection_methods: Vec<LoginMethod>,
    ) -> MusicResult<Self> {
        Self::load_with_host_lifecycle(
            path,
            services,
            settings,
            connection_methods,
            AdapterLifecycle::Pooled,
        )
        .await
    }
    pub(crate) async fn load_with_host_lifecycle(
        path: &Path,
        services: Arc<host::Services>,
        settings: Option<super::settings::AdapterSettingsDefinition>,
        connection_methods: Vec<LoginMethod>,
        lifecycle: AdapterLifecycle,
    ) -> MusicResult<Self> {
        Self::load_with_host_lifecycle_and_lyrics(
            path,
            services,
            settings,
            connection_methods,
            lifecycle,
            Default::default(),
        )
        .await
    }
    pub(crate) async fn load_with_host_lifecycle_and_lyrics(
        path: &Path,
        services: Arc<host::Services>,
        settings: Option<super::settings::AdapterSettingsDefinition>,
        connection_methods: Vec<LoginMethod>,
        lifecycle: AdapterLifecycle,
        lyric_platforms: std::collections::BTreeSet<String>,
    ) -> MusicResult<Self> {
        Self::load_inner(
            path,
            services.descriptor.clone(),
            Some(services),
            None,
            settings,
            connection_methods,
            lifecycle,
            lyric_platforms,
        )
        .await
    }
    async fn load_inner(
        path: &Path,
        expected: SourceDescriptor,
        services: Option<Arc<host::Services>>,
        resource_descriptor: Option<&super::provider::ResourceProviderDescriptor>,
        settings: Option<super::settings::AdapterSettingsDefinition>,
        connection_methods: Vec<LoginMethod>,
        lifecycle: AdapterLifecycle,
        expected_lyric_platforms: std::collections::BTreeSet<String>,
    ) -> MusicResult<Self> {
        expected.validate()?;
        validate_lyric_platforms(&expected_lyric_platforms)?;
        // The initial external ABI has no login, lyrics or download methods.
        if services.is_none()
            && expected
                .capabilities
                .iter()
                .any(|c| !matches!(c, Capability::Search | Capability::Browse))
        {
            return Err(ErrorCode::Unsupported.into());
        }
        let backend = if is_js_entry(path) {
            let read_started = std::time::Instant::now();
            let script_path = path.to_owned();
            let source = tauri::async_runtime::spawn_blocking(move || {
                std::fs::read_to_string(&script_path)
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn("adapter.js_read", error);
                    })
                    .map_err(|_| ErrorCode::InvalidData)
            })
            .await
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("adapter.js_read_join", error);
            })
            .map_err(|_| ErrorCode::Internal)??;
            log::info!(
                target: "nons::adapter",
                "source={} stage=read_js bytes={} elapsed_ms={}",
                expected.source.as_str(),
                source.len(),
                read_started.elapsed().as_millis()
            );
            AdapterBackend::Js {
                source: Arc::from(source),
            }
        } else {
            let permit = COMPILATIONS.acquire().await.map_err(|error| {
                crate::infrastructure::diagnostics::warn("adapter.compile_admission", error);
                ErrorCode::RateLimited
            })?;
            let engine_started = std::time::Instant::now();
            let engine = runtime::engine().map_err(|error| {
                log::error!(target: "nons::adapter", "runtime_failure reason={error}");
                ErrorCode::Internal
            })?;
            log::info!(target: "nons::adapter", "source={} stage=create_engine elapsed_ms={}", expected.source.as_str(), engine_started.elapsed().as_millis());
            let compile_engine = engine.clone();
            let compile_path = path.to_owned();
            let compile_source = expected.source.clone();
            let component = tauri::async_runtime::spawn_blocking(move || {
                let _permit = permit;
                let read_started = std::time::Instant::now();
                let bytes = std::fs::read(&compile_path)
                    .inspect_err(|error| { crate::infrastructure::diagnostics::warn("adapter.component_read", error); }).map_err(|_| ErrorCode::InvalidData)?;
                log::info!(target: "nons::adapter", "source={} stage=read_component bytes={} elapsed_ms={}", compile_source.as_str(), bytes.len(), read_started.elapsed().as_millis());
                runtime::compile_component(&compile_engine, &bytes).map(|compiled| {
                    log::info!(target: "nons::adapter", "source={} stage=compile_component cache={} elapsed_ms={}", compile_source.as_str(), compiled.cache, compiled.elapsed.as_millis());
                    compiled.component
                }).map_err(|error| {
                    log::error!(target: "nons::adapter", "stage=compile_component reason={error:#}");
                    ErrorCode::InvalidData
                })
            })
            .await
            .inspect_err(|error| { crate::infrastructure::diagnostics::warn("adapter.compile_join", error); }).map_err(|_| ErrorCode::Internal)??;
            AdapterBackend::Wasm {
                engine,
                component: Arc::new(tokio::sync::RwLock::new(Some((
                    component,
                    std::time::Instant::now(),
                )))),
            }
        };
        let adapter = Self {
            descriptor: expected,
            path: path.to_owned(),
            backend,
            lifecycle,
            services,
            sessions: Arc::new(sessions::Sessions::default()),
            pool: Arc::new(pool::InstancePool::default()),
            persistent: Mutex::new(None),
            persistent_epoch: AtomicU64::new(1),
            persistent_init: tokio::sync::Mutex::new(()),
            configuration: Default::default(),
            settings,
            connection_methods,
            lyric_platforms: expected_lyric_platforms.clone(),
        };
        let initialize_started = std::time::Instant::now();
        let (actual, expected) = if let Some(descriptor) = resource_descriptor {
            let actual: super::provider::ResourceProviderDescriptor = adapter
                .invoke("music.resource-descriptor", "null", None)
                .await?;
            actual.validate()?;
            (
                serde_json::to_value(actual),
                serde_json::to_value(descriptor),
            )
        } else {
            let mut raw: serde_json::Value =
                adapter.invoke("music.descriptor", "null", None).await?;
            let actual_lyric_platforms: std::collections::BTreeSet<String> = raw
                .as_object_mut()
                .and_then(|object| object.remove("lyricPlatforms"))
                .map(serde_json::from_value)
                .transpose()
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "adapter.descriptor_lyric_platforms",
                        error,
                    );
                })
                .map_err(|_| ErrorCode::InvalidData)?
                .unwrap_or_default();
            validate_lyric_platforms(&actual_lyric_platforms)?;
            if actual_lyric_platforms != expected_lyric_platforms {
                return Err(ErrorCode::InvalidData.into());
            }
            let actual: SourceDescriptor = serde_json::from_value(raw)
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("adapter.descriptor_decode", error);
                })
                .map_err(|_| ErrorCode::InvalidData)?;
            actual.validate()?;
            (
                serde_json::to_value(actual),
                serde_json::to_value(&adapter.descriptor),
            )
        };
        log::info!(target: "nons::adapter", "source={} stage=initialize elapsed_ms={}", adapter.descriptor.source.as_str(), initialize_started.elapsed().as_millis());
        if actual
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("adapter.descriptor_actual_encode", error);
            })
            .map_err(|_| ErrorCode::InvalidData)?
            != expected
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "adapter.descriptor_expected_encode",
                        error,
                    );
                })
                .map_err(|_| ErrorCode::InvalidData)?
        {
            return Err(ErrorCode::InvalidData.into());
        }
        adapter.schedule_idle_eviction();
        Ok(adapter)
    }

    async fn invoke_fresh<T: DeserializeOwned>(
        &self,
        method: &str,
        args: &str,
        context: Option<&RequestContext>,
    ) -> MusicResult<T> {
        let handler: Arc<dyn HostHandler> = match (&self.services, context) {
            (Some(services), Some(context)) => {
                host::Context::new(services.clone(), context.clone(), false)
            }
            (Some(services), None) => host::Context::new(
                services.clone(),
                RequestContext {
                    session: services.accounts.session(&services.descriptor.source),
                    adapter_generation: 1,
                    deadline: None,
                    cancellation: Default::default(),
                },
                false,
            ),
            _ => Arc::new(NoCapabilities),
        };
        let mut runtime = self
            .instantiate(handler, Arc::new(AtomicBool::new(false)))
            .await?;
        let reply: Reply<T> = runtime.call_typed(method, args).await.map_err(|error| {
            log::error!(target: "nons::adapter", "runtime_failure reason={error}");
            if let Some(services) = &self.services {
                if let Some(manager) = services.adapters.upgrade() {
                    manager.record_diagnostic(
                        services.descriptor.source.as_str(),
                        "runtime",
                        "error",
                        method,
                        None,
                        false,
                        &error,
                    );
                }
            }
            ErrorCode::Internal
        })?;
        match reply {
            Reply::Ok(value) => Ok(value),
            Reply::Error(error) => Err(error),
        }
    }

    fn clear_persistent(&self) {
        self.persistent_epoch.fetch_add(1, Ordering::AcqRel);
        let removed = self.persistent.lock().ok().and_then(|mut slot| slot.take());
        if let Some(instance) = removed {
            if let Some(ctx) = &instance.context {
                ctx.deactivate();
            }
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                let runtime = Arc::clone(&instance.runtime);
                handle.spawn(async move {
                    runtime.shutdown().await;
                });
            }
        }
    }

    async fn ensure_persistent(
        &self,
        source: &Arc<str>,
        scope: &pool::InstanceScope,
    ) -> MusicResult<Arc<ConcurrentJsRuntime>> {
        if let Ok(slot) = self.persistent.lock() {
            if let Some(instance) = slot.as_ref() {
                if instance.scope == *scope && instance.runtime.is_alive() {
                    return Ok(Arc::clone(&instance.runtime));
                }
            }
        }
        let _init_guard = self.persistent_init.lock().await;
        if let Ok(slot) = self.persistent.lock() {
            if let Some(instance) = slot.as_ref() {
                if instance.scope == *scope && instance.runtime.is_alive() {
                    return Ok(Arc::clone(&instance.runtime));
                }
            }
        }
        let epoch = self.persistent_epoch.load(Ordering::Acquire);
        let persistent_ctx = RequestContext {
            session: scope.session.clone(),
            adapter_generation: scope.adapter_generation,
            deadline: None,
            cancellation: Default::default(),
        };
        let host_context = self
            .services
            .as_ref()
            .map(|services| host::Context::new(services.clone(), persistent_ctx, false));
        let handler: Arc<dyn HostHandler> = match &host_context {
            Some(ctx) => ctx.clone(),
            None => Arc::new(NoCapabilities),
        };
        let swappable = Arc::new(pool::SwappableHost::new());
        let binding = swappable.bind(handler, host_context.clone());
        let runtime = Arc::new(
            ConcurrentJsRuntime::from_script(source, swappable, binding.interrupt_flag())
                .await
                .map_err(|error| {
                    log::error!(target: "nons::adapter", "js_persistent_failure reason={error}");
                    if let Some(ctx) = &host_context {
                        ctx.deactivate();
                    }
                    ErrorCode::Internal
                })?,
        );
        if self.persistent_epoch.load(Ordering::Acquire) != epoch {
            if let Some(ctx) = &host_context {
                ctx.deactivate();
            }
            runtime.shutdown().await;
            return Err(ErrorCode::StaleContext.into());
        }
        let previous = self
            .persistent
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .replace(PersistentInstance {
                runtime: Arc::clone(&runtime),
                _binding: binding,
                context: host_context,
                scope: scope.clone(),
            });
        if let Some(prev) = previous {
            if let Some(ctx) = &prev.context {
                ctx.deactivate();
            }
            tokio::spawn(async move {
                prev.runtime.shutdown().await;
            });
        }
        Ok(runtime)
    }

    async fn invoke_persistent<T: DeserializeOwned>(
        &self,
        source: &Arc<str>,
        method: &str,
        args: &str,
        context: &RequestContext,
    ) -> MusicResult<T> {
        let scope = pool::InstanceScope {
            session: context.session.clone(),
            adapter_generation: context.adapter_generation,
        };
        let runtime = self.ensure_persistent(source, &scope).await?;
        let reply: Reply<T> = match runtime.call_typed(method, args).await {
            Ok(reply) => reply,
            Err(error) => {
                if !runtime.is_alive() {
                    let removed = self.persistent.lock().ok().and_then(|mut slot| {
                        if slot
                            .as_ref()
                            .is_some_and(|inst| Arc::ptr_eq(&inst.runtime, &runtime))
                        {
                            slot.take()
                        } else {
                            None
                        }
                    });
                    drop(removed);
                }
                log::error!(target: "nons::adapter", "runtime_failure reason={error}");
                if let Some(services) = &self.services {
                    if let Some(manager) = services.adapters.upgrade() {
                        manager.record_diagnostic(
                            services.descriptor.source.as_str(),
                            "runtime",
                            "error",
                            method,
                            None,
                            false,
                            &error,
                        );
                    }
                }
                return Err(ErrorCode::Internal.into());
            }
        };
        if context.cancellation.is_cancelled() {
            return Err(ErrorCode::Cancelled.into());
        }
        match reply {
            Reply::Ok(value) => Ok(value),
            Reply::Error(error) => Err(error),
        }
    }

    async fn invoke<T: DeserializeOwned>(
        &self,
        method: &str,
        args: &str,
        context: Option<&RequestContext>,
    ) -> MusicResult<T> {
        // Bootstrap descriptor checks run before registration and stay one-shot.
        let Some(context) = context else {
            return self.invoke_fresh(method, args, None).await;
        };
        if context.cancellation.is_cancelled() {
            return Err(ErrorCode::Cancelled.into());
        }
        if context
            .deadline
            .is_some_and(|deadline| std::time::Instant::now() >= deadline)
        {
            return Err(ErrorCode::DeadlineExceeded.into());
        }
        // JS adapters opting into `lifecycle: "persistent"` keep a single concurrent runtime
        // scoped to (session, adapter_generation). WASM adapters declaring "persistent" stay pooled.
        if self.lifecycle == AdapterLifecycle::Persistent {
            if let AdapterBackend::Js { source } = &self.backend {
                return self.invoke_persistent(source, method, args, context).await;
            }
        }
        // Reuse warm Stores scoped by (session, adapter_generation) with a swappable per-call
        // HostHandler. Cancellation, traps, errors, open sockets, or generation changes drop the
        // Store so no poisoned or cross-session instance returns to the pool.
        let scope = pool::InstanceScope {
            session: context.session.clone(),
            adapter_generation: context.adapter_generation,
        };
        let host_context = self
            .services
            .as_ref()
            .map(|services| host::Context::new(services.clone(), context.clone(), false));
        let handler: Arc<dyn HostHandler> = match &host_context {
            Some(ctx) => ctx.clone(),
            None => Arc::new(NoCapabilities),
        };
        let (cached, checkout_epoch) = self.pool.checkout(&scope);
        let (mut instance, binding) = match cached {
            Some(instance) => {
                let binding = instance.host.bind(handler, host_context.clone());
                (instance, binding)
            }
            None => {
                let swappable = Arc::new(pool::SwappableHost::new());
                let binding = swappable.bind(handler, host_context.clone());
                let runtime = self
                    .instantiate(swappable.clone(), swappable.interrupt_flag())
                    .await?;
                (
                    pool::PooledInstance::new(runtime, swappable, scope, checkout_epoch),
                    binding,
                )
            }
        };
        let reply: Reply<T> = match instance.runtime.call_typed(method, args).await {
            Ok(reply) => reply,
            Err(error) => {
                if let Some(ctx) = &host_context {
                    if ctx.has_open_sockets().await {
                        ctx.release().await;
                    }
                }
                self.pool.record_discard();
                log::error!(target: "nons::adapter", "runtime_failure reason={error}");
                if let Some(services) = &self.services {
                    if let Some(manager) = services.adapters.upgrade() {
                        manager.record_diagnostic(
                            services.descriptor.source.as_str(),
                            "runtime",
                            "error",
                            method,
                            None,
                            false,
                            &error,
                        );
                    }
                }
                return Err(ErrorCode::Internal.into());
            }
        };
        let mut can_reuse = matches!(reply, Reply::Ok(_))
            && !instance.runtime.is_faulted()
            && !context.cancellation.is_cancelled()
            && !context
                .deadline
                .is_some_and(|deadline| std::time::Instant::now() >= deadline);
        if let Some(ctx) = &host_context {
            if ctx.has_open_sockets().await {
                ctx.release().await;
                can_reuse = false;
            } else if can_reuse && ctx.check().is_err() {
                can_reuse = false;
            }
        }
        // Unbind and deactivate the per-call HostHandler before draining/checking the Store back in.
        drop(binding);
        if can_reuse && instance.runtime.prepare_for_reuse().await {
            self.pool.checkin(instance);
        } else {
            self.pool.record_discard();
            drop(instance);
        }
        match reply {
            Reply::Ok(value) => Ok(value),
            Reply::Error(error) => Err(error),
        }
    }

    fn arguments(&self, request: &impl Serialize, context: &RequestContext) -> MusicResult<String> {
        let configuration = self
            .configuration
            .read()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("adapter.configuration_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?;
        Self::encode_arguments(&configuration, request, context)
    }
    fn encode_arguments(
        configuration: &serde_json::Map<String, serde_json::Value>,
        request: &impl Serialize,
        context: &RequestContext,
    ) -> MusicResult<String> {
        if context.cancellation.is_cancelled() {
            return Err(ErrorCode::Cancelled.into());
        }
        if context
            .deadline
            .is_some_and(|deadline| std::time::Instant::now() >= deadline)
        {
            return Err(ErrorCode::DeadlineExceeded.into());
        }
        let mut arguments = serde_json::json!({
            "request": request,
            "session": context.session,
            "adapterGeneration": context.adapter_generation,
        });
        if !configuration.is_empty() {
            arguments["configuration"] = serde_json::Value::Object(configuration.clone());
        }
        serde_json::to_string(&arguments)
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("adapter.arguments_encode", error);
            })
            .map_err(|_| ErrorCode::InvalidData.into())
    }

    fn set_configuration(
        &self,
        values: &serde_json::Map<String, serde_json::Value>,
    ) -> MusicResult<()> {
        *self
            .configuration
            .write()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("adapter.configuration_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)? = values.clone();
        self.pool.clear();
        self.clear_persistent();
        Ok(())
    }
    fn wire_resource(&self, wire: WireResource, operation: &str) -> MusicResult<PlaybackResource> {
        self.wire_resource_with_loudness(wire, operation)
            .map(|resolved| resolved.resource)
    }
    fn wire_resource_with_loudness(
        &self,
        wire: WireResource,
        operation: &str,
    ) -> MusicResult<super::resource::ResolvedResource> {
        let mut urls =
            std::iter::once(wire.url.as_str()).chain(wire.backup_urls.iter().map(String::as_str));
        for url in urls.by_ref() {
            crate::infrastructure::http::checked_url(url)
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(operation, error);
                })
                .map_err(|_| ErrorCode::PermissionDenied)?;
        }
        let primary = HttpAccess {
            url: wire.url,
            headers: wire.headers,
        };
        let access = if wire.backup_urls.is_empty() {
            ResourceAccess::Http(primary)
        } else {
            ResourceAccess::HttpFallback {
                primary,
                backup_urls: wire.backup_urls,
            }
        };
        let loudness = wire.metadata.loudness.and_then(|l| l.sanitized());
        Ok(super::resource::ResolvedResource {
            resource: PlaybackResource {
                metadata: wire.metadata.metadata,
                access,
            },
            loudness,
        })
    }
}

/// Uses the shared Component executor and Host, without registering a music platform.
pub(crate) struct ResourceComponent {
    runtime: ExternalAdapter,
    descriptor: super::provider::ResourceProviderDescriptor,
}
impl ResourceComponent {
    pub(crate) async fn load(
        path: &Path,
        descriptor: super::provider::ResourceProviderDescriptor,
        services: Arc<host::Services>,
        settings: Option<super::settings::AdapterSettingsDefinition>,
    ) -> MusicResult<Self> {
        Self::load_with_lifecycle(
            path,
            descriptor,
            services,
            settings,
            AdapterLifecycle::Pooled,
        )
        .await
    }
    pub(crate) async fn load_with_lifecycle(
        path: &Path,
        descriptor: super::provider::ResourceProviderDescriptor,
        services: Arc<host::Services>,
        settings: Option<super::settings::AdapterSettingsDefinition>,
        lifecycle: AdapterLifecycle,
    ) -> MusicResult<Self> {
        descriptor.validate()?;
        if services.permissions.credentials {
            return Err(ErrorCode::PermissionDenied.into());
        }
        let runtime = ExternalAdapter::load_inner(
            path,
            services.descriptor.clone(),
            Some(services),
            Some(&descriptor),
            settings,
            vec![],
            lifecycle,
            Default::default(),
        )
        .await?;
        Ok(Self {
            runtime,
            descriptor,
        })
    }
}
impl super::provider::ResourceProvider for ResourceComponent {
    fn descriptor(&self) -> &super::provider::ResourceProviderDescriptor {
        &self.descriptor
    }
    fn configure(&self, values: &serde_json::Map<String, serde_json::Value>) -> MusicResult<()> {
        self.runtime.set_configuration(values)
    }
    fn settings(&self) -> Option<super::settings::AdapterSettingsDefinition> {
        self.runtime.settings.clone()
    }
    fn revoke(&self) {
        self.runtime.revoke();
    }
    fn resolve_with_loudness<'a>(
        &'a self,
        request: &'a super::provider::ResourceRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, super::resource::ResolvedResource> {
        Box::pin(async move {
            request.validate(&self.descriptor)?;
            let wire: WireResource = self
                .runtime
                .invoke(
                    "music.resolve-resource",
                    &self.runtime.arguments(request, context)?,
                    Some(context),
                )
                .await?;
            self.runtime
                .wire_resource_with_loudness(wire, "adapter.resource_url_permissions")
        })
    }
    fn resolve<'a>(
        &'a self,
        request: &'a super::provider::ResourceRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, PlaybackResource> {
        Box::pin(async move {
            request.validate(&self.descriptor)?;
            let wire: WireResource = self
                .runtime
                .invoke(
                    "music.resolve-resource",
                    &self.runtime.arguments(request, context)?,
                    Some(context),
                )
                .await?;
            self.runtime
                .wire_resource(wire, "adapter.resource_url_permissions")
        })
    }
    fn search<'a>(
        &'a self,
        request: &'a super::provider::ResourceSearchRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, Page<MusicTrack>> {
        Box::pin(async move {
            request.validate(&self.descriptor)?;
            self.runtime
                .invoke(
                    "music.search-resources",
                    &self.runtime.arguments(request, context)?,
                    Some(context),
                )
                .await
        })
    }
}
impl MusicAdapter for ExternalAdapter {
    fn resolve_resource_with_loudness<'a>(
        &'a self,
        request: &'a super::provider::ResourceRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, super::resource::ResolvedResource> {
        Box::pin(async move {
            if !self
                .descriptor
                .supports_resource_platform(&request.track.reference.source)
            {
                return Err(ErrorCode::Unsupported.into());
            }
            if request.track.reference.source == self.descriptor.source {
                return self
                    .resolve_playback_with_loudness(
                        &ResolveRequest {
                            track: request.track.reference.clone(),
                            preferred_quality: request.preferred_quality.clone(),
                            allow_downgrade: request.allow_downgrade,
                        },
                        context,
                    )
                    .await;
            }
            let wire: WireResource = self
                .invoke(
                    "music.resolve-resource",
                    &self.arguments(request, context)?,
                    Some(context),
                )
                .await?;
            self.wire_resource_with_loudness(wire, "adapter.alternate_resource_url_permissions")
        })
    }
    fn resolve_resource<'a>(
        &'a self,
        request: &'a super::provider::ResourceRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, PlaybackResource> {
        Box::pin(async move {
            if !self
                .descriptor
                .supports_resource_platform(&request.track.reference.source)
            {
                return Err(ErrorCode::Unsupported.into());
            }
            if request.track.reference.source == self.descriptor.source {
                return self
                    .resolve_playback(
                        &ResolveRequest {
                            track: request.track.reference.clone(),
                            preferred_quality: request.preferred_quality.clone(),
                            allow_downgrade: request.allow_downgrade,
                        },
                        context,
                    )
                    .await;
            }
            let wire: WireResource = self
                .invoke(
                    "music.resolve-resource",
                    &self.arguments(request, context)?,
                    Some(context),
                )
                .await?;
            self.wire_resource(wire, "adapter.alternate_resource_url_permissions")
        })
    }
    fn cancel_login(&self, key: &str) {
        self.sessions.cancel(key);
    }
    fn revoke(&self) {
        self.sessions.revoke();
        self.pool.clear();
        self.clear_persistent();
        if let AdapterBackend::Wasm { component, .. } = &self.backend {
            if let Ok(mut slot) = component.try_write() {
                *slot = None;
            }
        }
    }
    fn account<'a>(
        &'a self,
        request: &'a super::business::AccountRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, super::business::AccountOutcome> {
        Box::pin(async move { self.account_request(request, context).await })
    }
    fn descriptor(&self) -> &SourceDescriptor {
        &self.descriptor
    }
    fn configure(&self, values: &serde_json::Map<String, serde_json::Value>) -> MusicResult<()> {
        self.set_configuration(values)
    }
    fn settings(&self) -> Option<super::settings::AdapterSettingsDefinition> {
        self.settings.clone()
    }
    fn connection_methods(&self) -> Vec<LoginMethod> {
        self.connection_methods.clone()
    }
    fn connection<'a>(
        &'a self,
        request: &'a super::connection::ConnectionRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, super::connection::ConnectionOutcome> {
        Box::pin(async move { self.connection_request(request, context).await })
    }
    fn read_track<'a>(
        &'a self,
        reference: &'a EntityRef,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, MusicTrack> {
        Box::pin(async move {
            context.check_reference(reference)?;
            self.invoke(
                "music.read-track",
                &self.arguments(reference, context)?,
                Some(context),
            )
            .await
        })
    }
    fn business<'a>(
        &'a self,
        request: &'a BusinessRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, BusinessResponse> {
        Box::pin(async move {
            self.invoke(
                "music.business",
                &self.arguments(request, context)?,
                Some(context),
            )
            .await
        })
    }
    fn search_mvs<'a>(
        &'a self,
        request: &'a MvSearchRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, Page<MvCandidate>> {
        Box::pin(async move {
            request.validate()?;
            let page: Page<MvCandidate> = self
                .invoke(
                    "music.search-mvs",
                    &self.arguments(request, context)?,
                    Some(context),
                )
                .await?;
            page.validate(&request.page)?;
            for candidate in &page.items {
                candidate.validate(&self.descriptor.source)?;
                candidate.cover.validate_adapter()?;
            }
            Ok(page)
        })
    }
    fn lyric_platforms(&self) -> std::collections::BTreeSet<String> {
        self.lyric_platforms.clone()
    }
    fn get_lyrics<'a>(
        &'a self,
        request: &'a LyricRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, Option<crate::model::Lyrics>> {
        Box::pin(async move {
            request.validate()?;
            let platform = request.track.as_ref().map(|t| t.reference.source.as_str());
            if !supports_lyric_platform(
                &self.descriptor.source,
                &self.descriptor.capabilities,
                &self.lyric_platforms,
                platform,
            ) {
                return Err(ErrorCode::Unsupported.into());
            }
            let mut result: Option<crate::model::Lyrics> = self
                .invoke(
                    "music.get-lyrics",
                    &self.arguments(request, context)?,
                    Some(context),
                )
                .await?;
            if let Some(lyrics) = result.as_mut() {
                validate_adapter_lyrics(lyrics, &self.descriptor.source)?;
            }
            Ok(result)
        })
    }
    fn lyric_match<'a>(
        &'a self,
        request: &'a LyricMatchRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, LyricMatchSubject> {
        Box::pin(async move {
            request.validate(&request.track.reference)?;
            if request.track.reference.source != self.descriptor.source {
                return Err(ErrorCode::Unsupported.into());
            }
            let subject: LyricMatchSubject = self
                .invoke(
                    "music.lyric-match",
                    &self.arguments(request, context)?,
                    Some(context),
                )
                .await?;
            subject.validate()?;
            Ok(subject)
        })
    }
    fn resolve_mv<'a>(
        &'a self,
        request: &'a MvResolveRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, PlaybackResource> {
        Box::pin(async move {
            request.validate(context)?;
            let wire: WireResource = self
                .invoke(
                    "music.resolve-mv",
                    &self.arguments(request, context)?,
                    Some(context),
                )
                .await?;
            self.wire_resource(wire, "adapter.mv_url_permissions")
        })
    }
    fn resolve_playback_with_loudness<'a>(
        &'a self,
        request: &'a ResolveRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, super::resource::ResolvedResource> {
        Box::pin(async move {
            request.validate(context)?;
            let wire: WireResource = self
                .invoke(
                    "music.resolve-playback",
                    &self.arguments(request, context)?,
                    Some(context),
                )
                .await?;
            self.wire_resource_with_loudness(wire, "adapter.playback_url_permissions")
        })
    }
    fn resolve_playback<'a>(
        &'a self,
        request: &'a ResolveRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, PlaybackResource> {
        Box::pin(async move {
            request.validate(context)?;
            let wire: WireResource = self
                .invoke(
                    "music.resolve-playback",
                    &self.arguments(request, context)?,
                    Some(context),
                )
                .await?;
            self.wire_resource(wire, "adapter.playback_url_permissions")
        })
    }
    fn resolve_cover<'a>(
        &'a self,
        request: &'a nons_music_adapter_sdk::cover::CoverRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, nons_music_adapter_sdk::cover::CoverResource> {
        Box::pin(async move {
            request.validate()?;
            let wire: WireCover = self
                .invoke(
                    "music.resolve-cover",
                    &self.arguments(request, context)?,
                    Some(context),
                )
                .await?;
            Ok(nons_music_adapter_sdk::cover::CoverResource {
                url: wire.url,
                headers: wire.headers,
            })
        })
    }
    fn report_playback<'a>(
        &'a self,
        request: &'a super::playback_report::PlaybackReportRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, ()> {
        Box::pin(async move {
            if !self
                .descriptor
                .capabilities
                .contains(&Capability::PlaybackReport)
            {
                return Err(ErrorCode::Unsupported.into());
            }
            request.validate(&self.descriptor.source)?;
            let _: Option<serde_json::Value> = self
                .invoke(
                    "music.report-playback",
                    &self.arguments(request, context)?,
                    Some(context),
                )
                .await?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod acceptance;
#[cfg(test)]
mod tests;
