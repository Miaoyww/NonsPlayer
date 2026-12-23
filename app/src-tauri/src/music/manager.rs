//! Backend registry, admission budgets and revocable resource ownership.
use super::{
    account::SessionContext, adapter::*, connection::*, identity::*, lyric::*, mv::*, resource::*,
    ErrorCode, MusicResult,
};
use std::{
    collections::BTreeMap,
    future::Future,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, Weak,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{Semaphore, SemaphorePermit};
mod providers;
mod retry;
pub use super::provider::PlaybackSource;
pub use providers::ResourceProviderStatus;

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}
type SessionProvider = Arc<dyn Fn() -> SessionContext + Send + Sync>;
struct Entry {
    adapter: Arc<dyn MusicAdapter>,
    session: SessionProvider,
    generation: Arc<AtomicU64>,
    accounts: Semaphore,
    reads: Semaphore,
    login_challenges: Mutex<BTreeMap<String, (SessionContext, u64, Instant)>>,
    revision: AtomicU64,
}
impl Entry {
    fn check(&self, context: &RequestContext) -> MusicResult<()> {
        if self.generation.load(Ordering::Acquire).is_multiple_of(2) {
            return Err(ErrorCode::SourceUnavailable.into());
        }
        context.check(&(self.session)(), self.generation.load(Ordering::Acquire))
    }
    async fn admit<'a>(
        &self,
        gate: &'a Semaphore,
        context: &RequestContext,
        operation: &'static str,
    ) -> MusicResult<SemaphorePermit<'a>> {
        self.check(context)?;
        let mut checks = tokio::time::interval_at(
            tokio::time::Instant::now() + Duration::from_millis(10),
            Duration::from_millis(10),
        );
        loop {
            tokio::select! {
                biased;
                _ = checks.tick() => self.check(context)?,
                permit = gate.acquire() => {
                    let permit = permit.inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(operation, error);
                    }).map_err(|_| ErrorCode::Internal)?;
                    self.check(context)?;
                    return Ok(permit);
                }
            }
        }
    }
}
#[derive(Default)]
pub struct AdapterManager {
    providers: Mutex<BTreeMap<SourceId, Arc<providers::ProviderEntry>>>,
    provider_loading: Mutex<BTreeMap<SourceId, ResourceProviderStatus>>,
    entries: Mutex<BTreeMap<SourceId, Arc<Entry>>>,
    loading: Mutex<BTreeMap<SourceId, AdapterStatus>>,
    resources: Mutex<BTreeMap<String, Weak<ResourceTicket>>>,
    configuration: Mutex<BTreeMap<SourceId, serde_json::Map<String, serde_json::Value>>>,
    preference_store: Mutex<Option<Arc<crate::storage::Store>>>,
    cover_handles: super::cover_handles::CoverHandleRegistry,
    next_handle: AtomicU64,
}
/// This ownership token is backend-only. Access is never serialized or logged.
pub struct ResourceTicket {
    entry: Option<Arc<Entry>>,
    provider: Option<providers::ProviderLease>,
    lease: ResourceLease,
    resource: PlaybackResource,
    issued_at: Instant,
}
impl std::fmt::Debug for ResourceTicket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ResourceTicket([redacted])")
    }
}
impl ResourceTicket {
    #[cfg(test)]
    pub(crate) fn for_audio_test(url: String, headers: Vec<(String, String)>) -> Arc<Self> {
        Self::for_audio_test_access(ResourceAccess::Http(HttpAccess { url, headers }))
    }
    #[cfg(test)]
    pub(crate) fn for_audio_test_expired(url: String) -> Arc<Self> {
        Self::for_audio_test_access_with_ttl(
            ResourceAccess::Http(HttpAccess {
                url,
                headers: vec![],
            }),
            Duration::ZERO,
        )
    }
    #[cfg(test)]
    pub(crate) fn for_audio_test_fallback(url: String, backups: Vec<String>) -> Arc<Self> {
        Self::for_audio_test_access(ResourceAccess::HttpFallback {
            primary: HttpAccess {
                url,
                headers: vec![],
            },
            backup_urls: backups,
        })
    }
    #[cfg(test)]
    fn for_audio_test_access(access: ResourceAccess) -> Arc<Self> {
        Self::for_audio_test_access_with_ttl(access, Duration::from_secs(3600))
    }
    #[cfg(test)]
    fn for_audio_test_access_with_ttl(access: ResourceAccess, ttl: Duration) -> Arc<Self> {
        Arc::new(Self {
            entry: None,
            provider: None,
            lease: ResourceLease {
                handle: ResourceHandle::try_from("audio-test".to_owned()).unwrap(),
                context: RequestContext {
                    session: SessionContext {
                        source: SourceId::try_from("test".to_owned()).unwrap(),
                        account: None,
                        generation: 1,
                    },
                    adapter_generation: 1,
                    deadline: None,
                    cancellation: Cancellation::default(),
                },
                playback_generation: 0,
                valid_until: Instant::now() + ttl,
            },
            resource: PlaybackResource {
                access,
                metadata: ResourceMetadata {
                    actual_quality: "test".into(),
                    extent: PlaybackExtent::Full,
                    expires_at_ms: None,
                },
            },
            issued_at: Instant::now(),
        })
    }
    /// Lightweight atomic checks validate prepared resources without network/IO.
    pub fn check(&self, playback_generation: u64) -> MusicResult<()> {
        if let Some(provider) = &self.provider {
            return provider.check(&self.lease, playback_generation);
        }
        let Some(entry) = self.entry.as_ref() else {
            return self.lease.check(
                &self.lease.context.session,
                self.lease.context.adapter_generation,
                playback_generation,
            );
        };
        if entry.generation.load(Ordering::Acquire).is_multiple_of(2) {
            return Err(ErrorCode::SourceUnavailable.into());
        }
        self.lease.check(
            &(entry.session)(),
            entry.generation.load(Ordering::Acquire),
            playback_generation,
        )
    }
    pub(crate) fn uri(&self) -> &str {
        match &self.resource.access {
            ResourceAccess::Http(http) => &http.url,
            ResourceAccess::HttpFallback { primary, .. } => &primary.url,
        }
    }
    pub(crate) fn urls(&self) -> Vec<&str> {
        match &self.resource.access {
            ResourceAccess::Http(http) => vec![&http.url],
            ResourceAccess::HttpFallback {
                primary,
                backup_urls,
            } => std::iter::once(primary.url.as_str())
                .chain(backup_urls.iter().map(String::as_str))
                .collect(),
        }
    }
    pub(crate) fn quality(&self) -> &str {
        &self.resource.metadata.actual_quality
    }
    pub(crate) fn headers(&self) -> &[(String, String)] {
        match &self.resource.access {
            ResourceAccess::Http(http) => &http.headers,
            ResourceAccess::HttpFallback { primary, .. } => &primary.headers,
        }
    }
    pub(crate) fn age_ms(&self) -> u64 {
        self.issued_at
            .elapsed()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX)
    }
    #[cfg(test)]
    pub(crate) fn valid_for_ms(&self) -> u64 {
        self.lease
            .valid_until
            .saturating_duration_since(Instant::now())
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX)
    }
}
const PLAYBACK_TICKET_MAX_TTL_MS: u64 = 30 * 60 * 1000;

