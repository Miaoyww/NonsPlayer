//! Device adapter preferences; lifecycle changes are serialized and never query cached.
use super::{
    identity::SourceId,
    manager::{AdapterManager, AdapterStatus},
};
use crate::{model::AppResult, storage::Store};
pub use nons_music_adapter_sdk::settings::AdapterSettingsDefinition;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PreferenceSnapshot {
    pub values: Map<String, Value>,
    pub revision: u64,
    pub diagnostics: BTreeMap<String, String>,
    pub pending_reload: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredPreferences {
    revision: u64,
    values: Map<String, Value>,
}

pub(crate) fn compile_definition(
    settings: AdapterSettingsDefinition,
) -> AppResult<crate::plugins::configuration::Compiled> {
    let mut definition = serde_json::to_value(settings).map_err(|error| error.to_string())?;
    definition
        .as_object_mut()
        .ok_or("适配器设置声明无效")?
        .insert("page".into(), serde_json::json!({"mode": "generated"}));
    let definition = serde_json::from_value(definition)
        .map_err(|error| format!("适配器设置声明无效：{error}"))?;
    crate::plugins::configuration::Compiled::compile(definition)
}

pub struct AdapterSettings {
    store: Arc<Store>,
    adapters: Arc<AdapterManager>,
    mutation: Mutex<()>,
}
impl AdapterSettings {
    pub(crate) fn set_resource_enabled(&self, id: SourceId, enabled: bool) -> AppResult<()> {
        let _guard = self
            .mutation
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("adapter.resource_enabled_lock", error);
            })
            .map_err(|_| "适配器设置锁不可用")?;
        if !self
            .adapters
            .resource_provider_statuses()
            .map_err(|e| e.to_string())?
            .iter()
            .any(|s| s.descriptor.id == id && !s.loading && s.load_error.is_none())
        {
            return Err("音源不存在".into());
        }
        self.store.set_setting(
            &format!("resourceProviderEnabledV1:{}", id.as_str()),
            if enabled { "true" } else { "false" },
        )?;
        self.adapters
            .set_resource_provider_enabled(&id, enabled)
            .map_err(|e| e.to_string())
    }
    pub fn new(store: Arc<Store>, adapters: Arc<AdapterManager>) -> AppResult<Self> {
        let settings = Self {
            store,
            adapters,
            mutation: Mutex::new(()),
        };
        settings
            .adapters
            .attach_preference_store(settings.store.clone());
        for status in settings.list()? {
            if settings
                .store
                .setting(&Self::key(&status.descriptor.source))?
                .as_deref()
                == Some("false")
            {
                settings
                    .adapters
                    .set_enabled(&status.descriptor.source, false)
                    .map_err(|e| e.to_string())?;
            }
        }
        for status in settings.list()? {
            if status.settings.is_some() {
                if let Err(error) = settings.restore_preferences(&status.descriptor.source) {
                    crate::infrastructure::diagnostics::warn("adapter.preferences_startup", error);
                }
            }
        }
        for status in settings
            .adapters
            .resource_provider_statuses()
            .map_err(|e| e.to_string())?
        {
            if status.settings.is_some() {
                if let Err(error) = settings.restore_preferences(&status.descriptor.id) {
                    crate::infrastructure::diagnostics::warn("adapter.preferences_startup", error);
                }
            }
        }
        Ok(settings)
    }
    fn key(source: &SourceId) -> String {
        format!("musicAdapterEnabledV1:{}", source.as_str())
    }
    pub(crate) fn restore_enabled(&self, source: &SourceId) -> AppResult<()> {
        let _guard = self
            .mutation
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("adapter.restore_enabled_lock", error);
            })
            .map_err(|_| "适配器设置锁不可用")?;
        let enabled = self.store.setting(&Self::key(source))?.as_deref() != Some("false");
        self.adapters
            .set_enabled(source, enabled)
            .map_err(|e| e.to_string())
    }
    fn preference_key(source: &SourceId) -> String {
        format!("adapterPreferencesV1:{}", source.as_str())
    }
    fn compiled(
        &self,
        source: &SourceId,
    ) -> AppResult<super::super::plugins::configuration::Compiled> {
        let settings = if let Some(status) = self
            .list()?
            .into_iter()
            .find(|status| &status.descriptor.source == source)
        {
            status.settings
        } else {
            self.adapters
                .resource_provider_statuses()
                .map_err(|e| e.to_string())?
                .into_iter()
                .find(|status| &status.descriptor.id == source)
                .ok_or("音乐来源不存在")?
                .settings
        };
        let settings = settings.ok_or("适配器未声明设置")?;
        compile_definition(settings)
    }
    fn stored(&self, source: &SourceId) -> AppResult<StoredPreferences> {
        stored_preferences(&self.store, source)
    }
    fn snapshot_from(
        &self,
        compiled: &super::super::plugins::configuration::Compiled,
        stored: &StoredPreferences,
    ) -> PreferenceSnapshot {
        let (values, diagnostics) = compiled.effective(&stored.values);
        PreferenceSnapshot {
            values,
            revision: stored.revision,
            diagnostics,
            pending_reload: false,
        }
    }
    fn restore_preferences(&self, source: &SourceId) -> AppResult<()> {
        let compiled = self.compiled(source)?;
        let stored = self.stored(source)?;
        let snapshot = self.snapshot_from(&compiled, &stored);
        self.adapters
            .configure(source, &snapshot.values)
            .map_err(|error| error.to_string())
    }
    pub fn preference_snapshot(&self, source: &SourceId) -> AppResult<PreferenceSnapshot> {
        let compiled = self.compiled(source)?;
        let stored = self.stored(source)?;
        Ok(self.snapshot_from(&compiled, &stored))
    }
    pub fn change_preferences(
        &self,
        source: &SourceId,
        revision: u64,
        patch: Option<Map<String, Value>>,
        reset: Option<Vec<String>>,
    ) -> AppResult<PreferenceSnapshot> {
        let _guard = self
            .mutation
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("adapter.preferences_lock", error);
            })
            .map_err(|_| "适配器设置锁不可用")?;
        let compiled = self.compiled(source)?;
        let mut stored = self.stored(source)?;
        if stored.revision != revision {
            return Err("适配器设置已被其他页面修改，请刷新后重试".into());
        }
        if stored.revision >= 9_007_199_254_740_991 {
            return Err("适配器设置修订号已耗尽".into());
        }
        compiled.apply(&mut stored.values, patch.as_ref(), reset.as_deref())?;
        stored.revision += 1;
        let text = serde_json::to_string(&stored).map_err(|error| error.to_string())?;
        if text.len() > 64 * 1024 {
            return Err("适配器设置超过 64KiB".into());
        }
        let snapshot = self.snapshot_from(&compiled, &stored);
        let key = Self::preference_key(source);
        let previous = self.store.setting(&key)?;
        self.store.set_setting(&key, &text)?;
        if let Err(error) = self.adapters.configure(source, &snapshot.values) {
            let restored = match previous {
                Some(value) => self.store.set_setting(&key, &value),
                None => self.store.remove_setting(&key),
            };
            if let Err(restore) = restored {
                crate::infrastructure::diagnostics::warn("adapter.preferences_rollback", restore);
            }
            return Err(error.to_string());
        }
        Ok(snapshot)
    }
    pub fn list(&self) -> AppResult<Vec<AdapterStatus>> {
        self.adapters.statuses().map_err(|e| e.to_string())
    }
    pub fn set_enabled(&self, source: SourceId, enabled: bool) -> AppResult<()> {
        let _guard = self
            .mutation
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("adapter.set_enabled_lock", error);
            })
            .map_err(|_| "适配器设置锁不可用")?;
        if !self.list()?.iter().any(|s| s.descriptor.source == source) {
            return Err("音乐来源不存在".into());
        }
        // Persist first: failed disk writes cannot silently change the running source.
        self.store
            .set_setting(&Self::key(&source), if enabled { "true" } else { "false" })?;
        self.adapters
            .set_enabled(&source, enabled)
            .map_err(|e| e.to_string())
    }
    pub fn reload(&self, source: SourceId) -> AppResult<()> {
        let _guard = self
            .mutation
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("adapter.reload_lock", error);
            })
            .map_err(|_| "适配器设置锁不可用")?;
        self.adapters.stamp(&source).map_err(|e| e.to_string())?;
        self.adapters.reload(&source).map_err(|e| e.to_string())
    }
}

