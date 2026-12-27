use super::identity::{OpaqueId, SourceId};
use crate::storage::{CoverHandleRecord, Store};
use nons_music_adapter_sdk::cover::{is_host_cover_url, CoverImage, CoverSize, CoverVariants};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use uuid::Uuid;

const SCHEME: &str = "nons-cover";
const MAX_MEMORY_HANDLES: usize = 4_096;
const EVICT_BATCH: usize = 1_024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HostCoverHandle {
    pub(crate) source: SourceId,
    pub(crate) account: Option<OpaqueId>,
    pub(crate) session_generation: u64,
    pub(crate) reference: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CoverHandlePath {
    pub(crate) token: String,
    pub(crate) size: CoverSize,
}

#[derive(Default)]
pub(crate) struct CoverHandleRegistry {
    state: Mutex<RegistryState>,
}

struct CachedHandle {
    handle: HostCoverHandle,
    lookup: String,
    last_access: u64,
}

#[derive(Default)]
struct RegistryState {
    store: Option<Arc<Store>>,
    by_token: BTreeMap<String, CachedHandle>,
    by_lookup: BTreeMap<String, String>,
    access_seq: u64,
}

impl RegistryState {
    fn touch(&mut self, token: &str) -> Option<HostCoverHandle> {
        self.access_seq = self.access_seq.wrapping_add(1);
        let seq = self.access_seq;
        let entry = self.by_token.get_mut(token)?;
        entry.last_access = seq;
        Some(entry.handle.clone())
    }

    fn insert(&mut self, token: String, lookup: String, handle: HostCoverHandle) {
        if !self.by_token.contains_key(&token) && self.by_token.len() >= MAX_MEMORY_HANDLES {
            let mut order: Vec<(u64, String)> = self
                .by_token
                .iter()
                .map(|(k, v)| (v.last_access, k.clone()))
                .collect();
            let evict_count = EVICT_BATCH.min(order.len());
            if evict_count > 0 {
                order.select_nth_unstable_by_key(evict_count - 1, |(seq, _)| *seq);
                for (_, old_token) in order.into_iter().take(evict_count) {
                    if let Some(old) = self.by_token.remove(&old_token) {
                        self.by_lookup.remove(&old.lookup);
                    }
                }
            }
        }
        self.access_seq = self.access_seq.wrapping_add(1);
        let seq = self.access_seq;
        if let Some(previous) = self.by_token.insert(
            token.clone(),
            CachedHandle {
                handle,
                lookup: lookup.clone(),
                last_access: seq,
            },
        ) {
            if previous.lookup != lookup {
                self.by_lookup.remove(&previous.lookup);
            }
        }
        self.by_lookup.insert(lookup, token);
    }
}

fn size_slug(size: CoverSize) -> &'static str {
    match size {
        CoverSize::Small => "small",
        CoverSize::Normal => "normal",
        CoverSize::Large => "large",
        CoverSize::Exlarge => "exlarge",
        CoverSize::Original => "original",
    }
}

fn parse_size(value: &str) -> Option<CoverSize> {
    match value {
        "small" => Some(CoverSize::Small),
        "normal" => Some(CoverSize::Normal),
        "large" => Some(CoverSize::Large),
        "exlarge" => Some(CoverSize::Exlarge),
        "original" => Some(CoverSize::Original),
        _ => None,
    }
}