impl AdapterManager {
    pub(crate) fn attach_preference_store(&self, store: Arc<crate::storage::Store>) {
        self.cover_handles.attach_store(store.clone());
        if let Ok(mut slot) = self.preference_store.lock().inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("music.preference_store_lock", error);
        }) {
            *slot = Some(store);
        }
    }
    pub(crate) fn clear_configuration(&self, source: &SourceId) {
        if let Ok(mut values) = self.configuration.lock().inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("music.clear_configuration_lock", error);
        }) {
            values.remove(source);
        }
    }
    fn initial_configuration(
        &self,
        source: &SourceId,
        settings: Option<&super::settings::AdapterSettingsDefinition>,
    ) -> MusicResult<Option<serde_json::Map<String, serde_json::Value>>> {
        if let Some(values) = self
            .configuration
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.initial_configuration_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?
            .get(source)
            .cloned()
        {
            return Ok(Some(values));
        }
        let (Some(settings), Some(store)) = (
            settings.cloned(),
            self.preference_store
                .lock()
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "music.preference_store_access_lock",
                        error,
                    );
                })
                .map_err(|_| ErrorCode::Internal)?
                .clone(),
        ) else {
            return Ok(None);
        };
        let values = match super::settings::stored_values(&store, source, settings.clone()) {
            Ok(values) => values,
            Err(error) => {
                crate::infrastructure::diagnostics::warn("adapter.preferences_load", error);
                super::settings::default_values(settings).map_err(|_| ErrorCode::InvalidData)?
            }
        };
        self.configuration
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn(
                    "music.initial_configuration_save_lock",
                    error,
                );
            })
            .map_err(|_| ErrorCode::Internal)?
            .insert(source.clone(), values.clone());
        Ok(Some(values))
    }
    pub fn configure(
        &self,
        source: &SourceId,
        values: &serde_json::Map<String, serde_json::Value>,
    ) -> MusicResult<()> {
        let entry = self
            .entries
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.configure_entries_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?
            .get(source)
            .cloned();
        if let Some(entry) = entry {
            entry.adapter.configure(values)?;
        }
        self.configuration
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.configure_values_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?
            .insert(source.clone(), values.clone());
        Ok(())
    }
    pub fn cancel_login(&self, source: &SourceId, key: &str) -> MusicResult<()> {
        let entry = self.entry(source)?;
        entry
            .login_challenges
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn(
                    "music.cancel_login_challenges_lock",
                    error,
                );
            })
            .map_err(|_| ErrorCode::Internal)?
            .remove(key);
        entry.adapter.cancel_login(key);
        Ok(())
    }
    pub fn statuses(&self) -> MusicResult<Vec<AdapterStatus>> {
        // Use the same lock order as registration so its pending -> ready handoff is atomic to readers.
        let entries = self
            .entries
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.status_entries_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?;
        let loading = self
            .loading
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.status_loading_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?;
        let mut statuses: Vec<_> = entries
            .values()
            .map(|entry| AdapterStatus {
                descriptor: entry.adapter.descriptor().clone(),
                settings: entry.adapter.settings(),
                connection_methods: entry.adapter.connection_methods(),
                enabled: !entry.generation.load(Ordering::Acquire).is_multiple_of(2),
                loading: false,
                load_error: None,
            })
            .collect();
        for status in loading.values() {
            if !statuses
                .iter()
                .any(|ready| ready.descriptor.source == status.descriptor.source)
            {
                statuses.push(status.clone());
            }
        }
        Ok(statuses)
    }
    /// Package metadata is visible before compilation, but grants no runtime capability.
    pub(crate) fn begin_loading_with_settings(
        &self,
        descriptor: SourceDescriptor,
        settings: Option<super::settings::AdapterSettingsDefinition>,
        connection_methods: Vec<LoginMethod>,
    ) -> MusicResult<()> {
        descriptor.validate()?;
        if let Some(settings) = &settings {
            settings.validate()?;
        }
        if !LoginMethod::validate_all(&connection_methods) {
            return Err(ErrorCode::InvalidData.into());
        }
        self.loading
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.begin_loading_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?
            .insert(
                descriptor.source.clone(),
                AdapterStatus {
                    descriptor,
                    settings,
                    connection_methods,
                    enabled: false,
                    loading: true,
                    load_error: None,
                },
            );
        Ok(())
    }
    pub(crate) fn loading_failed(&self, source: &SourceId, reason: &str) {
        if let Ok(mut loading) = (self.loading.lock()).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("music.loading_failed_lock", error);
        }) {
            if let Some(status) = loading.get_mut(source) {
                status.loading = false;
                status.load_error = Some(crate::infrastructure::diagnostics::redact(reason));
            }
        }
    }
    pub fn register(
        &self,
        adapter: Arc<dyn MusicAdapter>,
        session: SessionProvider,
    ) -> MusicResult<()> {
        adapter.descriptor().validate()?;
        if !adapter.connection_methods().is_empty()
            && !adapter
                .descriptor()
                .capabilities
                .contains(&Capability::Account)
        {
            return Err(ErrorCode::InvalidData.into());
        }
        if let Some(settings) = adapter.settings() {
            super::settings::compile_definition(settings).map_err(|_| ErrorCode::InvalidData)?;
        }
        let source = adapter.descriptor().source.clone();
        if self
            .providers
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.register_providers_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?
            .contains_key(&source)
        {
            return Err(ErrorCode::InvalidData.into());
        }
        if (session)().source != source {
            return Err(ErrorCode::InvalidData.into());
        }
        let configured = self.initial_configuration(&source, adapter.settings().as_ref())?;
        if let Some(values) = configured {
            adapter.configure(&values)?;
        }
        let mut entries = self
            .entries
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.register_entries_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?;
        if entries.contains_key(&source) {
            return Err(ErrorCode::InvalidData.into());
        }
        entries.insert(
            source.clone(),
            Arc::new(Entry {
                adapter,
                session,
                generation: Arc::new(AtomicU64::new(1)),
                accounts: Semaphore::new(1),
                reads: Semaphore::new(4),
                login_challenges: Default::default(),
                revision: AtomicU64::new(0),
            }),
        );
        self.loading
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.register_loading_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?
            .remove(&source);
        Ok(())
    }
    /// Replace a runtime adapter while retaining old resource tickets. The old
    /// entry is removed from routing but remains alive through any tickets that
    /// already own it, so an upgrade does not stop audio already handed off.
    pub(crate) fn replace(
        &self,
        adapter: Arc<dyn MusicAdapter>,
        session: SessionProvider,
    ) -> MusicResult<()> {
        adapter.descriptor().validate()?;
        if !adapter.connection_methods().is_empty()
            && !adapter
                .descriptor()
                .capabilities
                .contains(&Capability::Account)
        {
            return Err(ErrorCode::InvalidData.into());
        }
        if let Some(settings) = adapter.settings() {
            super::settings::compile_definition(settings).map_err(|_| ErrorCode::InvalidData)?;
        }
        let source = adapter.descriptor().source.clone();
        if (session)().source != source {
            return Err(ErrorCode::InvalidData.into());
        }
        let configured = self.initial_configuration(&source, adapter.settings().as_ref())?;
        if let Some(values) = configured {
            adapter.configure(&values)?;
        }
        let entry = Arc::new(Entry {
            adapter,
            session,
            generation: Arc::new(AtomicU64::new(1)),
            accounts: Semaphore::new(1),
            reads: Semaphore::new(4),
            login_challenges: Default::default(),
            revision: AtomicU64::new(0),
        });
        self.entries
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .insert(source.clone(), entry);
        self.providers
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .remove(&source);
        self.loading
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .remove(&source);
        Ok(())
    }
    /// Remove an adapter from new request routing. Existing resource tickets
    /// retain their Arc-owned entry and can finish independently.
    pub(crate) fn remove(&self, source: &SourceId) -> MusicResult<()> {
        let removed_entry = self
            .entries
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .remove(source)
            .is_some();
        let removed_provider = self
            .providers
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .remove(source)
            .is_some();
        self.loading
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .remove(source);
        self.provider_loading
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .remove(source);
        if removed_entry || removed_provider {
            Ok(())
        } else {
            Err(ErrorCode::NotFound.into())
        }
    }
    pub fn set_enabled(&self, source: &SourceId, enabled: bool) -> MusicResult<()> {
        let entry = self.entry(source)?;
        entry
            .generation
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                (current.is_multiple_of(2) == enabled).then_some(current + 1)
            })
            .ok();
        if !enabled {
            entry.adapter.revoke();
            entry
                .login_challenges
                .lock()
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "music.disable_challenges_lock",
                        error,
                    );
                })
                .map_err(|_| ErrorCode::Internal)?
                .clear();
        }
        Ok(())
    }
    /// Internal built-in reload; package loading is introduced with external ABI.
    pub fn reload(&self, source: &SourceId) -> MusicResult<()> {
        let entry = self.entry(source)?;
        entry.generation.fetch_add(2, Ordering::AcqRel);
        entry.adapter.revoke();
        entry
            .login_challenges
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.reload_challenges_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?
            .clear();
        Ok(())
    }
    fn entry(&self, source: &SourceId) -> MusicResult<Arc<Entry>> {
        self.entries
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.adapter_entry_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?
            .get(source)
            .cloned()
            .ok_or_else(|| ErrorCode::SourceUnavailable.into())
    }
    pub fn supports(&self, source: &str, capability: Capability) -> bool {
        SourceId::try_from(source.to_owned())
            .ok()
            .and_then(|source| self.entry(&source).ok())
            .is_some_and(|entry| {
                entry
                    .adapter
                    .descriptor()
                    .capabilities
                    .contains(&capability)
            })
    }
    pub fn stamp(&self, source: &SourceId) -> MusicResult<(SessionContext, u64)> {
        if let Some(stamp) = self.provider_stamp(source)? {
            return Ok(stamp);
        }
        let entry = self.entry(source)?;
        if entry.generation.load(Ordering::Acquire).is_multiple_of(2) {
            return Err(ErrorCode::SourceUnavailable.into());
        }
        Ok(((entry.session)(), entry.generation.load(Ordering::Acquire)))
    }
    fn context(entry: &Entry) -> RequestContext {
        RequestContext {
            session: (entry.session)(),
            adapter_generation: entry.generation.load(Ordering::Acquire),
            deadline: None,
            cancellation: Cancellation::default(),
        }
    }
    async fn run<T>(
        &self,
        entry: &Entry,
        context: &RequestContext,
        future: impl Future<Output = MusicResult<T>>,
    ) -> MusicResult<T> {
        entry.check(context)?;
        tokio::pin!(future);
        let mut checks = tokio::time::interval_at(
            tokio::time::Instant::now() + Duration::from_millis(10),
            Duration::from_millis(10),
        );
        loop {
            tokio::select! {
                biased;
                _ = checks.tick() => entry.check(context)?,
                result = &mut future => { entry.check(context)?; return result; }
            }
        }
    }
    pub fn cache_identity(&self, source: &SourceId) -> MusicResult<String> {
        let (session, generation) = self.stamp(source)?;
        let entry = self.entry(source)?;
        serde_json::to_string(&(session, generation, entry.revision.load(Ordering::Acquire)))
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.cache_identity_encode", error);
            })
            .map_err(|_| ErrorCode::Internal.into())
    }
    /// Cached catalog data must pass the same admission checks as a live business read.
    pub(crate) fn authorize_business(
        &self,
        source: &SourceId,
        request: &super::business::BusinessRequest,
    ) -> MusicResult<String> {
        request.validate(source)?;
        let entry = self.entry(source)?;
        let context = Self::context(&entry);
        entry.check(&context)?;
        if !request.supported_by(&entry.adapter.descriptor().capabilities) {
            return Err(ErrorCode::Unsupported.into());
        }
        if request.requires_account() && context.session.account.is_none() {
            return Err(ErrorCode::Unauthenticated.into());
        }
        self.cache_identity(source)
    }
    /// Authorization is checked even for public cache hits. Stamp changes on disable/reload.
    pub fn cover_access(&self, url: &str) -> MusicResult<String> {
        if let Some(path) = super::cover_handles::parse_cover_handle(url) {
            let handle = self
                .cover_handles
                .resolve(&path)
                .ok_or(ErrorCode::InvalidData)?;
            let entry = self.entry(&handle.source)?;
            let generation = entry.generation.load(Ordering::Acquire);
            let context = Self::context(&entry);
            if generation.is_multiple_of(2)
                || context.session.account != handle.account
                || context.session.generation != handle.session_generation
            {
                return Err(ErrorCode::PermissionDenied.into());
            }
            return serde_json::to_string(&(
                "cover",
                handle.source,
                generation,
                context.session.account,
                context.session.generation,
            ))
            .map_err(|_| ErrorCode::InvalidData.into());
        }
        let entries = self
            .entries
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.cover_entries_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?;
        let mut owners = entries
            .values()
            .filter_map(|entry| {
                let generation = entry.generation.load(Ordering::Acquire);
                let descriptor = entry.adapter.descriptor();
                (!generation.is_multiple_of(2)
                    && nons_music_adapter_sdk::cover::checked_url(url).is_ok())
                .then(|| (descriptor.source.clone(), generation))
            })
            .collect::<Vec<_>>();
        for provider in self
            .providers
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.cover_providers_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?
            .values()
        {
            let generation = provider.generation.load(Ordering::Acquire);
            let descriptor = provider.adapter.descriptor();
            if !generation.is_multiple_of(2)
                && nons_music_adapter_sdk::cover::checked_url(url).is_ok()
            {
                owners.push((descriptor.id.clone(), generation));
            }
        }
        if owners.is_empty() {
            return Err(ErrorCode::PermissionDenied.into());
        }
        owners.sort();
        serde_json::to_string(&owners)
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.cover_scope_encode", error);
            })
            .map_err(|_| ErrorCode::InvalidData.into())
    }
    pub async fn resolve_cover(
        &self,
        url: &str,
    ) -> MusicResult<nons_music_adapter_sdk::cover::CoverResource> {
        use nons_music_adapter_sdk::cover::CoverRequest;
        let path = super::cover_handles::parse_cover_handle(url).ok_or(ErrorCode::InvalidData)?;
        let handle = self
            .cover_handles
            .resolve(&path)
            .ok_or(ErrorCode::InvalidData)?;
        let entry = self.entry(&handle.source)?;
        let context = Self::context(&entry);
        if entry.generation.load(Ordering::Acquire).is_multiple_of(2)
            || context.session.account != handle.account
            || context.session.generation != handle.session_generation
        {
            return Err(ErrorCode::PermissionDenied.into());
        }
        entry.check(&context)?;
        let request = CoverRequest {
            reference: handle.reference,
            size: path.size,
        };
        request.validate()?;
        let resource = self
            .run(
                &entry,
                &context,
                entry.adapter.resolve_cover(&request, &context),
            )
            .await?;
        validate_cover_resource(&resource)?;
        entry.check(&context)?;
        Ok(resource)
    }
    pub fn descriptors(&self) -> MusicResult<Vec<SourceDescriptor>> {
        Ok(self
            .entries
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.descriptors_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?
            .values()
            .map(|e| e.adapter.descriptor().clone())
            .collect())
    }
    pub async fn business(
        &self,
        source: &SourceId,
        request: &super::business::BusinessRequest,
    ) -> MusicResult<super::business::BusinessResponse> {
        crate::infrastructure::diagnostics::observe(source.as_str(), request.operation(), async {
            let entry = self.entry(source)?;
            let context = Self::context(&entry);
            if request.is_write() {
                return self.business_inner(&entry, &context, source, request).await;
            }
            self.run(
                &entry,
                &context,
                retry::rate_limited_or(
                    || self.business_inner(&entry, &context, source, request),
                    |response| matches!(response,
                        super::business::BusinessResponse::Summary(summary)
                        if summary.liked_error.as_ref().is_some_and(|error| error.code == ErrorCode::RateLimited)
                    ),
                ),
            )
            .await
        })
        .await
    }
    async fn business_inner(
        &self,
        entry: &Entry,
        context: &RequestContext,
        source: &SourceId,
        request: &super::business::BusinessRequest,
    ) -> MusicResult<super::business::BusinessResponse> {
        use super::business::*;
        request.validate(source)?;
        entry.check(&context)?;
        if !request.supported_by(&entry.adapter.descriptor().capabilities) {
            return Err(ErrorCode::Unsupported.into());
        }
        if request.requires_account() && context.session.account.is_none() {
            return Err(ErrorCode::Unauthenticated.into());
        }
        let _permit = entry
            .admit(&entry.reads, &context, "music.business_read_admission")
            .await?;
        let revision = entry.revision.load(Ordering::Acquire);
        let scope = format!("{}-{revision}", cursor_scope(request, &context)?);
        let internal = decode_cursor(request, &scope)?;
        let mut result = self
            .run(
                &entry,
                &context,
                entry.adapter.business(&internal, &context),
            )
            .await?;
        Self::probe_library_collections(source, request, &result);
        Self::probe_playlist_tracks(source, request, &result);
        result.validate(request, source)?;
        self.rewrite_business_covers(&mut result, source, &context);
        if let BusinessResponse::Summary(summary) = &result {
            if context.session.account.as_ref() != Some(&summary.account.reference.id) {
                return Err(ErrorCode::InvalidData.into());
            }
        }
        if !request.is_write() && entry.revision.load(Ordering::Acquire) != revision {
            return Err(ErrorCode::StaleContext.into());
        }
        match &mut result {
            BusinessResponse::Tracks(p) => encode_cursor(&mut p.page.next_cursor, &scope)?,
            BusinessResponse::Entities(p) => encode_cursor(&mut p.next_cursor, &scope)?,
            BusinessResponse::FavoritesPage(p) => encode_cursor(&mut p.next_cursor, &scope)?,
            _ => (),
        }
        entry.check(&context)?;
        if request.is_write() {
            entry.revision.fetch_add(1, Ordering::AcqRel);
        }
        Ok(result)
    }
    fn probe_library_collections(
        source: &SourceId,
        request: &super::business::BusinessRequest,
        result: &super::business::BusinessResponse,
    ) {
        let super::business::BusinessRequest::LibraryCollections {
            kind,
            filter,
            page: request_page,
        } = request
        else {
            return;
        };
        let super::business::BusinessResponse::Entities(response_page) = result else {
            return;
        };
        let kind = match kind {
            EntityKind::Track => "track",
            EntityKind::Playlist => "playlist",
            EntityKind::Album => "album",
            EntityKind::Artist => "artist",
        };
        let filter = match filter.as_str() {
            "all" | "mine" | "liked" | "created" | "collected" => filter.as_str(),
            _ => "other",
        };
        log::info!(
            target: "nons::music",
            "source={} operation=libraryCollections stage=adapter_response kind={} filter={} limit={} cursor_present={} items={} next_cursor_present={}",
            crate::infrastructure::diagnostics::field(source.as_str()),
            kind,
            filter,
            request_page.limit,
            request_page.cursor.is_some(),
            response_page.items.len(),
            response_page.next_cursor.is_some(),
        );
    }
    fn probe_playlist_tracks(
        source: &SourceId,
        request: &super::business::BusinessRequest,
        result: &super::business::BusinessResponse,
    ) {
        let super::business::BusinessRequest::Tracks {
            entity,
            page: request_page,
        } = request
        else {
            return;
        };
        if entity.kind != EntityKind::Playlist {
            return;
        }
        let super::business::BusinessResponse::Tracks(response_page) = result else {
            return;
        };
        log::info!(
            target: "nons::music",
            "source={} operation=tracks stage=adapter_response kind=playlist limit={} cursor_present={} items={} total_present={} total={:?} next_cursor_present={}",
            crate::infrastructure::diagnostics::field(source.as_str()),
            request_page.limit,
            request_page.cursor.is_some(),
            response_page.page.items.len(),
            response_page.total.is_some(),
            response_page.total,
            response_page.page.next_cursor.is_some(),
        );
    }
    pub async fn account(
        &self,
        source: &SourceId,
        request: &super::business::AccountRequest,
        accounts: &Arc<super::accounts::AccountManager>,
    ) -> MusicResult<super::business::AccountPresentation> {
        use super::business::AccountRequest;
        let operation = match request {
            AccountRequest::BeginLogin { .. } => "beginLogin",
            AccountRequest::PollLogin { .. } => "pollLogin",
            AccountRequest::Profile => "profile",
            AccountRequest::Logout => "logout",
        };
        crate::infrastructure::diagnostics::observe(
            source.as_str(),
            operation,
            self.account_inner(source, request, accounts),
        )
        .await
    }
    pub async fn connection(
        &self,
        source: &SourceId,
        request: &ConnectionRequest,
        accounts: &Arc<super::accounts::AccountManager>,
    ) -> MusicResult<ConnectionPresentation> {
        let entry = self.entry(source)?;
        let context = Self::context(&entry);
        entry.check(&context)?;
        let methods = entry.adapter.connection_methods();
        if methods.is_empty() {
            return Err(ErrorCode::Unsupported.into());
        }
        if let ConnectionRequest::Begin {
            method: Some(method),
        } = request
        {
            if !methods.iter().any(|candidate| &candidate.id == method) {
                return Err(ErrorCode::Unsupported.into());
            }
        }
        if let ConnectionRequest::Submit { values, .. } = request {
            if values.len() > 16
                || values.iter().any(|(key, value)| {
                    key.is_empty()
                        || key.len() > 64
                        || !key
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
                        || value.len() > 4096
                })
            {
                return Err(ErrorCode::InvalidData.into());
            }
        }
        if let ConnectionRequest::Submit { key, .. } | ConnectionRequest::Poll { key } = request {
            let mut challenges = entry
                .login_challenges
                .lock()
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "music.connection_challenge_lock",
                        error,
                    );
                })
                .map_err(|_| ErrorCode::Internal)?;
            challenges.retain(|key, (_, _, expires)| {
                let valid = Instant::now() < *expires;
                if !valid {
                    entry.adapter.cancel_login(key);
                }
                valid
            });
            let (session, generation, _) = challenges.get(key).ok_or(ErrorCode::StaleContext)?;
            if session != &context.session || *generation != context.adapter_generation {
                return Err(ErrorCode::StaleContext.into());
            }
        }
        let _permit = entry
            .admit(&entry.accounts, &context, "music.connection_admission")
            .await?;
        let outcome = self
            .run(
                &entry,
                &context,
                entry.adapter.connection(request, &context),
            )
            .await?;
        entry.check(&context)?;
        outcome.presentation.validate()?;
        if outcome
            .credential
            .as_ref()
            .is_some_and(|(record, _)| record.avatar.validate_adapter().is_err())
        {
            return Err(ErrorCode::InvalidData.into());
        }
        let valid = match (request, &outcome.presentation) {
            (ConnectionRequest::Begin { .. }, ConnectionPresentation::Challenge { .. })
            | (ConnectionRequest::Begin { .. }, ConnectionPresentation::Form { .. }) => {
                outcome.credential.is_none()
            }
            (
                ConnectionRequest::Submit { .. } | ConnectionRequest::Poll { .. },
                ConnectionPresentation::Challenge { .. },
            )
            | (
                ConnectionRequest::Submit { .. } | ConnectionRequest::Poll { .. },
                ConnectionPresentation::Form { .. },
            ) => outcome.credential.is_none(),
            (
                ConnectionRequest::Submit { .. } | ConnectionRequest::Poll { .. },
                ConnectionPresentation::Progress { code, .. },
            ) => (*code == 803) == outcome.credential.is_some(),
            _ => false,
        };
        if !valid {
            return Err(ErrorCode::InvalidData.into());
        }
        if let (
            ConnectionRequest::Submit { key: expected, .. }
            | ConnectionRequest::Poll { key: expected },
            Some(key),
        ) = (
            request,
            match &outcome.presentation {
                ConnectionPresentation::Challenge { key, .. }
                | ConnectionPresentation::Form { key, .. } => Some(key),
                ConnectionPresentation::Progress { .. } => None,
            },
        ) {
            if expected != key {
                entry.adapter.cancel_login(key);
                return Err(ErrorCode::InvalidData.into());
            }
        }
        if let Some(key) = match &outcome.presentation {
            ConnectionPresentation::Challenge { key, .. }
            | ConnectionPresentation::Form { key, .. } => Some(key),
            ConnectionPresentation::Progress { .. } => None,
        } {
            let mut challenges = entry
                .login_challenges
                .lock()
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "music.connection_challenge_insert_lock",
                        error,
                    );
                })
                .map_err(|_| ErrorCode::Internal)?;
            challenges.retain(|key, (_, _, expires)| {
                let valid = Instant::now() < *expires;
                if !valid {
                    entry.adapter.cancel_login(key);
                }
                valid
            });
            if challenges.len() >= 4 && !challenges.contains_key(key) {
                entry.adapter.cancel_login(key);
                return Err(ErrorCode::RateLimited.into());
            }
            challenges.insert(
                key.to_owned(),
                (
                    context.session.clone(),
                    context.adapter_generation,
                    Instant::now() + Duration::from_secs(180),
                ),
            );
        }
        if let Some((record, credential)) = outcome.credential {
            let worker = accounts.clone();
            let mutation_context = context.clone();
            let connection_entry = entry.clone();
            let login_key = match request {
                ConnectionRequest::Submit { key, .. } | ConnectionRequest::Poll { key } => {
                    Some(key.clone())
                }
                ConnectionRequest::Begin { .. } => None,
            };
            worker
                .blocking(move |accounts| {
                    let challenges = connection_entry
                        .login_challenges
                        .lock()
                        .inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "music.connection_publication_check_lock",
                                error,
                            );
                        })
                        .map_err(|_| ErrorCode::Internal)?;
                    if login_key
                        .as_ref()
                        .is_some_and(|key| !challenges.contains_key(key))
                    {
                        return Err(ErrorCode::Cancelled.into());
                    }
                    accounts.accept_context(&mutation_context, record, credential)
                })
                .await?;
        }
        if let ConnectionRequest::Submit { key, .. } | ConnectionRequest::Poll { key } = request {
            if matches!(
                outcome.presentation,
                ConnectionPresentation::Progress {
                    code: 803 | 800,
                    ..
                }
            ) {
                entry
                    .login_challenges
                    .lock()
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "music.connection_publication_cleanup_lock",
                            error,
                        );
                    })
                    .map_err(|_| ErrorCode::Internal)?
                    .remove(key);
                entry.adapter.cancel_login(key);
            }
        }
        Ok(outcome.presentation)
    }
    async fn account_inner(
        &self,
        source: &SourceId,
        request: &super::business::AccountRequest,
        accounts: &Arc<super::accounts::AccountManager>,
    ) -> MusicResult<super::business::AccountPresentation> {
        use super::business::*;
        let entry = self.entry(source)?;
        let context = Self::context(&entry);
        entry.check(&context)?;
        let _permit = entry
            .admit(&entry.accounts, &context, "music.account_admission")
            .await?;
        if !entry
            .adapter
            .descriptor()
            .capabilities
            .contains(&Capability::Account)
        {
            return Err(ErrorCode::Unsupported.into());
        }
        if let AccountRequest::PollLogin { key } = request {
            // A challenge is meaningful only within this account and adapter generation.
            let mut challenges = entry
                .login_challenges
                .lock()
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "music.login_challenge_insert_lock",
                        error,
                    );
                })
                .map_err(|_| ErrorCode::Internal)?;
            challenges.retain(|key, (_, _, expires)| {
                let valid = Instant::now() < *expires;
                if !valid {
                    entry.adapter.cancel_login(key);
                }
                valid
            });
            let (session, generation, _) = challenges.get(key).ok_or(ErrorCode::StaleContext)?;
            if session != &context.session || *generation != context.adapter_generation {
                return Err(ErrorCode::StaleContext.into());
            }
        }
        if let AccountRequest::BeginLogin {
            method: Some(method),
        } = request
        {
            if !entry
                .adapter
                .descriptor()
                .login_methods
                .iter()
                .any(|candidate| &candidate.id == method)
            {
                return Err(ErrorCode::Unsupported.into());
            }
        }
        if matches!(request, AccountRequest::BeginLogin { .. }) {
            let mut challenges = entry
                .login_challenges
                .lock()
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "music.login_challenge_check_lock",
                        error,
                    );
                })
                .map_err(|_| ErrorCode::Internal)?;
            challenges.retain(|key, (_, _, expires)| {
                let valid = Instant::now() < *expires;
                if !valid {
                    entry.adapter.cancel_login(key);
                }
                valid
            });
            if challenges.len() >= 4 {
                return Err(ErrorCode::RateLimited.into());
            }
        }
        if matches!(request, AccountRequest::Logout) {
            // Deselect locally. A platform logout could revoke the saved credential,
            // preventing the user from selecting this account again.
            entry.check(&context)?;
            let worker = accounts.clone();
            let expected = context.session.clone();
            let local_error = worker
                .blocking(move |accounts| accounts.clear_expected(&expected))
                .await
                .err();
            let local_cleared = accounts.session(source) != context.session
                && accounts.session(source).account.is_none();
            if !local_cleared {
                return Ok(AccountPresentation::Logout(LogoutReport {
                    local_cleared,
                    local_error,
                    remote_error: None,
                }));
            }
            return Ok(AccountPresentation::Logout(LogoutReport {
                local_cleared,
                local_error,
                remote_error: None,
            }));
        }
        let outcome = self
            .run(&entry, &context, entry.adapter.account(request, &context))
            .await?;
        entry.check(&context)?;
        if let AccountPresentation::Profile(Some(record)) = &outcome.presentation {
            record.avatar.validate_adapter()?;
        }
        if let Some((record, _)) = &outcome.credential {
            record.avatar.validate_adapter()?;
        }
        let valid = match (request, &outcome.presentation) {
            (AccountRequest::BeginLogin { .. }, AccountPresentation::Challenge { key, image }) => {
                !key.is_empty()
                    && key.len() <= 256
                    && image.len() <= 64 * 1024
                    && outcome.credential.is_none()
            }
            (AccountRequest::PollLogin { .. }, AccountPresentation::Progress { code, .. }) => {
                (*code == 803) == outcome.credential.is_some()
            }
            (AccountRequest::Profile, AccountPresentation::Profile(record)) => {
                record.as_ref().is_none_or(|r| {
                    &r.reference.source == source
                        && (context.session.account.is_none()
                            || context.session.account.as_ref() == Some(&r.reference.id))
                })
            }
            _ => false,
        };
        if !valid {
            return Err(ErrorCode::InvalidData.into());
        }
        if let AccountPresentation::Challenge { key, .. } = &outcome.presentation {
            let mut challenges = entry
                .login_challenges
                .lock()
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "music.login_challenge_remove_lock",
                        error,
                    );
                })
                .map_err(|_| ErrorCode::Internal)?;
            challenges.retain(|key, (_, _, expires)| {
                let valid = Instant::now() < *expires;
                if !valid {
                    entry.adapter.cancel_login(key);
                }
                valid
            });
            if challenges.len() >= 4 {
                entry.adapter.cancel_login(key);
                return Err(ErrorCode::RateLimited.into());
            }
            challenges.insert(
                key.clone(),
                (
                    context.session.clone(),
                    context.adapter_generation,
                    Instant::now() + Duration::from_secs(180),
                ),
            );
        }
        if let Some((record, credential)) = outcome.credential {
            let worker = accounts.clone();
            let mutation_context = context.clone();
            let login_entry = entry.clone();
            let login_key = match request {
                AccountRequest::PollLogin { key } => Some(key.clone()),
                _ => None,
            };
            worker
                .blocking(move |accounts| {
                    // Cancellation also guards the backend persistence boundary, not
                    // only the WebUI callback. Keep the challenge locked until saved.
                    let challenges = login_entry
                        .login_challenges
                        .lock()
                        .inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "music.login_publication_check_lock",
                                error,
                            );
                        })
                        .map_err(|_| ErrorCode::Internal)?;
                    if login_key
                        .as_ref()
                        .is_some_and(|key| !challenges.contains_key(key))
                    {
                        return Err(ErrorCode::Cancelled.into());
                    }
                    accounts.accept_context(&mutation_context, record, credential)
                })
                .await?;
        } else if matches!(outcome.presentation, AccountPresentation::Profile(None))
            && context.session.account.is_some()
        {
            let expected = context.session.clone();
            accounts
                .blocking(move |accounts| accounts.invalidate(&expected))
                .await?;
        } else if let AccountPresentation::Profile(Some(record)) = &outcome.presentation {
            if context.session.account.as_ref() == Some(&record.reference.id) {
                let mutation_context = context.clone();
                let profile = record.clone();
                if let Err(error) = accounts
                    .blocking(move |accounts| {
                        accounts.update_profile_context(&mutation_context, &profile)
                    })
                    .await
                {
                    crate::infrastructure::diagnostics::warn("music.profile_metadata_sync", &error);
                }
            }
        }
        if let AccountRequest::PollLogin { key } = request {
            if matches!(
                outcome.presentation,
                AccountPresentation::Progress {
                    code: 803 | 800,
                    ..
                }
            ) {
                entry
                    .login_challenges
                    .lock()
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "music.login_publication_cleanup_lock",
                            error,
                        );
                    })
                    .map_err(|_| ErrorCode::Internal)?
                    .remove(key);
                entry.adapter.cancel_login(key);
            }
        }
        Ok(outcome.presentation)
    }
    pub async fn read_track(&self, reference: &EntityRef) -> MusicResult<MusicTrack> {
        crate::infrastructure::diagnostics::observe(reference.source.as_str(), "readTrack", async {
            let entry = self.entry(&reference.source)?;
            let context = Self::context(&entry);
            self.run(
                &entry,
                &context,
                retry::rate_limited(|| self.read_track_inner(&entry, &context, reference)),
            )
            .await
        })
        .await
    }
    async fn read_track_inner(
        &self,
        entry: &Entry,
        original: &RequestContext,
        reference: &EntityRef,
    ) -> MusicResult<MusicTrack> {
        let context = original.clone();
        entry.check(&context)?;
        context.check_reference(reference)?;
        let _permit = entry
            .admit(&entry.reads, &context, "music.track_read_admission")
            .await?;
        let mut track = self
            .run(
                &entry,
                &context,
                entry.adapter.read_track(reference, &context),
            )
            .await?;
        track.validate(reference)?;
        track.cover.validate_adapter()?;
        track.cover = self.cover_handles.rewrite_cover(
            track.cover,
            &reference.source,
            context.session.account.as_ref(),
            context.session.generation,
        );
        entry.check(&context)?;
        Ok(track)
    }
    pub fn mv_sources(&self) -> MusicResult<Vec<SourceDescriptor>> {
        Ok(self
            .entries
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.mv_sources_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?
            .values()
            .filter_map(|entry| {
                (!entry.generation.load(Ordering::Acquire).is_multiple_of(2)
                    && entry
                        .adapter
                        .descriptor()
                        .capabilities
                        .contains(&Capability::Mv))
                .then(|| entry.adapter.descriptor().clone())
            })
            .collect())
    }
    pub async fn search_mvs(
        &self,
        source: &SourceId,
        request: &MvSearchRequest,
    ) -> MusicResult<Page<MvCandidate>> {
        crate::infrastructure::diagnostics::observe(source.as_str(), "searchMvs", async {
            request.validate()?;
            let entry = self.entry(source)?;
            let context = Self::context(&entry);
            self.run(
                &entry,
                &context,
                retry::rate_limited(|| self.search_mvs_inner(&entry, &context, request)),
            )
            .await
        })
        .await
    }
    async fn search_mvs_inner(
        &self,
        entry: &Entry,
        context: &RequestContext,
        request: &MvSearchRequest,
    ) -> MusicResult<Page<MvCandidate>> {
        entry.check(context)?;
        if !entry
            .adapter
            .descriptor()
            .capabilities
            .contains(&Capability::Mv)
        {
            return Err(ErrorCode::Unsupported.into());
        }
        let _permit = entry
            .admit(&entry.reads, context, "music.mv_search_admission")
            .await?;
        let mut page = self
            .run(entry, context, entry.adapter.search_mvs(request, context))
            .await?;
        page.validate(&request.page)?;
        for candidate in &mut page.items {
            candidate.validate(&entry.adapter.descriptor().source)?;
            candidate.cover.validate_adapter()?;
            candidate.cover = self.cover_handles.rewrite_cover(
                candidate.cover.clone(),
                &entry.adapter.descriptor().source,
                context.session.account.as_ref(),
                context.session.generation,
            );
        }
        entry.check(context)?;
        Ok(page)
    }
    pub async fn lyric_match(
        &self,
        source: &str,
        track: &MusicTrack,
    ) -> MusicResult<LyricMatchSubject> {
        let source = SourceId::try_from(source.to_owned())?;
        let entry = self.entry(&source)?;
        let context = Self::context(&entry);
        self.run(&entry, &context, async {
            entry.check(&context)?;
            if !entry
                .adapter
                .descriptor()
                .capabilities
                .contains(&Capability::LyricMatch)
            {
                return Err(ErrorCode::Unsupported.into());
            }
            let _permit = entry
                .admit(&entry.reads, &context, "music.lyric_match_admission")
                .await?;
            let subject = entry
                .adapter
                .lyric_match(
                    &LyricMatchRequest {
                        track: track.clone(),
                    },
                    &context,
                )
                .await?;
            subject.validate()?;
            entry.check(&context)?;
            Ok(subject)
        })
        .await
    }
    pub async fn resolve_playback(
        &self,
        request: &ResolveRequest,
        playback_generation: u64,
    ) -> MusicResult<Arc<ResourceTicket>> {
        crate::infrastructure::diagnostics::observe(
            request.track.source.as_str(),
            "resolvePlayback",
            async {
                let entry = self.entry(&request.track.source)?;
                let context = Self::context(&entry);
                self.run(
                    &entry,
                    &context,
                    retry::rate_limited(|| {
                        self.resolve_playback_inner(
                            entry.clone(),
                            context.clone(),
                            request,
                            playback_generation,
                        )
                    }),
                )
                .await
            },
        )
        .await
    }
    pub async fn resolve_mv(
        &self,
        request: &MvResolveRequest,
        playback_generation: u64,
    ) -> MusicResult<Arc<ResourceTicket>> {
        crate::infrastructure::diagnostics::observe(
            request.mv.source.as_str(),
            "resolveMv",
            async {
                let entry = self.entry(&request.mv.source)?;
                let context = Self::context(&entry);
                self.run(
                    &entry,
                    &context,
                    retry::rate_limited(|| {
                        self.resolve_mv_inner(
                            entry.clone(),
                            context.clone(),
                            request,
                            playback_generation,
                        )
                    }),
                )
                .await
            },
        )
        .await
    }
    async fn resolve_mv_inner(
        &self,
        entry: Arc<Entry>,
        context: RequestContext,
        request: &MvResolveRequest,
        playback_generation: u64,
    ) -> MusicResult<Arc<ResourceTicket>> {
        entry.check(&context)?;
        request.validate(&context)?;
        if !entry
            .adapter
            .descriptor()
            .capabilities
            .contains(&Capability::Mv)
        {
            return Err(ErrorCode::Unsupported.into());
        }
        let resource = self
            .run(
                &entry,
                &context,
                entry.adapter.resolve_mv(request, &context),
            )
            .await?;
        resource.metadata.require_full(now_ms())?;
        validate_access(&resource.access)?;
        let ttl = resource
            .metadata
            .expires_at_ms
            .map(|expiry| expiry.saturating_sub(now_ms()))
            .unwrap_or(2 * 60 * 60 * 1000)
            .min(2 * 60 * 60 * 1000);
        if ttl == 0 {
            return Err(ErrorCode::DeadlineExceeded.into());
        }
        entry.check(&context)?;
        self.register_resource(entry, context, playback_generation, resource, ttl)
    }
    async fn resolve_playback_inner(
        &self,
        entry: Arc<Entry>,
        context: RequestContext,
        request: &ResolveRequest,
        playback_generation: u64,
    ) -> MusicResult<Arc<ResourceTicket>> {
        entry.check(&context)?;
        request.validate(&context)?;
        let resource = self
            .run(
                &entry,
                &context,
                entry.adapter.resolve_playback(request, &context),
            )
            .await?;
        resource.metadata.require_full(now_ms())?;
        validate_access(&resource.access)?;
        let ttl = resource
            .metadata
            .expires_at_ms
            .map(|expiry| expiry.saturating_sub(now_ms()))
            .unwrap_or(PLAYBACK_TICKET_MAX_TTL_MS)
            .min(PLAYBACK_TICKET_MAX_TTL_MS);
        if ttl == 0 {
            return Err(ErrorCode::DeadlineExceeded.into());
        }
        entry.check(&context)?;
        self.register_resource(entry, context, playback_generation, resource, ttl)
    }
    fn register_resource(
        &self,
        entry: Arc<Entry>,
        context: RequestContext,
        playback_generation: u64,
        resource: PlaybackResource,
        ttl: u64,
    ) -> MusicResult<Arc<ResourceTicket>> {
        let mut resources = self
            .resources
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.playback_registry_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?;
        resources.retain(|_, v| v.strong_count() > 0);
        if resources.len() >= 16 {
            return Err(ErrorCode::RateLimited.into());
        }
        let handle = ResourceHandle::try_from(format!(
            "resource-{}",
            self.next_handle.fetch_add(1, Ordering::Relaxed)
        ))?;
        let ticket = Arc::new(ResourceTicket {
            entry: Some(entry.clone()),
            provider: None,
            lease: ResourceLease {
                handle,
                context,
                playback_generation,
                valid_until: Instant::now() + Duration::from_millis(ttl),
            },
            resource,
            issued_at: Instant::now(),
        });
        resources.insert(ticket.lease.handle.as_str().into(), Arc::downgrade(&ticket));
        ticket.check(playback_generation)?;
        Ok(ticket)
    }
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdapterStatus {
    pub descriptor: SourceDescriptor,
    pub settings: Option<super::settings::AdapterSettingsDefinition>,
    pub connection_methods: Vec<LoginMethod>,
    pub enabled: bool,
    pub loading: bool,
    pub load_error: Option<String>,
}
fn cursor_scope(
    request: &super::business::BusinessRequest,
    context: &RequestContext,
) -> MusicResult<String> {
    use sha2::{Digest, Sha256};
    let mut value = serde_json::to_value(request)
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("music.cursor_request_encode", error);
        })
        .map_err(|_| ErrorCode::InvalidData)?;
    if let Some(page) = value.get_mut("page") {
        page["cursor"] = serde_json::Value::Null;
    }
    let bytes = serde_json::to_vec(&(
        value,
        &context.session.source,
        &context.session.account,
        context.session.generation,
        context.adapter_generation,
    ))
    .inspect_err(|error| {
        crate::infrastructure::diagnostics::warn("music.cursor_scope_encode", error);
    })
    .map_err(|_| ErrorCode::InvalidData)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}
