use super::*;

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
    pub(super) fn initial_configuration(
        &self,
        source: &SourceId,
        settings: Option<&super::super::settings::AdapterSettingsDefinition>,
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
        let values = match super::super::settings::stored_values(&store, source, settings.clone()) {
            Ok(values) => values,
            Err(error) => {
                crate::infrastructure::diagnostics::warn("adapter.preferences_load", error);
                super::super::settings::default_values(settings)
                    .map_err(|_| ErrorCode::InvalidData)?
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
        let provider = self
            .providers
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.configure_providers_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?
            .get(source)
            .cloned();
        if let Some(provider) = provider {
            provider.adapter.configure(values)?;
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
        let removed_challenge = entry
            .login_challenges
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn(
                    "music.cancel_login_challenges_lock",
                    error,
                );
            })
            .map_err(|_| ErrorCode::Internal)?
            .remove(key)
            .is_some();
        entry.adapter.cancel_login(key);
        log::info!(
            target: "nons::adapter",
            "source={} operation=music.cancel_login removed_challenge={}",
            source.as_str(),
            removed_challenge
        );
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
                lyric_platforms: entry.adapter.lyric_platforms(),
                settings: entry.adapter.settings(),
                connection_methods: entry.adapter.connection_methods(),
                enabled: entry.lifecycle.snapshot().enabled,
                loading: false,
                load_error: None,
                account_expired: entry.is_account_expired(),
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
        settings: Option<super::super::settings::AdapterSettingsDefinition>,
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
                    lyric_platforms: Default::default(),
                    settings,
                    connection_methods,
                    enabled: false,
                    loading: true,
                    load_error: None,
                    account_expired: false,
                },
            );
        Ok(())
    }
    pub(crate) fn loading_failed(&self, source: &SourceId, reason: &str) {
        let redacted = crate::infrastructure::diagnostics::redact(reason);
        log::warn!(
            target: "nons::adapter",
            "source={} stage=load_failed reason={redacted}",
            source.as_str()
        );
        if let Ok(mut loading) = (self.loading.lock()).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("music.loading_failed_lock", error);
        }) {
            if let Some(status) = loading.get_mut(source) {
                status.loading = false;
                status.load_error = Some(redacted.clone());
            }
        }
        self.record_diagnostic(
            source.as_str(),
            "lifecycle",
            "error",
            "load",
            None,
            false,
            &redacted,
        );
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
            super::super::settings::compile_definition(settings)
                .map_err(|_| ErrorCode::InvalidData)?;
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
                lifecycle: LifecycleState::new(true),
                state_changed: watch::channel(0).0,
                accounts: Semaphore::new(1),
                reads: Semaphore::new(4),
                reports: Semaphore::new(2),
                login_challenges: Default::default(),
                login_created: Default::default(),
                account_expired: Default::default(),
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
        self.record_diagnostic(
            source.as_str(),
            "lifecycle",
            "info",
            "register",
            None,
            true,
            "",
        );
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
            super::super::settings::compile_definition(settings)
                .map_err(|_| ErrorCode::InvalidData)?;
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
            lifecycle: LifecycleState::new(true),
            state_changed: watch::channel(0).0,
            accounts: Semaphore::new(1),
            reads: Semaphore::new(4),
            reports: Semaphore::new(2),
            login_challenges: Default::default(),
            login_created: Default::default(),
            account_expired: Default::default(),
            revision: AtomicU64::new(0),
        });
        if let Some(previous) = self
            .entries
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .insert(source.clone(), entry)
        {
            previous.adapter.revoke();
            previous.notify_change();
            log::info!(
                target: "nons::adapter",
                "source={} operation=adapter.replace",
                source.as_str()
            );
        }
        self.providers
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .remove(&source);
        self.loading
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .remove(&source);
        self.record_diagnostic(
            source.as_str(),
            "lifecycle",
            "info",
            "replace",
            None,
            true,
            "",
        );
        Ok(())
    }
    /// Remove an adapter from new request routing. Existing resource tickets
    /// retain their Arc-owned entry and can finish independently.
    pub(crate) fn remove(&self, source: &SourceId) -> MusicResult<()> {
        let removed_entry = self
            .entries
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .remove(source);
        let removed_provider = self
            .providers
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .remove(source);
        let had_entry = removed_entry.is_some();
        let had_provider = removed_provider.is_some();
        if let Some(entry) = removed_entry {
            entry.adapter.revoke();
            entry.notify_change();
        }
        if let Some(provider) = removed_provider {
            provider.notify_change();
        }
        self.loading
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .remove(source);
        self.provider_loading
            .lock()
            .map_err(|_| ErrorCode::Internal)?
            .remove(source);
        if had_entry || had_provider {
            self.record_diagnostic(
                source.as_str(),
                "lifecycle",
                "info",
                "remove",
                None,
                true,
                "",
            );
            Ok(())
        } else {
            Err(ErrorCode::NotFound.into())
        }
    }
    pub fn set_enabled(&self, source: &SourceId, enabled: bool) -> MusicResult<()> {
        let entry = self.entry(source)?;
        entry.lifecycle.set_enabled(enabled);
        entry.notify_change();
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
        log::info!(
            target: "nons::adapter",
            "source={} operation=adapter.{}",
            source.as_str(),
            if enabled { "enable" } else { "disable" }
        );
        self.record_diagnostic(
            source.as_str(),
            "lifecycle",
            "info",
            if enabled { "enable" } else { "disable" },
            None,
            true,
            "",
        );
        Ok(())
    }
    /// Internal built-in reload; package loading is introduced with external ABI.
    pub fn reload(&self, source: &SourceId) -> MusicResult<()> {
        let entry = self.entry(source)?;
        entry.lifecycle.bump_generation();
        entry.notify_change();
        entry.adapter.revoke();
        entry
            .login_challenges
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.reload_challenges_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?
            .clear();
        log::info!(
            target: "nons::adapter",
            "source={} operation=adapter.reload",
            source.as_str()
        );
        self.record_diagnostic(
            source.as_str(),
            "lifecycle",
            "info",
            "reload",
            None,
            true,
            "",
        );
        Ok(())
    }
}
