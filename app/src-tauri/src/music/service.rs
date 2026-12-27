//! Playback routing for uniform online identities and host-owned local tracks.
use super::manager::{AdapterManager, ResourceTicket};
use crate::model::{AppResult, ResolvedTrack, Track, TrackSource};
use std::sync::Arc;

pub type ResolvedPlayback = (
    ResolvedTrack,
    Option<Arc<ResourceTicket>>,
    Option<super::manager::PlaybackSource>,
);
#[derive(Clone, Default)]
pub struct PlaybackSelection {
    pub provider: Option<String>,
    pub track: Option<Track>,
    pub streaming: bool,
}
pub struct CollectionQueue {
    pub tracks: Vec<Track>,
    pub more: bool,
}

pub struct MusicService {
    pub adapters: Arc<AdapterManager>,
    pub accounts: Option<Arc<super::accounts::AccountManager>>,
    pub collections: Option<Arc<super::collections::Collections>>,
}
impl MusicService {
    pub async fn query(
        &self,
        source: &super::identity::SourceId,
        request: &super::business::BusinessRequest,
        refresh: bool,
    ) -> super::MusicResult<super::business::BusinessResponse> {
        if let (Some(collections), super::business::BusinessRequest::Tracks { entity, page }) =
            (&self.collections, request)
        {
            if entity.source != *source {
                log::error!(target: "nons::music", "operation=tracks stage=request_source code=InvalidData reason=entity_source_mismatch source={} entity_source={} entity_kind={:?} entity_id={}",
                    crate::infrastructure::diagnostics::field(source.as_str()),
                    crate::infrastructure::diagnostics::field(entity.source.as_str()), entity.kind,
                    crate::infrastructure::diagnostics::field(entity.id.as_str()));
                return Err(super::ErrorCode::InvalidData.into());
            }
            if entity.kind == super::identity::EntityKind::Playlist {
                return collections.query(entity, page, refresh).await;
            }
        }
        let response = self.adapters.business(source, request).await?;
        if request.is_write() {
            if let Some(collections) = &self.collections {
                let invalidated = match request {
                    super::business::BusinessRequest::PlaylistTrack { playlist, .. }
                    | super::business::BusinessRequest::UpdatePlaylist { playlist, .. }
                    | super::business::BusinessRequest::DeletePlaylist { playlist } => {
                        collections
                            .invalidate_entity(playlist.source.clone(), playlist.id.as_str())
                            .await
                    }
                    super::business::BusinessRequest::SetFavorite { .. } => {
                        collections.invalidate_source(source.clone()).await
                    }
                    _ => Ok(()),
                };
                let _ = invalidated.inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("collection.invalidate", error)
                });
            }
        }
        Ok(response)
    }
    pub(crate) async fn cached_collection(
        &self,
        entity: &super::identity::EntityRef,
    ) -> AppResult<Option<super::collections::CachedCollection>> {
        if entity.kind == super::identity::EntityKind::Playlist {
            if let Some(collections) = &self.collections {
                return collections.cached(entity).await.map_err(|e| e.to_string());
            }
        }
        Ok(None)
    }
    pub async fn collection_queue(
        &self,
        entity: &super::identity::EntityRef,
    ) -> AppResult<CollectionQueue> {
        let mut queue = self.collection_tracks_raw(entity, 1000, false).await?;
        for track in &mut queue.tracks {
            self.adapters.rewrite_track_cover(track);
        }
        Ok(queue)
    }
    pub(crate) async fn collection_queue_raw(
        &self,
        entity: &super::identity::EntityRef,
    ) -> AppResult<CollectionQueue> {
        self.collection_tracks_raw(entity, 1000, false).await
    }
    pub(crate) async fn collection_queue_refresh_raw(
        &self,
        entity: &super::identity::EntityRef,
    ) -> AppResult<CollectionQueue> {
        self.collection_tracks_raw(entity, 1000, true).await
    }
    pub(crate) async fn collection_first_raw(
        &self,
        entity: &super::identity::EntityRef,
    ) -> AppResult<CollectionQueue> {
        self.collection_tracks_raw(entity, 1, false).await
    }

    /// Returns one membership flag per requested track. Reads pages until every requested
    /// track is found or the playlist ends, so cached prefixes still produce exact results.
    pub async fn playlist_contains(
        &self,
        source: &super::identity::SourceId,
        playlist: &super::identity::EntityRef,
        tracks: &[super::identity::EntityRef],
        refresh: bool,
    ) -> super::MusicResult<Vec<bool>> {
        use super::{
            adapter::{Cursor, PageRequest},
            business::{BusinessRequest, BusinessResponse},
            identity::EntityKind,
        };
        if playlist.source != *source
            || playlist.kind != EntityKind::Playlist
            || tracks.len() > 1000
            || tracks
                .iter()
                .any(|track| track.source != *source || track.kind != EntityKind::Track)
        {
            return Err(super::ErrorCode::InvalidData.into());
        }
        if tracks.is_empty() {
            return Ok(Vec::new());
        }
        if !refresh {
            if let Some(collections) = &self.collections {
                if let Some(result) = collections.contains(playlist, tracks).await? {
                    return Ok(result);
                }
            }
        }
        let wanted = tracks
            .iter()
            .map(|track| track.id.as_str())
            .collect::<std::collections::HashSet<_>>();
        let mut found = std::collections::HashSet::new();
        let mut cursor: Option<Cursor> = None;
        for _ in 0..1000 {
            let request = BusinessRequest::Tracks {
                entity: playlist.clone(),
                page: PageRequest {
                    cursor: cursor.clone(),
                    limit: 100,
                },
            };
            let response = self
                .query(source, &request, refresh && cursor.is_none())
                .await
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "music.playlist_contains.query",
                        error,
                    );
                })?;
            let BusinessResponse::Tracks(page) = response else {
                crate::infrastructure::diagnostics::warn(
                    "music.playlist_contains.response",
                    "unexpected response type",
                );
                return Err(super::ErrorCode::InvalidData.into());
            };
            for track in page.page.items {
                if wanted.contains(track.reference.id.as_str()) {
                    found.insert(track.reference.id.as_str().to_owned());
                }
            }
            if found.len() == wanted.len() {
                break;
            }
            let next = page.page.next_cursor;
            if next.is_none() {
                cursor = None;
                break;
            }
            if next == cursor {
                crate::infrastructure::diagnostics::warn(
                    "music.playlist_contains.cursor",
                    "provider cursor did not advance",
                );
                return Err(super::ErrorCode::InvalidData.into());
            }
            cursor = next;
        }
        if found.len() != wanted.len() && cursor.is_some() {
            crate::infrastructure::diagnostics::warn(
                "music.playlist_contains.pages",
                "playlist membership exceeded the page budget",
            );
            return Err(super::ErrorCode::InvalidData.into());
        }
        if let Some(collections) = &self.collections {
            let _ = (collections.complete_in_background(playlist).await).inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.playlist_contains.complete", error);
            });
        }
        Ok(tracks
            .iter()
            .map(|track| found.contains(track.id.as_str()))
            .collect())
    }

    async fn collection_tracks_raw(
        &self,
        entity: &super::identity::EntityRef,
        limit: usize,
        refresh: bool,
    ) -> AppResult<CollectionQueue> {
        use super::{
            adapter::PageRequest,
            business::{BusinessRequest, BusinessResponse},
            identity::EntityKind,
        };
        if entity.kind == EntityKind::Track {
            return Err("曲目不能作为收藏展开".into());
        }
        if !refresh && entity.kind == EntityKind::Playlist {
            if let Some(collections) = &self.collections {
                if let Some(cached) = collections
                    .cached_raw(entity)
                    .await
                    .map_err(|e| e.to_string())?
                {
                    if cached.ready || cached.tracks.len() >= limit {
                        let more = cached.more || cached.tracks.len() > limit;
                        return Ok(CollectionQueue {
                            tracks: cached.tracks.into_iter().take(limit).collect(),
                            more,
                        });
                    }
                }
            }
        }
        let scope = self
            .adapters
            .cache_identity(&entity.source)
            .map_err(|e| e.to_string())?;
        let mut tracks = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        let mut cursor = None;
        let mut more = false;
        for _ in 0..100 {
            let page = PageRequest {
                cursor: cursor.clone(),
                limit: limit.min(100) as u16,
            };
            let request = if entity.kind == EntityKind::Artist {
                BusinessRequest::ArtistTracks {
                    artist: entity.clone(),
                    page,
                }
            } else {
                BusinessRequest::Tracks {
                    entity: entity.clone(),
                    page,
                }
            };
            let response = match (&self.collections, &request) {
                (Some(collections), BusinessRequest::Tracks { entity, page })
                    if entity.kind == EntityKind::Playlist =>
                {
                    collections
                        .query_raw(entity, page, refresh && cursor.is_none())
                        .await
                }
                _ => self.adapters.business_raw(&entity.source, &request).await,
            }
            .map_err(|e| e.to_string())?;
            let BusinessResponse::Tracks(response) = response else {
                return Err("收藏曲目响应无效".into());
            };
            if response.page.next_cursor.is_some() && response.page.next_cursor == cursor {
                return Err("音乐来源返回重复游标".into());
            }
            for track in response.page.items {
                if seen.insert(track.reference.clone()) && tracks.len() < limit {
                    tracks.push(Track::from_music(track).map_err(|e| e.to_string())?);
                }
            }
            cursor = response.page.next_cursor;
            more = cursor.is_some();
            if !more || tracks.len() >= limit {
                break;
            }
        }
        if self
            .adapters
            .cache_identity(&entity.source)
            .map_err(|e| e.to_string())?
            != scope
        {
            return Err("账号或音乐来源状态已变化".into());
        }
        Ok(CollectionQueue { tracks, more })
    }
    pub fn new(adapters: Arc<AdapterManager>) -> Self {
        Self {
            adapters,
            accounts: None,
            collections: None,
        }
    }
    pub async fn resolve(
        &self,
        track: Track,
        quality: &str,
        downgrade: bool,
        generation: u64,
    ) -> AppResult<ResolvedPlayback> {
        self.resolve_selected(track, quality, downgrade, generation, None)
            .await
    }
    pub async fn resolve_selected(
        &self,
        original: Track,
        quality: &str,
        downgrade: bool,
        generation: u64,
        selection: Option<PlaybackSelection>,
    ) -> AppResult<ResolvedPlayback> {
        self.resolve_selected_notifying(
            original,
            quality,
            downgrade,
            generation,
            selection,
            &|_| {},
        )
        .await
    }
    pub async fn resolve_selected_notifying(
        &self,
        original: Track,
        quality: &str,
        downgrade: bool,
        generation: u64,
        selection: Option<PlaybackSelection>,
        notify: &(dyn Fn(super::manager::PlaybackSource) + Send + Sync),
    ) -> AppResult<ResolvedPlayback> {
        let original_key = original.key.clone();
        let mut track = selection
            .as_ref()
            .and_then(|s| s.track.clone())
            .unwrap_or(original);
        if matches!(track.source, TrackSource::Local { .. }) {
            return crate::playback_resource::resolve(track)
                .await
                .map(|resolved| (resolved, None, None));
        }
        let mut metadata = nons_music_adapter_sdk::metadata::queue_metadata(track.clone())
            .map_err(|e| e.to_string())?
            .track;
        // Some searchable audio services omit duration. Hydrate only the selected
        // track through the ordinary catalog contract, never every search result.
        if metadata.duration_ms == 0 {
            if let Ok(enriched) =
                (self.adapters.read_track(&metadata.reference).await).inspect_err(|error| {
                    log::warn!(target: "nons::music", "operation=playback_hydrate stage=read_track source={} code={:?} reason={} track_id={}", metadata.reference.source.as_str(), error.code, error, crate::infrastructure::diagnostics::field(metadata.reference.id.as_str()));
                })
            {
                metadata = enriched;
                track.duration_ms = metadata.duration_ms;
            }
        }
        let (ticket, mut source) = self
            .adapters
            .resolve_with_providers_notifying(
                &super::provider::ResourceRequest {
                    track: metadata,
                    preferred_quality: quality.into(),
                    allow_downgrade: downgrade,
                },
                selection.as_ref().and_then(|s| s.provider.as_deref()),
                generation,
                &|mut source| {
                    source.changed |= track.key != original_key;
                    notify(source);
                },
            )
            .await
            .map_err(|e| e.to_string())?;
        source.changed |= track.key != original_key;
        Ok((
            ResolvedTrack {
                decoded_audio: None,
                track,
                uri: ticket.uri().into(),
                quality: Some(ticket.quality().into()),
            },
            Some(ticket),
            Some(source),
        ))
    }
}
