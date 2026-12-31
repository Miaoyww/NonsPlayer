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

    let swappable = Arc::new(pool::SwappableHost::new());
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

#[tokio::test]
async fn host_diagnostic_report_accepts_structured_and_legacy_shapes_with_redaction() {
    use crate::music::accounts::{AccountManager, CredentialStore};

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

    struct Stub(SourceDescriptor);
    impl MusicAdapter for Stub {
        fn descriptor(&self) -> &SourceDescriptor {
            &self.0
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
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(crate::storage::Store::open(&dir.path().join("diag.sqlite3")).unwrap());
    let manager = Arc::new(AdapterManager::default());
    let accounts = Arc::new(AccountManager::new(store.clone(), Arc::new(EmptySecrets)).unwrap());
    let session_source = source();
    manager
        .register(
            Arc::new(Stub(descriptor())),
            Arc::new(move || SessionContext {
                source: session_source.clone(),
                account: None,
                generation: 1,
            }),
        )
        .unwrap();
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
                generation: 1,
            },
            adapter_generation: 1,
            deadline: None,
            cancellation: Cancellation::default(),
        },
        false,
    );

    ctx.call(
        "diagnostic.report",
        r#"{"stage":"fetch","class":"network","code":"timeout"}"#,
    )
    .await
    .unwrap();
    ctx.call(
        "diagnostic.report",
        r#"{"level":"info","operation":"report.upload","ok":true,"message":"event=Ended outcome=accepted token=SECRET"}"#,
    )
    .await
    .unwrap();
    assert_eq!(
        ctx.call(
            "diagnostic.report",
            r#"{"level":"fatal","operation":"bad","ok":false}"#,
        )
        .await
        .unwrap_err(),
        "invalidData"
    );

    let entries = manager.list_diagnostics(source().as_str()).unwrap();
    assert!(entries
        .iter()
        .any(|entry| entry.kind == "report" && entry.operation == "fetch" && !entry.ok));
    let structured = entries
        .iter()
        .find(|entry| entry.kind == "report" && entry.operation == "report.upload")
        .unwrap();
    assert!(structured.ok);
    assert_eq!(structured.level, "info");
    assert!(structured.message.contains("outcome=accepted"));
    assert!(!structured.message.contains("SECRET"));
}

const JS_FIXTURE_SCRIPT: &str = r#"
const DESCRIPTOR = {
  source: "fixture-radio",
  displayName: "外部测试来源",
  description: "验证通用音源能力的测试平台",
  platforms: ["fixture-radio", "netease"],
  contractVersion: 2,
  capabilities: ["search", "browse"],
};

function track(reference) {
  return {
    reference,
    title: "Fixture",
    artist: "Artist",
    album: "Album",
    aliases: [],
    artists: [],
    albumReference: null,
    durationMs: 1000,
    cover: { original: "", small: "", normal: "", large: "", exlarge: "" },
    associations: [],
  };
}

module.exports = {
  initialize() {},
  shutdown() {},
  call(method, rawArgs) {
    if (method === "music.descriptor") {
      return JSON.stringify({ status: "ok", data: DESCRIPTOR });
    }
    const args = JSON.parse(rawArgs);
    if (!args.session || args.session.source !== "fixture-radio") {
      return JSON.stringify({ status: "error", data: { code: "permissionDenied", retryAfterMs: null } });
    }
    if (method === "music.read-track") {
      const id = args.request.id;
      if (id === "trap") {
        throw new Error("js fixture fault");
      }
      return JSON.stringify({ status: "ok", data: track(args.request) });
    }
    return JSON.stringify({ status: "error", data: { code: "unsupported", retryAfterMs: null } });
  },
};
"#;

