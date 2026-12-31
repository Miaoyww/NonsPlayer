//! Audio provider registry, independent of catalog/AccountManager registration.
use super::*;
use crate::music::provider::*;
use serde::Serialize;
mod diagnostics;
#[cfg(test)]
mod tests;

pub(super) struct ProviderEntry {
    pub adapter: Arc<dyn ResourceProvider>,
    pub lifecycle: Arc<LifecycleState>,
    state_changed: watch::Sender<u64>,
    catalog: Option<Arc<Entry>>,
}
impl ProviderEntry {
    pub(super) fn notify_change(&self) {
        self.state_changed
            .send_modify(|value| *value = value.wrapping_add(1));
    }
    fn session(&self) -> SessionContext {
        if let Some(catalog) = &self.catalog {
            return (catalog.session)();
        }
        SessionContext {
            source: self.adapter.descriptor().id.clone(),
            account: None,
            generation: 0,
        }
    }
    fn check(&self, context: &RequestContext) -> MusicResult<()> {
        let state = self.lifecycle.snapshot();
        if !state.enabled {
            return Err(ErrorCode::SourceUnavailable.into());
        }
        context.check(&self.session(), state.generation)
    }
}
pub(super) struct ProviderLease {
    entry: Arc<ProviderEntry>,
    origin: Option<(Arc<Entry>, RequestContext)>,
}
impl ProviderLease {
    pub(super) fn check(&self, lease: &ResourceLease, generation: u64) -> MusicResult<()> {
        let state = self.entry.lifecycle.snapshot();
        if !state.enabled {
            return Err(ErrorCode::SourceUnavailable.into());
        }
        if let Some((entry, context)) = &self.origin {
            let origin_state = entry.lifecycle.snapshot();
            // Resolution deadline does not expire already prepared resources.
            if !origin_state.enabled
                || (entry.session)() != context.session
                || origin_state.generation != context.adapter_generation
            {
                return Err(ErrorCode::StaleContext.into());
            }
        }
        lease.check(&self.entry.session(), state.generation, generation)
    }

    pub(super) fn diagnose(&self, lease: &ResourceLease, generation: u64) -> String {
        let state = self.entry.lifecycle.snapshot();
        let cur_session = self.entry.session();
        let origin_diag = match &self.origin {
            Some((entry, context)) => {
                let origin_state = entry.lifecycle.snapshot();
                let origin_session = (entry.session)();
                format!(
                    "origin_source={} origin_enabled={} origin_adapter_gen={}/{} origin_session_gen={}/{} origin_account_same={} origin_cancelled={}",
                    entry.adapter.descriptor().source.as_str(),
                    origin_state.enabled,
                    context.adapter_generation,
                    origin_state.generation,
                    context.session.generation,
                    origin_session.generation,
                    context.session.account == origin_session.account,
                    context.cancellation.is_cancelled()
                )
            }
            None => "origin=none".into(),
        };
        let now = Instant::now();
        let (remaining_ms, expired_by_ms) = if lease.valid_until >= now {
            (lease.valid_until.duration_since(now).as_millis(), 0u128)
        } else {
            (0u128, now.duration_since(lease.valid_until).as_millis())
        };
        format!(
            "kind=provider provider_source={} provider_enabled={} adapter_gen={}/{} session_gen={}/{} account_same={} playback_gen={}/{} cancelled={} remaining_ms={remaining_ms} expired_by_ms={expired_by_ms} {origin_diag}",
            self.entry.adapter.descriptor().id.as_str(),
            state.enabled,
            lease.context.adapter_generation,
            state.generation,
            lease.context.session.generation,
            cur_session.generation,
            lease.context.session.account == cur_session.account,
            lease.playback_generation,
            generation,
            lease.context.cancellation.is_cancelled(),
        )
    }
}
#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ResourceProviderStatus {
    pub descriptor: ResourceProviderDescriptor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<super::super::settings::AdapterSettingsDefinition>,
    pub enabled: bool,
    pub loading: bool,
    pub load_error: Option<String>,
}

