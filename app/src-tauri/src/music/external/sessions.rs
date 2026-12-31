//! Bounded persistent Components for login only; ordinary reads keep fresh Stores.
use super::*;
use crate::music::business::{AccountOutcome, AccountPresentation, AccountRequest};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Sessions {
    slots: Mutex<HashMap<String, Arc<Slot>>>,
}
pub(super) struct Slot {
    runtime: tokio::sync::Mutex<pool::AdapterRuntime>,
    host: Arc<host::Context>,
    interrupt: Arc<AtomicBool>,
    template: RequestContext,
    expires: Instant,
    pub(super) closed: AtomicBool,
}
impl Slot {
    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.interrupt.store(true, Ordering::Release);
        self.host.deactivate();
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        self.close();
    }
}
impl Sessions {
    pub(super) fn is_empty(&self) -> bool {
        self.slots.lock().is_ok_and(|slots| slots.is_empty())
    }
    pub fn cancel(&self, key: &str) {
        if let Ok(mut slots) = (self.slots.lock()).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("adapter.login_cancel_lock", error);
        }) {
            if let Some(slot) = slots.remove(key) {
                slot.close();
            }
        }
    }
    pub(super) fn cancel_if_same(&self, key: &str, slot: &Arc<Slot>) {
        if let Ok(mut slots) = (self.slots.lock()).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("adapter.login_cancel_lock", error);
        }) {
            if slots
                .get(key)
                .is_some_and(|current| Arc::ptr_eq(current, slot))
            {
                if let Some(removed) = slots.remove(key) {
                    removed.close();
                }
            }
        }
    }
    pub fn revoke(&self) {
        if let Ok(mut slots) = (self.slots.lock()).inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("adapter.login_revoke_lock", error);
        }) {
            for slot in slots.values() {
                slot.close();
            }
            slots.clear();
        }
    }
    pub(super) fn get(&self, key: &str) -> MusicResult<Arc<Slot>> {
        self.slots
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("adapter.login_lookup_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?
            .get(key)
            .cloned()
            .ok_or_else(|| ErrorCode::StaleContext.into())
    }
    fn insert(self: &Arc<Self>, source: &str, key: String, slot: Slot) -> MusicResult<()> {
        let slot = Arc::new(slot);
        let replaced = {
            let mut slots = self.slots.lock().map_err(|error| {
                log::error!(target: "nons::adapter", "runtime_failure reason={error}");
                ErrorCode::Internal
            })?;
            let now = Instant::now();
            slots.retain(|_, existing| {
                let active = !existing.closed.load(Ordering::Acquire) && now < existing.expires;
                if !active {
                    existing.close();
                }
                active
            });
            if !slots.contains_key(&key) && slots.len() >= 4 {
                log::warn!(
                    target: "nons::adapter",
                    "source={source} operation=login.session_insert reason=capacity_limit active={}",
                    slots.len()
                );
                return Err(ErrorCode::RateLimited.into());
            }
            slots.insert(key.clone(), slot.clone())
        };
        if let Some(previous) = replaced {
            previous.close();
            log::info!(
                target: "nons::adapter",
                "source={source} operation=login.session_replace reason=duplicate_key"
            );
        } else {
            log::info!(
                target: "nons::adapter",
                "source={source} operation=login.session_insert"
            );
        }
        let weak = Arc::downgrade(&slot);
        let registry = Arc::downgrade(self);
        let source = source.to_owned();
        tokio::spawn(async move {
            let mut tick = Instant::now();
            let mut events_supported = true;
            loop {
                let Some(slot) = weak.upgrade() else {
                    break;
                };
                if slot.closed.load(Ordering::Acquire) || Instant::now() >= slot.expires {
                    break;
                }
                let context = slot.template.clone();
                if let Err(error) = slot.host.renew(context).and_then(|_| slot.host.check()) {
                    log::info!(target: "nons::adapter", "operation=login.renew reason={error}");
                    break;
                }
                if !events_supported {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
                let event = match slot.host.next_event(100).await {
                    Ok(event) => event,
                    Err(error) => {
                        if !slot.closed.load(Ordering::Acquire) && !slot.host.cancel.is_cancelled()
                        {
                            crate::infrastructure::diagnostics::warn("login.next_event", error);
                        }
                        break;
                    }
                };
                let should_tick =
                    tick.elapsed() >= Duration::from_secs(1) && slot.host.has_open_sockets().await;
                if event.is_some() || should_tick {
                    use base64::Engine as _;
                    let value = match event {
                        Some(runtime::host_io::Event::Binary(message)) => {
                            serde_json::json!({"kind":"binary","socket":message.socket,"data":base64::engine::general_purpose::STANDARD.encode(message.data)})
                        }
                        Some(runtime::host_io::Event::Closed(socket)) => {
                            serde_json::json!({"kind":"closed","socket":socket})
                        }
                        None => serde_json::json!({"kind":"tick"}),
                    };
                    tick = Instant::now();
                    let mut runtime = slot.runtime.lock().await;
                    let arguments = value.to_string();
                    tokio::select! {
                        result = runtime.call("runtime:event", &arguments) => {
                            match result.inspect_err(|error| { crate::infrastructure::diagnostics::warn("adapter.login_event_call", error); }).ok().and_then(|reply| serde_json::from_str::<Reply<serde_json::Value>>(&reply).inspect_err(|error| { crate::infrastructure::diagnostics::warn("adapter.login_event_reply_decode", error); }).ok()) {
                                Some(Reply::Ok(_)) => {},
                                Some(Reply::Error(error)) if error.code == ErrorCode::Unsupported => {
                                    crate::infrastructure::diagnostics::warn("login.runtime_event", error);
                                    events_supported = false;
                                },
                                Some(Reply::Error(error)) => {
                                    crate::infrastructure::diagnostics::warn("login.runtime_event", error);
                                    break;
                                },
                                _ => break,
                            }
                        },
                        _ = slot.host.cancel.cancelled() => break,
                    }
                }
            }
            if let Some(slot) = weak.upgrade() {
                log::info!(
                    target: "nons::adapter",
                    "source={source} operation=login.session_exit closed={} cancelled={} expired={}",
                    slot.closed.load(Ordering::Acquire),
                    slot.host.cancel.is_cancelled(),
                    Instant::now() >= slot.expires
                );
                slot.host.release().await;
                if let Some(registry) = registry.upgrade() {
                    registry.cancel_if_same(&key, &slot);
                }
            }
        });
        Ok(())
    }
}
impl ExternalAdapter {
    pub(super) async fn account_request(
        &self,
        request: &AccountRequest,
        context: &RequestContext,
    ) -> MusicResult<AccountOutcome> {
        let services = self.services.clone().ok_or(ErrorCode::Unsupported)?;
        match request {
            AccountRequest::BeginLogin { .. } => {
                let host = host::Context::new(services, context.clone(), true);
                let interrupt = Arc::new(AtomicBool::new(false));
                let mut runtime = self
                    .instantiate(host.clone(), Arc::clone(&interrupt))
                    .await?;
                // Each generic phase gets one invocation budget. The UI receives no
                // challenge until creation finishes; both phases share the same deadline.
                let preparation: Reply<()> = runtime
                    .call_typed("music.prepare-login", &self.arguments(request, context)?)
                    .await
                    .map_err(|error| {
                        log::error!(target: "nons::adapter", "login_preparation_failure reason={error}");
                        ErrorCode::Internal
                    })?;
                match preparation {
                    Reply::Ok(()) => {}
                    Reply::Error(error) => return Err(error),
                }
                let reply: Reply<AccountPresentation> = runtime
                    .call_typed("music.account", &self.arguments(request, context)?)
                    .await
                    .map_err(|error| {
                        log::error!(target: "nons::adapter", "runtime_failure reason={error}");
                        ErrorCode::Internal
                    })?;
                let presentation = match reply {
                    Reply::Ok(value) => value,
                    Reply::Error(error) => return Err(error),
                };
                let AccountPresentation::Challenge { key, .. } = &presentation else {
                    return Err(ErrorCode::InvalidData.into());
                };
                if key.is_empty() || key.len() > 256 {
                    return Err(ErrorCode::InvalidData.into());
                }
                let expires = Instant::now() + Duration::from_secs(180);
                self.sessions.insert(
                    self.descriptor.source.as_str(),
                    key.clone(),
                    Slot {
                        runtime: tokio::sync::Mutex::new(runtime),
                        host,
                        interrupt,
                        template: context.clone(),
                        expires,
                        closed: AtomicBool::new(false),
                    },
                )?;
                Ok(AccountOutcome {
                    presentation,
                    credential: None,
                })
            }
            AccountRequest::PollLogin { key } => {
                let slot = self.sessions.get(key).inspect_err(|error| {
                    if error.code == ErrorCode::StaleContext {
                        log::info!(
                            target: "nons::adapter",
                            "source={} operation=login.session_lookup reason=missing",
                            self.descriptor.source.as_str()
                        );
                    }
                })?;
                let closed = slot.closed.load(Ordering::Acquire);
                if closed || Instant::now() >= slot.expires {
                    log::info!(
                        target: "nons::adapter",
                        "source={} operation=login.session_lookup reason={}",
                        self.descriptor.source.as_str(),
                        if closed { "closed" } else { "expired" }
                    );
                    self.sessions.cancel_if_same(key, &slot);
                    return Err(ErrorCode::StaleContext.into());
                }
                slot.host
                    .renew(context.clone())
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "adapter.login_context_renew",
                            error,
                        );
                    })
                    .map_err(|_| ErrorCode::StaleContext)?;
                let mut runtime = slot.runtime.lock().await;
                let reply: Reply<AccountPresentation> = runtime
                    .call_typed("music.account", &self.arguments(request, context)?)
                    .await
                    .map_err(|error| {
                        log::error!(target: "nons::adapter", "runtime_failure reason={error}");
                        ErrorCode::Internal
                    })?;
                let presentation = match reply {
                    Reply::Ok(value) => value,
                    Reply::Error(error) => return Err(error),
                };
                let credential = if matches!(
                    presentation,
                    AccountPresentation::Progress { code, .. }
                        if crate::music::manager::ChallengeProgress::is_confirmed(code)
                ) {
                    let pending = slot.host.pending.lock().map_err(|error| {
                        log::error!(target: "nons::adapter", "runtime_failure reason={error}");
                        ErrorCode::Internal
                    })?;
                    let (record, credential) = pending.as_ref().ok_or(ErrorCode::InvalidData)?;
                    // Retain the challenge copy until AccountManager confirms persistence.
                    Some((
                        record.clone(),
                        crate::music::account::OpaqueCredential::new(credential.expose().to_vec())?,
                    ))
                } else {
                    None
                };
                if matches!(
                    presentation,
                    AccountPresentation::Progress { code, .. }
                        if crate::music::manager::ChallengeProgress::is_expired(code)
                ) {
                    self.sessions.cancel(key);
                }
                Ok(AccountOutcome {
                    presentation,
                    credential,
                })
            }
            AccountRequest::Profile => {
                let presentation = self
                    .invoke(
                        "music.account",
                        &self.arguments(request, context)?,
                        Some(context),
                    )
                    .await?;
                Ok(AccountOutcome {
                    presentation,
                    credential: None,
                })
            }
            AccountRequest::Logout => Err(ErrorCode::Unsupported.into()),
        }
    }

    pub(super) async fn connection_request(
        &self,
        request: &ConnectionRequest,
        context: &RequestContext,
    ) -> MusicResult<ConnectionOutcome> {
        let services = self.services.clone().ok_or(ErrorCode::Unsupported)?;
        match request {
            ConnectionRequest::Begin { .. } => {
                let host = host::Context::new(services, context.clone(), true);
                let interrupt = Arc::new(AtomicBool::new(false));
                let mut runtime = self
                    .instantiate(host.clone(), Arc::clone(&interrupt))
                    .await?;
                let reply: Reply<ConnectionPresentation> = runtime
                    .call_typed("music.connection", &self.arguments(request, context)?)
                    .await
                    .map_err(|error| {
                        log::error!(target: "nons::adapter", "runtime_failure reason={error}");
                        ErrorCode::Internal
                    })?;
                let presentation = match reply {
                    Reply::Ok(value) => value,
                    Reply::Error(error) => return Err(error),
                };
                presentation.validate()?;
                let key = match &presentation {
                    ConnectionPresentation::Challenge { key, .. }
                    | ConnectionPresentation::Form { key, .. } => key,
                    ConnectionPresentation::Progress { .. } => {
                        return Err(ErrorCode::InvalidData.into());
                    }
                };
                if key.is_empty() || key.len() > 256 {
                    return Err(ErrorCode::InvalidData.into());
                }
                let expires = Instant::now() + Duration::from_secs(180);
                self.sessions.insert(
                    self.descriptor.source.as_str(),
                    key.clone(),
                    Slot {
                        runtime: tokio::sync::Mutex::new(runtime),
                        host,
                        interrupt,
                        template: context.clone(),
                        expires,
                        closed: AtomicBool::new(false),
                    },
                )?;
                Ok(ConnectionOutcome {
                    presentation,
                    credential: None,
                })
            }
            ConnectionRequest::Submit { key, .. } | ConnectionRequest::Poll { key } => {
                let slot = self.sessions.get(key).inspect_err(|error| {
                    if error.code == ErrorCode::StaleContext {
                        log::info!(
                            target: "nons::adapter",
                            "source={} operation=connection.session_lookup reason=missing",
                            self.descriptor.source.as_str()
                        );
                    }
                })?;
                let closed = slot.closed.load(Ordering::Acquire);
                if closed || Instant::now() >= slot.expires {
                    log::info!(
                        target: "nons::adapter",
                        "source={} operation=connection.session_lookup reason={}",
                        self.descriptor.source.as_str(),
                        if closed { "closed" } else { "expired" }
                    );
                    self.sessions.cancel_if_same(key, &slot);
                    return Err(ErrorCode::StaleContext.into());
                }
                slot.host
                    .renew(context.clone())
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "adapter.connection_context_renew",
                            error,
                        );
                    })
                    .map_err(|_| ErrorCode::StaleContext)?;
                let mut runtime = slot.runtime.lock().await;
                let reply: Reply<ConnectionPresentation> = runtime
                    .call_typed("music.connection", &self.arguments(request, context)?)
                    .await
                    .map_err(|error| {
                        log::error!(target: "nons::adapter", "runtime_failure reason={error}");
                        ErrorCode::Internal
                    })?;
                let presentation = match reply {
                    Reply::Ok(value) => value,
                    Reply::Error(error) => return Err(error),
                };
                presentation.validate()?;
                let credential = if matches!(
                    presentation,
                    ConnectionPresentation::Progress { code, .. }
                        if crate::music::manager::ChallengeProgress::is_confirmed(code)
                ) {
                    let pending = slot.host.pending.lock().map_err(|error| {
                        log::error!(target: "nons::adapter", "runtime_failure reason={error}");
                        ErrorCode::Internal
                    })?;
                    let (record, credential) = pending.as_ref().ok_or(ErrorCode::InvalidData)?;
                    Some((
                        record.clone(),
                        crate::music::account::OpaqueCredential::new(credential.expose().to_vec())?,
                    ))
                } else {
                    None
                };
                if matches!(
                    presentation,
                    ConnectionPresentation::Progress { code, .. }
                        if crate::music::manager::ChallengeProgress::is_expired(code)
                ) {
                    self.sessions.cancel(key);
                }
                Ok(ConnectionOutcome {
                    presentation,
                    credential,
                })
            }
        }
    }
}
