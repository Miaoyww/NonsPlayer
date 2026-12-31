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
use tokio::sync::{watch, Semaphore, SemaphorePermit};
mod business;
pub(crate) use business::ChallengeProgress;
mod covers;
mod media;
mod playback;
mod providers;
mod registry;
mod report;
mod retry;
#[cfg(test)]
mod tests;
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
/// Fallback check interval only for un-notified external SDK `Cancellation`
/// atomics and closure-backed `SessionProvider` mutations.
const EXTERNAL_STATE_FALLBACK: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Debug)]
pub(super) struct LifecycleSnapshot {
    pub enabled: bool,
    pub generation: u64,
}

pub(super) struct LifecycleState(Mutex<LifecycleSnapshot>);

impl LifecycleState {
    pub(super) fn new(enabled: bool) -> Arc<Self> {
        Arc::new(Self(Mutex::new(LifecycleSnapshot {
            enabled,
            generation: 1,
        })))
    }
    pub(super) fn snapshot(&self) -> LifecycleSnapshot {
        self.0
            .lock()
            .map(|guard| *guard)
            .unwrap_or(LifecycleSnapshot {
                enabled: false,
                generation: 0,
            })
    }
    pub(super) fn set_enabled(&self, enabled: bool) -> bool {
        if let Ok(mut guard) = self.0.lock() {
            if guard.enabled != enabled {
                guard.enabled = enabled;
                guard.generation = guard.generation.saturating_add(1);
                return true;
            }
        }
        false
    }
    pub(super) fn bump_generation(&self) {
        if let Ok(mut guard) = self.0.lock() {
            guard.generation = guard.generation.saturating_add(1);
        }
    }
}

