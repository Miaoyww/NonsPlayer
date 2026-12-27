//! Semantic artwork sizes. Pixel dimensions and platform URL rules belong to adapters.
use crate::{ErrorCode, MusicResult};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum CoverSize {
    Small,
    #[default]
    Normal,
    Large,
    Exlarge,
    Original,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct CoverVariants {
    pub original: String,
    pub small: String,
    pub normal: String,
    pub large: String,
    pub exlarge: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct CoverReference {
    pub reference: String,
}

/// Artwork metadata always uses semantic sizes, including host-owned local paths.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(untagged)]
pub enum CoverImage {
    Variants(CoverVariants),
    Reference(CoverReference),
}
impl Default for CoverImage {
    fn default() -> Self {
        Self::from(String::new())
    }
}
impl From<String> for CoverImage {
    fn from(value: String) -> Self {
        Self::Variants(CoverVariants {
            original: value.clone(),
            small: value.clone(),
            normal: value.clone(),
            large: value.clone(),
            exlarge: value,
        })
    }
}
impl From<&str> for CoverImage {
    fn from(value: &str) -> Self {
        Self::from(value.to_owned())
    }
}
impl std::ops::Deref for CoverImage {
    type Target = str;
    fn deref(&self) -> &str {
        self.url(CoverSize::Original)
    }
}
impl std::fmt::Display for CoverImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self)
    }
}
impl PartialEq<&str> for CoverImage {
    fn eq(&self, value: &&str) -> bool {
        &**self == *value
    }
}
impl CoverImage {
    pub fn reference(value: impl Into<String>) -> Self {
        Self::Reference(CoverReference {
            reference: value.into(),
        })
    }
    pub fn as_reference(&self) -> Option<&str> {
        match self {
            Self::Variants(_) => None,
            Self::Reference(reference) => Some(&reference.reference),
        }
    }
    pub fn url(&self, size: CoverSize) -> &str {
        match self {
            Self::Variants(value) => match size {
                CoverSize::Small => &value.small,
                CoverSize::Normal => &value.normal,
                CoverSize::Large => &value.large,
                CoverSize::Exlarge => &value.exlarge,
                CoverSize::Original => &value.original,
            },
            Self::Reference(_) => "",
        }
    }
    /// Public artwork uses complete URL variants; authenticated artwork is resolved by the host.
    pub fn validate_adapter(&self) -> MusicResult<()> {
        match self {
            Self::Variants(value) => {
                if [
                    &value.original,
                    &value.small,
                    &value.normal,
                    &value.large,
                    &value.exlarge,
                ]
                .iter()
                .all(|url| url.is_empty())
                {
                    return Ok(());
                }
                for input in [
                    &value.original,
                    &value.small,
                    &value.normal,
                    &value.large,
                    &value.exlarge,
                ] {
                    let url = url::Url::parse(input).map_err(|_| ErrorCode::InvalidData)?;
                    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
                        return Err(ErrorCode::InvalidData.into());
                    }
                }
                Ok(())
            }
            Self::Reference(reference) => {
                if valid_reference(&reference.reference) {
                    Ok(())
                } else {
                    Err(ErrorCode::InvalidData.into())
                }
            }
        }
    }
}

fn valid_reference(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 2048 && !value.chars().any(char::is_control)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CoverRequest {
    pub reference: String,
    pub size: CoverSize,
}
impl CoverRequest {
    pub fn validate(&self) -> MusicResult<()> {
        if valid_reference(&self.reference) {
            Ok(())
        } else {
            Err(ErrorCode::InvalidData.into())
        }
    }
}

#[derive(Clone)]
pub struct CoverResource {
    pub url: String,
    pub headers: Vec<(String, String)>,
}
impl std::fmt::Debug for CoverResource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CoverResource([redacted])")
    }
}

pub fn is_host_cover_url(value: &str) -> bool {
    value.starts_with("nons-cover://")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn semantic_sizes_accept_adapter_defined_urls_and_reject_incomplete_live_artwork() {
        let image: CoverImage = serde_json::from_str(r#"{"original":"https://cdn.example/raw","small":"https://cdn.example/tiny","normal":"https://cdn.example/card","large":"https://cdn.example/detail","exlarge":"https://cdn.example/media"}"#).unwrap();
        assert!(image.validate_adapter().is_ok());
        assert_eq!(image.url(CoverSize::Small), "https://cdn.example/tiny");
        assert!(serde_json::from_str::<CoverImage>(
            r#"{"original":"https://cdn.example/raw","small":"https://cdn.example/tiny"}"#
        )
        .is_err());
        assert!(serde_json::from_str::<CoverImage>(r#""https://cdn.example/old""#).is_err());
        assert!(CoverImage::default().validate_adapter().is_ok());
        let reference = CoverImage::reference("cover-art-1");
        assert!(reference.validate_adapter().is_ok());
        assert_eq!(reference.as_reference(), Some("cover-art-1"));
        assert_eq!(reference.url(CoverSize::Original), "");
        assert!(CoverImage::reference(" ").validate_adapter().is_err());
        let local = CoverImage::from("C:/covers/local.png");
        assert_eq!(
            serde_json::to_value(&local).unwrap()["original"],
            "C:/covers/local.png"
        );
        assert!(local.validate_adapter().is_err());
    }
}

pub fn checked_url(input: &str) -> MusicResult<url::Url> {
    let url = url::Url::parse(input).map_err(|_| ErrorCode::InvalidData)?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(ErrorCode::PermissionDenied.into());
    }
    Ok(url)
}

#[cfg(test)]
mod host_tests {
    use super::*;
    #[test]
    fn cover_urls_allow_any_host_and_port_but_keep_http_syntax() {
        for url in [
            "https://p1.cdn.example/a.jpg",
            "https://images.example/a.jpg",
            "https://fakecdn.example/a.jpg",
            "https://p1.cdn.example.evil/a.jpg",
            "https://user:secret@images.example/a.jpg",
            "https://images.example:444/a.jpg",
            "https://127.0.0.1/a.jpg",
            "https://other.example/a.jpg",
        ] {
            assert!(checked_url(url).is_ok());
            assert!(CoverImage::from(url).validate_adapter().is_ok());
        }
        for url in ["file:///a.jpg", "ftp://example.org/a.jpg"] {
            assert!(checked_url(url).is_err(), "{url}");
        }
        let long = format!("https://example.org/{}", "a".repeat(3000));
        assert!(checked_url(&long).is_ok());
        assert!(checked_url("https://localhost:8080/a").is_ok());
    }
}
