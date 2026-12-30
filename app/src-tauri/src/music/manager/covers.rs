use super::playback::valid_audio_headers;
use super::*;

impl AdapterManager {
    /// Authorization is checked even for public cache hits. Stamp changes on disable/reload.
    pub fn cover_access(&self, url: &str) -> MusicResult<String> {
        if let Some(path) = super::super::cover_handles::parse_cover_handle(url) {
            let handle = self
                .cover_handles
                .resolve(&path)
                .ok_or(ErrorCode::InvalidData)?;
            let entry = self.entry(&handle.source)?;
            let state = entry.lifecycle.snapshot();
            let context = Self::context(&entry);
            if !state.enabled
                || context.session.account != handle.account
                || context.session.generation != handle.session_generation
            {
                return Err(ErrorCode::PermissionDenied.into());
            }
            return serde_json::to_string(&(
                "cover",
                handle.source,
                state.generation,
                context.session.account,
                context.session.generation,
            ))
            .map_err(|_| ErrorCode::InvalidData.into());
        }
        let entries = self
            .entries
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.cover_entries_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?;
        let mut owners = entries
            .values()
            .filter_map(|entry| {
                let state = entry.lifecycle.snapshot();
                let descriptor = entry.adapter.descriptor();
                (state.enabled && nons_music_adapter_sdk::cover::checked_url(url).is_ok())
                    .then(|| (descriptor.source.clone(), state.generation))
            })
            .collect::<Vec<_>>();
        for provider in self
            .providers
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.cover_providers_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?
            .values()
        {
            let state = provider.lifecycle.snapshot();
            let descriptor = provider.adapter.descriptor();
            if state.enabled && nons_music_adapter_sdk::cover::checked_url(url).is_ok() {
                owners.push((descriptor.id.clone(), state.generation));
            }
        }
        if owners.is_empty() {
            return Err(ErrorCode::PermissionDenied.into());
        }
        owners.sort();
        serde_json::to_string(&owners)
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.cover_scope_encode", error);
            })
            .map_err(|_| ErrorCode::InvalidData.into())
    }
    pub async fn resolve_cover(
        &self,
        url: &str,
    ) -> MusicResult<nons_music_adapter_sdk::cover::CoverResource> {
        use nons_music_adapter_sdk::cover::CoverRequest;
        let path =
            super::super::cover_handles::parse_cover_handle(url).ok_or(ErrorCode::InvalidData)?;
        let handle = self
            .cover_handles
            .resolve(&path)
            .ok_or(ErrorCode::InvalidData)?;
        let entry = self.entry(&handle.source)?;
        let context = Self::context(&entry);
        if !entry.lifecycle.snapshot().enabled
            || context.session.account != handle.account
            || context.session.generation != handle.session_generation
        {
            return Err(ErrorCode::PermissionDenied.into());
        }
        entry.check(&context)?;
        let request = CoverRequest {
            reference: handle.reference,
            size: path.size,
        };
        request.validate()?;
        let started = Instant::now();
        let resource = self
            .run(
                &entry,
                &context,
                entry.adapter.resolve_cover(&request, &context),
            )
            .await;
        let elapsed_ms = started.elapsed().as_millis() as u64;
        let resource = match resource {
            Ok(resource) => {
                self.record_diagnostic(
                    handle.source.as_str(),
                    "call",
                    "info",
                    "resolveCover",
                    Some(elapsed_ms),
                    true,
                    "",
                );
                resource
            }
            Err(error) => {
                self.record_diagnostic(
                    handle.source.as_str(),
                    "call",
                    if matches!(error.code, ErrorCode::Cancelled | ErrorCode::StaleContext) {
                        "info"
                    } else {
                        "warn"
                    },
                    "resolveCover",
                    Some(elapsed_ms),
                    false,
                    &format!("{:?}: {error}", error.code),
                );
                return Err(error);
            }
        };
        validate_cover_resource(&resource)?;
        entry.check(&context)?;
        Ok(resource)
    }
}

pub(super) fn validate_cover_resource(
    resource: &nons_music_adapter_sdk::cover::CoverResource,
) -> MusicResult<()> {
    let url = url::Url::parse(&resource.url).map_err(|_| ErrorCode::InvalidData)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !valid_audio_headers(&resource.headers)
    {
        return Err(ErrorCode::InvalidData.into());
    }
    Ok(())
}

impl AdapterManager {
    pub(crate) fn rewrite_business_response(
        &self,
        source: &SourceId,
        response: &mut super::super::business::BusinessResponse,
    ) -> MusicResult<()> {
        let entry = self.entry(source)?;
        let context = Self::context(&entry);
        self.rewrite_business_covers(response, source, &context);
        Ok(())
    }