#[tokio::test]
async fn quickjs_resource_provider_supports_async_http_state_settings_and_hot_pool() {
    use crate::music::accounts::{AccountManager, CredentialStore};
    use crate::music::provider::{ResourceProvider, ResourceProviderDescriptor};
    use std::io::{Read, Write};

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

    // Minimal local HTTP server to test async nonsHost.httpRequest end-to-end.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut socket, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let _ = socket.read(&mut buf);
            let body = r#"{"url":"https://audio.example.com/ok.flac","quality":"lossless"}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(resp.as_bytes());
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let script_path = dir.path().join("adapter.js");
    let script = format!(
        r#"
let instanceCalls = 0;
const DESCRIPTOR = {{
  id: "js-audio",
  displayName: "JS Audio",
  description: null,
  contractVersion: 3,
  platforms: ["netease"],
  searchPlatforms: [],
}};

module.exports = {{
  async call(method, rawArgs) {{
    if (method === "music.resource-descriptor") {{
      return {{ status: "ok", data: DESCRIPTOR }};
    }}
    const args = JSON.parse(rawArgs);
    if (method === "music.resolve-resource") {{
      if (args.request.track.reference.id === "boom") {{
        throw new Error("simulated js failure");
      }}
      instanceCalls += 1;
      const prev = await nonsHost.stateGet("resolve-count");
      const next = (prev ? Number(prev) : 0) + 1;
      await nonsHost.stateSet("resolve-count", String(next));
      const resp = await nonsHost.httpRequest({{
        url: "http://{addr}/resolve",
        method: "GET",
        timeoutMs: 3000,
      }});
      const payload = JSON.parse(new TextDecoder().decode(resp.body));
      const configuredQuality = (args.configuration && args.configuration.quality) || payload.quality;
      return {{
        status: "ok",
        data: {{
          metadata: {{
            actualQuality: `${{configuredQuality}}-c${{next}}-i${{instanceCalls}}`,
            extent: {{ kind: "full" }},
            expiresAtMs: null,
          }},
          url: payload.url,
          headers: [],
        }},
      }};
    }}
    return {{ status: "error", data: {{ code: "unsupported", retryAfterMs: null }} }};
  }},
}};
"#
    );
    std::fs::write(&script_path, script).unwrap();

    let store =
        Arc::new(crate::storage::Store::open(&dir.path().join("js-provider.sqlite3")).unwrap());
    let accounts = Arc::new(AccountManager::new(store.clone(), Arc::new(EmptySecrets)).unwrap());
    let manager = Arc::new(AdapterManager::default());
    let provider_id = SourceId::try_from("js-audio".to_owned()).unwrap();
    let provider_descriptor = ResourceProviderDescriptor {
        id: provider_id.clone(),
        display_name: "JS Audio".into(),
        description: None,
        contract_version: 3,
        platforms: [SourceId::try_from("netease".to_owned()).unwrap()].into(),
        search_platforms: Default::default(),
    };
    let host_identity = SourceDescriptor {
        source: provider_id.clone(),
        display_name: "JS Audio".into(),
        description: None,
        platforms: Default::default(),
        contract_version: 3,
        login_methods: vec![],
        capabilities: Default::default(),
        share_link_templates: Default::default(),
    };
    let services = Arc::new(
        host::Services::new(
            accounts,
            Arc::downgrade(&manager),
            store.clone(),
            Arc::new(crate::infrastructure::http::Http::new().unwrap()),
            host::Permissions {
                system: true,
                state: true,
                credentials: false,
            },
            host_identity,
        )
        .unwrap(),
    );
    let component = Arc::new(
        ResourceComponent::load(&script_path, provider_descriptor, services, None)
            .await
            .unwrap(),
    );
    component
        .configure(&serde_json::Map::from_iter([(
            "quality".into(),
            serde_json::json!("hires"),
        )]))
        .unwrap();
    manager
        .register_resource_provider(component.clone())
        .unwrap();

    let make_req = |id: &str| crate::music::provider::ResourceRequest {
        track: MusicTrack {
            reference: EntityRef {
                source: SourceId::try_from("netease".to_owned()).unwrap(),
                kind: EntityKind::Track,
                id: OpaqueId::try_from(id.to_owned()).unwrap(),
            },
            title: "Song".into(),
            aliases: vec![],
            artist: "Artist".into(),
            artists: vec![],
            album: "Album".into(),
            album_reference: None,
            duration_ms: 180000,
            cover: Default::default(),
            associations: vec![],
            lyric_identifiers: vec![],
            unavailable_reason: None,
        },
        preferred_quality: "lossless".into(),
        allow_downgrade: true,
    };

    // Call 1: cold QuickJS instance, persists state resolve-count=1, instanceCalls=1.
    let (ticket1, _) = manager
        .resolve_with_providers(&make_req("song-1"), Some("js-audio"), 1)
        .await
        .unwrap();
    assert_eq!(ticket1.quality(), "hires-c1-i1");

    // Call 2: hits hot QuickJS pool -> state=2 AND same JS VM instanceCalls=2!
    let (ticket2, _) = manager
        .resolve_with_providers(&make_req("song-2"), Some("js-audio"), 1)
        .await
        .unwrap();
    assert_eq!(ticket2.quality(), "hires-c2-i2");
    assert_eq!(component.runtime.pool.stats().hits, 1);
    assert_eq!(component.runtime.pool.stats().idle, 1);

    // Call 3: JS exception discards the hot instance cleanly.
    assert!(manager
        .resolve_with_providers(&make_req("boom"), Some("js-audio"), 1)
        .await
        .is_err());
    assert_eq!(component.runtime.pool.stats().idle, 0);
    assert_eq!(component.runtime.pool.stats().discards, 1);

    let persisted =
        crate::music::adapter_state::read(&store, &provider_id, "resolve-count").unwrap();
    assert_eq!(persisted.as_deref(), Some("2"));
    server.join().unwrap();
}