fn decode_cursor(
    request: &super::business::BusinessRequest,
    scope: &str,
) -> MusicResult<super::business::BusinessRequest> {
    let mut value = serde_json::to_value(request)
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("music.cursor_restore_request_encode", error);
        })
        .map_err(|_| ErrorCode::InvalidData)?;
    if let Some(page) = value.get_mut("page") {
        if let Some(cursor) = page["cursor"].as_str() {
            let (binding, raw): (String, String) = serde_json::from_str(cursor)
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("music.cursor_envelope_decode", error);
                })
                .map_err(|_| ErrorCode::InvalidData)?;
            if binding != scope {
                return Err(ErrorCode::StaleContext.into());
            }
            page["cursor"] = serde_json::Value::String(raw);
        }
    }
    serde_json::from_value(value)
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("music.cursor_request_decode", error);
        })
        .map_err(|_| ErrorCode::InvalidData.into())
}
fn encode_cursor(cursor: &mut Option<Cursor>, scope: &str) -> MusicResult<()> {
    if let Some(raw) = cursor.take() {
        *cursor = Some(Cursor::try_from(
            serde_json::to_string(&(scope, raw.as_str()))
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("music.cursor_envelope_encode", error);
                })
                .map_err(|_| ErrorCode::InvalidData)?,
        )?);
    }
    Ok(())
}

