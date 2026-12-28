//! Non-blocking playback lifecycle reporting routed independently from catalog reads.
use super::*;
use crate::music::playback_report::PlaybackReportRequest;

const REPORT_TIMEOUT: Duration = Duration::from_secs(10);

impl AdapterManager {
    pub async fn report_playback(&self, request: &PlaybackReportRequest) -> MusicResult<()> {
        let source = &request.track.source;
        request.validate(source)?;
        let entry = self.entry(source)?;
        if !entry
            .adapter
            .descriptor()
            .capabilities
            .contains(&Capability::PlaybackReport)
        {
            return Err(ErrorCode::Unsupported.into());
        }
        let mut context = Self::context(&entry);
        entry.check(&context)?;
        if context.session.account.is_none() {
            return Err(ErrorCode::Unauthenticated.into());
        }
        context.deadline = Some(Instant::now() + REPORT_TIMEOUT);
        let _permit = entry
            .reports
            .try_acquire()
            .map_err(|_| ErrorCode::RateLimited)?;
        crate::infrastructure::diagnostics::observe(source.as_str(), "reportPlayback", async {
            let result = tokio::time::timeout(
                REPORT_TIMEOUT,
                self.run(
                    &entry,
                    &context,
                    entry.adapter.report_playback(request, &context),
                ),
            )
            .await
            .map_err(|_| crate::music::MusicError::from(ErrorCode::DeadlineExceeded))
            .and_then(|inner| inner);
            entry.observe_auth(&context, &result);
            result
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::music::{
        identity::{EntityKind, OpaqueId},
        playback_report::{
            PlaybackDelivery, PlaybackEventKind, PlaybackPlayMode, PlaybackReportRequest,
        },
    };
    use std::collections::BTreeSet;

    struct StubAdapter {
        descriptor: SourceDescriptor,
        calls: AtomicU64,
    }

    impl MusicAdapter for StubAdapter {
        fn descriptor(&self) -> &SourceDescriptor {
            &self.descriptor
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
        fn report_playback<'a>(
            &'a self,
            _: &'a PlaybackReportRequest,
            _: &'a RequestContext,
        ) -> AdapterFuture<'a, ()> {
            Box::pin(async move {
                self.calls.fetch_add(1, Ordering::AcqRel);
                Ok(())
            })
        }
    }

    fn request(source: &SourceId) -> PlaybackReportRequest {
        PlaybackReportRequest {
            event: PlaybackEventKind::Started,
            play_session_id: "session-1".into(),
            track: EntityRef {
                source: source.clone(),
                kind: EntityKind::Track,
                id: OpaqueId::try_from("42".to_owned()).unwrap(),
            },
            duration_ms: 180_000,
            played_ms: 0,
            wall_ms: 0,
            end_reason: None,
            actual_quality: Some("exhigh".into()),
            play_mode: PlaybackPlayMode::Sequence,
            delivery: PlaybackDelivery::Stream,
            window_focused: Some(true),
            is_preview: false,
            origin: None,
            occurred_at_ms: 1_760_000_000_000,
            error_code: None,
        }
    }

    #[tokio::test]
    async fn enforces_capability_and_account_before_reporting() {
        let source = SourceId::try_from("netease".to_owned()).unwrap();
        let manager = AdapterManager::default();
        let adapter = Arc::new(StubAdapter {
            descriptor: SourceDescriptor {
                source: source.clone(),
                display_name: "Test".into(),
                description: None,
                platforms: BTreeSet::new(),
                contract_version: nons_music_adapter_sdk::CONTRACT_VERSION,
                login_methods: vec![],
                capabilities: BTreeSet::new(),
                share_link_templates: BTreeMap::new(),
            },
            calls: AtomicU64::new(0),
        });
        let session_source = source.clone();
        manager
            .register(
                adapter.clone(),
                Arc::new(move || SessionContext {
                    source: session_source.clone(),
                    account: None,
                    generation: 1,
                }),
            )
            .unwrap();
        assert_eq!(
            manager
                .report_playback(&request(&source))
                .await
                .unwrap_err()
                .code,
            ErrorCode::Unsupported
        );

        let cap_adapter = Arc::new(StubAdapter {
            descriptor: SourceDescriptor {
                capabilities: BTreeSet::from([Capability::PlaybackReport]),
                ..adapter.descriptor.clone()
            },
            calls: AtomicU64::new(0),
        });
        let session_source = source.clone();
        manager
            .replace(
                cap_adapter.clone(),
                Arc::new(move || SessionContext {
                    source: session_source.clone(),
                    account: None,
                    generation: 1,
                }),
            )
            .unwrap();
        assert_eq!(
            manager
                .report_playback(&request(&source))
                .await
                .unwrap_err()
                .code,
            ErrorCode::Unauthenticated
        );

        let session_source = source.clone();
        manager
            .replace(
                cap_adapter.clone(),
                Arc::new(move || SessionContext {
                    source: session_source.clone(),
                    account: Some(OpaqueId::try_from("u1".to_owned()).unwrap()),
                    generation: 2,
                }),
            )
            .unwrap();
        manager.report_playback(&request(&source)).await.unwrap();
        assert_eq!(cap_adapter.calls.load(Ordering::Acquire), 1);
    }
}