#[tokio::test]
async fn wasm_vs_quickjs_cold_and_warm_benchmark() {
    let dir = tempfile::tempdir().unwrap();
    let js_path = dir.path().join("adapter.js");
    std::fs::write(&js_path, JS_FIXTURE_SCRIPT).unwrap();

    // Load WASM adapter
    let wasm_load_started = Instant::now();
    let (wasm_manager, _, wasm_adapter) = setup().await;
    let wasm_load_us = wasm_load_started.elapsed().as_micros();

    // Load equivalent native QuickJS adapter
    let js_load_started = Instant::now();
    let js_adapter = Arc::new(ExternalAdapter::load(&js_path, descriptor()).await.unwrap());
    let js_load_us = js_load_started.elapsed().as_micros();
    let js_manager = Arc::new(AdapterManager::default());
    js_manager
        .register(
            js_adapter.clone(),
            Arc::new(move || SessionContext {
                source: source(),
                account: Some(OpaqueId::try_from("account:1".to_owned()).unwrap()),
                generation: 1,
            }),
        )
        .unwrap();

    let rounds = 50usize;
    let measure = |samples: &mut Vec<u128>| {
        samples.sort_unstable();
        let p50 = samples[samples.len() / 2];
        let mean = samples.iter().sum::<u128>() / (samples.len() as u128);
        (p50, mean)
    };

    let mut wasm_cold = Vec::with_capacity(rounds);
    for _ in 0..rounds {
        wasm_adapter.pool.clear();
        let started = Instant::now();
        wasm_manager.read_track(&reference("bench")).await.unwrap();
        wasm_cold.push(started.elapsed().as_micros());
    }
    let mut wasm_warm = Vec::with_capacity(rounds);
    for _ in 0..rounds {
        let started = Instant::now();
        wasm_manager.read_track(&reference("bench")).await.unwrap();
        wasm_warm.push(started.elapsed().as_micros());
    }

    let mut js_cold = Vec::with_capacity(rounds);
    for _ in 0..rounds {
        js_adapter.pool.clear();
        let started = Instant::now();
        js_manager.read_track(&reference("bench")).await.unwrap();
        js_cold.push(started.elapsed().as_micros());
    }
    let mut js_warm = Vec::with_capacity(rounds);
    for _ in 0..rounds {
        let started = Instant::now();
        js_manager.read_track(&reference("bench")).await.unwrap();
        js_warm.push(started.elapsed().as_micros());
    }

    let (wasm_cold_p50, wasm_cold_mean) = measure(&mut wasm_cold);
    let (wasm_warm_p50, wasm_warm_mean) = measure(&mut wasm_warm);
    let (js_cold_p50, js_cold_mean) = measure(&mut js_cold);
    let (js_warm_p50, js_warm_mean) = measure(&mut js_warm);

    eprintln!(
        "wasm_vs_quickjs rounds={rounds}\n  WASM   : load_us={wasm_load_us} cold_p50_us={wasm_cold_p50} cold_mean_us={wasm_cold_mean} warm_p50_us={wasm_warm_p50} warm_mean_us={wasm_warm_mean}\n  QuickJS: load_us={js_load_us} cold_p50_us={js_cold_p50} cold_mean_us={js_cold_mean} warm_p50_us={js_warm_p50} warm_mean_us={js_warm_mean}"
    );
    assert!(js_adapter.pool.stats().hits >= rounds as u64);
}