fn validate_access(access: &ResourceAccess) -> MusicResult<()> {
    let (http, backups) = match access {
        ResourceAccess::Http(http) => (http, &[][..]),
        ResourceAccess::HttpFallback {
            primary,
            backup_urls,
        } => (primary, backup_urls.as_slice()),
    };
    let url = url::Url::parse(&http.url)
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("music.audio_url_parse", error);
        })
        .map_err(|_| ErrorCode::InvalidData)?;
    if !matches!(url.scheme(), "https" | "http") || url.host_str().is_none() {
        return Err(ErrorCode::InvalidData.into());
    }
    if !valid_audio_headers(&http.headers) {
        return Err(ErrorCode::InvalidData.into());
    }
    for input in backups {
        let url = url::Url::parse(input)
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.audio_backup_url_parse", error);
            })
            .map_err(|_| ErrorCode::InvalidData)?;
        if !matches!(url.scheme(), "https" | "http") || url.host_str().is_none() {
            return Err(ErrorCode::InvalidData.into());
        }
    }
    Ok(())
}

fn validate_cover_resource(
    resource: &nons_music_adapter_sdk::cover::CoverResource,
) -> MusicResult<()> {
    let url = url::Url::parse(&resource.url).map_err(|_| ErrorCode::InvalidData)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !valid_audio_headers(&resource.headers)
    {
        return Err(ErrorCode::InvalidData.into());
    }
    Ok(())
}

