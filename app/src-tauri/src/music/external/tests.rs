use super::*;
use crate::music::{account::SessionContext, manager::AdapterManager};
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

fn source() -> SourceId {
    SourceId::try_from("fixture-radio".to_owned()).unwrap()
}
fn descriptor() -> SourceDescriptor {
    SourceDescriptor {
        source: source(),
        display_name: "外部测试来源".into(),
        description: Some("验证通用音源能力的测试平台".into()),
        platforms: [source(), SourceId::try_from("netease".to_owned()).unwrap()].into(),
        contract_version: 2,
        login_methods: Vec::new(),
        share_link_templates: Default::default(),
        capabilities: [Capability::Search, Capability::Browse]
            .into_iter()
            .collect(),
    }
}
fn path() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/music-fixture/backend/target/wasm32-unknown-unknown/release/music_fixture.wasm")
}
// Tests share the process-wide compilation budget; serialize fixture loading only.
static LOADS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
async fn load(expected: SourceDescriptor) -> MusicResult<ExternalAdapter> {
    let _guard = LOADS.lock().await;
    ExternalAdapter::load(&path(), expected).await
}

#[tokio::test]
async fn external_loading_waits_for_compile_capacity_and_rejects_invalid_components() {
    let _guard = LOADS.lock().await;
    let one = COMPILATIONS.try_acquire().unwrap();
    let two = COMPILATIONS.try_acquire().unwrap();
    let fixture = path();
    let loading = ExternalAdapter::load(&fixture, descriptor());
    tokio::pin!(loading);
    assert!(
        tokio::time::timeout(Duration::from_millis(50), &mut loading)
            .await
            .is_err()
    );
    drop((one, two));
    loading.await.unwrap();
    let file = tempfile::NamedTempFile::new().unwrap();
    assert_eq!(
        ExternalAdapter::load(file.path(), descriptor())
            .await
            .err()
            .unwrap()
            .code,
        ErrorCode::InvalidData
    );
}
#[test]
fn configuration_is_included_in_adapter_arguments_only_when_declared() {
    let context = RequestContext {
        session: SessionContext {
            source: source(),
            account: None,
            generation: 3,
        },
        adapter_generation: 5,
        deadline: None,
        cancellation: Default::default(),
    };
    let empty = serde_json::Map::new();
    let plain: serde_json::Value = serde_json::from_str(
        &ExternalAdapter::encode_arguments(&empty, &"request", &context).unwrap(),
    )
    .unwrap();
    assert!(plain.get("configuration").is_none());
    let configuration =
        serde_json::Map::from_iter([("serverLyrics".into(), serde_json::json!(true))]);
    let configured: serde_json::Value = serde_json::from_str(
        &ExternalAdapter::encode_arguments(&configuration, &"request", &context).unwrap(),
    )
    .unwrap();
    assert_eq!(configured["configuration"]["serverLyrics"], true);
}
fn reference(id: &str) -> EntityRef {
    EntityRef {
        source: source(),
        kind: EntityKind::Track,
        id: OpaqueId::try_from(id.to_owned()).unwrap(),
    }
}
async fn setup() -> (Arc<AdapterManager>, Arc<AtomicU64>, Arc<ExternalAdapter>) {
    let adapter = Arc::new(
        load(descriptor())
            .await
            .expect("Build music fixture before running tests"),
    );
    let manager = Arc::new(AdapterManager::default());
    let session = Arc::new(AtomicU64::new(1));
    let generation = session.clone();
    manager
        .register(
            adapter.clone(),
            Arc::new(move || SessionContext {
                source: source(),
                account: Some(
                    OpaqueId::try_from(format!("account:{}", generation.load(Ordering::Acquire)))
                        .unwrap(),
                ),
                generation: generation.load(Ordering::Acquire),
            }),
        )
        .unwrap();
    (manager, session, adapter)
}
fn search(cursor: Option<Cursor>) -> BusinessRequest {
    BusinessRequest::Search {
        keyword: "fixture".into(),
        kind: EntityKind::Track,
        page: PageRequest { cursor, limit: 1 },
    }
}
fn resolve(id: &str) -> ResolveRequest {
    ResolveRequest {
        track: reference(id),
        preferred_quality: "fixture".into(),
        allow_downgrade: false,
    }
}

