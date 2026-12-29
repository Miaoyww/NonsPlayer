//! Independent audio providers. Provider identity never replaces a track's platform.
use crate::{
    adapter::{AdapterFuture, Page, PageRequest, RequestContext},
    identity::{EntityKind, MusicTrack, SourceId},
    resource::{PlaybackResource, ResolvedResource},
    ErrorCode, MusicResult,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Public playback attribution; access URLs and headers stay backend-only.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct PlaybackSource {
    pub provider: String,
    pub display_name: String,
    pub platform: SourceId,
    pub changed: bool,
    pub track: crate::identity::EntityRef,
    pub title: String,
    pub artist: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ResourceProviderDescriptor {
    pub id: SourceId,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub contract_version: u32,
    pub platforms: BTreeSet<SourceId>,
    /// Only these platforms participate in search; results retain their platform IDs.
    #[serde(default)]
    pub search_platforms: BTreeSet<SourceId>,
}
impl ResourceProviderDescriptor {
    pub fn validate(&self) -> MusicResult<()> {
        if !crate::supports_contract_version(self.contract_version) {
            return Err(ErrorCode::Unsupported.into());
        }
        if matches!(self.id.as_str(), "local" | "official")
            || self.display_name.trim().is_empty()
            || self.display_name.len() > 256
            || self
                .description
                .as_ref()
                .is_some_and(|text| text.trim().is_empty() || text.chars().count() > 1024)
            || self.platforms.is_empty()
            || self.platforms.len() > 16
            || self.platforms.iter().any(|s| s.as_str() == "local")
            || !self.search_platforms.is_subset(&self.platforms)
        {
            return Err(ErrorCode::InvalidData.into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResourceRequest {
    pub track: MusicTrack,
    pub preferred_quality: String,
    pub allow_downgrade: bool,
}
impl ResourceRequest {
    pub fn validate(&self, descriptor: &ResourceProviderDescriptor) -> MusicResult<()> {
        self.track.validate(&self.track.reference)?;
        if self.track.reference.kind != EntityKind::Track
            || !descriptor.platforms.contains(&self.track.reference.source)
            || self.preferred_quality.is_empty()
            || self.preferred_quality.len() > 128
        {
            return Err(ErrorCode::InvalidData.into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResourceSearchRequest {
    pub platform: SourceId,
    pub keyword: String,
    pub page: PageRequest,
}
impl ResourceSearchRequest {
    pub fn validate(&self, descriptor: &ResourceProviderDescriptor) -> MusicResult<()> {
        self.page.validate()?;
        if !descriptor.search_platforms.contains(&self.platform) {
            return Err(ErrorCode::Unsupported.into());
        }
        if self.keyword.trim().is_empty() || self.keyword.len() > 1024 {
            return Err(ErrorCode::InvalidData.into());
        }
        Ok(())
    }
}

pub trait ResourceProvider: Send + Sync {
    fn descriptor(&self) -> &ResourceProviderDescriptor;
    fn configure(&self, _values: &serde_json::Map<String, serde_json::Value>) -> MusicResult<()> {
        Ok(())
    }
    fn settings(&self) -> Option<crate::settings::AdapterSettingsDefinition> {
        None
    }
    fn revoke(&self) {}
    fn resolve_with_loudness<'a>(
        &'a self,
        request: &'a ResourceRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, ResolvedResource> {
        Box::pin(async move {
            self.resolve(request, context)
                .await
                .map(ResolvedResource::from)
        })
    }
    fn resolve<'a>(
        &'a self,
        request: &'a ResourceRequest,
        context: &'a RequestContext,
    ) -> AdapterFuture<'a, PlaybackResource>;
    fn search<'a>(
        &'a self,
        _request: &'a ResourceSearchRequest,
        _context: &'a RequestContext,
    ) -> AdapterFuture<'a, Page<MusicTrack>> {
        Box::pin(async { Err(ErrorCode::Unsupported.into()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_search_outside_supported_platforms_and_identity_aliases() {
        let mut descriptor: ResourceProviderDescriptor = serde_json::from_str(
            r#"{"id":"test-audio","displayName":"Test","contractVersion":2,"platforms":["netease"],"searchPlatforms":["qqmusic"]}"#,
        ).unwrap();
        assert!(descriptor.validate().is_err());
        descriptor.search_platforms.clear();
        assert!(descriptor.validate().is_ok());
        assert!(descriptor.description.is_none());
        descriptor.description = Some("提供备用音源".into());
        assert!(descriptor.validate().is_ok());
        for text in ["".to_owned(), "  ".to_owned(), "文".repeat(1025)] {
            descriptor.description = Some(text);
            assert!(descriptor.validate().is_err());
        }
        descriptor.description = None;
        descriptor.platforms.insert(descriptor.id.clone());
        assert!(descriptor.validate().is_ok());
        descriptor
            .platforms
            .insert(SourceId::try_from("local".to_owned()).unwrap());
        assert!(descriptor.validate().is_err());
        descriptor.platforms = [SourceId::try_from("netease".to_owned()).unwrap()].into();
        descriptor.id = SourceId::try_from("official".to_owned()).unwrap();
        assert!(descriptor.validate().is_err());
    }
}