fn stored_preferences(store: &Store, source: &SourceId) -> AppResult<StoredPreferences> {
    match store.setting(&AdapterSettings::preference_key(source))? {
        Some(value) => {
            serde_json::from_str(&value).map_err(|error| format!("适配器设置损坏：{error}"))
        }
        None => Ok(StoredPreferences {
            revision: 0,
            values: Map::new(),
        }),
    }
}

pub(crate) fn stored_values(
    store: &Store,
    source: &SourceId,
    definition: AdapterSettingsDefinition,
) -> AppResult<Map<String, Value>> {
    let compiled = compile_definition(definition)?;
    let stored = stored_preferences(store, source)?;
    Ok(compiled.effective(&stored.values).0)
}

pub(crate) fn default_values(
    definition: AdapterSettingsDefinition,
) -> AppResult<Map<String, Value>> {
    let compiled = compile_definition(definition)?;
    Ok(compiled.effective(&Map::new()).0)
}

#[tauri::command]
pub async fn adapter_list(
    settings: tauri::State<'_, Arc<AdapterSettings>>,
) -> AppResult<Vec<AdapterStatus>> {
    settings.list()
}

#[tauri::command]
pub fn adapter_diagnostics_list(
    id: SourceId,
    settings: tauri::State<'_, Arc<AdapterSettings>>,
) -> AppResult<Vec<crate::infrastructure::diagnostics::DiagnosticEntry>> {
    settings.adapters.list_diagnostics(id.as_str())
}