#[tokio::test]
async fn real_component_declared_platform_audio_uses_unified_dispatch_without_changing_identity() {
    let (manager, session, _) = setup().await;
    let mut track = manager
        .read_track(&reference("foreign-song"))
        .await
        .unwrap();
    track.reference.source = SourceId::try_from("netease".to_owned()).unwrap();
    let request = crate::music::provider::ResourceRequest {
        track,
        preferred_quality: "fixture-cross".into(),
        allow_downgrade: false,
    };
    let (ticket, attribution) = manager
        .resolve_with_providers(&request, None, 7)
        .await
        .unwrap();
    assert_eq!(attribution.provider, "fixture-radio");
    assert_eq!(attribution.track, request.track.reference);
    assert_eq!(attribution.platform.as_str(), "netease");
    assert_eq!(ticket.quality(), "fixture-cross");
    assert!(ticket.check(7).is_ok());
    session.fetch_add(1, Ordering::AcqRel);
    assert_eq!(ticket.check(7).unwrap_err().code, ErrorCode::StaleContext);
    let mut unsupported = request;
    unsupported.track.reference.source = SourceId::try_from("unknown-platform".to_owned()).unwrap();
    assert!(manager
        .resolve_with_providers(&unsupported, None, 7)
        .await
        .is_err());
}

#[tokio::test]
async fn real_component_routes_uniform_queue_track_through_playback_service() {
    let (manager, session, _) = setup().await;
    let reference = reference("音乐:α/001");
    let music = manager.read_track(&reference).await.unwrap();
    let track = crate::model::Track::from_music(music).unwrap();
    let key = track.key.clone();
    let service = crate::music::service::MusicService::new(manager.clone());
    let (resolved, ticket, _) = service.resolve(track, "fixture", false, 11).await.unwrap();
    assert_eq!(resolved.track.key, key);
    assert_eq!(resolved.track.source_id(), "fixture-radio");
    let ticket = ticket.unwrap();
    ticket.check(11).unwrap();
    session.fetch_add(1, Ordering::AcqRel);
    assert_eq!(ticket.check(11).unwrap_err().code, ErrorCode::StaleContext);
    // Revocation does not delete the stable queue identity.
    assert_eq!(resolved.track.key, key);
}

#[tokio::test]
async fn real_component_opaque_ids_two_pages_missing_capability_and_account_switch() {
    let (manager, session, _) = setup().await;
    let track = manager.read_track(&reference("音乐:α/001")).await.unwrap();
    assert_eq!(track.reference.id.as_str(), "音乐:α/001");
    let BusinessResponse::Tracks(first) = manager.business(&source(), &search(None)).await.unwrap()
    else {
        panic!()
    };
    let cursor = first.page.next_cursor.unwrap();
    let BusinessResponse::Tracks(last) = manager
        .business(&source(), &search(Some(cursor.clone())))
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(last.page.items[0].reference.id.as_str(), "广播:β/last");
    assert!(last.page.next_cursor.is_none());
    assert_eq!(
        manager
            .business(&source(), &BusinessRequest::Favorites)
            .await
            .unwrap_err()
            .code,
        ErrorCode::Unsupported
    );
    session.fetch_add(1, Ordering::AcqRel);
    assert_eq!(
        manager
            .business(&source(), &search(Some(cursor)))
            .await
            .unwrap_err()
            .code,
        ErrorCode::StaleContext
    );
    assert_eq!(
        manager
            .read_track(&reference("wrong-source"))
            .await
            .unwrap_err()
            .code,
        ErrorCode::InvalidData
    );
    assert_eq!(
        manager
            .read_track(&reference("host-denied"))
            .await
            .unwrap_err()
            .code,
        ErrorCode::PermissionDenied
    );
}

