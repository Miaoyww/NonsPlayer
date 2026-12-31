use super::{
    account::SessionContext,
    identity::{EntityRef, MusicTrack, SourceId},
    resource::{PlaybackResource, ResolveRequest, ResolvedResource},
    ErrorCode, MusicResult,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Instant,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum Capability {
    Search,
    Browse,
    Account,
    UserLibrary,
    MediaLibrary,
    Favorites,
    FavoritesRead,
    PlaylistWrite,
    Recommendations,
    PrivateFm,
    Lyrics,
    LyricMatch,
    Mv,
    Download,
    PlaybackReport,
}

/// Track read and playback resolution are mandatory, not optional capability groups.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct SourceDescriptor {
    pub source: SourceId,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Platforms whose original track references this adapter can resolve.
    /// An omitted list retains the legacy own-platform capability.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub platforms: BTreeSet<SourceId>,
    pub contract_version: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub login_methods: Vec<LoginMethod>,
    pub capabilities: BTreeSet<Capability>,
    /// Public entity links; the host URL-encodes the opaque ID into `{id}`.
    #[serde(default)]
    pub share_link_templates: BTreeMap<super::identity::EntityKind, String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LoginMethod {
    pub id: String,
    pub label: String,
}
impl LoginMethod {
    pub fn validate_all(methods: &[LoginMethod]) -> bool {
        methods.len() <= 8
            && methods.iter().enumerate().all(|(index, method)| {
                !method.id.is_empty()
                    && method.id.len() <= 32
                    && method.id.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                    })
                    && !method.label.trim().is_empty()
                    && method.label.len() <= 128
                    && methods[..index].iter().all(|other| other.id != method.id)
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum OperationAvailability {
    Available,
    Unavailable { reason: super::ErrorCode },
}

impl SourceDescriptor {
    pub fn supports_resource_platform(&self, platform: &SourceId) -> bool {
        platform == &self.source || self.platforms.contains(platform)
    }

    pub fn validate(&self) -> MusicResult<()> {
        if self.platforms.len() > 16
            || self
                .platforms
                .iter()
                .any(|platform| platform.as_str() == "local")
        {
            return Err(ErrorCode::InvalidData.into());
        }
        if !super::supports_contract_version(self.contract_version) {
            return Err(ErrorCode::Unsupported.into());
        }
        if self.login_methods.len() > 8
            || self
                .login_methods
                .iter()
                .enumerate()
                .any(|(index, method)| {
                    method.id.is_empty()
                        || method.id.len() > 32
                        || !method
                            .id
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                        || method.label.trim().is_empty()
                        || method.label.len() > 128
                        || self.login_methods[..index]
                            .iter()
                            .any(|other| other.id == method.id)
                })
            || (!self.login_methods.is_empty() && !self.capabilities.contains(&Capability::Account))
        {
            return Err(ErrorCode::InvalidData.into());
        }
        if self.source.as_str() == "local"
            || self.display_name.trim().is_empty()
            || self.display_name.len() > 256
            || self
                .description
                .as_ref()
                .is_some_and(|text| text.trim().is_empty() || text.chars().count() > 1024)
        {
            return Err(ErrorCode::InvalidData.into());
        }
        for template in self.share_link_templates.values() {
            if template.len() > 2048 || template.matches("{id}").count() != 1 {
                return Err(ErrorCode::InvalidData.into());
            }
            let parsed = url::Url::parse(&template.replace("{id}", "entity-id"))
                .map_err(|_| ErrorCode::InvalidData)?;
            if !matches!(parsed.scheme(), "http" | "https")
                || parsed.host_str().is_none()
                || parsed
                    .host_str()
                    .is_some_and(|host| host.contains("entity-id"))
            {
                return Err(ErrorCode::InvalidData.into());
            }
        }
        Ok(())
    }
    /// Account/track restrictions are separate from what the adapter implements.
    pub fn availability(
        &self,
        capability: Capability,
        restriction: Option<ErrorCode>,
    ) -> OperationAvailability {
        match (self.capabilities.contains(&capability), restriction) {
            (false, _) => OperationAvailability::Unavailable {
                reason: ErrorCode::Unsupported,
            },
            (true, Some(reason)) => OperationAvailability::Unavailable { reason },
            (true, None) => OperationAvailability::Available,
        }
    }
}

#[derive(Clone, Default)]
pub struct Cancellation(Arc<AtomicBool>);
impl Cancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

#[derive(Clone)]
pub struct RequestContext {
    pub session: SessionContext,
    pub adapter_generation: u64,
    pub deadline: Option<Instant>,
    pub cancellation: Cancellation,
}

impl RequestContext {
    /// Admission and publication checks. Managers must also wake awaiting work when
    /// cancellation, account, or instance changes make the context stale.
    pub fn check(
        &self,
        current_session: &SessionContext,
        current_adapter_generation: u64,
    ) -> MusicResult<()> {
        if self.cancellation.is_cancelled() {
            return Err(ErrorCode::Cancelled.into());
        }
        if self
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            return Err(ErrorCode::DeadlineExceeded.into());
        }
        if &self.session != current_session || self.adapter_generation != current_adapter_generation
        {
            return Err(ErrorCode::StaleContext.into());
        }
        Ok(())
    }
    pub fn check_reference(&self, reference: &EntityRef) -> MusicResult<()> {
        if reference.source != self.session.source
            || reference.kind != super::identity::EntityKind::Track
        {
            return Err(ErrorCode::InvalidData.into());
        }
        Ok(())
    }
}

/// A cursor is not an entity ID and may encode arbitrary platform pagination state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type), specta(transparent))]
#[serde(try_from = "String")]
pub struct Cursor(String);
impl Cursor {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl TryFrom<String> for Cursor {
    type Error = super::MusicError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.is_empty() || value.len() > 4096 {
            return Err(ErrorCode::InvalidData.into());
        }
        Ok(Self(value))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct PageRequest {
    pub cursor: Option<Cursor>,
    pub limit: u16,
}
impl PageRequest {
    pub fn validate(&self) -> MusicResult<()> {
        if self.limit == 0 || self.limit > 100 {
            return Err(ErrorCode::InvalidData.into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<Cursor>,
}
impl<T: Serialize> Page<T> {
    pub fn validate(&self, request: &PageRequest) -> MusicResult<()> {
        request.validate()?;
        if self.items.len() > usize::from(request.limit) {
            return Err(ErrorCode::InvalidData.into());
        }
        Ok(())
    }
}

/// Host-owned cache identity; actual results still use the existing cache services.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct CacheScope {
    pub source: SourceId,
    pub account: Option<super::identity::OpaqueId>,
    pub session_generation: u64,
    pub adapter_generation: u64,
    pub operation: String,
    /// Canonicalized business parameters only, never credentials or resource URLs.
    pub parameters: String,
}

/// Suggestions only: the host clamps TTL/size and owns eviction and invalidation.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct CacheAdvice {
    pub max_age_ms: u64,
}

/// Published only after a successful write under a still-current request context.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct WriteImpact {
    pub operations: BTreeSet<String>,
    pub entities: Vec<EntityRef>,
}

pub type LogoutAction = Pin<Box<dyn Future<Output = MusicResult<()>> + Send>>;
pub type AdapterFuture<'a, T> = Pin<Box<dyn Future<Output = MusicResult<T>> + Send + 'a>>;

/// Backend-only base contract. Optional groups acquire methods as they are migrated.
/// AdapterManager must validate DTO size/kind/source and context before publishing.
pub trait MusicAdapter: Send + Sync {
    /// Resolve the original platform identity without changing the catalog item.
    /// Cross-platform providers override this method and declare `platforms`.
    fn resolve_resource<'a>(
        &'a self,
        request: &'a crate::provider::ResourceRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, PlaybackResource> {
        Box::pin(async move {
            if request.track.reference.source != self.descriptor().source {
                return Err(ErrorCode::Unsupported.into());
            }
            self.resolve_playback(
                &ResolveRequest {
                    track: request.track.reference.clone(),
                    preferred_quality: request.preferred_quality.clone(),
                    allow_downgrade: request.allow_downgrade,
                },
                context,
            )
            .await
        })
    }
    fn cancel_login(&self, _key: &str) {}
    /// Apply validated, non-secret adapter preferences before registration or after a live edit.
    fn configure(&self, _values: &serde_json::Map<String, serde_json::Value>) -> MusicResult<()> {
        Ok(())
    }
    fn settings(&self) -> Option<super::settings::AdapterSettingsDefinition> {
        None
    }
    /// Methods rendered by the optional connection setup API; legacy login stays in `account`.
    fn connection_methods(&self) -> Vec<LoginMethod> {
        Vec::new()
    }
    fn connection<'a>(
        &'a self,
        _request: &'a super::connection::ConnectionRequest,
        _context: &'a RequestContext,
    ) -> AdapterFuture<'a, super::connection::ConnectionOutcome> {
        Box::pin(async { Err(ErrorCode::Unsupported.into()) })
    }
    /// Release temporary backend sessions on disable/reload/shutdown.
    fn revoke(&self) {}
    fn descriptor(&self) -> &SourceDescriptor;
    fn prepare_logout<'a>(
        &'a self,
        _context: &'a RequestContext,
    ) -> AdapterFuture<'a, LogoutAction> {
        Box::pin(async { Err(ErrorCode::Unsupported.into()) })
    }
    fn business<'a>(
        &'a self,
        _request: &'a super::business::BusinessRequest,
        _context: &'a RequestContext,
    ) -> AdapterFuture<'a, super::business::BusinessResponse> {
        Box::pin(async { Err(ErrorCode::Unsupported.into()) })
    }
    fn search_mvs<'a>(
        &'a self,
        _request: &'a super::mv::MvSearchRequest,
        _context: &'a RequestContext,
    ) -> AdapterFuture<'a, Page<super::mv::MvCandidate>> {
        Box::pin(async { Err(ErrorCode::Unsupported.into()) })
    }
    /// Platforms whose tracks this adapter can supply lyrics for (empty means own platform only;
    /// `"*"` matches all platforms including local tracks).
    fn lyric_platforms(&self) -> BTreeSet<String> {
        BTreeSet::new()
    }
    fn get_lyrics<'a>(
        &'a self,
        _request: &'a super::lyric::LyricRequest,
        _context: &'a RequestContext,
    ) -> AdapterFuture<'a, Option<super::queue::Lyrics>> {
        Box::pin(async { Err(ErrorCode::Unsupported.into()) })
    }
    fn lyric_match<'a>(
        &'a self,
        _request: &'a super::lyric::LyricMatchRequest,
        _context: &'a RequestContext,
    ) -> AdapterFuture<'a, super::lyric::LyricMatchSubject> {
        Box::pin(async { Err(ErrorCode::Unsupported.into()) })
    }
    fn resolve_mv<'a>(
        &'a self,
        _request: &'a super::mv::MvResolveRequest,
        _context: &'a RequestContext,
    ) -> AdapterFuture<'a, PlaybackResource> {
        Box::pin(async { Err(ErrorCode::Unsupported.into()) })
    }
    fn account<'a>(
        &'a self,
        _request: &'a super::business::AccountRequest,
        _context: &'a RequestContext,
    ) -> AdapterFuture<'a, super::business::AccountOutcome> {
        Box::pin(async { Err(ErrorCode::Unsupported.into()) })
    }
    fn read_track<'a>(
        &'a self,
        reference: &'a EntityRef,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, MusicTrack>;
    fn resolve_resource_with_loudness<'a>(
        &'a self,
        request: &'a crate::provider::ResourceRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, ResolvedResource> {
        Box::pin(async move {
            if request.track.reference.source != self.descriptor().source {
                return self
                    .resolve_resource(request, context)
                    .await
                    .map(ResolvedResource::from);
            }
            self.resolve_playback_with_loudness(
                &ResolveRequest {
                    track: request.track.reference.clone(),
                    preferred_quality: request.preferred_quality.clone(),
                    allow_downgrade: request.allow_downgrade,
                },
                context,
            )
            .await
        })
    }
    fn resolve_playback_with_loudness<'a>(
        &'a self,
        request: &'a ResolveRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, ResolvedResource> {
        Box::pin(async move {
            self.resolve_playback(request, context)
                .await
                .map(ResolvedResource::from)
        })
    }
    fn resolve_playback<'a>(
        &'a self,
        request: &'a ResolveRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, PlaybackResource>;
    fn resolve_cover<'a>(
        &'a self,
        _request: &'a super::cover::CoverRequest,
        _context: &'a RequestContext,
    ) -> AdapterFuture<'a, super::cover::CoverResource> {
        Box::pin(async { Err(ErrorCode::Unsupported.into()) })
    }
    fn report_playback<'a>(
        &'a self,
        _request: &'a super::playback_report::PlaybackReportRequest,
        _context: &'a RequestContext,
    ) -> AdapterFuture<'a, ()> {
        Box::pin(async { Err(ErrorCode::Unsupported.into()) })
    }
}

