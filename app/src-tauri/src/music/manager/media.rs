use super::playback::validate_access;
use super::*;

impl AdapterManager {
    pub fn mv_sources(&self) -> MusicResult<Vec<SourceDescriptor>> {
        Ok(self
            .entries
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.mv_sources_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?
            .values()
            .filter(|entry| {
                entry.lifecycle.snapshot().enabled
                    && entry
                        .adapter
                        .descriptor()
                        .capabilities
                        .contains(&Capability::Mv)
            })
            .map(|entry| entry.adapter.descriptor().clone())
            .collect())
    }
    pub async fn search_mvs(
        &self,
        source: &SourceId,
        request: &MvSearchRequest,
    ) -> MusicResult<Page<MvCandidate>> {
        self.observe(source.as_str(), "searchMvs", async {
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
    pub(crate) fn lyric_adapters(&self, platform: Option<&str>) -> Vec<LyricAdapterCandidate> {
        let Ok(entries) = self.entries.lock().inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("music.lyric_adapters_lock", error);
        }) else {
            return Vec::new();
        };
        entries
            .values()
            .filter_map(|entry| {
                let state = entry.lifecycle.snapshot();
                if !state.enabled {
                    return None;
                }
                let descriptor = entry.adapter.descriptor();
                if !nons_music_adapter_sdk::lyric::supports_lyric_platform(
                    &descriptor.source,
                    &descriptor.capabilities,
                    &entry.adapter.lyric_platforms(),
                    platform,
                ) {
                    return None;
                }
                Some(LyricAdapterCandidate {
                    source: descriptor.source.clone(),
                    generation: state.generation,
                })
            })
            .collect()
    }
    pub(crate) fn lyric_adapter_generation(&self, source: &str) -> Option<u64> {
        let source = SourceId::try_from(source.to_owned()).ok()?;
        let entry = self.entry(&source).ok()?;
        let state = entry.lifecycle.snapshot();
        if !state.enabled
            || !entry
                .adapter
                .descriptor()
                .capabilities
                .contains(&Capability::Lyrics)
        {
            return None;
        }
        Some(state.generation)
    }
    pub(crate) async fn get_lyrics(
        &self,
        source: &str,
        request: &nons_music_adapter_sdk::lyric::LyricRequest,
    ) -> MusicResult<Option<crate::model::Lyrics>> {
        let source = SourceId::try_from(source.to_owned())?;
        request.validate()?;
        let entry = self.entry(&source)?;
        let context = Self::context(&entry);
        let platform = request.track.as_ref().map(|t| t.reference.source.as_str());
        self.observe(source.as_str(), "getLyrics", async {
            self.run(&entry, &context, async {
                entry.check(&context)?;
                let descriptor = entry.adapter.descriptor();
                if !nons_music_adapter_sdk::lyric::supports_lyric_platform(
                    &descriptor.source,
                    &descriptor.capabilities,
                    &entry.adapter.lyric_platforms(),
                    platform,
                ) {
                    return Err(ErrorCode::Unsupported.into());
                }
                let _permit = entry
                    .admit(&entry.reads, &context, "music.get_lyrics_admission")
                    .await?;
                let mut result = entry.adapter.get_lyrics(request, &context).await?;
                if let Some(lyrics) = result.as_mut() {
                    nons_music_adapter_sdk::lyric::validate_adapter_lyrics(lyrics, &source)?;
                }
                entry.check(&context)?;
                Ok(result)
            })
            .await
        })
        .await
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
    pub async fn resolve_mv(
        &self,
        request: &MvResolveRequest,
        playback_generation: u64,
    ) -> MusicResult<Arc<ResourceTicket>> {
        self.observe(request.mv.source.as_str(), "resolveMv", async {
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
        })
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
        self.register_resource(entry, context, playback_generation, resource, None, ttl)
    }
}