#[tokio::test]
async fn quickjs_timers_support_sleep_timeout_interval_promise_race_and_clean_pool_reuse() {
    use crate::music::accounts::{AccountManager, CredentialStore};
    use crate::music::provider::ResourceProviderDescriptor;
    use std::io::{Read, Write};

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

    // Two endpoints: /fast responds immediately, /slow stalls for 500ms.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut socket, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let n = socket.read(&mut buf).unwrap_or(0);
            let req_text = String::from_utf8_lossy(&buf[..n]);
            if req_text.contains("GET /slow") {
                std::thread::sleep(Duration::from_millis(500));
            }
            let body = if req_text.contains("GET /slow") {
                "slow"
            } else {
                "fast"
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(resp.as_bytes());
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let script_path = dir.path().join("adapter.js");
    let script = format!(
        r#"
let leakedFired = 0;
const DESCRIPTOR = {{
  id: "js-timer",
  displayName: "JS Timer",
  description: null,
  contractVersion: 3,
  platforms: ["netease"],
  searchPlatforms: [],
}};

module.exports = {{
  async call(method, rawArgs) {{
    if (method === "music.resource-descriptor") {{
      return {{ status: "ok", data: DESCRIPTOR }};
    }}
    const args = JSON.parse(rawArgs);
    const id = args.request.track.reference.id;
    if (method !== "music.resolve-resource") {{
      return {{ status: "error", data: {{ code: "unsupported", retryAfterMs: null }} }};
    }}

    if (id === "basic-timers") {{
      let cancelledFired = false;
      const cancelId = setTimeout(() => {{ cancelledFired = true; }}, 15);
      clearTimeout(cancelId);

      const argsResult = await new Promise((resolve) => {{
        setTimeout((a, b) => resolve(`${{a}}-${{b}}`), 25, "ok", 42);
      }});

      await nonsHost.sleep(20);

      let ticks = [];
      await new Promise((resolve) => {{
        const iv = setInterval((tag) => {{
          ticks.push(tag);
          if (ticks.length >= 3) {{
            clearInterval(iv);
            resolve();
          }}
        }}, 12, "t");
      }});

      if (cancelledFired) {{
        throw new Error("cancelled timer should not have fired");
      }}
      return {{
        status: "ok",
        data: {{
          metadata: {{
            actualQuality: `${{argsResult}}-${{ticks.length}}`,
            extent: {{ kind: "full" }},
            expiresAtMs: null,
          }},
          url: "https://audio.example.com/basic.mp3",
          headers: [],
        }},
      }};
    }}

    if (id === "race-fast-uncancelled") {{
      // Intentionally leave a 5s timer uncancelled to verify end-of-call cleanup.
      const winner = await Promise.race([
        nonsHost.httpRequest({{ url: "http://{addr}/fast", method: "GET", timeoutMs: 2000 }}).then((r) => new TextDecoder().decode(r.body)),
        new Promise((resolve) => {{
          setTimeout(() => {{
            leakedFired += 1;
            resolve("timeout");
          }}, 5000);
        }}),
      ]);
      // Also leave a short 40ms timer uncancelled to ensure it cannot fire in the next pooled call.
      setTimeout(() => {{ leakedFired += 100; }}, 40);
      return {{
        status: "ok",
        data: {{
          metadata: {{
            actualQuality: `${{winner}}-leak${{leakedFired}}`,
            extent: {{ kind: "full" }},
            expiresAtMs: null,
          }},
          url: "https://audio.example.com/fast.mp3",
          headers: [],
        }},
      }};
    }}

    if (id === "check-no-leak") {{
      await nonsHost.sleep(70);
      return {{
        status: "ok",
        data: {{
          metadata: {{
            actualQuality: `leak${{leakedFired}}`,
            extent: {{ kind: "full" }},
            expiresAtMs: null,
          }},
          url: "https://audio.example.com/check.mp3",
          headers: [],
        }},
      }};
    }}

    if (id === "race-timeout-wins") {{
      const winner = await Promise.race([
        nonsHost.httpRequest({{ url: "http://{addr}/slow", method: "GET", timeoutMs: 3000 }}).then((r) => new TextDecoder().decode(r.body)),
        new Promise((resolve) => setTimeout(() => resolve("timed-out"), 60)),
      ]);
      return {{
        status: "ok",
        data: {{
          metadata: {{
            actualQuality: winner,
            extent: {{ kind: "full" }},
            expiresAtMs: null,
          }},
          url: "https://audio.example.com/timeout.mp3",
          headers: [],
        }},
      }};
    }}

    return {{ status: "error", data: {{ code: "notFound", retryAfterMs: null }} }};
  }},
}};
"#
    );
    std::fs::write(&script_path, script).unwrap();

    let store =
        Arc::new(crate::storage::Store::open(&dir.path().join("js-timer.sqlite3")).unwrap());
    let accounts = Arc::new(AccountManager::new(store.clone(), Arc::new(EmptySecrets)).unwrap());
    let manager = Arc::new(AdapterManager::default());
    let provider_id = SourceId::try_from("js-timer".to_owned()).unwrap();
    let provider_descriptor = ResourceProviderDescriptor {
        id: provider_id.clone(),
        display_name: "JS Timer".into(),
        description: None,
        contract_version: 3,
        platforms: [SourceId::try_from("netease".to_owned()).unwrap()].into(),
        search_platforms: Default::default(),
    };
    let host_identity = SourceDescriptor {
        source: provider_id,
        display_name: "JS Timer".into(),
        description: None,
        platforms: Default::default(),
        contract_version: 3,
        login_methods: vec![],
        capabilities: Default::default(),
        share_link_templates: Default::default(),
    };
    let services = Arc::new(
        host::Services::new(
            accounts,
            Arc::downgrade(&manager),
            store,
            Arc::new(crate::infrastructure::http::Http::new().unwrap()),
            host::Permissions {
                system: true,
                state: false,
                credentials: false,
            },
            host_identity,
        )
        .unwrap(),
    );
    let component = Arc::new(
        ResourceComponent::load(&script_path, provider_descriptor, services, None)
            .await
            .unwrap(),
    );
    manager
        .register_resource_provider(component.clone())
        .unwrap();

    let make_req = |id: &str| crate::music::provider::ResourceRequest {
        track: MusicTrack {
            reference: EntityRef {
                source: SourceId::try_from("netease".to_owned()).unwrap(),
                kind: EntityKind::Track,
                id: OpaqueId::try_from(id.to_owned()).unwrap(),
            },
            title: "Song".into(),
            aliases: vec![],
            artist: "Artist".into(),
            artists: vec![],
            album: "Album".into(),
            album_reference: None,
            duration_ms: 180000,
            cover: Default::default(),
            associations: vec![],
            lyric_identifiers: vec![],
            unavailable_reason: None,
        },
        preferred_quality: "lossless".into(),
        allow_downgrade: true,
    };

    // 1. setTimeout + clearTimeout + nonsHost.sleep + setInterval + clearInterval
    let started = Instant::now();
    let (t1, _) = manager
        .resolve_with_providers(&make_req("basic-timers"), Some("js-timer"), 1)
        .await
        .unwrap();
    assert_eq!(t1.quality(), "ok-42-3");
    assert!(started.elapsed() >= Duration::from_millis(55));
    assert_eq!(component.runtime.pool.stats().idle, 1);

    // 2. Promise.race where fast HTTP wins over uncancelled 5s & 40ms timers -> must return fast & clean pool.
    let race_started = Instant::now();
    let (t2, _) = manager
        .resolve_with_providers(&make_req("race-fast-uncancelled"), Some("js-timer"), 1)
        .await
        .unwrap();
    assert_eq!(t2.quality(), "fast-leak0");
    assert!(
        race_started.elapsed() < Duration::from_millis(1000),
        "uncancelled 5s timer must not delay call completion"
    );
    assert_eq!(component.runtime.pool.stats().idle, 1);

    // 3. Pooled reuse after waiting 70ms proves the old uncancelled 40ms timer was cancelled and never leaked.
    let (t3, _) = manager
        .resolve_with_providers(&make_req("check-no-leak"), Some("js-timer"), 1)
        .await
        .unwrap();
    assert_eq!(t3.quality(), "leak0");
    assert_eq!(component.runtime.pool.stats().hits, 2);

    // 4. Promise.race where 60ms timeout beats stalled 500ms HTTP endpoint.
    let timeout_started = Instant::now();
    let (t4, _) = manager
        .resolve_with_providers(&make_req("race-timeout-wins"), Some("js-timer"), 1)
        .await
        .unwrap();
    assert_eq!(t4.quality(), "timed-out");
    assert!(
        timeout_started.elapsed() < Duration::from_millis(350),
        "timeout branch must win without waiting for 500ms slow HTTP"
    );

    server.join().unwrap();
}

#[tokio::test]
async fn persistent_js_resource_provider_survives_errors_and_rebuilds_on_configure() {
    let script = r#"
    let initCount = 0;
    let calls = 0;
    module.exports = {
      initialize() {
        initCount += 1;
      },
      async call(method, rawArgs) {
        if (method === 'music.resource-descriptor') {
          return {
            status: 'ok',
            data: {
              id: 'js-persistent',
              displayName: 'JS Persistent',
              description: null,
              contractVersion: 3,
              platforms: ['netease'],
              searchPlatforms: ['netease'],
            },
          };
        }
        const args = JSON.parse(rawArgs);
        if (method === 'music.resolve-resource') {
          calls += 1;
          const myCall = calls;
          const id = args.request.track.reference.id;
          if (id === 'fail-once') {
            return { status: 'error', data: { code: 'sourceUnavailable', retryAfterMs: null } };
          }
          if (id === 'slow') {
            await nonsHost.sleep(150);
          }
          const quality = `calls${myCall}-q${(args.configuration && args.configuration.mode) || 'default'}`;
          return {
            status: 'ok',
            data: {
              metadata: { actualQuality: quality, extent: { kind: 'full' }, expiresAtMs: null },
              url: 'https://example.org/song.mp3',
              headers: [],
            },
          };
        }
        return { status: 'error', data: { code: 'unsupported', retryAfterMs: null } };
      },
    };
    "#;
    let dir = tempfile::tempdir().unwrap();
    let script_path = dir.path().join("adapter.js");
    std::fs::write(&script_path, script).unwrap();

    let manager = Arc::new(AdapterManager::default());
    let store = Arc::new(crate::storage::Store::open(&dir.path().join("state.sqlite3")).unwrap());
    struct EmptySecrets;
    impl crate::music::accounts::CredentialStore for EmptySecrets {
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
    let accounts = Arc::new(
        crate::music::accounts::AccountManager::new(store.clone(), Arc::new(EmptySecrets)).unwrap(),
    );
    let http = Arc::new(crate::infrastructure::http::Http::new().unwrap());
    let provider_descriptor = crate::music::provider::ResourceProviderDescriptor {
        id: SourceId::try_from("js-persistent".to_owned()).unwrap(),
        display_name: "JS Persistent".into(),
        description: None,
        contract_version: 3,
        platforms: [SourceId::try_from("netease".to_owned()).unwrap()]
            .into_iter()
            .collect(),
        search_platforms: [SourceId::try_from("netease".to_owned()).unwrap()]
            .into_iter()
            .collect(),
    };
    let host_identity = SourceDescriptor {
        source: provider_descriptor.id.clone(),
        display_name: provider_descriptor.display_name.clone(),
        description: None,
        platforms: Default::default(),
        contract_version: 3,
        login_methods: vec![],
        capabilities: Default::default(),
        share_link_templates: Default::default(),
    };
    let services = Arc::new(
        host::Services::new(
            accounts,
            Arc::downgrade(&manager),
            store,
            http,
            host::Permissions {
                system: false,
                state: true,
                credentials: false,
            },
            host_identity,
        )
        .unwrap(),
    );
    let component = Arc::new(
        ResourceComponent::load_with_lifecycle(
            &script_path,
            provider_descriptor,
            services,
            None,
            AdapterLifecycle::Persistent,
        )
        .await
        .unwrap(),
    );
    manager
        .register_resource_provider(component.clone())
        .unwrap();

    let make_req = |id: &str| crate::music::provider::ResourceRequest {
        track: MusicTrack {
            reference: EntityRef {
                source: SourceId::try_from("netease".to_owned()).unwrap(),
                kind: EntityKind::Track,
                id: OpaqueId::try_from(id.to_owned()).unwrap(),
            },
            title: "Song".into(),
            aliases: vec![],
            artist: "Artist".into(),
            artists: vec![],
            album: "Album".into(),
            album_reference: None,
            duration_ms: 180_000,
            cover: Default::default(),
            associations: vec![],
            lyric_identifiers: vec![],
            unavailable_reason: None,
        },
        preferred_quality: "320k".into(),
        allow_downgrade: true,
    };

    // Reply::Error must NOT discard the persistent runtime.
    let err = manager
        .resolve_with_providers(&make_req("fail-once"), Some("js-persistent"), 1)
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::SourceUnavailable);

    let (t1, _) = manager
        .resolve_with_providers(&make_req("ok"), Some("js-persistent"), 1)
        .await
        .unwrap();
    assert_eq!(t1.quality(), "calls2-qdefault");

    // Overlapping calls share the same persistent instance without blocking each other.
    let m2 = manager.clone();
    let slow_task = tokio::spawn(async move {
        m2.resolve_with_providers(&make_req("slow"), Some("js-persistent"), 1)
            .await
            .unwrap()
            .0
            .quality()
            .to_owned()
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    let fast_started = Instant::now();
    let (t_fast, _) = manager
        .resolve_with_providers(&make_req("fast"), Some("js-persistent"), 1)
        .await
        .unwrap();
    assert!(
        fast_started.elapsed() < Duration::from_millis(100),
        "fast call blocked behind slow call: {:?}",
        fast_started.elapsed()
    );
    let slow_quality = slow_task.await.unwrap();
    assert!(t_fast.quality().starts_with("calls4-"));
    assert!(slow_quality.starts_with("calls3-"));

    // configure() tears down and recreates the persistent instance (calls resets to 1).
    use crate::music::provider::ResourceProvider as _;
    component
        .configure(&serde_json::Map::from_iter([(
            "mode".into(),
            serde_json::json!("custom"),
        )]))
        .unwrap();
    let (t_after, _) = manager
        .resolve_with_providers(&make_req("after-config"), Some("js-persistent"), 1)
        .await
        .unwrap();
    assert_eq!(t_after.quality(), "calls1-qcustom");
}

#[tokio::test]
async fn host_http_request_does_not_cancel_session_token() {
    use crate::music::accounts::{AccountManager, CredentialStore};
    use crate::wasm_runtime::{host_io, HostHandler, HttpRequestOptions};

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

    struct Stub(SourceDescriptor);
    impl MusicAdapter for Stub {
        fn descriptor(&self) -> &SourceDescriptor {
            &self.0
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

    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(crate::storage::Store::open(&dir.path().join("http.sqlite3")).unwrap());
    let accounts = Arc::new(AccountManager::new(store.clone(), Arc::new(EmptySecrets)).unwrap());
    let manager = Arc::new(AdapterManager::default());
    let session_source = source();
    let session_accounts = accounts.clone();
    manager
        .register(
            Arc::new(Stub(descriptor())),
            Arc::new(move || session_accounts.session(&session_source)),
        )
        .unwrap();
    let (session, adapter_generation) = manager.stamp(&source()).unwrap();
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
            session,
            adapter_generation,
            deadline: None,
            cancellation: Cancellation::default(),
        },
        true,
    );

    let request = host_io::Request {
        url: "not-a-valid-url".into(),
        method: "GET".into(),
        headers: Vec::new(),
        body: Vec::new(),
        follow_redirects: false,
        timeout_ms: 1000,
    };
    assert!(ctx
        .http_request_with_options(request.clone(), HttpRequestOptions::default())
        .await
        .is_err());
    assert!(!ctx.cancel.is_cancelled());

    let extra = tokio_util::sync::CancellationToken::new();
    assert!(ctx
        .http_request_with_options(
            request,
            HttpRequestOptions {
                cancel: Some(extra.clone()),
                ..HttpRequestOptions::default()
            }
        )
        .await
        .is_err());
    assert!(!ctx.cancel.is_cancelled());
    assert!(!extra.is_cancelled());
}
