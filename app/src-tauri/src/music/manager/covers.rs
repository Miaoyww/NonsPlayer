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
            let generation = entry.generation.load(Ordering::Acquire);
            let context = Self::context(&entry);
            if generation.is_multiple_of(2)
                || context.session.account != handle.account
                || context.session.generation != handle.session_generation
            {
                return Err(ErrorCode::PermissionDenied.into());
            }
            return serde_json::to_string(&(
                "cover",
                handle.source,
                generation,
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
                let generation = entry.generation.load(Ordering::Acquire);
                let descriptor = entry.adapter.descriptor();
                (!generation.is_multiple_of(2)
                    && nons_music_adapter_sdk::cover::checked_url(url).is_ok())
                .then(|| (descriptor.source.clone(), generation))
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
            let generation = provider.generation.load(Ordering::Acquire);
            let descriptor = provider.adapter.descriptor();
            if !generation.is_multiple_of(2)
                && nons_music_adapter_sdk::cover::checked_url(url).is_ok()
            {
                owners.push((descriptor.id.clone(), generation));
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
        if entry.generation.load(Ordering::Acquire).is_multiple_of(2)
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
        let resource = self
            .run(
                &entry,
                &context,
                entry.adapter.resolve_cover(&request, &context),
            )
            .await?;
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
