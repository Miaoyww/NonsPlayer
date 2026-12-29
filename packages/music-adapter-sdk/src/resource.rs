use super::{adapter::RequestContext, identity::EntityRef, ErrorCode, MusicResult};
use serde::{Deserialize, Serialize};
use std::time::Instant;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ResolveRequest {
    pub track: EntityRef,
    pub preferred_quality: String,
    pub allow_downgrade: bool,
}
impl ResolveRequest {
    pub fn validate(&self, context: &RequestContext) -> MusicResult<()> {
        context.check_reference(&self.track)?;
        if self.preferred_quality.is_empty() || self.preferred_quality.len() > 128 {
            return Err(ErrorCode::InvalidData.into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PlaybackExtent {
    Full,
    Preview { start_ms: u64, end_ms: u64 },
}

/// Optional provider-supplied loudness normalization metadata for a resolved audio resource.
/// When `gain_db` or `album_gain_db` is present, `reference_lufs` declares the reference target
/// (for example `-18.0` for ReplayGain or `-23.0` for EBU R128).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", default)]
pub struct ResourceLoudness {
    pub integrated_lufs: Option<f32>,
    pub gain_db: Option<f32>,
    pub reference_lufs: Option<f32>,
    pub album_gain_db: Option<f32>,
    pub true_peak_db: Option<f32>,
    pub peak: Option<f32>,
    pub album_peak: Option<f32>,
}

impl ResourceLoudness {
    /// Returns a sanitized copy dropping non-finite or out-of-range values, or `None` if empty.
    pub fn sanitized(&self) -> Option<Self> {
        let valid_range = |v: Option<f32>, min: f32, max: f32| {
            v.filter(|x| x.is_finite() && (min..=max).contains(x))
        };
        let sanitized = Self {
            integrated_lufs: valid_range(self.integrated_lufs, -70.0, 0.0),
            gain_db: valid_range(self.gain_db, -36.0, 36.0),
            reference_lufs: valid_range(self.reference_lufs, -40.0, 0.0),
            album_gain_db: valid_range(self.album_gain_db, -36.0, 36.0),
            true_peak_db: valid_range(self.true_peak_db, -70.0, 12.0),
            peak: self
                .peak
                .filter(|x| x.is_finite() && *x > 0.0 && *x <= 16.0),
            album_peak: self
                .album_peak
                .filter(|x| x.is_finite() && *x > 0.0 && *x <= 16.0),
        };
        if sanitized.integrated_lufs.is_none()
            && sanitized.gain_db.is_none()
            && sanitized.album_gain_db.is_none()
            && sanitized.true_peak_db.is_none()
            && sanitized.peak.is_none()
            && sanitized.album_peak.is_none()
        {
            None
        } else {
            Some(sanitized)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ResourceMetadata {
    pub actual_quality: String,
    pub extent: PlaybackExtent,
    /// Absolute Unix milliseconds; None means the provider did not supply an expiry.
    pub expires_at_ms: Option<u64>,
}

/// Playback resource paired with optional provider-supplied loudness metadata.
#[derive(Debug)]
pub struct ResolvedResource {
    pub resource: PlaybackResource,
    pub loudness: Option<ResourceLoudness>,
}

impl From<PlaybackResource> for ResolvedResource {
    fn from(resource: PlaybackResource) -> Self {
        Self {
            resource,
            loudness: None,
        }
    }
}

/// Backend-only transport data. No serialization; Debug always redacts the entire access.
/// AdapterManager validates access before registering the backend-only resource.
pub struct HttpAccess {
    pub url: String,
    pub headers: Vec<(String, String)>,
}
impl std::fmt::Debug for HttpAccess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HttpAccess([redacted])")
    }
}

#[derive(Debug)]
pub enum ResourceAccess {
    Http(HttpAccess),
    HttpFallback {
        primary: HttpAccess,
        backup_urls: Vec<String>,
    },
}

/// Returned only to the host. It must never become a queue item or ordinary plugin DTO.
#[derive(Debug)]
pub struct PlaybackResource {
    pub metadata: ResourceMetadata,
    pub access: ResourceAccess,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type), specta(transparent))]
#[serde(try_from = "String")]
pub struct ResourceHandle(String);
impl ResourceHandle {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl TryFrom<String> for ResourceHandle {
    type Error = super::MusicError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.is_empty()
            || value.len() > 128
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(ErrorCode::InvalidData.into());
        }
        Ok(Self(value))
    }
}

/// Controlled resource ownership; this is internal and must not be accepted as IPC authority.
pub struct ResourceLease {
    pub handle: ResourceHandle,
    pub context: RequestContext,
    pub playback_generation: u64,
    /// Host cap also bounds resources whose platform expiry is unknown.
    pub valid_until: Instant,
}
impl ResourceLease {
    pub fn check(
        &self,
        session: &super::account::SessionContext,
        adapter_generation: u64,
        playback_generation: u64,
    ) -> MusicResult<()> {
        // The request deadline governs resolution, not the lifetime of a prepared resource.
        if self.context.cancellation.is_cancelled() {
            return Err(ErrorCode::Cancelled.into());
        }
        if &self.context.session != session || self.context.adapter_generation != adapter_generation
        {
            return Err(ErrorCode::StaleContext.into());
        }
        if self.playback_generation != playback_generation {
            return Err(ErrorCode::StaleContext.into());
        }
        if Instant::now() >= self.valid_until {
            return Err(ErrorCode::DeadlineExceeded.into());
        }
        Ok(())
    }
}

impl ResourceMetadata {
    pub fn require_full(&self, now_ms: u64) -> MusicResult<()> {
        if self.actual_quality.is_empty() || self.actual_quality.len() > 128 {
            return Err(ErrorCode::InvalidData.into());
        }
        if !matches!(self.extent, PlaybackExtent::Full) {
            return Err(ErrorCode::PermissionDenied.into());
        }
        if self.expires_at_ms.is_some_and(|expiry| expiry <= now_ms) {
            return Err(ErrorCode::DeadlineExceeded.into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_loudness_defaults_and_sanitizes_invalid_values() {
        let legacy: ResourceMetadata = serde_json::from_str(
            r#"{"actualQuality":"320k","extent":{"kind":"full"},"expiresAtMs":null}"#,
        )
        .unwrap();
        assert_eq!(legacy.actual_quality, "320k");

        let dirty = ResourceLoudness {
            integrated_lufs: Some(f32::NAN),
            gain_db: Some(-4.5),
            reference_lufs: Some(-18.0),
            album_gain_db: Some(f32::INFINITY),
            true_peak_db: Some(-1.0),
            peak: Some(0.0),
            album_peak: Some(-0.5),
        };
        let clean = dirty.sanitized().unwrap();
        assert_eq!(clean.integrated_lufs, None);
        assert_eq!(clean.gain_db, Some(-4.5));
        assert_eq!(clean.reference_lufs, Some(-18.0));
        assert_eq!(clean.album_gain_db, None);
        assert_eq!(clean.true_peak_db, Some(-1.0));
        assert_eq!(clean.peak, None);
        assert_eq!(clean.album_peak, None);

        assert!(ResourceLoudness {
            reference_lufs: Some(-18.0),
            ..Default::default()
        }
        .sanitized()
        .is_none());
    }
}
