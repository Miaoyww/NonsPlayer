use super::*;

impl AdapterManager {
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
    async fn resolve_playback_inner(
        &self,
        entry: Arc<Entry>,
        context: RequestContext,
        request: &ResolveRequest,
        playback_generation: u64,
    ) -> MusicResult<Arc<ResourceTicket>> {
        entry.check(&context)?;
        request.validate(&context)?;
        let resolved = self
            .run(
                &entry,
                &context,
                entry
                    .adapter
                    .resolve_playback_with_loudness(request, &context),
            )
            .await?;
        let resource = resolved.resource;
        let loudness = resolved.loudness.and_then(|l| l.sanitized());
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
        self.register_resource(entry, context, playback_generation, resource, loudness, ttl)
    }
    pub(super) fn register_resource(
        &self,
        entry: Arc<Entry>,
        context: RequestContext,
        playback_generation: u64,
        resource: PlaybackResource,
        loudness: Option<nons_music_adapter_sdk::resource::ResourceLoudness>,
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
            loudness,
            issued_at: Instant::now(),
        });
        resources.insert(ticket.lease.handle.as_str().into(), Arc::downgrade(&ticket));
        ticket.check(playback_generation)?;
        Ok(ticket)
    }
}

pub(super) fn validate_access(access: &ResourceAccess) -> MusicResult<()> {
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

pub(super) fn valid_audio_headers(headers: &[(String, String)]) -> bool {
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