#[tokio::test]
async fn real_component_resources_expiry_preview_headers_and_disable_recovery() {
    let (manager, session, _) = setup().await;
    for (id, code) in [
        ("expired", ErrorCode::DeadlineExceeded),
        ("preview", ErrorCode::PermissionDenied),
    ] {
        assert_eq!(
            manager
                .resolve_playback(&resolve(id), 7)
                .await
                .unwrap_err()
                .code,
            code
        );
    }
    let with_headers = manager
        .resolve_playback(&resolve("headers"), 7)
        .await
        .unwrap();
    assert_eq!(with_headers.headers().len(), 1);
    with_headers.check(7).unwrap();
    assert!(!format!("{with_headers:?}").contains("private"));
    let resource = manager
        .resolve_playback(&resolve("音乐:α/001"), 7)
        .await
        .unwrap();
    assert!(!format!("{resource:?}").contains("private"));
    session.fetch_add(1, Ordering::AcqRel);
    assert_eq!(resource.check(7).unwrap_err().code, ErrorCode::StaleContext);
    let resource = manager
        .resolve_playback(&resolve("音乐:α/001"), 7)
        .await
        .unwrap();
    manager.set_enabled(&source(), false).unwrap();
    assert_eq!(
        resource.check(7).unwrap_err().code,
        ErrorCode::SourceUnavailable
    );
    assert_eq!(
        manager
            .read_track(&reference("音乐:α/001"))
            .await
            .unwrap_err()
            .code,
        ErrorCode::SourceUnavailable
    );
    manager.set_enabled(&source(), true).unwrap();
    manager.read_track(&reference("音乐:α/001")).await.unwrap();
    assert_eq!(resource.check(7).unwrap_err().code, ErrorCode::StaleContext);
    let resource = manager
        .resolve_playback(&resolve("音乐:α/001"), 7)
        .await
        .unwrap();
    manager.reload(&source()).unwrap();
    assert_eq!(resource.check(7).unwrap_err().code, ErrorCode::StaleContext);
}

#[tokio::test]
async fn real_component_faults_do_not_poison_next_request() {
    let (manager, _, _) = setup().await;
    for id in ["trap", "invalid-json"] {
        assert_eq!(
            manager.read_track(&reference(id)).await.unwrap_err().code,
            ErrorCode::Internal,
            "{id}"
        );
        manager.read_track(&reference("healthy")).await.unwrap();
    }
}

#[tokio::test]
async fn external_dropped_requests_release_stores() {
    let (manager, _, adapter) = setup().await;
    let context = RequestContext {
        session: manager.stamp(&source()).unwrap().0,
        adapter_generation: 1,
        deadline: Some(Instant::now() + Duration::from_secs(3)),
        cancellation: Cancellation::default(),
    };
    let reference = reference("loop");
    let mut future = adapter.read_track(&reference, &context);
    // Poll once, then cancel during guest execution or initialization; Store and permit drop.
    std::future::poll_fn(|cx| {
        let _ = future.as_mut().poll(cx);
        std::task::Poll::Ready(())
    })
    .await;
    drop(future);
    manager
        .read_track(&self::reference("healthy"))
        .await
        .unwrap();
}

#[tokio::test]
async fn external_descriptor_version_and_identity_are_verified_before_registration() {
    let mut wrong = descriptor();
    wrong.source = SourceId::try_from("other".to_owned()).unwrap();
    assert_eq!(
        load(wrong).await.err().unwrap().code,
        ErrorCode::InvalidData
    );
    let mut wrong = descriptor();
    wrong.contract_version = 4;
    assert_eq!(
        load(wrong).await.err().unwrap().code,
        ErrorCode::Unsupported
    );
    let mut wrong = descriptor();
    wrong.capabilities.insert(Capability::Account);
    assert_eq!(
        load(wrong).await.err().unwrap().code,
        ErrorCode::Unsupported
    );
}

#[tokio::test]
async fn external_form_connection_survives_past_tick_interval_without_runtime_event() {
    use crate::music::accounts::{AccountManager, CredentialStore};
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct MemorySecrets(std::sync::Mutex<BTreeMap<String, Vec<u8>>>);
    impl CredentialStore for MemorySecrets {
        fn read(&self, key: &str) -> MusicResult<Option<Vec<u8>>> {
            Ok(self.0.lock().unwrap().get(key).cloned())
        }
        fn write(&self, key: &str, data: &[u8]) -> MusicResult<()> {
            self.0.lock().unwrap().insert(key.into(), data.into());
            Ok(())
        }
        fn delete(&self, key: &str) -> MusicResult<()> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
    }

    let _guard = LOADS.lock().await;
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(
        crate::storage::Store::open(&directory.path().join("connection.sqlite3")).unwrap(),
    );
    let accounts =
        Arc::new(AccountManager::new(store.clone(), Arc::new(MemorySecrets::default())).unwrap());
    let manager = Arc::new(AdapterManager::default());
    accounts.bind(&manager);
    let services = Arc::new(
        host::Services::new(
            accounts.clone(),
            Arc::downgrade(&manager),
            store,
            Arc::new(crate::infrastructure::http::Http::new().unwrap()),
            host::Permissions {
                system: false,
                state: false,
                credentials: true,
            },
            descriptor(),
        )
        .unwrap(),
    );
    let adapter = Arc::new(
        ExternalAdapter::load_with_host(&path(), services)
            .await
            .expect("Build music fixture before running tests"),
    );
    let current = accounts.clone();
    let current_source = source();
    manager
        .register(
            adapter.clone(),
            Arc::new(move || current.session(&current_source)),
        )
        .unwrap();

    let (session, adapter_generation) = manager.stamp(&source()).unwrap();
    let context = RequestContext {
        session,
        adapter_generation,
        deadline: None,
        cancellation: Cancellation::default(),
    };
    let outcome = adapter
        .connection(
            &ConnectionRequest::Begin {
                method: Some("password".into()),
            },
            &context,
        )
        .await
        .unwrap();
    let ConnectionPresentation::Form { key, .. } = outcome.presentation else {
        panic!("expected form presentation");
    };

    tokio::time::sleep(Duration::from_millis(1250)).await;

    let reply = adapter
        .connection(
            &ConnectionRequest::Submit {
                key: key.clone(),
                values: BTreeMap::from([("url".into(), "http://emby.local:8096".into())]),
            },
            &context,
        )
        .await
        .unwrap();
    assert!(matches!(
        reply.presentation,
        ConnectionPresentation::Progress { code: 801, .. }
    ));

    adapter.cancel_login(&key);
    assert!(adapter.sessions.is_empty());
}

