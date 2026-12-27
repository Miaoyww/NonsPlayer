use crate::model::AppResult;
use moka::future::Cache;
use serde_json::{json, Value};
use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};

type CacheKey = (u64, String, crate::music::identity::EntityRef);

pub struct SongService {
    generation: AtomicU64,
    pub(super) music: Arc<crate::music::service::MusicService>,
    cache: Cache<CacheKey, crate::music::identity::MusicTrack>,
}

impl SongService {
    pub(super) async fn account_credentials(&self, args: &Value) -> AppResult<Value> {
        use crate::music::{account::AccountAccess, adapter::RequestContext, identity::SourceId};
        use base64::Engine;
        let source: SourceId =
            serde_json::from_value(args.get("source").ok_or("缺少账号来源")?.clone())
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "plugins.accounts.read_credentials.parse_source",
                        error,
                    );
                })
                .map_err(|_| "账号来源无效")?;
        let stamp = self
            .music
            .adapters
            .stamp(&source)
            .map_err(|e| e.to_string())?;
        let scope = self
            .music
            .adapters
            .cache_identity(&source)
            .map_err(|e| e.to_string())?;
        if args
            .get("scope")
            .and_then(Value::as_str)
            .is_some_and(|expected| expected != scope)
        {
            return Err("账号上下文已变化".into());
        }
        let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0);
        let length = args.get("length").and_then(Value::as_u64).unwrap_or(4096);
        if offset > 65536 || length == 0 || length > 4096 {
            return Err("凭据读取范围无效".into());
        }
        let accounts = self.music.accounts.as_ref().ok_or("账号管理不可用")?;
        let context = RequestContext {
            session: stamp.0.clone(),
            adapter_generation: stamp.1,
            deadline: None,
            cancellation: Default::default(),
        };
        let credential = accounts
            .blocking(move |accounts| {
                if context.session.account.is_some() {
                    accounts.scoped_access(&context)?.read(&context).map(Some)
                } else {
                    Ok(None)
                }
            })
            .await
            .map_err(|e| e.to_string())?;
        if self
            .music
            .adapters
            .stamp(&source)
            .map_err(|e| e.to_string())?
            != stamp
        {
            return Err("账号或来源状态已变化".into());
        }
        let bytes = credential
            .as_ref()
            .map(|value| value.expose())
            .unwrap_or_default();
        if offset as usize > bytes.len() {
            return Err("凭据读取范围无效".into());
        }
        let data = &bytes[offset as usize..bytes.len().min(offset as usize + length as usize)];
        Ok(
            json!({"data":base64::engine::general_purpose::STANDARD.encode(data),"offset":offset,"total":bytes.len(),"generation":stamp.0.generation,"scope":scope}),
        )
    }

    pub fn new(music: Arc<crate::music::service::MusicService>) -> Self {
        Self {
            music,
            generation: AtomicU64::new(0),
            cache: Cache::builder()
                .max_capacity(128)
                .time_to_live(Duration::from_secs(600))
                .build(),
        }
    }

    pub fn invalidate(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.cache.invalidate_all();
    }

    pub async fn read_track(
        &self,
        reference: &crate::music::identity::EntityRef,
    ) -> AppResult<crate::music::identity::MusicTrack> {
        let stamp = self
            .music
            .adapters
            .cache_identity(&reference.source)
            .map_err(|e| e.to_string())?;
        let generation = self.generation.load(Ordering::SeqCst);
        let key = (generation, stamp.clone(), reference.clone());
        let music = self.music.clone();
        let req_ref = reference.clone();
        let track = self
            .cache
            .try_get_with(key.clone(), async move {
                music
                    .adapters
                    .read_track(&req_ref)
                    .await
                    .map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())?;
        // Ensure account/generation didn't change while the fetch was in flight.
        if generation != self.generation.load(Ordering::SeqCst)
            || stamp
                != self
                    .music
                    .adapters
                    .cache_identity(&reference.source)
                    .map_err(|e| e.to_string())?
        {
            self.cache.invalidate(&key).await;
            return Err("账号状态已变化".into());
        }
        Ok(track)
    }

    pub async fn clear(&self) {
        self.invalidate();
        self.cache.run_pending_tasks().await;
    }

    pub async fn cache_status(&self) -> AppResult<crate::infrastructure::other_cache::Usage> {
        let generation = self.generation.load(Ordering::SeqCst);
        let mut usage = crate::infrastructure::other_cache::Usage::default();
        for (key, track) in self.cache.iter() {
            let (entry_generation, stamp, reference) = &*key;
            if *entry_generation != generation {
                continue;
            }
            usage.entries += 1;
            usage.used_bytes += serde_json::to_vec(&(reference, stamp, &track))
                .map_err(|error| error.to_string())?
                .len() as u64;
        }
        Ok(usage)
    }
}