struct Entry {
    adapter: Arc<dyn MusicAdapter>,
    session: SessionProvider,
    lifecycle: Arc<LifecycleState>,
    state_changed: watch::Sender<u64>,
    accounts: Semaphore,
    reads: Semaphore,
    reports: Semaphore,
    login_challenges: Mutex<BTreeMap<String, (SessionContext, u64, Instant)>>,
    login_created: Mutex<Option<Instant>>,
    account_expired: Mutex<Option<SessionContext>>,
    revision: AtomicU64,
}
impl Entry {
    fn notify_change(&self) {
        self.state_changed
            .send_modify(|value| *value = value.wrapping_add(1));
    }
    fn check(&self, context: &RequestContext) -> MusicResult<()> {
        let state = self.lifecycle.snapshot();
        if !state.enabled {
            return Err(ErrorCode::SourceUnavailable.into());
        }
        context.check(&(self.session)(), state.generation)
    }
    async fn admit<'a>(
        &self,
        gate: &'a Semaphore,
        context: &RequestContext,
        operation: &'static str,
    ) -> MusicResult<SemaphorePermit<'a>> {
        self.check(context)?;
        let mut changed = self.state_changed.subscribe();
        let mut fallback = tokio::time::interval_at(
            tokio::time::Instant::now() + EXTERNAL_STATE_FALLBACK,
            EXTERNAL_STATE_FALLBACK,
        );
        loop {
            tokio::select! {
                biased;
                _ = changed.changed() => self.check(context)?,
                _ = fallback.tick() => self.check(context)?,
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
    /// 适配器明确拒绝当前账号凭据后记录会话代次；账号变化后旧记录自动失效。
    fn observe_auth<T>(&self, context: &RequestContext, result: &MusicResult<T>) {
        let mut expired = match self.account_expired.lock() {
            Ok(expired) => expired,
            Err(error) => {
                crate::infrastructure::diagnostics::warn("music.account_expired_lock", error);
                return;
            }
        };
        match result {
            Err(error)
                if error.code == ErrorCode::Unauthenticated
                    && context.session.account.is_some() =>
            {
                *expired = Some(context.session.clone());
            }
            Ok(_) => *expired = None,
            _ => {}
        }
    }
    fn is_account_expired(&self) -> bool {
        let expired = match self.account_expired.lock() {
            Ok(expired) => expired,
            Err(error) => {
                crate::infrastructure::diagnostics::warn("music.account_expired_lock", error);
                return false;
            }
        };
        expired
            .as_ref()
            .is_some_and(|session| *session == (self.session)())
    }
}
type CacheInvalidator = Arc<dyn Fn(SourceId, Vec<String>) + Send + Sync>;

#[derive(Default)]
pub struct AdapterManager {
    providers: Mutex<BTreeMap<SourceId, Arc<providers::ProviderEntry>>>,
    provider_loading: Mutex<BTreeMap<SourceId, ResourceProviderStatus>>,
    entries: Mutex<BTreeMap<SourceId, Arc<Entry>>>,
    loading: Mutex<BTreeMap<SourceId, AdapterStatus>>,
    resources: Mutex<BTreeMap<String, Weak<ResourceTicket>>>,
    configuration: Mutex<BTreeMap<SourceId, serde_json::Map<String, serde_json::Value>>>,
    preference_store: Mutex<Option<Arc<crate::storage::Store>>>,
    cache_invalidator: Mutex<Option<CacheInvalidator>>,
    cover_handles: super::cover_handles::CoverHandleRegistry,
    diagnostics: Arc<crate::infrastructure::diagnostics::DiagnosticStore>,
    next_handle: AtomicU64,
}

impl AdapterManager {
    pub(crate) fn record_diagnostic(
        &self,
        id: &str,
        kind: &str,
        level: &str,
        operation: &str,
        duration_ms: Option<u64>,
        ok: bool,
        message: &str,
    ) {
        self.diagnostics
            .record(id, kind, level, operation, duration_ms, ok, message);
    }
    pub(crate) fn list_diagnostics(
        &self,
        id: &str,
    ) -> crate::model::AppResult<Vec<crate::infrastructure::diagnostics::DiagnosticEntry>> {
        self.diagnostics.list(id)
    }
    pub(crate) fn clear_diagnostics(&self, id: &str) -> crate::model::AppResult<()> {
        self.diagnostics.clear(id)
    }
    pub(super) async fn observe<T>(
        &self,
        source: &str,
        operation: &str,
        future: impl Future<Output = MusicResult<T>>,
    ) -> MusicResult<T> {
        let started = Instant::now();
        let result = crate::infrastructure::diagnostics::observe(source, operation, future).await;
        let elapsed_ms = started.elapsed().as_millis() as u64;
        match &result {
            Ok(_) => self.record_diagnostic(
                source,
                "call",
                "info",
                operation,
                Some(elapsed_ms),
                true,
                "",
            ),
            Err(error) => {
                let level = if matches!(error.code, ErrorCode::Cancelled | ErrorCode::StaleContext)
                {
                    "info"
                } else {
                    "warn"
                };
                let message = match error.retry_after_ms {
                    Some(retry_ms) => {
                        format!("{:?} (retryAfterMs={retry_ms}): {error}", error.code)
                    }
                    None => format!("{:?}: {error}", error.code),
                };
                self.record_diagnostic(
                    source,
                    "call",
                    level,
                    operation,
                    Some(elapsed_ms),
                    false,
                    &message,
                );
            }
        }
        result
    }
    pub fn set_cache_invalidator(&self, handler: CacheInvalidator) {
        if let Ok(mut guard) = self.cache_invalidator.lock() {
            *guard = Some(handler);
        }
    }

    pub fn invalidate_source_cache(&self, source: SourceId, paths: Vec<String>) {
        let handler = self
            .cache_invalidator
            .lock()
            .ok()
            .and_then(|guard| guard.clone());
        if let Some(handler) = handler {
            handler(source, paths);
        }
    }
}
/// This ownership token is backend-only. Access is never serialized or logged.
pub struct ResourceTicket {
    entry: Option<Arc<Entry>>,
    provider: Option<providers::ProviderLease>,
    lease: ResourceLease,
    resource: PlaybackResource,
    loudness: Option<nons_music_adapter_sdk::resource::ResourceLoudness>,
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
            loudness: None,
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
        let state = entry.lifecycle.snapshot();
        if !state.enabled {
            return Err(ErrorCode::SourceUnavailable.into());
        }
        self.lease
            .check(&(entry.session)(), state.generation, playback_generation)
    }
    pub(crate) fn diagnose(&self, playback_generation: u64) -> String {
        let now = Instant::now();
        let expires_at_ms = self
            .resource
            .metadata
            .expires_at_ms
            .map_or_else(|| "none".to_owned(), |value| value.to_string());
        let (remaining_ms, expired_by_ms) = if self.lease.valid_until >= now {
            (
                self.lease.valid_until.duration_since(now).as_millis(),
                0u128,
            )
        } else {
            (
                0u128,
                now.duration_since(self.lease.valid_until).as_millis(),
            )
        };
        let detail = if let Some(provider) = &self.provider {
            provider.diagnose(&self.lease, playback_generation)
        } else if let Some(entry) = self.entry.as_ref() {
            let state = entry.lifecycle.snapshot();
            let cur_session = (entry.session)();
            format!(
                "kind=entry source={} enabled={} adapter_gen={}/{} session_gen={}/{} account_same={} playback_gen={}/{} cancelled={} remaining_ms={remaining_ms} expired_by_ms={expired_by_ms}",
                entry.adapter.descriptor().source.as_str(),
                state.enabled,
                self.lease.context.adapter_generation,
                state.generation,
                self.lease.context.session.generation,
                cur_session.generation,
                self.lease.context.session.account == cur_session.account,
                self.lease.playback_generation,
                playback_generation,
                self.lease.context.cancellation.is_cancelled(),
            )
        } else {
            format!(
                "kind=detached source={} playback_gen={}/{} cancelled={} remaining_ms={remaining_ms} expired_by_ms={expired_by_ms}",
                self.lease.context.session.source.as_str(),
                self.lease.playback_generation,
                playback_generation,
                self.lease.context.cancellation.is_cancelled(),
            )
        };
        format!(
            "age_ms={} expires_at_ms={expires_at_ms} now_ms={} {detail}",
            self.age_ms(),
            now_ms()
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
    pub(crate) fn loudness(&self) -> Option<nons_music_adapter_sdk::resource::ResourceLoudness> {
        self.loudness
            .as_ref()
            .and_then(|loudness| loudness.sanitized())
    }
    pub(crate) fn is_preview(&self) -> bool {
        matches!(
            self.resource.metadata.extent,
            PlaybackExtent::Preview { .. }
        )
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
        let state = entry.lifecycle.snapshot();
        if !state.enabled {
            return Err(ErrorCode::SourceUnavailable.into());
        }
        Ok(((entry.session)(), state.generation))
    }
    fn context(entry: &Entry) -> RequestContext {
        RequestContext {
            session: (entry.session)(),
            adapter_generation: entry.lifecycle.snapshot().generation,
            deadline: None,
            cancellation: Cancellation::default(),
        }
    }
    pub(crate) fn clear_cover_handles(&self) {
        self.cover_handles.clear_memory();
    }
    pub fn notify_session_change(&self, source: &SourceId) {
        if let Ok(entry) = self.entry(source) {
            entry.notify_change();
        }
    }
    pub(crate) fn subscribe_state(&self, source: &SourceId) -> Option<watch::Receiver<u64>> {
        self.entry(source)
            .ok()
            .map(|entry| entry.state_changed.subscribe())
    }
    async fn run<T>(
        &self,
        entry: &Entry,
        context: &RequestContext,
        future: impl Future<Output = MusicResult<T>>,
    ) -> MusicResult<T> {
        entry.check(context)?;
        tokio::pin!(future);
        let mut changed = entry.state_changed.subscribe();
        let mut fallback = tokio::time::interval_at(
            tokio::time::Instant::now() + EXTERNAL_STATE_FALLBACK,
            EXTERNAL_STATE_FALLBACK,
        );
        loop {
            tokio::select! {
                biased;
                _ = changed.changed() => entry.check(context)?,
                _ = fallback.tick() => entry.check(context)?,
                result = &mut future => {
                    entry.check(context)?;
                    entry.observe_auth(context, &result);
                    return result;
                }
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
}

#[derive(Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AdapterStatus {
    pub descriptor: SourceDescriptor,
    #[serde(default)]
    pub lyric_platforms: std::collections::BTreeSet<String>,
    pub settings: Option<super::settings::AdapterSettingsDefinition>,
    pub connection_methods: Vec<LoginMethod>,
    pub enabled: bool,
    pub loading: bool,
    pub load_error: Option<String>,
    /// 当前账号的凭据已被适配器拒绝，需要重新登录或切换账号。
    pub account_expired: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct LyricAdapterCandidate {
    pub source: SourceId,
    pub generation: u64,
}