#[tokio::test]
async fn external_form_connection_replaces_duplicate_key_and_keeps_new_session_alive() {
    use crate::music::accounts::{AccountManager, CredentialStore};
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct MemorySecrets(std::sync::Mutex<BTreeMap<String, Vec<u8>>>);
    impl CredentialStore for MemorySecrets {
        fn read(&self, key: &str) -> MusicResult<Option<Vec<u8>>> {
            Ok(self.0.lock().unwrap().get(key).cloned())
        }
        fn write(&self, key: &str, data: &[u8]) -> MusicResult<()> {
            self.0.lock().unwrap().insert(key.into(), data.into());
            Ok(())
        }
        fn delete(&self, key: &str) -> MusicResult<()> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
    }

    let _guard = LOADS.lock().await;
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(
        crate::storage::Store::open(&directory.path().join("connection-dup.sqlite3")).unwrap(),
    );
    let accounts =
        Arc::new(AccountManager::new(store.clone(), Arc::new(MemorySecrets::default())).unwrap());
    let manager = Arc::new(AdapterManager::default());
    accounts.bind(&manager);
    let services = Arc::new(
        host::Services::new(
            accounts.clone(),
            Arc::downgrade(&manager),
            store,
            Arc::new(crate::infrastructure::http::Http::new().unwrap()),
            host::Permissions {
                system: false,
                state: false,
                credentials: true,
            },
            descriptor(),
        )
        .unwrap(),
    );
    let adapter = Arc::new(
        ExternalAdapter::load_with_host(&path(), services)
            .await
            .expect("Build music fixture before running tests"),
    );
    let current = accounts.clone();
    let current_source = source();
    manager
        .register(
            adapter.clone(),
            Arc::new(move || current.session(&current_source)),
        )
        .unwrap();

    let (session, adapter_generation) = manager.stamp(&source()).unwrap();
    let context = RequestContext {
        session,
        adapter_generation,
        deadline: None,
        cancellation: Cancellation::default(),
    };
    let first = adapter
        .connection(
            &ConnectionRequest::Begin {
                method: Some("password".into()),
            },
            &context,
        )
        .await
        .unwrap();
    let ConnectionPresentation::Form { key: first_key, .. } = first.presentation else {
        panic!("expected form presentation");
    };
    let first_slot = adapter.sessions.get(&first_key).unwrap();

    // Fixture returns the same key ("server"); the second begin must replace the first instead of failing with rateLimited.
    let second = adapter
        .connection(
            &ConnectionRequest::Begin {
                method: Some("password".into()),
            },
            &context,
        )
        .await
        .unwrap();
    let ConnectionPresentation::Form {
        key: second_key, ..
    } = second.presentation
    else {
        panic!("expected form presentation");
    };
    assert_eq!(first_key, second_key);
    assert!(first_slot.closed.load(std::sync::atomic::Ordering::Acquire));

    let second_slot = adapter.sessions.get(&second_key).unwrap();
    assert!(!Arc::ptr_eq(&first_slot, &second_slot));

    // A late cleanup referencing the replaced slot must not remove the new slot.
    adapter.sessions.cancel_if_same(&second_key, &first_slot);
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(Arc::ptr_eq(
        &adapter.sessions.get(&second_key).unwrap(),
        &second_slot
    ));

    let reply = adapter
        .connection(
            &ConnectionRequest::Submit {
                key: second_key.clone(),
                values: BTreeMap::from([("url".into(), "http://emby.local:8096".into())]),
            },
            &context,
        )
        .await
        .unwrap();
    assert!(matches!(
        reply.presentation,
        ConnectionPresentation::Progress { code: 801, .. }
    ));

    adapter.cancel_login(&second_key);
    assert!(adapter.sessions.is_empty());
}