#[cfg(test)]
mod share_link_tests {
    use super::*;
    use crate::identity::EntityKind;

    #[test]
    fn optional_description_and_audio_platforms_preserve_legacy_descriptors() {
        let mut descriptor: SourceDescriptor = serde_json::from_str(
            r#"{"source":"fixture","displayName":"Fixture","contractVersion":2,"capabilities":[]}"#,
        )
        .unwrap();
        assert!(descriptor.description.is_none());
        assert!(descriptor.supports_resource_platform(&descriptor.source));
        let other = SourceId::try_from("other".to_owned()).unwrap();
        assert!(!descriptor.supports_resource_platform(&other));
        descriptor.platforms.insert(other.clone());
        descriptor.description = Some("文".repeat(1024));
        assert!(descriptor.validate().is_ok());
        assert!(descriptor.supports_resource_platform(&other));
        let decoded: SourceDescriptor =
            serde_json::from_str(&serde_json::to_string(&descriptor).unwrap()).unwrap();
        assert_eq!(decoded.description, descriptor.description);
        for text in ["".to_owned(), "  ".to_owned(), "文".repeat(1025)] {
            descriptor.description = Some(text);
            assert!(descriptor.validate().is_err());
        }
        descriptor.description = None;
        descriptor
            .platforms
            .insert(SourceId::try_from("local".to_owned()).unwrap());
        assert!(descriptor.validate().is_err());
    }