    pub(crate) fn rewrite_cover_for_source(
        &self,
        source: &SourceId,
        cover: nons_music_adapter_sdk::cover::CoverImage,
    ) -> nons_music_adapter_sdk::cover::CoverImage {
        use nons_music_adapter_sdk::cover::CoverImage;
        if !matches!(cover, CoverImage::Reference(_)) {
            return cover;
        }
        let Ok(entry) = self.entry(source).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("music.cover_rewrite_entry", error);
        }) else {
            return CoverImage::default();
        };
        if !entry.lifecycle.snapshot().enabled {
            crate::infrastructure::diagnostics::warn(
                "music.cover_rewrite_disabled",
                "cover source is disabled",
            );
            return CoverImage::default();
        }
        let context = Self::context(&entry);
        self.cover_handles.rewrite_cover(
            cover,
            source,
            context.session.account.as_ref(),
            context.session.generation,
        )
    }

    pub(crate) fn rewrite_track_cover(&self, track: &mut crate::model::Track) {
        use nons_music_adapter_sdk::cover::CoverImage;
        let crate::model::TrackSource::Online { track: music } = &mut track.source else {
            return;
        };
        let same = track.cover == music.cover;
        if matches!(music.cover, CoverImage::Reference(_)) {
            music.cover = self.rewrite_cover_for_source(
                &music.reference.source,
                std::mem::take(&mut music.cover),
            );
        }
        if same {
            track.cover = music.cover.clone();
        } else if matches!(track.cover, CoverImage::Reference(_)) {
            track.cover = self.rewrite_cover_for_source(
                &music.reference.source,
                std::mem::take(&mut track.cover),
            );
        }
    }

    pub(crate) fn unrewrite_cover(
        &self,
        source: &SourceId,
        cover: nons_music_adapter_sdk::cover::CoverImage,
    ) -> nons_music_adapter_sdk::cover::CoverImage {
        use nons_music_adapter_sdk::cover::CoverImage;
        if !super::super::cover_handles::contains_cover_handle(&cover) {
            return cover;
        }
        let Some(original) = super::super::cover_handles::parse_cover_handle_variants(&cover)
        else {
            crate::infrastructure::diagnostics::warn(
                "music.cover_unrewrite_invalid",
                "malformed host cover handle variants dropped",
            );
            return CoverImage::default();
        };
        let Some(handle) = self.cover_handles.resolve(&original) else {
            crate::infrastructure::diagnostics::warn(
                "music.cover_unrewrite_missing",
                "host cover handle not found",
            );
            return CoverImage::default();
        };
        let Ok(entry) = self.entry(source).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("music.cover_unrewrite_entry", error);
        }) else {
            return CoverImage::default();
        };
        let context = Self::context(&entry);
        if !entry.lifecycle.snapshot().enabled
            || handle.source != *source
            || handle.account != context.session.account
            || handle.session_generation != context.session.generation
        {
            crate::infrastructure::diagnostics::warn(
                "music.cover_unrewrite_scope",
                "host cover handle does not match current session",
            );
            return CoverImage::default();
        }
        CoverImage::reference(handle.reference)
    }

    pub(crate) fn unrewrite_music_track(&self, track: &mut MusicTrack) {
        let cover = std::mem::take(&mut track.cover);
        track.cover = self.unrewrite_cover(&track.reference.source, cover);
    }

    #[cfg(test)]
    pub(crate) fn unrewrite_track(&self, track: &mut crate::model::Track) {
        let crate::model::TrackSource::Online { track: music } = &mut track.source else {
            return;
        };
        let same = track.cover == music.cover;
        self.unrewrite_music_track(music);
        if same {
            track.cover = music.cover.clone();
        } else {
            let cover = std::mem::take(&mut track.cover);
            track.cover = self.unrewrite_cover(&music.reference.source, cover);
        }
    }

    pub(super) fn rewrite_business_covers(
        &self,
        response: &mut super::super::business::BusinessResponse,
        source: &SourceId,
        context: &RequestContext,
    ) {
        use super::super::business::BusinessResponse;
        let rewrite = |cover: &mut nons_music_adapter_sdk::cover::CoverImage| {
            let current = std::mem::take(cover);
            *cover = self.cover_handles.rewrite_cover(
                current,
                source,
                context.session.account.as_ref(),
                context.session.generation,
            );
        };
        match response {
            BusinessResponse::Tracks(page) => {
                for track in &mut page.page.items {
                    rewrite(&mut track.cover);
                }
            }
            BusinessResponse::Entities(page) => {
                for item in &mut page.items {
                    rewrite(&mut item.cover);
                }
            }
            BusinessResponse::Entity(item) => rewrite(&mut item.cover),
            BusinessResponse::Detail(detail) => rewrite(&mut detail.item.cover),
            BusinessResponse::Summary(summary) => {
                if let Some(item) = &mut summary.liked_playlist {
                    rewrite(&mut item.cover);
                }
                for track in &mut summary.liked_tracks {
                    rewrite(&mut track.cover);
                }
            }
            _ => {}
        }
    }
}
