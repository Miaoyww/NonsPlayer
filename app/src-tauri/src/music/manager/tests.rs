use super::super::resource::{HttpAccess, PlaybackExtent, ResourceMetadata};
use super::playback::validate_access;
use super::*;
use std::sync::atomic::AtomicBool;
struct TestAdapter {
    descriptor: SourceDescriptor,
    blocked: bool,
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
    calls: Arc<AtomicU64>,
    wrong_identity: bool,
    expiry: Option<u64>,
    cover_reference: bool,
    unauthorized: Arc<AtomicBool>,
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
            if self.unauthorized.load(Ordering::Acquire) {
                return Err(ErrorCode::Unauthenticated.into());
            }
            if self.blocked && !request.is_write() {
                self.release.notified().await;
            }
            match request {
                BusinessRequest::Search { .. } => {
                    let mut track = adapter(false)
                        .read_track(&reference_for("opaque:01/track"), context)
                        .await?;
                    if self.wrong_identity {
                        track.reference.source = SourceId::try_from("wrong".to_owned()).unwrap();
                    }
                    Ok(BusinessResponse::Tracks(TrackPage {
                        page: Page {
                            items: vec![track],
                            next_cursor: Some(Cursor::try_from("provider:next/page".to_owned())?),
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
        unauthorized: Default::default(),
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
        let first = tokio::time::timeout(
            Duration::from_secs(1),
            service.collection_first_raw(&entity),
        )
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
    let store =
        Arc::new(crate::storage::Store::open(&directory.path().join("accounts.sqlite3")).unwrap());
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
async fn repeated_login_challenges_are_throttled_per_source() {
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
    let directory = tempfile::tempdir().unwrap();
    let store =
        Arc::new(crate::storage::Store::open(&directory.path().join("accounts.sqlite3")).unwrap());
    let accounts = Arc::new(AccountManager::new(store, Arc::new(Secrets)).unwrap());
    let mut provider = adapter(false);
    provider.descriptor.capabilities.insert(Capability::Account);
    let (manager, _, _) = setup(provider);
    accounts.bind(&manager);
    manager
        .account(
            &source(),
            &AccountRequest::BeginLogin { method: None },
            &accounts,
        )
        .await
        .unwrap();
    let throttled = manager
        .account(
            &source(),
            &AccountRequest::BeginLogin { method: None },
            &accounts,
        )
        .await
        .unwrap_err();
    assert_eq!(throttled.code, ErrorCode::RateLimited);
    assert!(throttled.retry_after_ms.is_some());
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
    {
        let url = "file:///tmp/music";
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
async fn unauthenticated_marks_the_selected_account_expired_until_recovered() {
    let manager = Arc::new(AdapterManager::default());
    let generation = Arc::new(AtomicU64::new(0));
    let current = generation.clone();
    let fixture = business_adapter(false);
    let unauthorized = fixture.unauthorized.clone();
    manager
        .register(
            Arc::new(fixture),
            Arc::new(move || SessionContext {
                source: source(),
                account: Some(OpaqueId::try_from("listener".to_owned()).unwrap()),
                generation: current.load(Ordering::Acquire),
            }),
        )
        .unwrap();
    let expired = || {
        manager
            .statuses()
            .unwrap()
            .into_iter()
            .find(|status| status.descriptor.source == source())
            .unwrap()
            .account_expired
    };
    assert!(!expired());
    unauthorized.store(true, Ordering::Release);
    assert_eq!(
        manager
            .business(&source(), &search("q", None))
            .await
            .unwrap_err()
            .code,
        ErrorCode::Unauthenticated
    );
    assert!(expired());
    unauthorized.store(false, Ordering::Release);
    manager
        .business(&source(), &search("q", None))
        .await
        .unwrap();
    assert!(!expired());
    unauthorized.store(true, Ordering::Release);
    assert!(manager
        .business(&source(), &search("q", None))
        .await
        .is_err());
    assert!(expired());
    generation.fetch_add(1, Ordering::AcqRel);
    assert!(!expired());

    let anonymous = business_adapter(false);
    anonymous.unauthorized.store(true, Ordering::Release);
    let (manager, _, _) = setup(anonymous);
    assert_eq!(
        manager
            .business(&source(), &search("q", None))
            .await
            .unwrap_err()
            .code,
        ErrorCode::Unauthenticated
    );
    assert!(
        !manager
            .statuses()
            .unwrap()
            .into_iter()
            .find(|status| status.descriptor.source == source())
            .unwrap()
            .account_expired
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
        tokio::spawn(async move { query_manager.business(&source(), &search("q", None)).await });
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
    let store =
        Arc::new(crate::storage::Store::open(&directory.path().join("accounts.sqlite3")).unwrap());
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

#[tokio::test]
async fn adapter_diagnostics_records_lifecycle_calls_and_clears_per_source() {
    let manager = AdapterManager::default();
    let src = source();
    manager
        .register(
            Arc::new(adapter(false)),
            Arc::new(move || SessionContext {
                source: source(),
                account: None,
                generation: 1,
            }),
        )
        .unwrap();
    manager.set_enabled(&src, false).unwrap();
    manager.set_enabled(&src, true).unwrap();
    let _ = manager
        .read_track(&EntityRef {
            source: src.clone(),
            kind: EntityKind::Track,
            id: OpaqueId::try_from("track-1".to_owned()).unwrap(),
        })
        .await;
    manager.record_diagnostic("other", "lifecycle", "info", "register", None, true, "");

    let entries = manager.list_diagnostics(src.as_str()).unwrap();
    assert!(entries
        .iter()
        .any(|entry| entry.kind == "lifecycle" && entry.operation == "register" && entry.ok));
    assert!(entries
        .iter()
        .any(|entry| entry.kind == "lifecycle" && entry.operation == "disable"));
    assert!(entries
        .iter()
        .any(|entry| entry.kind == "lifecycle" && entry.operation == "enable"));
    assert!(entries
        .iter()
        .any(|entry| entry.kind == "call" && entry.operation == "readTrack"));

    manager.clear_diagnostics(src.as_str()).unwrap();
    assert!(manager.list_diagnostics(src.as_str()).unwrap().is_empty());
    assert_eq!(manager.list_diagnostics("other").unwrap().len(), 1);
}