fn valid_token(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(crate) fn is_cover_handle(value: &str) -> bool {
    is_host_cover_url(value)
}

fn host_cover_url(size: CoverSize, token: &str) -> String {
    format!("{SCHEME}://cover/{}/{token}", size_slug(size))
}

pub(crate) fn parse_cover_handle(value: &str) -> Option<CoverHandlePath> {
    let parsed = url::Url::parse(value).ok()?;
    if parsed.scheme() != SCHEME || parsed.host_str()? != "cover" {
        return None;
    }
    let mut segments = parsed.path_segments()?;
    let size = parse_size(segments.next()?)?;
    let token = segments.next()?;
    if segments.next().is_some() || !valid_token(token) {
        return None;
    }
    Some(CoverHandlePath {
        token: token.to_owned(),
        size,
    })
}

pub(crate) fn parse_cover_handle_variants(cover: &CoverImage) -> Option<CoverHandlePath> {
    let CoverImage::Variants(variants) = cover else {
        return None;
    };
    let original = parse_cover_handle(&variants.original)?;
    let expected = [
        (CoverSize::Original, &variants.original),
        (CoverSize::Small, &variants.small),
        (CoverSize::Normal, &variants.normal),
        (CoverSize::Large, &variants.large),
        (CoverSize::Exlarge, &variants.exlarge),
    ];
    if original.size == CoverSize::Original
        && expected.iter().all(|(size, url)| {
            parse_cover_handle(url)
                .is_some_and(|parsed| parsed.size == *size && parsed.token == original.token)
        })
    {
        Some(original)
    } else {
        None
    }
}

pub(crate) fn contains_cover_handle(cover: &CoverImage) -> bool {
    match cover {
        CoverImage::Variants(variants) => [
            &variants.original,
            &variants.small,
            &variants.normal,
            &variants.large,
            &variants.exlarge,
        ]
        .iter()
        .any(|url| is_cover_handle(url)),
        CoverImage::Reference(_) => false,
    }
}

fn lookup_key(
    source: &SourceId,
    account: Option<&OpaqueId>,
    session_generation: u64,
    reference: &str,
) -> Option<String> {
    let value = serde_json::to_vec(&(
        source.as_str(),
        account.map(OpaqueId::as_str),
        session_generation,
        reference,
    ))
    .ok()?;
    Some(format!("{:x}", Sha256::digest(value)))
}

fn stored_record(
    source: &SourceId,
    account: Option<&OpaqueId>,
    session_generation: u64,
    reference: &str,
) -> Option<CoverHandleRecord> {
    Some(CoverHandleRecord {
        lookup_key: lookup_key(source, account, session_generation, reference)?,
        source: source.as_str().to_owned(),
        account: account.map(|value| value.as_str().to_owned()),
        session_generation: i64::try_from(session_generation).ok()?,
        reference: reference.to_owned(),
    })
}

fn handle_from_record(record: CoverHandleRecord) -> Option<HostCoverHandle> {
    let source = SourceId::try_from(record.source).ok()?;
    let account = record.account.map(OpaqueId::try_from).transpose().ok()?;
    let session_generation = u64::try_from(record.session_generation).ok()?;
    CoverImage::reference(record.reference.clone())
        .validate_adapter()
        .ok()?;
    Some(HostCoverHandle {
        source,
        account,
        session_generation,
        reference: record.reference,
    })
}

impl CoverHandleRegistry {
    pub(crate) fn attach_store(&self, store: Arc<Store>) {
        if let Ok(mut state) = self.state.lock().inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("music.cover_handle_store_lock", error);
        }) {
            state.store = Some(store);
        }
    }

    pub(crate) fn clear_memory(&self) {
        if let Ok(mut state) = self.state.lock().inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("music.cover_handle_clear_lock", error);
        }) {
            state.by_token.clear();
            state.by_lookup.clear();
        }
    }

    fn token_for(
        &self,
        source: &SourceId,
        account: Option<&OpaqueId>,
        session_generation: u64,
        reference: &str,
    ) -> Option<String> {
        let record = stored_record(source, account, session_generation, reference)?;
        let lookup = record.lookup_key.clone();
        let mut state = self
            .state
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.cover_handle_lock", error);
            })
            .ok()?;
        if let Some(token) = state.by_lookup.get(&lookup).cloned() {
            let _ = state.touch(&token);
            return Some(token);
        }
        if let Some(store) = state.store.clone() {
            match store.cover_handle_by_lookup(&lookup) {
                Ok(Some((token, saved))) if saved.lookup_key == lookup && valid_token(&token) => {
                    if let Some(handle) = handle_from_record(saved) {
                        state.insert(token.clone(), lookup, handle);
                        return Some(token);
                    }
                    crate::infrastructure::diagnostics::warn(
                        "music.cover_handle_load",
                        "stored cover handle is invalid",
                    );
                }
                Ok(_) => {}
                Err(error) => {
                    crate::infrastructure::diagnostics::warn("music.cover_handle_load", error);
                }
            }
        }
        let token = Uuid::new_v4().simple().to_string();
        let handle = HostCoverHandle {
            source: source.clone(),
            account: account.cloned(),
            session_generation,
            reference: reference.to_owned(),
        };
        state.insert(token.clone(), lookup, handle);
        if let Some(store) = &state.store {
            if let Err(error) = store.store_cover_handle(&token, &record) {
                crate::infrastructure::diagnostics::warn("music.cover_handle_save", error);
            }
        }
        Some(token)
    }

    pub(crate) fn rewrite_cover(
        &self,
        cover: CoverImage,
        source: &SourceId,
        account: Option<&OpaqueId>,
        session_generation: u64,
    ) -> CoverImage {
        let CoverImage::Reference(reference) = cover else {
            return cover;
        };
        let Some(token) = self.token_for(source, account, session_generation, &reference.reference)
        else {
            crate::infrastructure::diagnostics::warn(
                "music.cover_handle_create",
                "cover handle reference is not encodable",
            );
            return CoverImage::default();
        };
        CoverImage::Variants(CoverVariants {
            original: host_cover_url(CoverSize::Original, &token),
            small: host_cover_url(CoverSize::Small, &token),
            normal: host_cover_url(CoverSize::Normal, &token),
            large: host_cover_url(CoverSize::Large, &token),
            exlarge: host_cover_url(CoverSize::Exlarge, &token),
        })
    }

    pub(crate) fn resolve(&self, path: &CoverHandlePath) -> Option<HostCoverHandle> {
        let mut state = self
            .state
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.cover_handle_lock", error);
            })
            .ok()?;
        if let Some(handle) = state.touch(&path.token) {
            return Some(handle);
        }
        let store = state.store.clone()?;
        match store.cover_handle_by_token(&path.token) {
            Ok(Some(record)) if valid_token(&path.token) => {
                let lookup = record.lookup_key.clone();
                let handle = handle_from_record(record).or_else(|| {
                    crate::infrastructure::diagnostics::warn(
                        "music.cover_handle_load",
                        "stored cover handle is invalid",
                    );
                    None
                })?;
                state.insert(path.token.clone(), lookup, handle.clone());
                Some(handle)
            }
            Ok(_) => None,
            Err(error) => {
                crate::infrastructure::diagnostics::warn("music.cover_handle_load", error);
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> SourceId {
        SourceId::try_from("subsonic".to_owned()).unwrap()
    }

    #[test]
    fn host_cover_handles_are_opaque_and_cover_all_semantic_sizes() {
        let registry = CoverHandleRegistry::default();
        let account = OpaqueId::try_from("account / 1".to_owned()).unwrap();
        let cover = registry.rewrite_cover(
            CoverImage::reference("https://user:secret@example.test/art"),
            &source(),
            Some(&account),
            7,
        );
        for size in [
            CoverSize::Original,
            CoverSize::Small,
            CoverSize::Normal,
            CoverSize::Large,
            CoverSize::Exlarge,
        ] {
            let url = cover.url(size);
            assert!(is_cover_handle(url));
            assert!(!url.contains("secret"));
            assert!(!url.contains("account"));
            let parsed = parse_cover_handle(url).unwrap();
            assert_eq!(parsed.size, size);
            let handle = registry.resolve(&parsed).unwrap();
            assert_eq!(handle.source, source());
            assert_eq!(handle.account, Some(account.clone()));
            assert_eq!(handle.session_generation, 7);
            assert_eq!(handle.reference, "https://user:secret@example.test/art");
        }
    }

    #[test]
    fn session_changes_get_a_new_handle_and_malformed_handles_are_rejected() {
        let registry = CoverHandleRegistry::default();
        let first = registry.rewrite_cover(CoverImage::reference("al-1"), &source(), None, 1);
        let second = registry.rewrite_cover(CoverImage::reference("al-1"), &source(), None, 2);
        assert_ne!(
            parse_cover_handle(first.url(CoverSize::Normal))
                .unwrap()
                .token,
            parse_cover_handle(second.url(CoverSize::Normal))
                .unwrap()
                .token
        );
        assert!(parse_cover_handle("https://example.com/a.jpg").is_none());
        assert!(parse_cover_handle("nons-cover://subsonic/invalid/-/eA").is_none());
        assert!(parse_cover_handle("nons-cover://cover/small/not-a-token").is_none());
    }

    #[test]
    fn opaque_handles_survive_registry_restart_without_reencoding_the_reference() {
        let directory = crate::test_support::TestDir::new();
        let store = Arc::new(Store::open(&directory.0.join("handles.sqlite3")).unwrap());
        let first = CoverHandleRegistry::default();
        first.attach_store(store.clone());
        let cover = first.rewrite_cover(
            CoverImage::reference("private reference"),
            &source(),
            None,
            9,
        );
        let url = cover.url(CoverSize::Normal).to_owned();
        drop(first);

        let reopened = CoverHandleRegistry::default();
        reopened.attach_store(store);
        let parsed = parse_cover_handle(&url).unwrap();
        assert_eq!(
            reopened.resolve(&parsed).unwrap().reference,
            "private reference"
        );
        assert_eq!(
            reopened
                .rewrite_cover(
                    CoverImage::reference("private reference"),
                    &source(),
                    None,
                    9,
                )
                .url(CoverSize::Normal),
            url
        );
    }

    #[test]
    fn memory_registry_evicts_oldest_entries_and_clears_on_request() {
        let registry = CoverHandleRegistry::default();
        for i in 0..(MAX_MEMORY_HANDLES + 64) {
            let _ = registry.rewrite_cover(
                CoverImage::reference(format!("ref-{i}")),
                &source(),
                None,
                1,
            );
        }
        {
            let state = registry.state.lock().unwrap();
            assert!(state.by_token.len() <= MAX_MEMORY_HANDLES);
            assert_eq!(state.by_token.len(), state.by_lookup.len());
        }
        registry.clear_memory();
        let state = registry.state.lock().unwrap();
        assert!(state.by_token.is_empty());
        assert!(state.by_lookup.is_empty());
    }

    #[test]
    fn handle_variant_validation_rejects_mismatched_tokens_sizes_and_mixed_schemes() {
        let token = "0123456789abcdef0123456789abcdef";
        let other = "fedcba9876543210fedcba9876543210";
        let valid = CoverImage::Variants(CoverVariants {
            original: format!("nons-cover://cover/original/{token}"),
            small: format!("nons-cover://cover/small/{token}"),
            normal: format!("nons-cover://cover/normal/{token}"),
            large: format!("nons-cover://cover/large/{token}"),
            exlarge: format!("nons-cover://cover/exlarge/{token}"),
        });
        assert!(contains_cover_handle(&valid));
        assert_eq!(parse_cover_handle_variants(&valid).unwrap().token, token);
        assert!(!contains_cover_handle(&CoverImage::reference("private")));
        assert!(!contains_cover_handle(&CoverImage::from(
            "https://cdn.example/a.jpg"
        )));

        let mismatched = CoverImage::Variants(CoverVariants {
            original: format!("nons-cover://cover/original/{token}"),
            small: format!("nons-cover://cover/small/{other}"),
            normal: format!("nons-cover://cover/normal/{token}"),
            large: format!("nons-cover://cover/large/{token}"),
            exlarge: format!("nons-cover://cover/exlarge/{token}"),
        });
        assert!(contains_cover_handle(&mismatched));
        assert!(parse_cover_handle_variants(&mismatched).is_none());

        let wrong_size = CoverImage::Variants(CoverVariants {
            original: format!("nons-cover://cover/small/{token}"),
            small: format!("nons-cover://cover/small/{token}"),
            normal: format!("nons-cover://cover/normal/{token}"),
            large: format!("nons-cover://cover/large/{token}"),
            exlarge: format!("nons-cover://cover/exlarge/{token}"),
        });
        assert!(parse_cover_handle_variants(&wrong_size).is_none());

        let mixed = CoverImage::Variants(CoverVariants {
            original: "https://cdn.example/a.jpg".into(),
            small: format!("nons-cover://cover/small/{token}"),
            normal: "https://cdn.example/a.jpg".into(),
            large: "https://cdn.example/a.jpg".into(),
            exlarge: "https://cdn.example/a.jpg".into(),
        });
        assert!(contains_cover_handle(&mixed));
        assert!(parse_cover_handle_variants(&mixed).is_none());
    }
}