#[tokio::test]
async fn hot_pool_reuses_instances_within_scope_and_isolates_sessions_faults_and_revocations() {
    let (manager, session, adapter) = setup().await;
    assert_eq!(adapter.pool.stats().idle, 0);

    // First call instantiates cold Store and checks it into the pool.
    manager.read_track(&reference("healthy")).await.unwrap();
    let stats = adapter.pool.stats();
    assert_eq!(
        (stats.misses, stats.hits, stats.discards, stats.idle),
        (1, 0, 0, 1)
    );

    // Second call with identical (session, adapter_generation) reuses the warm Store.
    manager.read_track(&reference("healthy")).await.unwrap();
    let stats = adapter.pool.stats();
    assert_eq!(
        (stats.misses, stats.hits, stats.discards, stats.idle),
        (1, 1, 0, 1)
    );

    // Guest trap checks out the warm Store and discards it instead of returning it.
    assert_eq!(
        manager
            .read_track(&reference("trap"))
            .await
            .unwrap_err()
            .code,
        ErrorCode::Internal
    );
    let stats = adapter.pool.stats();
    assert_eq!(
        (stats.misses, stats.hits, stats.discards, stats.idle),
        (1, 2, 1, 0)
    );

    // Next healthy call creates a clean Store.
    manager.read_track(&reference("healthy")).await.unwrap();
    let stats = adapter.pool.stats();
    assert_eq!(
        (stats.misses, stats.hits, stats.discards, stats.idle),
        (2, 2, 1, 1)
    );

    // Guest Reply::Error also discards the Store.
    assert_eq!(
        manager
            .read_track(&reference("host-denied"))
            .await
            .unwrap_err()
            .code,
        ErrorCode::PermissionDenied
    );
    let stats = adapter.pool.stats();
    assert_eq!(
        (stats.misses, stats.hits, stats.discards, stats.idle),
        (2, 3, 2, 0)
    );

    manager.read_track(&reference("healthy")).await.unwrap();
    assert_eq!(adapter.pool.stats().idle, 1);

    // Session switch evicts old-session Store rather than reusing it.
    session.fetch_add(1, Ordering::AcqRel);
    manager.read_track(&reference("healthy")).await.unwrap();
    let stats = adapter.pool.stats();
    assert_eq!((stats.misses, stats.hits, stats.idle), (4, 3, 1));

    // Configuration change clears warm instances.
    adapter
        .configure(&serde_json::Map::from_iter([(
            "mode".into(),
            serde_json::json!("fast"),
        )]))
        .unwrap();
    assert_eq!(adapter.pool.stats().idle, 0);

    manager.read_track(&reference("healthy")).await.unwrap();
    assert_eq!(adapter.pool.stats().idle, 1);

    // Reload revokes the adapter and clears the pool.
    manager.reload(&source()).unwrap();
    assert_eq!(adapter.pool.stats().idle, 0);

    manager.read_track(&reference("healthy")).await.unwrap();
    let stats = adapter.pool.stats();
    assert_eq!((stats.misses, stats.hits, stats.idle), (6, 3, 1));
}

#[tokio::test]
async fn hot_pool_drops_cancelled_requests_and_evicts_idle_instances_after_ttl() {
    let (manager, _, adapter) = setup().await;
    manager.read_track(&reference("healthy")).await.unwrap();
    assert_eq!(adapter.pool.stats().idle, 1);

    let (session, adapter_generation) = manager.stamp(&source()).unwrap();
    let context = RequestContext {
        session,
        adapter_generation,
        deadline: Some(Instant::now() + Duration::from_secs(3)),
        cancellation: Cancellation::default(),
    };
    let loop_ref = reference("loop");
    let mut future = adapter.read_track(&loop_ref, &context);
    std::future::poll_fn(|cx| {
        let _ = future.as_mut().poll(cx);
        std::task::Poll::Ready(())
    })
    .await;
    drop(future);
    // Checked-out Store dropped on cancellation and was not returned to the pool.
    assert_eq!(adapter.pool.stats().idle, 0);

    // Configure short TTL and verify automatic background eviction.
    adapter.pool.set_idle_ttl(Duration::from_millis(50));
    manager.read_track(&reference("healthy")).await.unwrap();
    assert_eq!(adapter.pool.stats().idle, 1);

    tokio::time::sleep(Duration::from_millis(140)).await;
    assert_eq!(adapter.pool.stats().idle, 0);
}