/// Present a catalog adapter's audio capability through the same resolver seam.
/// Keep its own account, instance generation and admission budget.
struct CatalogAudio {
    entry: Arc<Entry>,
    descriptor: ResourceProviderDescriptor,
}
impl ResourceProvider for CatalogAudio {
    fn descriptor(&self) -> &ResourceProviderDescriptor {
        &self.descriptor
    }
    fn resolve_with_loudness<'a>(
        &'a self,
        request: &'a ResourceRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, nons_music_adapter_sdk::resource::ResolvedResource> {
        Box::pin(async move {
            crate::infrastructure::diagnostics::observe(
                self.descriptor.id.as_str(),
                if request.track.reference.source == self.descriptor.id {
                    "resolvePlayback"
                } else {
                    "resolveResource"
                },
                self.entry
                    .adapter
                    .resolve_resource_with_loudness(request, context),
            )
            .await
        })
    }
    fn resolve<'a>(
        &'a self,
        request: &'a ResourceRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, PlaybackResource> {
        Box::pin(async move {
            crate::infrastructure::diagnostics::observe(
                self.descriptor.id.as_str(),
                if request.track.reference.source == self.descriptor.id {
                    "resolvePlayback"
                } else {
                    "resolveResource"
                },
                self.entry.adapter.resolve_resource(request, context),
            )
            .await
        })
    }
}

impl AdapterManager {
    fn catalog_audio(entry: &Arc<Entry>) -> Arc<ProviderEntry> {
        let descriptor = entry.adapter.descriptor();
        Arc::new(ProviderEntry {
            adapter: Arc::new(CatalogAudio {
                entry: entry.clone(),
                descriptor: ResourceProviderDescriptor {
                    id: descriptor.source.clone(),
                    display_name: descriptor.display_name.clone(),
                    description: descriptor.description.clone(),
                    contract_version: descriptor.contract_version,
                    platforms: descriptor
                        .platforms
                        .iter()
                        .cloned()
                        .chain(std::iter::once(descriptor.source.clone()))
                        .collect(),
                    search_platforms: Default::default(),
                },
            }),
            lifecycle: entry.lifecycle.clone(),
            state_changed: entry.state_changed.clone(),
            catalog: Some(entry.clone()),
        })
    }

    fn audio_candidates(&self, platform: &SourceId) -> MusicResult<Vec<Arc<ProviderEntry>>> {
        let mut candidates: Vec<_> = self
            .providers
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .values()
            .filter(|entry| {
                entry.lifecycle.snapshot().enabled
                    && entry.adapter.descriptor().platforms.contains(platform)
            })
            .cloned()
            .collect();
        for entry in self
            .entries
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .values()
        {
            let descriptor = entry.adapter.descriptor();
            if &descriptor.source == platform
                || !entry.lifecycle.snapshot().enabled
                || !descriptor.supports_resource_platform(platform)
            {
                continue;
            }
            candidates.push(Self::catalog_audio(entry));
        }
        candidates.sort_by(|left, right| {
            left.adapter
                .descriptor()
                .id
                .cmp(&right.adapter.descriptor().id)
        });
        Ok(candidates)
    }