#[tauri::command]
pub fn adapter_diagnostics_clear(
    id: SourceId,
    settings: tauri::State<'_, Arc<AdapterSettings>>,
) -> AppResult<()> {
    settings.adapters.clear_diagnostics(id.as_str())
}

#[tauri::command]
pub async fn adapter_set_enabled(
    source: SourceId,
    enabled: bool,
    settings: tauri::State<'_, Arc<AdapterSettings>>,
    app: tauri::AppHandle,
) -> AppResult<()> {
    let settings = settings.inner().clone();
    let changed = source.clone();
    tauri::async_runtime::spawn_blocking(move || settings.set_enabled(source, enabled))
        .await
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("adapter.set_enabled_task_join", error);
        })
        .map_err(|_| "适配器设置任务失败")??;
    notify(&app, &changed);
    Ok(())
}

#[tauri::command]
pub async fn adapter_reload(
    source: SourceId,
    settings: tauri::State<'_, Arc<AdapterSettings>>,
    app: tauri::AppHandle,
) -> AppResult<()> {
    let settings = settings.inner().clone();
    let changed = source.clone();
    tauri::async_runtime::spawn_blocking(move || settings.reload(source))
        .await
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("adapter.reload_task_join", error);
        })
        .map_err(|_| "适配器设置任务失败")??;
    notify(&app, &changed);
    Ok(())
}

#[tauri::command]
pub async fn adapter_preferences_snapshot(
    source: SourceId,
    settings: tauri::State<'_, Arc<AdapterSettings>>,
) -> AppResult<PreferenceSnapshot> {
    settings.preference_snapshot(&source)
}

#[tauri::command]
pub async fn adapter_preferences_change(
    source: SourceId,
    revision: u64,
    patch: Option<Map<String, Value>>,
    reset: Option<Vec<String>>,
    settings: tauri::State<'_, Arc<AdapterSettings>>,
    app: tauri::AppHandle,
) -> AppResult<PreferenceSnapshot> {
    let settings = settings.inner().clone();
    let changed = source.clone();
    let snapshot = tauri::async_runtime::spawn_blocking(move || {
        settings.change_preferences(&source, revision, patch, reset)
    })
    .await
    .inspect_err(|error| {
        crate::infrastructure::diagnostics::warn("adapter.preferences_task_join", error);
    })
    .map_err(|_| "适配器设置任务失败")??;
    notify(&app, &changed);
    Ok(snapshot)
}