    #[test]
    fn validates_public_templates_and_defaults_legacy_descriptors() {
        let mut descriptor: SourceDescriptor = serde_json::from_str(
            r#"{"source":"fixture","displayName":"Fixture","contractVersion":2,"capabilities":[]}"#,
        )
        .unwrap();
        assert!(descriptor.share_link_templates.is_empty());
        assert!(descriptor.validate().is_ok());
        for template in [
            "https://example.com/song/{id}",
            "https://example.com/#/song?id={id}",
            "https://user:secret@example.com/{id}",
        ] {
            descriptor
                .share_link_templates
                .insert(EntityKind::Track, template.into());
            assert!(descriptor.validate().is_ok());
        }
        for template in [
            "https://example.com/song",
            "https://example.com/{id}/{id}",
            "file:///{id}",
            "https://{id}.example.com/song",
        ] {
            descriptor
                .share_link_templates
                .insert(EntityKind::Track, template.into());
            assert!(descriptor.validate().is_err(), "{template}");
        }
    }

    #[test]
    fn descriptor_construction_uses_only_current_fields() {
        let source = SourceId::try_from("fixture".to_owned()).unwrap();
        let descriptor = SourceDescriptor {
            source: source.clone(),
            display_name: "Fixture".to_owned(),
            description: None,
            platforms: BTreeSet::new(),
            contract_version: crate::CONTRACT_VERSION,
            login_methods: Vec::new(),
            capabilities: BTreeSet::from([Capability::Search]),
            share_link_templates: BTreeMap::new(),
        };
        assert!(descriptor.validate().is_ok());
        assert!(descriptor.supports_resource_platform(&source));
        assert_eq!(
            descriptor.availability(Capability::Search, None),
            OperationAvailability::Available
        );
        assert_eq!(
            descriptor.availability(Capability::Browse, None),
            OperationAvailability::Unavailable {
                reason: ErrorCode::Unsupported
            }
        );
    }
}