    pub fn supports_audio_provider(&self, id: &str, platform: &SourceId) -> MusicResult<bool> {
        Ok(self
            .audio_candidates(platform)?
            .iter()
            .any(|entry| entry.adapter.descriptor().id.as_str() == id))
    }
    pub(crate) fn begin_resource_loading(
        &self,
        descriptor: ResourceProviderDescriptor,
        settings: Option<super::super::settings::AdapterSettingsDefinition>,
    ) -> MusicResult<()> {
        descriptor.validate()?;
        if let Some(settings) = &settings {
            settings.validate()?;
        }
        self.provider_loading
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .insert(
                descriptor.id.clone(),
                ResourceProviderStatus {
                    descriptor,
                    settings,
                    enabled: false,
                    loading: true,
                    load_error: None,
                },
            );
        Ok(())
    }
    pub(crate) fn resource_loading_failed(&self, id: &SourceId, error: &str) {
        let redacted = crate::infrastructure::diagnostics::redact(error);
        log::warn!(
            target: "nons::adapter",
            "source={} stage=resource_load_failed reason={redacted}",
            id.as_str()
        );
        if let Ok(mut pending) = self.provider_loading.lock() {
            if let Some(status) = pending.get_mut(id) {
                status.loading = false;
                status.load_error = Some(redacted.clone());
            }
        }
        self.record_diagnostic(
            id.as_str(),
            "lifecycle",
            "error",
            "load",
            None,
            false,
            &redacted,
        );
    }
    pub fn register_resource_provider(
        &self,
        adapter: Arc<dyn ResourceProvider>,
    ) -> MusicResult<()> {
        self.register_resource_provider_with_enabled(adapter, true)
    }
    pub(crate) fn register_resource_provider_with_enabled(
        &self,
        adapter: Arc<dyn ResourceProvider>,
        enabled: bool,
    ) -> MusicResult<()> {
        adapter.descriptor().validate()?;
        if let Some(settings) = adapter.settings() {
            super::super::settings::compile_definition(settings)
                .map_err(|_| ErrorCode::InvalidData)?;
        }
        let id = adapter.descriptor().id.clone();
        let configured = self.initial_configuration(&id, adapter.settings().as_ref())?;
        if let Some(values) = configured {
            adapter.configure(&values)?;
        }
        let entries = self.entries.lock().map_err(|_| ErrorCode::Internal)?;
        let mut providers = self.providers.lock().map_err(|_| ErrorCode::Internal)?;
        if entries.contains_key(&id) || providers.contains_key(&id) || providers.len() >= 16 {
            return Err(ErrorCode::InvalidData.into());
        }
        providers.insert(
            id.clone(),
            Arc::new(ProviderEntry {
                adapter,
                lifecycle: LifecycleState::new(enabled),
                state_changed: watch::channel(0).0,
                catalog: None,
            }),
        );
        self.provider_loading
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .remove(&id);
        self.record_diagnostic(id.as_str(), "lifecycle", "info", "register", None, true, "");
        Ok(())
    }
    pub(crate) fn replace_resource_provider_with_enabled(
        &self,
        adapter: Arc<dyn ResourceProvider>,
        enabled: bool,
    ) -> MusicResult<()> {
        adapter.descriptor().validate()?;
        if let Some(settings) = adapter.settings() {
            super::super::settings::compile_definition(settings)
                .map_err(|_| ErrorCode::InvalidData)?;
        }
        let id = adapter.descriptor().id.clone();
        let configured = self.initial_configuration(&id, adapter.settings().as_ref())?;
        if let Some(values) = configured {
            adapter.configure(&values)?;
        }
        let mut providers = self.providers.lock().map_err(|_| ErrorCode::Internal)?;
        if !providers.contains_key(&id) {
            drop(providers);
            return self.register_resource_provider_with_enabled(adapter, enabled);
        }
        if let Some(previous) = providers.insert(
            id.clone(),
            Arc::new(ProviderEntry {
                adapter,
                lifecycle: LifecycleState::new(enabled),
                state_changed: watch::channel(0).0,
                catalog: None,
            }),
        ) {
            previous.notify_change();
        }
        self.provider_loading
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .remove(&id);
        self.record_diagnostic(id.as_str(), "lifecycle", "info", "replace", None, true, "");
        Ok(())
    }
    pub(crate) fn remove_resource_provider(&self, id: &SourceId) -> MusicResult<()> {
        let removed = self
            .providers
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .remove(id);
        let had_removed = removed.is_some();
        if let Some(entry) = removed {
            entry.notify_change();
        }
        self.provider_loading
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .remove(id);
        if had_removed {
            self.record_diagnostic(id.as_str(), "lifecycle", "info", "remove", None, true, "");
            Ok(())
        } else {
            Err(ErrorCode::NotFound.into())
        }
    }
    pub fn resource_provider_statuses(&self) -> MusicResult<Vec<ResourceProviderStatus>> {
        let mut statuses = self
            .providers
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .values()
            .map(|entry| ResourceProviderStatus {
                descriptor: entry.adapter.descriptor().clone(),
                settings: entry.adapter.settings(),
                enabled: entry.lifecycle.snapshot().enabled,
                loading: false,
                load_error: None,
            })
            .collect::<Vec<_>>();
        for status in self
            .provider_loading
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .values()
        {
            if !statuses
                .iter()
                .any(|s| s.descriptor.id == status.descriptor.id)
            {
                statuses.push(status.clone());
            }
        }
        Ok(statuses)
    }
    pub fn set_resource_provider_enabled(&self, id: &SourceId, enabled: bool) -> MusicResult<()> {
        let entry = self
            .providers
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .get(id)
            .cloned()
            .ok_or(ErrorCode::NotFound)?;
        entry.lifecycle.set_enabled(enabled);
        entry.notify_change();
        if !enabled {
            entry.adapter.revoke();
        }
        self.record_diagnostic(
            id.as_str(),
            "lifecycle",
            "info",
            if enabled { "enable" } else { "disable" },
            None,
            true,
            "",
        );
        Ok(())
    }
    pub(super) fn provider_stamp(
        &self,
        id: &SourceId,
    ) -> MusicResult<Option<(SessionContext, u64)>> {
        let entry = self
            .providers
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .get(id)
            .cloned();
        entry
            .map(|e| {
                let state = e.lifecycle.snapshot();
                if !state.enabled {
                    return Err(ErrorCode::SourceUnavailable.into());
                }
                Ok((e.session(), state.generation))
            })
            .transpose()
    }
    async fn run_provider<T>(
        &self,
        entry: &ProviderEntry,
        context: &RequestContext,
        origin: Option<&(Arc<Entry>, RequestContext)>,
        future: impl Future<Output = MusicResult<T>>,
    ) -> MusicResult<T> {
        tokio::pin!(future);
        let mut provider_changed = entry.state_changed.subscribe();
        let mut origin_changed = origin.map(|(owner, _)| owner.state_changed.subscribe());
        let mut fallback = tokio::time::interval_at(
            tokio::time::Instant::now() + EXTERNAL_STATE_FALLBACK,
            EXTERNAL_STATE_FALLBACK,
        );
        loop {
            entry.check(context)?;
            if let Some((owner, scope)) = origin {
                owner.check(scope)?;
            }
            tokio::select! {
                biased;
                _ = provider_changed.changed() => {},
                _ = async {
                    if let Some(rx) = origin_changed.as_mut() {
                        let _ = rx.changed().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {},
                _ = fallback.tick() => {},
                result = &mut future => {
                    entry.check(context)?;
                    if let Some((owner, scope)) = origin { owner.check(scope)?; }
                    return result;
                }
            }
        }
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub async fn search_resource_provider(
        &self,
        id: &SourceId,
        request: &ResourceSearchRequest,
    ) -> MusicResult<Page<MusicTrack>> {
        self.search_resource_provider_call(id, request, true).await
    }
    pub(crate) async fn search_resource_provider_raw(
        &self,
        id: &SourceId,
        request: &ResourceSearchRequest,
    ) -> MusicResult<Page<MusicTrack>> {
        self.search_resource_provider_call(id, request, false).await
    }
    async fn search_resource_provider_call(
        &self,
        id: &SourceId,
        request: &ResourceSearchRequest,
        rewrite_covers: bool,
    ) -> MusicResult<Page<MusicTrack>> {
        let entry = self
            .providers
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .get(id)
            .cloned()
            .ok_or(ErrorCode::NotFound)?;
        let context = RequestContext {
            session: entry.session(),
            adapter_generation: entry.lifecycle.snapshot().generation,
            deadline: None,
            cancellation: Default::default(),
        };
        self.observe(
            id.as_str(),
            "searchResources",
            self.run_provider(
                &entry,
                &context,
                None,
                retry::rate_limited(|| {
                    self.search_resource_provider_inner(
                        &entry,
                        &context,
                        id,
                        request,
                        rewrite_covers,
                    )
                }),
            ),
        )
        .await
    }
    async fn search_resource_provider_inner(
        &self,
        entry: &ProviderEntry,
        context: &RequestContext,
        id: &SourceId,
        request: &ResourceSearchRequest,
        rewrite_covers: bool,
    ) -> MusicResult<Page<MusicTrack>> {
        entry.check(context)?;
        request.validate(entry.adapter.descriptor())?;
        let scope = serde_json::to_string(&(
            id,
            context.adapter_generation,
            &request.platform,
            &request.keyword,
            request.page.limit,
        ))
        .map_err(|_| ErrorCode::Internal)?;
        let mut inner = request.clone();
        if let Some(cursor) = &request.page.cursor {
            let (binding, raw): (String, String) =
                serde_json::from_str(cursor.as_str()).map_err(|_| ErrorCode::InvalidData)?;
            if binding != scope {
                return Err(ErrorCode::StaleContext.into());
            }
            inner.page.cursor = Some(Cursor::try_from(raw)?);
        }
        let mut page = self
            .run_provider(entry, context, None, entry.adapter.search(&inner, context))
            .await?;
        page.validate(&request.page)?;
        for track in &mut page.items {
            if track.reference.source != request.platform {
                return Err(ErrorCode::InvalidData.into());
            }
            track.validate(&track.reference)?;
            track.cover.validate_adapter()?;
            if rewrite_covers {
                let cover = std::mem::take(&mut track.cover);
                track.cover = self.cover_handles.rewrite_cover(
                    cover,
                    &track.reference.source,
                    context.session.account.as_ref(),
                    context.session.generation,
                );
            }
        }
        super::business::encode_cursor(&mut page.next_cursor, &scope)?;
        // Account for the cursor envelope as well as the guest's page.
        page.validate(&request.page)?;
        Ok(page)
    }
    /// Explicit selection first, otherwise catalog first. Every operational failure
    /// advances once; cancellation/revocation never starts another network request.
    pub async fn resolve_with_providers(
        &self,
        request: &ResourceRequest,
        selected: Option<&str>,
        generation: u64,
    ) -> MusicResult<(Arc<ResourceTicket>, PlaybackSource)> {
        self.resolve_with_providers_notifying(request, selected, generation, &|_| {})
            .await
    }
    pub async fn resolve_with_providers_notifying(
        &self,
        request: &ResourceRequest,
        selected: Option<&str>,
        generation: u64,
        notify: &(dyn Fn(PlaybackSource) + Send + Sync),
    ) -> MusicResult<(Arc<ResourceTicket>, PlaybackSource)> {
        let request_id = diagnostics::next_request_id();
        let platform = &request.track.reference.source;
        request
            .track
            .validate(&request.track.reference)
            .inspect_err(|error| {
                let diagnostic = diagnostics::Attempt::new(
                    request_id,
                    0,
                    "unselected",
                    &request.track.reference,
                );
                diagnostic.stage(
                    "track_validate",
                    request
                        .track
                        .validate_with_reason(&request.track.reference)
                        .err()
                        .unwrap_or("track_metadata_invalid"),
                );
                diagnostic.finish::<()>(&Err(error.clone()));
            })?;
        let origin = match self.entry(platform) {
            Ok(entry) => {
                let context = Self::context(&entry);
                entry.check(&context)?;
                Some((entry, context))
            }
            Err(error) => {
                log::info!(target: "nons::music", "operation=resolve_origin source={} code={:?}; trying resource providers", platform.as_str(), error.code);
                None
            }
        };
        let providers = self.audio_candidates(platform)?;
        if selected.is_some_and(|id| {
            id != "official"
                && !providers
                    .iter()
                    .any(|p| p.adapter.descriptor().id.as_str() == id)
        }) {
            return Err(ErrorCode::SourceUnavailable.into());
        }
        let mut attempts = Vec::new();
        if let Some(id) = selected.filter(|id| *id != "official") {
            attempts.push(Some(id.to_owned()));
        }
        if origin.is_some() {
            attempts.push(None);
        }
        for p in &providers {
            let id = p.adapter.descriptor().id.as_str();
            if selected != Some(id) {
                attempts.push(Some(id.to_owned()));
            }
        }
        let mut last = ErrorCode::SourceUnavailable.into();
        for (attempt, id) in attempts.into_iter().enumerate() {
            if let Some((entry, scope)) = &origin {
                entry.check(scope)?;
            }
            let display_name = id
                .as_ref()
                .and_then(|id| {
                    providers
                        .iter()
                        .find(|p| p.adapter.descriptor().id.as_str() == id)
                })
                .map(|p| p.adapter.descriptor().display_name.clone())
                .or_else(|| {
                    origin
                        .as_ref()
                        .map(|(e, _)| e.adapter.descriptor().display_name.clone())
                })
                .unwrap_or_default();
            let source = PlaybackSource {
                provider: id.clone().unwrap_or_else(|| "official".into()),
                display_name,
                platform: platform.clone(),
                changed: attempt > 0 || id.is_some(),
                track: request.track.reference.clone(),
                title: request.track.title.clone(),
                artist: request.track.artist.clone(),
            };
            notify(source.clone());
            let result = if let Some(id) = &id {
                let entry = providers
                    .iter()
                    .find(|p| p.adapter.descriptor().id.as_str() == id)
                    .ok_or(ErrorCode::SourceUnavailable)?
                    .clone();
                self.resolve_provider(
                    entry,
                    request,
                    origin.clone(),
                    generation,
                    request_id,
                    attempt + 1,
                )
                .await
            } else {
                let entry = &origin.as_ref().ok_or(ErrorCode::SourceUnavailable)?.0;
                self.resolve_provider(
                    Self::catalog_audio(entry),
                    request,
                    origin.clone(),
                    generation,
                    request_id,
                    attempt + 1,
                )
                .await
            };
            if let Some(id) = &id {
                if providers.iter().any(|p| {
                    p.adapter.descriptor().id.as_str() == id && !p.lifecycle.snapshot().enabled
                }) {
                    return Err(ErrorCode::SourceUnavailable.into());
                }
            }
            match result {
                Ok(ticket) => {
                    return Ok((ticket, source));
                }
                Err(error)
                    if matches!(error.code, ErrorCode::Cancelled | ErrorCode::StaleContext) =>
                {
                    return Err(error)
                }
                Err(error) => last = error,
            }
        }
        Err(last)
    }
    async fn resolve_provider(
        &self,
        entry: Arc<ProviderEntry>,
        request: &ResourceRequest,
        origin: Option<(Arc<Entry>, RequestContext)>,
        generation: u64,
        request_id: u64,
        attempt: usize,
    ) -> MusicResult<Arc<ResourceTicket>> {
        let diagnostic = diagnostics::Attempt::new(
            request_id,
            attempt,
            entry.adapter.descriptor().id.as_str(),
            &request.track.reference,
        );
        let context = RequestContext {
            session: entry.session(),
            adapter_generation: entry.lifecycle.snapshot().generation,
            deadline: None,
            cancellation: Default::default(),
        };
        let result = self
            .run_provider(
                &entry,
                &context,
                origin.as_ref(),
                retry::rate_limited(|| {
                    diagnostic.start_try();
                    self.resolve_provider_inner(
                        entry.clone(),
                        context.clone(),
                        request,
                        origin.clone(),
                        generation,
                        &diagnostic,
                    )
                }),
            )
            .await;
        let (summary, elapsed_ms) = diagnostic.finish(&result);
        let (level, ok) = match &result {
            Ok(_) => ("info", true),
            Err(error) if matches!(error.code, ErrorCode::Cancelled | ErrorCode::StaleContext) => {
                ("info", false)
            }
            Err(_) => ("warn", false),
        };
        self.record_diagnostic(
            entry.adapter.descriptor().id.as_str(),
            "call",
            level,
            if request.track.reference.source == entry.adapter.descriptor().id {
                "resolvePlayback"
            } else {
                "resolveResource"
            },
            Some(elapsed_ms),
            ok,
            &summary,
        );
        result
    }
    async fn resolve_provider_inner(
        &self,
        entry: Arc<ProviderEntry>,
        context: RequestContext,
        request: &ResourceRequest,
        origin: Option<(Arc<Entry>, RequestContext)>,
        generation: u64,
        diagnostic: &diagnostics::Attempt<'_>,
    ) -> MusicResult<Arc<ResourceTicket>> {
        diagnostic.stage("context", "provider_or_origin_context_invalid");
        entry.check(&context)?;
        if let Some((owner, scope)) = &origin {
            owner.check(scope)?;
        }
        diagnostic.stage("request_validate", "resource_request_invalid");
        request
            .validate(entry.adapter.descriptor())
            .inspect_err(|_| {
                diagnostic.stage(
                    "request_validate",
                    diagnostics::request_reason(request, entry.adapter.descriptor()),
                );
            })?;
        diagnostic.stage("provider_resolve", "provider_request_failed");
        let resolved = self
            .run_provider(
                &entry,
                &context,
                origin.as_ref(),
                entry.adapter.resolve_with_loudness(request, &context),
            )
            .await?;
        let resource = resolved.resource;
        let loudness = resolved.loudness.and_then(|l| l.sanitized());
        diagnostic.stage("resource_metadata", "resource_metadata_invalid");
        resource
            .metadata
            .require_full(now_ms())
            .inspect_err(|error| {
                diagnostic.stage(
                    "resource_metadata",
                    diagnostics::metadata_reason(error.code),
                );
            })?;
        diagnostic.stage("resource_access", "resource_access_invalid");
        super::playback::validate_access(&resource.access).inspect_err(|_| {
            diagnostic.stage(
                "resource_access",
                diagnostics::access_reason(&resource.access),
            );
        })?;
        let ttl = resource
            .metadata
            .expires_at_ms
            .map(|expiry| expiry.saturating_sub(now_ms()))
            .unwrap_or(PLAYBACK_TICKET_MAX_TTL_MS)
            .min(PLAYBACK_TICKET_MAX_TTL_MS);
        diagnostic.stage("resource_expiry", "resource_expired_before_registration");
        if ttl == 0 {
            return Err(ErrorCode::DeadlineExceeded.into());
        }
        diagnostic.stage("resource_registry", "resource_registry_unavailable_or_full");
        let mut resources = self.resources.lock().map_err(|_| ErrorCode::Internal)?;
        resources.retain(|_, v| v.strong_count() > 0);
        if resources.len() >= 16 {
            return Err(ErrorCode::RateLimited.into());
        }
        let handle = ResourceHandle::try_from(format!(
            "resource-{}",
            self.next_handle.fetch_add(1, Ordering::Relaxed)
        ))?;
        let ticket = Arc::new(ResourceTicket {
            entry: None,
            provider: Some(ProviderLease {
                entry: entry.clone(),
                origin,
            }),
            lease: ResourceLease {
                handle,
                context,
                playback_generation: generation,
                valid_until: Instant::now() + Duration::from_millis(ttl),
            },
            resource,
            loudness,
            issued_at: Instant::now(),
        });
        diagnostic.stage("resource_handoff", "resource_invalid_before_handoff");
        ticket.check(generation)?;
        resources.insert(ticket.lease.handle.as_str().into(), Arc::downgrade(&ticket));
        Ok(ticket)
    }
}