impl AdapterManager {
    fn rewrite_business_covers(
        &self,
        response: &mut super::business::BusinessResponse,
        source: &SourceId,
        context: &RequestContext,
    ) {
        use super::business::BusinessResponse;
        let rewrite = |cover: &mut nons_music_adapter_sdk::cover::CoverImage| {
            let current = std::mem::take(cover);
            *cover = self.cover_handles.rewrite_cover(
                current,
                source,
                context.session.account.as_ref(),
                context.session.generation,
            );
        };
        match response {
            BusinessResponse::Tracks(page) => {
                for track in &mut page.page.items {
                    rewrite(&mut track.cover);
                }
            }
            BusinessResponse::Entities(page) => {
                for item in &mut page.items {
                    rewrite(&mut item.cover);
                }
            }
            BusinessResponse::Entity(item) => rewrite(&mut item.cover),
            BusinessResponse::Detail(detail) => rewrite(&mut detail.item.cover),
            BusinessResponse::Summary(summary) => {
                if let Some(item) = &mut summary.liked_playlist {
                    rewrite(&mut item.cover);
                }
                for track in &mut summary.liked_tracks {
                    rewrite(&mut track.cover);
                }
            }
            _ => {}
        }
    }
}

fn valid_audio_headers(headers: &[(String, String)]) -> bool {
    headers.iter().all(|(name, value)| {
        http::header::HeaderName::from_bytes(name.as_bytes()).is_ok()
            && http::header::HeaderValue::from_str(value).is_ok()
            && ![
                "host",
                "range",
                "content-length",
                "transfer-encoding",
                "connection",
                "accept-encoding",
                "if-range",
                "proxy-authorization",
                "proxy-connection",
                "upgrade",
            ]
            .iter()
            .any(|reserved| name.eq_ignore_ascii_case(reserved))
    })
}