#[tokio::test]
async fn hot_pool_bounds_idle_capacity_under_concurrency_and_benchmarks_cold_vs_warm() {
    let (manager, _, adapter) = setup().await;
    let mut join_set = tokio::task::JoinSet::new();
    for index in 0..6 {
        let manager = manager.clone();
        join_set.spawn(async move {
            manager
                .read_track(&reference(&format!("concurrent-{index}")))
                .await
                .unwrap()
        });
    }
    while let Some(result) = join_set.join_next().await {
        result.unwrap();
    }
    assert!(adapter.pool.stats().idle <= pool::POOL_MAX_IDLE);

    // Measure cold (cleared pool) vs warm (reused Store) invoke latency on the real fixture.
    let rounds = 20u32;
    let mut cold_us = Vec::with_capacity(rounds as usize);
    for _ in 0..rounds {
        adapter.pool.clear();
        let started = Instant::now();
        manager.read_track(&reference("bench-cold")).await.unwrap();
        cold_us.push(started.elapsed().as_micros());
    }
    let mut warm_us = Vec::with_capacity(rounds as usize);
    for _ in 0..rounds {
        let started = Instant::now();
        manager.read_track(&reference("bench-warm")).await.unwrap();
        warm_us.push(started.elapsed().as_micros());
    }
    cold_us.sort_unstable();
    warm_us.sort_unstable();
    let cold_p50 = cold_us[cold_us.len() / 2];
    let warm_p50 = warm_us[warm_us.len() / 2];
    let cold_mean = cold_us.iter().sum::<u128>() / u128::from(rounds);
    let warm_mean = warm_us.iter().sum::<u128>() / u128::from(rounds);
    eprintln!(
        "pool_benchmark rounds={rounds} cold_p50_us={cold_p50} cold_mean_us={cold_mean} warm_p50_us={warm_p50} warm_mean_us={warm_mean} stats={:?}",
        adapter.pool.stats()
    );
    assert!(adapter.pool.stats().hits >= u64::from(rounds));
}

#[tokio::test]
async fn swappable_host_rejects_unbound_calls_and_deactivates_context_on_drop() {
    use crate::music::accounts::{AccountManager, CredentialStore};

    #[derive(Default)]
    struct EmptySecrets;
    impl CredentialStore for EmptySecrets {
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

    let swappable = Arc::new(pool::SwappableHost::new(false));
    assert_eq!(
        swappable.call("diagnostic.report", "{}").await.unwrap_err(),
        "staleContext"
    );

    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(crate::storage::Store::open(&dir.path().join("swap.sqlite3")).unwrap());
    let accounts = Arc::new(AccountManager::new(store.clone(), Arc::new(EmptySecrets)).unwrap());
    let manager = Arc::new(AdapterManager::default());
    let services = Arc::new(
        host::Services::new(
            accounts,
            Arc::downgrade(&manager),
            store,
            Arc::new(crate::infrastructure::http::Http::new().unwrap()),
            host::Permissions {
                system: false,
                state: false,
                credentials: false,
            },
            descriptor(),
        )
        .unwrap(),
    );
    let ctx = host::Context::new(
        services,
        RequestContext {
            session: SessionContext {
                source: source(),
                account: None,
                generation: 0,
            },
            adapter_generation: 1,
            deadline: None,
            cancellation: Cancellation::default(),
        },
        false,
    );
    {
        let _binding = swappable.bind(ctx.clone(), Some(ctx.clone()));
        assert!(ctx.active.load(Ordering::Acquire));
        assert!(!ctx.cancel.is_cancelled());
    }
    assert!(!ctx.active.load(Ordering::Acquire));
    assert!(ctx.cancel.is_cancelled());
    assert_eq!(
        swappable.call("diagnostic.report", "{}").await.unwrap_err(),
        "staleContext"
    );
}