fn notify(app: &tauri::AppHandle, source: &SourceId) {
    use tauri::Emitter;
    let _ = (app.emit("adapters-changed", source)).inspect_err(|error| {
        crate::infrastructure::diagnostics::warn("app.emit", error);
    });
    let _ = (app.emit("music-changed", source)).inspect_err(|error| {
        crate::infrastructure::diagnostics::warn("app.emit", error);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::music::account::SessionContext;
    use nons_music_adapter_sdk::adapter::{AdapterFuture, MusicAdapter, RequestContext};
    use nons_music_adapter_sdk::identity::{EntityRef, MusicTrack};
    use nons_music_adapter_sdk::resource::{PlaybackResource, ResolveRequest};
    use nons_music_adapter_sdk::{ErrorCode, MusicResult};
    use serde_json::json;
    fn source() -> SourceId {
        SourceId::try_from("netease".to_owned()).unwrap()
    }
    fn manager() -> Arc<AdapterManager> {
        let manager = Arc::new(AdapterManager::default());
        manager
            .register(
                Arc::new(nons_adapter_netease::NeteaseAdapter::new(Arc::new(
                    nons_adapter_netease::platform::Netease::with_cookie(None),
                ))),
                Arc::new(|| SessionContext {
                    source: source(),
                    account: None,
                    generation: 0,
                }),
            )
            .unwrap();
        manager
    }
    #[test]
    fn disabled_preference_survives_restart_and_reload_does_not_enable() {
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&directory.path().join("settings.sqlite3")).unwrap());
        let adapters = manager();
        let settings = AdapterSettings::new(store.clone(), adapters.clone()).unwrap();
        let original_scope = adapters.cache_identity(&source()).unwrap();
        settings.set_enabled(source(), false).unwrap();
        assert!(!settings.list().unwrap()[0].enabled);
        assert!(adapters.cache_identity(&source()).is_err());
        assert!(settings.reload(source()).is_err());
        let restored = AdapterSettings::new(store, manager()).unwrap();
        assert!(!restored.list().unwrap()[0].enabled);
        settings.set_enabled(source(), true).unwrap();
        assert_ne!(adapters.cache_identity(&source()).unwrap(), original_scope);
        let enabled_scope = adapters.cache_identity(&source()).unwrap();
        settings.reload(source()).unwrap();
        assert_ne!(adapters.cache_identity(&source()).unwrap(), enabled_scope);
        assert!(settings.list().unwrap()[0].enabled);
    }
    #[test]
    fn unknown_source_cannot_publish_a_preference_or_change_registered_source() {
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&directory.path().join("settings.sqlite3")).unwrap());
        let settings = AdapterSettings::new(store.clone(), manager()).unwrap();
        let unknown = SourceId::try_from("unknown".to_owned()).unwrap();
        assert!(settings.set_enabled(unknown.clone(), false).is_err());
        assert!(store
            .setting(&AdapterSettings::key(&unknown))
            .unwrap()
            .is_none());
        assert!(settings.list().unwrap()[0].enabled);
    }
    #[test]
    fn persistence_failure_keeps_running_source_enabled() {
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&directory.path().join("settings.sqlite3")).unwrap());
        let settings = AdapterSettings::new(store.clone(), manager()).unwrap();
        store
            .write_conn()
            .lock()
            .unwrap()
            .execute_batch("PRAGMA query_only = ON")
            .unwrap();
        assert!(settings.set_enabled(source(), false).is_err());
        assert!(settings.list().unwrap()[0].enabled);
    }

    struct PreferenceAdapter {
        descriptor: nons_music_adapter_sdk::adapter::SourceDescriptor,
        definition: AdapterSettingsDefinition,
        configured: Mutex<Option<Map<String, Value>>>,
    }
    impl MusicAdapter for PreferenceAdapter {
        fn descriptor(&self) -> &nons_music_adapter_sdk::adapter::SourceDescriptor {
            &self.descriptor
        }
        fn settings(&self) -> Option<AdapterSettingsDefinition> {
            Some(self.definition.clone())
        }
        fn configure(&self, values: &Map<String, Value>) -> MusicResult<()> {
            *self.configured.lock().unwrap() = Some(values.clone());
            Ok(())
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
    fn preference_definition() -> AdapterSettingsDefinition {
        serde_json::from_value(json!({
            "version": 1,
            "fields": [{
                "key": "serverLyrics",
                "title": "服务器歌词",
                "description": "优先读取服务器提供的歌词",
                "schema": {"type": "boolean"},
                "default": false,
                "apply": "live",
                "editor": {"kind": "switch", "options": []}
            }]
        }))
        .unwrap()
    }
    fn preference_manager(
        definition: AdapterSettingsDefinition,
    ) -> (Arc<AdapterManager>, Arc<PreferenceAdapter>) {
        let source = source();
        let adapter = Arc::new(PreferenceAdapter {
            descriptor: nons_music_adapter_sdk::adapter::SourceDescriptor {
                source: source.clone(),
                display_name: "preference fixture".into(),
                description: None,
                platforms: Default::default(),
                contract_version: nons_music_adapter_sdk::CONTRACT_VERSION,
                login_methods: vec![],
                share_link_templates: Default::default(),
                capabilities: Default::default(),
            },
            definition,
            configured: Mutex::new(None),
        });
        let manager = Arc::new(AdapterManager::default());
        let session_source = source.clone();
        manager
            .register(
                adapter.clone(),
                Arc::new(move || SessionContext {
                    source: session_source.clone(),
                    account: None,
                    generation: 0,
                }),
            )
            .unwrap();
        (manager, adapter)
    }
    #[test]
    fn preferences_are_revisioned_applied_and_restored_without_secrets() {
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&directory.path().join("settings.sqlite3")).unwrap());
        let definition = preference_definition();
        let (manager, adapter) = preference_manager(definition.clone());
        let settings = AdapterSettings::new(store.clone(), manager).unwrap();
        let initial = settings.preference_snapshot(&source()).unwrap();
        assert_eq!(initial.revision, 0);
        assert_eq!(initial.values["serverLyrics"], json!(false));
        assert_eq!(
            adapter.configured.lock().unwrap().as_ref().unwrap()["serverLyrics"],
            json!(false)
        );
        let mut patch = Map::new();
        patch.insert("serverLyrics".into(), json!(true));
        let changed = settings
            .change_preferences(&source(), 0, Some(patch.clone()), None)
            .unwrap();
        assert_eq!(changed.revision, 1);
        assert_eq!(changed.values["serverLyrics"], json!(true));
        assert_eq!(
            adapter.configured.lock().unwrap().as_ref().unwrap()["serverLyrics"],
            json!(true)
        );
        assert!(settings
            .change_preferences(&source(), 0, Some(patch.clone()), None)
            .is_err());
        let mut unknown = Map::new();
        unknown.insert("password".into(), json!("not-a-setting"));
        assert!(settings
            .change_preferences(&source(), 1, Some(unknown), None)
            .is_err());

        let (restored_manager, restored_adapter) = preference_manager(definition.clone());
        AdapterSettings::new(store.clone(), restored_manager).unwrap();
        assert_eq!(
            restored_adapter
                .configured
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()["serverLyrics"],
            json!(true)
        );
        let late_manager = Arc::new(AdapterManager::default());
        AdapterSettings::new(store, late_manager.clone()).unwrap();
        let late_adapter = Arc::new(PreferenceAdapter {
            descriptor: nons_music_adapter_sdk::adapter::SourceDescriptor {
                source: source(),
                display_name: "late fixture".into(),
                description: None,
                platforms: Default::default(),
                contract_version: nons_music_adapter_sdk::CONTRACT_VERSION,
                login_methods: vec![],
                share_link_templates: Default::default(),
                capabilities: Default::default(),
            },
            definition,
            configured: Mutex::new(None),
        });
        let session_source = source();
        late_manager
            .register(
                late_adapter.clone(),
                Arc::new(move || SessionContext {
                    source: session_source.clone(),
                    account: None,
                    generation: 0,
                }),
            )
            .unwrap();
        assert_eq!(
            late_adapter.configured.lock().unwrap().as_ref().unwrap()["serverLyrics"],
            json!(true)
        );
    }

    struct PreferenceResourceProvider {
        descriptor: nons_music_adapter_sdk::provider::ResourceProviderDescriptor,
        definition: AdapterSettingsDefinition,
        configured: Mutex<Option<Map<String, Value>>>,
    }
    impl nons_music_adapter_sdk::provider::ResourceProvider for PreferenceResourceProvider {
        fn descriptor(&self) -> &nons_music_adapter_sdk::provider::ResourceProviderDescriptor {
            &self.descriptor
        }
        fn settings(&self) -> Option<AdapterSettingsDefinition> {
            Some(self.definition.clone())
        }
        fn configure(&self, values: &Map<String, Value>) -> MusicResult<()> {
            *self.configured.lock().unwrap() = Some(values.clone());
            Ok(())
        }
        fn resolve<'a>(
            &'a self,
            _: &'a nons_music_adapter_sdk::provider::ResourceRequest,
            _: &'a RequestContext,
        ) -> AdapterFuture<'a, PlaybackResource> {
            Box::pin(async { Err(ErrorCode::Unsupported.into()) })
        }
    }
    #[test]
    fn resource_provider_preferences_are_revisioned_applied_and_restored() {
        let directory = tempfile::tempdir().unwrap();
        let store =
            Arc::new(Store::open(&directory.path().join("provider-settings.sqlite3")).unwrap());
        let id = SourceId::try_from("custom-audio".to_owned()).unwrap();
        let definition = preference_definition();
        let provider = Arc::new(PreferenceResourceProvider {
            descriptor: nons_music_adapter_sdk::provider::ResourceProviderDescriptor {
                id: id.clone(),
                display_name: "Custom Audio".into(),
                description: None,
                contract_version: nons_music_adapter_sdk::CONTRACT_VERSION,
                platforms: [source()].into(),
                search_platforms: Default::default(),
            },
            definition: definition.clone(),
            configured: Mutex::new(None),
        });
        let manager = Arc::new(AdapterManager::default());
        manager
            .register_resource_provider(provider.clone())
            .unwrap();
        let settings = AdapterSettings::new(store.clone(), manager.clone()).unwrap();
        let initial = settings.preference_snapshot(&id).unwrap();
        assert_eq!(initial.revision, 0);
        assert_eq!(initial.values["serverLyrics"], json!(false));
        assert_eq!(
            provider.configured.lock().unwrap().as_ref().unwrap()["serverLyrics"],
            json!(false)
        );
        let mut patch = Map::new();
        patch.insert("serverLyrics".into(), json!(true));
        let changed = settings
            .change_preferences(&id, 0, Some(patch.clone()), None)
            .unwrap();
        assert_eq!(changed.revision, 1);
        assert_eq!(
            provider.configured.lock().unwrap().as_ref().unwrap()["serverLyrics"],
            json!(true)
        );
        assert!(settings
            .change_preferences(&id, 0, Some(patch), None)
            .is_err());

        let late_manager = Arc::new(AdapterManager::default());
        AdapterSettings::new(store, late_manager.clone()).unwrap();
        let late_provider = Arc::new(PreferenceResourceProvider {
            descriptor: nons_music_adapter_sdk::provider::ResourceProviderDescriptor {
                id,
                display_name: "Late Custom Audio".into(),
                description: None,
                contract_version: nons_music_adapter_sdk::CONTRACT_VERSION,
                platforms: [source()].into(),
                search_platforms: Default::default(),
            },
            definition,
            configured: Mutex::new(None),
        });
        late_manager
            .register_resource_provider(late_provider.clone())
            .unwrap();
        assert_eq!(
            late_provider.configured.lock().unwrap().as_ref().unwrap()["serverLyrics"],
            json!(true)
        );
    }
}