#[cfg(test)]
mod tests {
    use super::super::resource::{HttpAccess, PlaybackExtent, ResourceMetadata};
    use super::*;
    struct TestAdapter {
        descriptor: SourceDescriptor,
        blocked: bool,
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        calls: Arc<AtomicU64>,
        wrong_identity: bool,
        expiry: Option<u64>,
        cover_reference: bool,
    }
    impl MusicAdapter for TestAdapter {
        fn account<'a>(
            &'a self,
            request: &'a super::super::business::AccountRequest,
            _: &'a RequestContext,
        ) -> AdapterFuture<'a, super::super::business::AccountOutcome> {
            use super::super::{account::*, business::*};
            Box::pin(async move {
                if matches!(request, AccountRequest::BeginLogin { .. }) {
                    return Ok(AccountOutcome {
                        presentation: AccountPresentation::Challenge {
                            key: "challenge".into(),
                            image: "data:image/png;base64,dGVzdA==".into(),
                        },
                        credential: None,
                    });
                }
                if !matches!(request, AccountRequest::PollLogin { .. }) {
                    return Err(ErrorCode::Unsupported.into());
                }
                self.entered.notify_one();
                self.release.notified().await;
                Ok(AccountOutcome {
                    presentation: AccountPresentation::Progress {
                        code: 803,
                        message: "登录成功".into(),
                    },
                    credential: Some((
                        AccountRecord {
                            reference: AccountRef {
                                source: source(),
                                id: OpaqueId::try_from("listener".to_owned())?,
                            },
                            display_name: "Listener".into(),
                            avatar: Default::default(),
                        },
                        OpaqueCredential::new(b"test-secret".to_vec())?,
                    )),
                })
            })
        }
        fn descriptor(&self) -> &SourceDescriptor {
            &self.descriptor
        }
        fn business<'a>(
            &'a self,
            request: &'a super::super::business::BusinessRequest,
            context: &'a RequestContext,
        ) -> AdapterFuture<'a, super::super::business::BusinessResponse> {
            use super::super::business::*;
            Box::pin(async move {
                self.calls.fetch_add(1, Ordering::SeqCst);
                self.entered.notify_one();
                if self.blocked && !request.is_write() {
                    self.release.notified().await;
                }
                match request {
                    BusinessRequest::Search { .. } => {
                        let mut track = adapter(false)
                            .read_track(&reference_for("opaque:01/track"), context)
                            .await?;
                        if self.wrong_identity {
                            track.reference.source =
                                SourceId::try_from("wrong".to_owned()).unwrap();
                        }
                        Ok(BusinessResponse::Tracks(TrackPage {
                            page: Page {
                                items: vec![track],
                                next_cursor: Some(Cursor::try_from(
                                    "provider:next/page".to_owned(),
                                )?),
                            },
                            total: None,
                            description: None,
                        }))
                    }
                    BusinessRequest::Tracks { page, .. }
                    | BusinessRequest::ArtistTracks { page, .. } => {
                        let offset = page
                            .cursor
                            .as_ref()
                            .map_or(0, |cursor| cursor.as_str().parse::<usize>().unwrap());
                        if offset > 0 {
                            self.release.notified().await;
                        }
                        let end = (offset + usize::from(page.limit)).min(150);
                        let template = adapter(false)
                            .read_track(&reference_for("template"), context)
                            .await?;
                        let items = (offset..end)
                            .map(|index| MusicTrack {
                                reference: reference_for(&index.to_string()),
                                ..template.clone()
                            })
                            .collect();
                        Ok(BusinessResponse::Tracks(TrackPage {
                            page: Page {
                                items,
                                next_cursor: (end < 150)
                                    .then(|| Cursor::try_from(end.to_string()).unwrap()),
                            },
                            total: Some(150),
                            description: None,
                        }))
                    }
                    BusinessRequest::FavoritesPage { page } => {
                        if let Some(cursor) = &page.cursor {
                            assert_eq!(cursor.as_str(), "provider:next/page");
                        }
                        Ok(BusinessResponse::FavoritesPage(Page {
                            items: vec![reference_for("liked-song")],
                            next_cursor: if page.cursor.is_none() {
                                Some(Cursor::try_from("provider:next/page".to_owned())?)
                            } else {
                                None
                            },
                        }))
                    }
                    BusinessRequest::Suggestions { keyword } => {
                        Ok(BusinessResponse::Suggestions(vec![keyword.clone()]))
                    }
                    request if request.is_write() => Ok(BusinessResponse::Write(WriteImpact {
                        operations: ["favorites".to_owned()].into_iter().collect(),
                        entities: vec![],
                    })),
                    _ => Err(ErrorCode::Unsupported.into()),
                }
            })
        }
        fn read_track<'a>(
            &'a self,
            reference: &'a EntityRef,
            _: &'a RequestContext,
        ) -> AdapterFuture<'a, MusicTrack> {
            Box::pin(async move {
                self.calls.fetch_add(1, Ordering::SeqCst);
                self.entered.notify_one();
                if self.blocked {
                    std::future::pending::<()>().await;
                }
                Ok(MusicTrack {
                    reference: if self.wrong_identity {
                        reference_for("other")
                    } else {
                        reference.clone()
                    },
                    title: "song".into(),
                    aliases: vec![],
                    artist: "artist".into(),
                    artists: vec![],
                    album: "album".into(),
                    album_reference: None,
                    duration_ms: 1000,
                    cover: if self.cover_reference {
                        nons_music_adapter_sdk::cover::CoverImage::reference("al-1")
                    } else {
                        Default::default()
                    },
                    associations: vec![],
                    lyric_identifiers: vec![],
                    unavailable_reason: None,
                })
            })
        }
        fn resolve_playback<'a>(
            &'a self,
            _: &'a ResolveRequest,
            _: &'a RequestContext,
        ) -> AdapterFuture<'a, PlaybackResource> {
            Box::pin(async move {
                Ok(PlaybackResource {
                    metadata: ResourceMetadata {
                        actual_quality: "test".into(),
                        extent: PlaybackExtent::Full,
                        expires_at_ms: self.expiry,
                    },
                    access: ResourceAccess::Http(HttpAccess {
                        url: "https://example.com/audio?secret=hidden".into(),
                        headers: vec![],
                    }),
                })
            })
        }
        fn resolve_cover<'a>(
            &'a self,
            request: &'a nons_music_adapter_sdk::cover::CoverRequest,
            _: &'a RequestContext,
        ) -> AdapterFuture<'a, nons_music_adapter_sdk::cover::CoverResource> {
            Box::pin(async move {
                if !self.cover_reference || request.reference != "al-1" {
                    return Err(ErrorCode::Unsupported.into());
                }
                Ok(nons_music_adapter_sdk::cover::CoverResource {
                    url: "https://img.example/al-1.png".into(),
                    headers: vec![("Referer".into(), "https://music.example".into())],
                })
            })
        }
        fn search_mvs<'a>(
            &'a self,
            request: &'a MvSearchRequest,
            _: &'a RequestContext,
        ) -> AdapterFuture<'a, Page<MvCandidate>> {
            Box::pin(async move {
                assert_eq!(request.query, "song");
                Ok(Page {
                    items: vec![MvCandidate {
                        reference: reference_for("BV1xx411c7mD"),
                        title: "MV".into(),
                        uploader: "uploader".into(),
                        duration_ms: 1000,
                        cover: Default::default(),
                    }],
                    next_cursor: None,
                })
            })
        }
        fn resolve_mv<'a>(
            &'a self,
            _: &MvResolveRequest,
            _: &'a RequestContext,
        ) -> AdapterFuture<'a, PlaybackResource> {
            Box::pin(async move {
                Ok(PlaybackResource {
                    metadata: ResourceMetadata {
                        actual_quality: "1080p".into(),
                        extent: PlaybackExtent::Full,
                        expires_at_ms: None,
                    },
                    access: ResourceAccess::Http(HttpAccess {
                        url: "https://example.com/video.m4s".into(),
                        headers: vec![],
                    }),
                })
            })
        }
    }
    fn source() -> SourceId {
        SourceId::try_from("test".to_owned()).unwrap()
    }
    fn reference_for(id: &str) -> EntityRef {
        EntityRef {
            source: source(),
            kind: EntityKind::Track,
            id: OpaqueId::try_from(id.to_owned()).unwrap(),
        }
    }
    fn adapter(blocked: bool) -> TestAdapter {
        TestAdapter {
            descriptor: SourceDescriptor {
                source: source(),
                display_name: "test".into(),
                description: None,
                platforms: Default::default(),
                contract_version: super::super::CONTRACT_VERSION,
                login_methods: Vec::new(),
                share_link_templates: Default::default(),
                capabilities: Default::default(),
            },
            blocked,
            entered: Default::default(),
            release: Default::default(),
            calls: Default::default(),
            wrong_identity: false,
            expiry: None,
            cover_reference: false,
        }
    }
    fn setup(adapter: TestAdapter) -> (Arc<AdapterManager>, Arc<AtomicU64>, Arc<TestAdapter>) {
        let manager = Arc::new(AdapterManager::default());
        let generation = Arc::new(AtomicU64::new(0));
        let session_generation = generation.clone();
        let adapter = Arc::new(adapter);
        manager
            .register(
                adapter.clone(),
                Arc::new(move || SessionContext {
                    source: source(),
                    account: None,
                    generation: session_generation.load(Ordering::Acquire),
                }),
            )
            .unwrap();
        (manager, generation, adapter)
    }
    #[tokio::test]
    async fn collection_first_returns_before_slow_remaining_pages() {
        for kind in [EntityKind::Playlist, EntityKind::Artist] {
            let mut fixture = adapter(false);
            fixture.descriptor.capabilities.insert(Capability::Browse);
            let (manager, _, provider) = setup(fixture);
            let service = Arc::new(super::super::service::MusicService::new(manager));
            let entity = EntityRef {
                source: source(),
                kind,
                id: OpaqueId::try_from("collection".to_owned()).unwrap(),
            };
            let first =
                tokio::time::timeout(Duration::from_secs(1), service.collection_first(&entity))
                    .await
                    .expect("first song must not wait for blocked later pages")
                    .unwrap();
            assert_eq!(first.tracks.len(), 1);
            assert!(first.more);
            assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
            let key = first.tracks[0].key.clone();
            let full = tokio::spawn(async move { service.collection_queue(&entity).await });
            tokio::time::timeout(Duration::from_secs(1), async {
                while provider.calls.load(Ordering::SeqCst) < 3 {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            assert!(
                !full.is_finished(),
                "remaining pages should still be blocked"
            );
            provider.release.notify_one();
            let queue = tokio::time::timeout(Duration::from_secs(1), full)
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            assert_eq!(queue.tracks.len(), 150);
            assert_eq!(queue.tracks[0].key, key);
            assert!(!queue.more);
        }
    }
    fn request() -> ResolveRequest {
        ResolveRequest {
            track: reference_for("A:non-numeric/01"),
            preferred_quality: "test".into(),
            allow_downgrade: false,
        }
    }

    #[test]
    fn cover_access_follows_adapter_instances_not_declared_hosts_or_accounts() {
        let provider = adapter(false);
        let (manager, accounts, _) = setup(provider);
        let url = "https://images.art.example/cover.jpg";
        let initial = manager.cover_access(url).unwrap();
        assert!(manager
            .cover_access("https://other.example/cover.jpg")
            .is_ok());
        accounts.fetch_add(1, Ordering::AcqRel);
        assert_eq!(manager.cover_access(url).unwrap(), initial);
        manager.set_enabled(&source(), false).unwrap();
        assert!(manager.cover_access(url).is_err());
        manager.set_enabled(&source(), true).unwrap();
        assert_ne!(manager.cover_access(url).unwrap(), initial);
    }
    #[tokio::test]
    async fn cover_references_become_host_handles_and_resolve_through_the_adapter() {
        let mut fixture = adapter(false);
        fixture.cover_reference = true;
        let (manager, session_generation, _) = setup(fixture);
        let track = manager
            .read_track(&reference_for("opaque:01/track"))
            .await
            .unwrap();
        let url = track
            .cover
            .url(nons_music_adapter_sdk::cover::CoverSize::Exlarge)
            .to_owned();
        assert!(url.starts_with("nons-cover://cover/exlarge/"));
        assert!(!url.contains("al-1"));
        let resource = manager.resolve_cover(&url).await.unwrap();
        assert_eq!(resource.url, "https://img.example/al-1.png");
        assert_eq!(
            resource.headers,
            vec![("Referer".to_owned(), "https://music.example".to_owned())]
        );
        assert!(manager.cover_access(&url).is_ok());
        let mut response =
            super::super::business::BusinessResponse::Tracks(super::super::business::TrackPage {
                page: super::super::adapter::Page {
                    items: vec![track],
                    next_cursor: None,
                },
                total: None,
                description: None,
            });
        let context = RequestContext {
            session: SessionContext {
                source: source(),
                account: None,
                generation: 0,
            },
            adapter_generation: 1,
            deadline: None,
            cancellation: Cancellation::default(),
        };
        manager.rewrite_business_covers(&mut response, &source(), &context);
        let super::super::business::BusinessResponse::Tracks(page) = response else {
            panic!("tracks response");
        };
        assert!(page.page.items[0]
            .cover
            .url(nons_music_adapter_sdk::cover::CoverSize::Normal)
            .starts_with("nons-cover://cover/normal/"));
        session_generation.fetch_add(1, Ordering::AcqRel);
        assert!(manager.cover_access(&url).is_err());
        assert!(manager.resolve_cover(&url).await.is_err());
    }
    #[tokio::test]
    async fn registry_validates_and_never_overwrites_a_source() {
        let (manager, _, provider) = setup(adapter(false));
        assert_eq!(
            manager
                .register(
                    provider,
                    Arc::new(|| SessionContext {
                        source: source(),
                        account: None,
                        generation: 0
                    })
                )
                .unwrap_err()
                .code,
            ErrorCode::InvalidData
        );
        let track = manager.read_track(&request().track).await.unwrap();
        assert_eq!(track.reference.id.as_str(), "A:non-numeric/01");
        manager.set_enabled(&source(), false).unwrap();
        assert_eq!(
            manager.read_track(&request().track).await.unwrap_err().code,
            ErrorCode::SourceUnavailable
        );
        manager.set_enabled(&source(), true).unwrap();
        manager.read_track(&request().track).await.unwrap();
        let mut malformed = adapter(false);
        malformed.wrong_identity = true;
        assert_eq!(
            setup(malformed)
                .0
                .read_track(&request().track)
                .await
                .unwrap_err()
                .code,
            ErrorCode::InvalidData
        );
    }

    #[tokio::test]
    async fn cancelled_login_cannot_publish_late_credentials() {
        use super::super::{accounts::*, business::*};
        struct Secrets;
        impl CredentialStore for Secrets {
            fn read(&self, _: &str) -> MusicResult<Option<Vec<u8>>> {
                Ok(None)
            }
            fn write(&self, _: &str, _: &[u8]) -> MusicResult<()> {
                panic!("cancelled login must not write credentials")
            }
            fn delete(&self, _: &str) -> MusicResult<()> {
                Ok(())
            }
        }
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(
            crate::storage::Store::open(&directory.path().join("accounts.sqlite3")).unwrap(),
        );
        let accounts = Arc::new(AccountManager::new(store, Arc::new(Secrets)).unwrap());
        let mut provider = adapter(false);
        provider.descriptor.capabilities.insert(Capability::Account);
        let (manager, _, provider) = setup(provider);
        accounts.bind(&manager);
        manager
            .account(
                &source(),
                &AccountRequest::BeginLogin { method: None },
                &accounts,
            )
            .await
            .unwrap();
        let worker = manager.clone();
        let worker_accounts = accounts.clone();
        let poll = tokio::spawn(async move {
            worker
                .account(
                    &source(),
                    &AccountRequest::PollLogin {
                        key: "challenge".into(),
                    },
                    &worker_accounts,
                )
                .await
        });
        provider.entered.notified().await;
        manager.cancel_login(&source(), "challenge").unwrap();
        provider.release.notify_one();
        assert_eq!(
            poll.await.unwrap().err().unwrap().code,
            ErrorCode::Cancelled
        );
        assert!(accounts.records(&source()).unwrap().is_empty());
        assert!(accounts.session(&source()).account.is_none());
    }
    #[tokio::test]
    async fn pending_queries_are_cancelled_without_adapter_cooperation() {
        for change in 0..3 {
            let (manager, session, adapter) = setup(adapter(true));
            let worker = manager.clone();
            let query = tokio::spawn(async move { worker.read_track(&request().track).await });
            adapter.entered.notified().await;
            let expected = match change {
                0 => {
                    manager.set_enabled(&source(), false).unwrap();
                    ErrorCode::SourceUnavailable
                }
                1 => {
                    session.fetch_add(1, Ordering::AcqRel);
                    ErrorCode::StaleContext
                }
                _ => {
                    manager.reload(&source()).unwrap();
                    ErrorCode::StaleContext
                }
            };
            let result = tokio::time::timeout(Duration::from_secs(1), query)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(result.unwrap_err().code, expected);
        }
    }
    #[tokio::test]
    async fn playback_has_a_reserved_budget_when_reads_are_full() {
        let (manager, _, _) = setup(adapter(false));
        let entry = manager.entry(&source()).unwrap();
        let reads = entry.reads.try_acquire_many(4).unwrap();
        let track = request().track;
        let read = manager.read_track(&track);
        tokio::pin!(read);
        let resource = manager.resolve_playback(&request(), 7).await.unwrap();
        resource.check(7).unwrap();
        assert_eq!(resource.check(8).unwrap_err().code, ErrorCode::StaleContext);
        drop(reads);
        read.await.unwrap();
        manager.set_enabled(&source(), false).unwrap();
    }
    #[tokio::test]
    async fn mv_capability_is_filtered_and_resolved_with_its_own_ticket_lifetime() {
        let mut provider = adapter(false);
        provider.descriptor.capabilities.insert(Capability::Mv);
        let (manager, _, _) = setup(provider);
        assert_eq!(manager.mv_sources().unwrap().len(), 1);
        let request = MvSearchRequest {
            track: MvTrackQuery {
                title: "song".into(),
                artists: vec![],
                duration_ms: 1000,
            },
            query: "song".into(),
            page: PageRequest {
                cursor: None,
                limit: 1,
            },
        };
        let page = manager.search_mvs(&source(), &request).await.unwrap();
        assert_eq!(page.items[0].reference.id.as_str(), "BV1xx411c7mD");
        let ticket = manager
            .resolve_mv(
                &MvResolveRequest {
                    mv: page.items[0].reference.clone(),
                },
                7,
            )
            .await
            .unwrap();
        ticket.check(7).unwrap();
        manager.set_enabled(&source(), false).unwrap();
        assert!(manager.mv_sources().unwrap().is_empty());
        assert_eq!(
            ticket.check(7).unwrap_err().code,
            ErrorCode::SourceUnavailable
        );
    }
    #[tokio::test]
    async fn busy_reads_recover_after_permits_are_released() {
        use super::super::business::*;
        for business in [false, true] {
            let (manager, _, provider) = setup(business_adapter(false));
            let entry = manager.entry(&source()).unwrap();
            let permits = entry.reads.try_acquire_many(4).unwrap();
            let query = async {
                if business {
                    manager
                        .business(
                            &source(),
                            &BusinessRequest::Suggestions {
                                keyword: "song".into(),
                            },
                        )
                        .await
                        .map(|_| ())
                } else {
                    manager.read_track(&request().track).await.map(|_| ())
                }
            };
            let release = async {
                tokio::time::sleep(Duration::from_millis(100)).await;
                assert_eq!(provider.calls.load(Ordering::Acquire), 0);
                drop(permits);
            };
            let (result, _) = tokio::join!(query, release);
            result.unwrap();
            assert_eq!(provider.calls.load(Ordering::Acquire), 1);
        }
    }
    #[tokio::test]
    async fn busy_backoff_is_cancelled_on_account_change() {
        let (manager, session, provider) = setup(adapter(false));
        let entry = manager.entry(&source()).unwrap();
        let permits = entry.reads.try_acquire_many(4).unwrap();
        let query = async { manager.read_track(&request().track).await };
        let change = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            session.fetch_add(1, Ordering::AcqRel);
            drop(permits);
        };
        let (result, _) = tokio::time::timeout(Duration::from_millis(400), async {
            tokio::join!(query, change)
        })
        .await
        .unwrap();
        assert_eq!(result.unwrap_err().code, ErrorCode::StaleContext);
        assert_eq!(provider.calls.load(Ordering::Acquire), 0);
    }
    #[tokio::test]
    async fn busy_backoff_is_cancelled_on_disable() {
        let (manager, _, provider) = setup(adapter(false));
        let entry = manager.entry(&source()).unwrap();
        let permits = entry.reads.try_acquire_many(4).unwrap();
        let query = async { manager.read_track(&request().track).await };
        let disable = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            manager.set_enabled(&source(), false).unwrap();
            drop(permits);
        };
        let (result, _) = tokio::time::timeout(Duration::from_millis(400), async {
            tokio::join!(query, disable)
        })
        .await
        .unwrap();
        assert_eq!(result.unwrap_err().code, ErrorCode::SourceUnavailable);
        assert_eq!(provider.calls.load(Ordering::Acquire), 0);
    }
    #[tokio::test]
    async fn account_lock_wait_is_cancelled_on_account_change_or_disable() {
        use super::super::{accounts::*, business::*};
        struct Secrets;
        impl CredentialStore for Secrets {
            fn read(&self, _: &str) -> MusicResult<Option<Vec<u8>>> {
                Ok(None)
            }
            fn write(&self, _: &str, _: &[u8]) -> MusicResult<()> {
                Ok(())
            }
            fn delete(&self, _: &str) -> MusicResult<()> {
                Ok(())
            }
        }
        for disable in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let store = Arc::new(
                crate::storage::Store::open(&directory.path().join("accounts.sqlite3")).unwrap(),
            );
            let accounts = Arc::new(AccountManager::new(store, Arc::new(Secrets)).unwrap());
            let mut provider = adapter(false);
            provider.descriptor.capabilities.insert(Capability::Account);
            let (manager, session, _) = setup(provider);
            accounts.bind(&manager);
            let entry = manager.entry(&source()).unwrap();
            let held = entry.accounts.try_acquire().unwrap();
            let source = source();
            let wait = manager.account(
                &source,
                &AccountRequest::BeginLogin { method: None },
                &accounts,
            );
            tokio::pin!(wait);
            assert!(tokio::time::timeout(Duration::from_millis(50), &mut wait)
                .await
                .is_err());
            if disable {
                manager.set_enabled(&source, false).unwrap();
            } else {
                session.fetch_add(1, Ordering::AcqRel);
            }
            let result = tokio::time::timeout(Duration::from_millis(400), &mut wait)
                .await
                .unwrap();
            assert_eq!(
                result.unwrap_err().code,
                if disable {
                    ErrorCode::SourceUnavailable
                } else {
                    ErrorCode::StaleContext
                }
            );
            drop(held);
        }
    }
    #[tokio::test]
    async fn busy_writes_are_not_automatically_replayed() {
        use super::super::business::*;
        let manager = AdapterManager::default();
        let provider = Arc::new(business_adapter(false));
        manager
            .register(
                provider.clone(),
                Arc::new(|| SessionContext {
                    source: source(),
                    account: Some(OpaqueId::try_from("listener".to_owned()).unwrap()),
                    generation: 0,
                }),
            )
            .unwrap();
        let entry = manager.entry(&source()).unwrap();
        let permits = entry.reads.try_acquire_many(4).unwrap();
        let request = BusinessRequest::SetFavorite {
            track: request().track,
            liked: true,
        };
        let source = source();
        let write = manager.business(&source, &request);
        tokio::pin!(write);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(provider.calls.load(Ordering::Acquire), 0);
        drop(permits);
        tokio::time::timeout(Duration::from_millis(400), &mut write)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(provider.calls.load(Ordering::Acquire), 1);
    }
    #[tokio::test]
    async fn explicit_cancellation_drops_pending_futures() {
        let (manager, _, _) = setup(adapter(false));
        let entry = manager.entry(&source()).unwrap();
        let context = AdapterManager::context(&entry);
        let run = manager.run::<()>(&entry, &context, std::future::pending());
        tokio::pin!(run);
        tokio::time::sleep(Duration::from_millis(50)).await;
        context.cancellation.cancel();
        assert_eq!(
            tokio::time::timeout(Duration::from_millis(400), &mut run)
                .await
                .unwrap()
                .unwrap_err()
                .code,
            ErrorCode::Cancelled
        );
    }
    #[tokio::test]
    async fn resource_ownership_is_bounded_revocable_and_redacted() {
        let (manager, session, _) = setup(adapter(false));
        let mut resources = vec![];
        for _ in 0..16 {
            resources.push(manager.resolve_playback(&request(), 7).await.unwrap());
        }
        assert_eq!(
            manager
                .resolve_playback(&request(), 7)
                .await
                .unwrap_err()
                .code,
            ErrorCode::RateLimited
        );
        resources.pop();
        let ticket = manager.resolve_playback(&request(), 7).await.unwrap();
        assert!(!format!("{ticket:?}").contains("hidden"));
        session.fetch_add(1, Ordering::AcqRel);
        assert_eq!(ticket.check(7).unwrap_err().code, ErrorCode::StaleContext);
        manager.set_enabled(&source(), false).unwrap();
        assert_eq!(
            ticket.check(7).unwrap_err().code,
            ErrorCode::SourceUnavailable
        );
        manager.set_enabled(&source(), true).unwrap();
        assert_eq!(ticket.check(7).unwrap_err().code, ErrorCode::StaleContext);
    }
    #[tokio::test]
    async fn provider_expiry_is_checked_again_before_handoff() {
        let mut provider = adapter(false);
        provider.expiry = Some(now_ms() + 100);
        let (manager, _, _) = setup(provider);
        let resource = manager.resolve_playback(&request(), 7).await.unwrap();
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(
            resource.check(7).unwrap_err().code,
            ErrorCode::DeadlineExceeded
        );
        assert_eq!(
            manager
                .resolve_playback(&request(), 7)
                .await
                .unwrap_err()
                .code,
            ErrorCode::DeadlineExceeded
        );
    }
    #[tokio::test]
    async fn playback_ticket_default_lifetime_exceeds_one_minute_and_caps_at_thirty_minutes() {
        let (manager, _, _) = setup(adapter(false));
        let resource = manager.resolve_playback(&request(), 7).await.unwrap();
        let remaining = resource.valid_for_ms();
        assert!(
            remaining > 60_000 && remaining <= PLAYBACK_TICKET_MAX_TTL_MS,
            "unexpected playback ticket ttl: {remaining}ms"
        );
    }
    #[test]
    fn unsafe_or_unimplemented_access_is_rejected() {
        for url in ["file:///tmp/music"] {
            assert_eq!(
                validate_access(&ResourceAccess::Http(HttpAccess {
                    url: url.into(),
                    headers: vec![]
                }))
                .unwrap_err()
                .code,
                ErrorCode::InvalidData
            );
        }
        validate_access(&ResourceAccess::Http(HttpAccess {
            url: "https://example.com/a".into(),
            headers: vec![("Authorization".into(), "secret".into())],
        }))
        .unwrap();
        for url in [
            "https://user:secret@example.com/a",
            "https://example.com/a#fragment",
        ] {
            validate_access(&ResourceAccess::Http(HttpAccess {
                url: url.into(),
                headers: vec![],
            }))
            .unwrap();
        }
        let long_url = format!("https://example.com/{}", "a".repeat(16 * 1024));
        validate_access(&ResourceAccess::Http(HttpAccess {
            url: long_url.clone(),
            headers: (0..33)
                .map(|index| (format!("X-Header-{index}"), "v".repeat(4 * 1024)))
                .collect(),
        }))
        .unwrap();
        validate_access(&ResourceAccess::HttpFallback {
            primary: HttpAccess {
                url: long_url.clone(),
                headers: vec![],
            },
            backup_urls: (0..9).map(|_| long_url.clone()).collect(),
        })
        .unwrap();
        for (name, value) in [
            ("Range", "bytes=0-"),
            ("X-Token", "secret\r\nInjected: yes"),
            ("bad header", "value"),
            ("Host", "example.com"),
        ] {
            assert_eq!(
                validate_access(&ResourceAccess::Http(HttpAccess {
                    url: "https://example.com/a".into(),
                    headers: vec![(name.into(), value.into())],
                }))
                .unwrap_err()
                .code,
                ErrorCode::InvalidData
            );
        }
    }
    #[tokio::test]
    async fn favorites_pages_pass_through_host_cursor_binding_and_reject_foreign_sessions() {
        use super::super::business::*;
        let manager = AdapterManager::default();
        let mut provider = adapter(false);
        provider
            .descriptor
            .capabilities
            .insert(Capability::FavoritesRead);
        let session = Arc::new(AtomicU64::new(1));
        let current = session.clone();
        manager
            .register(
                Arc::new(provider),
                Arc::new(move || SessionContext {
                    source: source(),
                    account: Some(OpaqueId::try_from("account:A".to_owned()).unwrap()),
                    generation: current.load(Ordering::Acquire),
                }),
            )
            .unwrap();
        let request = |cursor| BusinessRequest::FavoritesPage {
            page: PageRequest { cursor, limit: 1 },
        };
        let BusinessResponse::FavoritesPage(first) =
            manager.business(&source(), &request(None)).await.unwrap()
        else {
            panic!("favorites page")
        };
        let cursor = first.next_cursor.unwrap();
        assert_ne!(cursor.as_str(), "provider:next/page");
        let BusinessResponse::FavoritesPage(last) = manager
            .business(&source(), &request(Some(cursor.clone())))
            .await
            .unwrap()
        else {
            panic!("favorites page")
        };
        assert!(last.next_cursor.is_none());
        session.fetch_add(1, Ordering::AcqRel);
        assert_eq!(
            manager
                .business(&source(), &request(Some(cursor)))
                .await
                .unwrap_err()
                .code,
            ErrorCode::StaleContext
        );
    }
    #[test]
    fn library_collections_probe_logs_adapter_counts_without_raw_filter() {
        use super::super::business::*;
        crate::infrastructure::diagnostics::test_log::start();
        let request = BusinessRequest::LibraryCollections {
            kind: EntityKind::Playlist,
            filter: "collected\nsecret".into(),
            page: PageRequest {
                cursor: Some(Cursor::try_from("provider".to_owned()).unwrap()),
                limit: 30,
            },
        };
        let response = BusinessResponse::Entities(Page {
            items: Vec::new(),
            next_cursor: None,
        });
        AdapterManager::probe_library_collections(&source(), &request, &response);
        let output = crate::infrastructure::diagnostics::test_log::take().join("\n");
        assert_eq!(output.lines().count(), 1, "{output}");
        assert!(output.contains("stage=adapter_response"), "{output}");
        assert!(output.contains("filter=other"), "{output}");
        assert!(output.contains("cursor_present=true"), "{output}");
        assert!(output.contains("items=0"), "{output}");
        assert!(output.contains("next_cursor_present=false"), "{output}");
        assert!(!output.contains("secret"), "{output}");
    }
    #[test]
    fn playlist_tracks_probe_logs_counts_without_entity_id_or_cursor() {
        use super::super::business::*;
        crate::infrastructure::diagnostics::test_log::start();
        let request = BusinessRequest::Tracks {
            entity: EntityRef {
                source: source(),
                kind: EntityKind::Playlist,
                id: OpaqueId::try_from("secret-playlist".to_owned()).unwrap(),
            },
            page: PageRequest {
                cursor: Some(Cursor::try_from("secret-cursor".to_owned()).unwrap()),
                limit: 100,
            },
        };
        let response = BusinessResponse::Tracks(TrackPage {
            page: Page {
                items: Vec::new(),
                next_cursor: Some(Cursor::try_from("secret-next".to_owned()).unwrap()),
            },
            total: Some(42),
            description: None,
        });
        AdapterManager::probe_playlist_tracks(&source(), &request, &response);
        let output = crate::infrastructure::diagnostics::test_log::take().join("\n");
        assert_eq!(output.lines().count(), 1, "{output}");
        assert!(output.contains("operation=tracks"), "{output}");
        assert!(output.contains("items=0"), "{output}");
        assert!(output.contains("total_present=true"), "{output}");
        assert!(output.contains("next_cursor_present=true"), "{output}");
        assert!(!output.contains("secret"), "{output}");
    }
    fn business_adapter(blocked: bool) -> TestAdapter {
        let mut provider = adapter(blocked);
        provider.descriptor.capabilities = [Capability::Search, Capability::Favorites]
            .into_iter()
            .collect();
        provider
    }
    fn search(keyword: &str, cursor: Option<Cursor>) -> super::super::business::BusinessRequest {
        super::super::business::BusinessRequest::Search {
            keyword: keyword.into(),
            kind: EntityKind::Track,
            page: PageRequest { cursor, limit: 1 },
        }
    }
    #[tokio::test]
    async fn business_capabilities_references_and_account_requirements_are_enforced() {
        use super::super::business::*;
        let (manager, _, _) = setup(adapter(false));
        assert_eq!(
            manager
                .business(&source(), &search("q", None))
                .await
                .unwrap_err()
                .code,
            ErrorCode::Unsupported
        );
        let (manager, _, _) = setup(business_adapter(false));
        assert_eq!(
            manager
                .business(&source(), &BusinessRequest::Favorites)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Unauthenticated
        );
        let request = BusinessRequest::SetFavorite {
            track: EntityRef {
                source: SourceId::try_from("other".to_owned()).unwrap(),
                ..reference_for("abc")
            },
            liked: true,
        };
        assert_eq!(
            manager
                .business(&source(), &request)
                .await
                .unwrap_err()
                .code,
            ErrorCode::InvalidData
        );
        let BusinessResponse::Tracks(page) = manager
            .business(&source(), &search("q", None))
            .await
            .unwrap()
        else {
            panic!("track page");
        };
        assert_eq!(page.page.items[0].reference.id.as_str(), "opaque:01/track");
        let mut malformed = business_adapter(false);
        malformed.wrong_identity = true;
        assert_eq!(
            setup(malformed)
                .0
                .business(&source(), &search("q", None))
                .await
                .unwrap_err()
                .code,
            ErrorCode::InvalidData
        );
    }
    #[tokio::test]
    async fn cursors_are_bound_to_query_session_and_instance_without_parsing_provider_tokens() {
        use super::super::business::*;
        let (manager, session, _) = setup(business_adapter(false));
        let BusinessResponse::Tracks(page) = manager
            .business(&source(), &search("first", None))
            .await
            .unwrap()
        else {
            panic!("track page");
        };
        let cursor = page.page.next_cursor.unwrap();
        manager
            .business(&source(), &search("first", Some(cursor.clone())))
            .await
            .unwrap();
        assert_eq!(
            manager
                .business(&source(), &search("different", Some(cursor.clone())))
                .await
                .unwrap_err()
                .code,
            ErrorCode::StaleContext
        );
        session.fetch_add(1, Ordering::AcqRel);
        assert_eq!(
            manager
                .business(&source(), &search("first", Some(cursor.clone())))
                .await
                .unwrap_err()
                .code,
            ErrorCode::StaleContext
        );
        manager.reload(&source()).unwrap();
        assert_eq!(
            manager
                .business(&source(), &search("first", Some(cursor)))
                .await
                .unwrap_err()
                .code,
            ErrorCode::StaleContext
        );
    }
    #[tokio::test]
    async fn successful_writes_reject_older_inflight_queries_and_change_cache_identity() {
        use super::super::business::*;
        let manager = Arc::new(AdapterManager::default());
        let provider = Arc::new(business_adapter(true));
        manager
            .register(
                provider.clone(),
                Arc::new(|| SessionContext {
                    source: source(),
                    account: Some(OpaqueId::try_from("account:A".to_owned()).unwrap()),
                    generation: 1,
                }),
            )
            .unwrap();
        let before = manager.cache_identity(&source()).unwrap();
        let query_manager = manager.clone();
        let job =
            tokio::spawn(
                async move { query_manager.business(&source(), &search("q", None)).await },
            );
        provider.entered.notified().await;
        let request = BusinessRequest::SetFavorite {
            track: reference_for("track:01"),
            liked: true,
        };
        manager.business(&source(), &request).await.unwrap();
        assert_ne!(before, manager.cache_identity(&source()).unwrap());
        provider.release.notify_one();
        assert_eq!(
            job.await.unwrap().unwrap_err().code,
            ErrorCode::StaleContext
        );
    }

    struct FormAdapter {
        descriptor: SourceDescriptor,
    }
    impl MusicAdapter for FormAdapter {
        fn descriptor(&self) -> &SourceDescriptor {
            &self.descriptor
        }
        fn connection_methods(&self) -> Vec<LoginMethod> {
            vec![LoginMethod {
                id: "server".into(),
                label: "连接服务器".into(),
            }]
        }
        fn connection<'a>(
            &'a self,
            request: &'a ConnectionRequest,
            _: &'a RequestContext,
        ) -> AdapterFuture<'a, ConnectionOutcome> {
            use super::super::account::{AccountRecord, AccountRef, OpaqueCredential};
            Box::pin(async move {
                match request {
                    ConnectionRequest::Begin { .. } => Ok(ConnectionOutcome {
                        presentation: ConnectionPresentation::Form {
                            key: "server".into(),
                            title: "连接服务器".into(),
                            description: "填写服务器地址和账号".into(),
                            submit_label: "连接".into(),
                            fields: vec![
                                ConnectionFormField {
                                    id: "url".into(),
                                    label: "服务器地址".into(),
                                    kind: ConnectionFormFieldKind::Url,
                                    required: true,
                                    placeholder: String::new(),
                                    options: vec![],
                                },
                                ConnectionFormField {
                                    id: "password".into(),
                                    label: "密码".into(),
                                    kind: ConnectionFormFieldKind::Password,
                                    required: true,
                                    placeholder: String::new(),
                                    options: vec![],
                                },
                            ],
                        },
                        credential: None,
                    }),
                    ConnectionRequest::Submit { values, .. }
                        if values.get("url").map(String::as_str) == Some("http://nas:4533")
                            && values.get("password").map(String::as_str) == Some("secret") =>
                    {
                        Ok(ConnectionOutcome {
                            presentation: ConnectionPresentation::Progress {
                                code: 803,
                                message: "连接成功".into(),
                            },
                            credential: Some((
                                AccountRecord {
                                    reference: AccountRef {
                                        source: source(),
                                        id: OpaqueId::try_from("nas".to_owned())?,
                                    },
                                    display_name: "家庭 NAS".into(),
                                    avatar: Default::default(),
                                },
                                OpaqueCredential::new(b"server-secret".to_vec())?,
                            )),
                        })
                    }
                    ConnectionRequest::Submit { .. } => Ok(ConnectionOutcome {
                        presentation: ConnectionPresentation::Progress {
                            code: 801,
                            message: "连接信息不正确".into(),
                        },
                        credential: None,
                    }),
                    ConnectionRequest::Poll { .. } => Err(ErrorCode::Unsupported.into()),
                }
            })
        }
        fn read_track<'a>(
            &'a self,
            _: &'a EntityRef,
            _: &'a RequestContext,
        ) -> AdapterFuture<'a, MusicTrack> {
            Box::pin(async { Err(ErrorCode::Unsupported.into()) })
        }
        fn resolve_playback<'a>(
            &'a self,
            _: &'a ResolveRequest,
            _: &'a RequestContext,
        ) -> AdapterFuture<'a, PlaybackResource> {
            Box::pin(async { Err(ErrorCode::Unsupported.into()) })
        }
    }
    #[tokio::test]
    async fn connection_form_requires_submission_and_publishes_credentials() {
        use super::super::accounts::{AccountManager, CredentialStore};
        struct Secrets(std::sync::Mutex<BTreeMap<String, Vec<u8>>>);
        impl CredentialStore for Secrets {
            fn read(&self, key: &str) -> MusicResult<Option<Vec<u8>>> {
                Ok(self.0.lock().unwrap().get(key).cloned())
            }
            fn write(&self, key: &str, data: &[u8]) -> MusicResult<()> {
                self.0.lock().unwrap().insert(key.into(), data.to_vec());
                Ok(())
            }
            fn delete(&self, key: &str) -> MusicResult<()> {
                self.0.lock().unwrap().remove(key);
                Ok(())
            }
        }
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(
            crate::storage::Store::open(&directory.path().join("accounts.sqlite3")).unwrap(),
        );
        let accounts = Arc::new(
            AccountManager::new(
                store,
                Arc::new(Secrets(std::sync::Mutex::new(BTreeMap::new()))),
            )
            .unwrap(),
        );
        let mut descriptor = adapter(false).descriptor;
        descriptor.capabilities.insert(Capability::Account);
        let manager = Arc::new(AdapterManager::default());
        let session_accounts = accounts.clone();
        let session_source = source();
        manager
            .register(
                Arc::new(FormAdapter { descriptor }),
                Arc::new(move || session_accounts.session(&session_source)),
            )
            .unwrap();
        accounts.bind(&manager);
        let form = manager
            .connection(
                &source(),
                &ConnectionRequest::Begin {
                    method: Some("server".into()),
                },
                &accounts,
            )
            .await
            .unwrap();
        let ConnectionPresentation::Form { key, fields, .. } = form else {
            panic!("expected a generated form");
        };
        assert_eq!(fields.len(), 2);
        let values = BTreeMap::from([
            ("url".into(), "http://nas:4533".into()),
            ("password".into(), "secret".into()),
        ]);
        let result = manager
            .connection(
                &source(),
                &ConnectionRequest::Submit {
                    key: key.clone(),
                    values,
                },
                &accounts,
            )
            .await
            .unwrap();
        assert!(matches!(
            result,
            ConnectionPresentation::Progress { code: 803, .. }
        ));
        assert_eq!(
            accounts
                .current_record(&source())
                .unwrap()
                .unwrap()
                .display_name,
            "家庭 NAS"
        );
        assert_eq!(
            manager
                .connection(
                    &source(),
                    &ConnectionRequest::Submit {
                        key,
                        values: BTreeMap::new(),
                    },
                    &accounts,
                )
                .await
                .unwrap_err()
                .code,
            ErrorCode::StaleContext
        );
    }
}
