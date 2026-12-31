/// Semantic interpretation of the wire login/connection progress codes
/// (`803` = confirmed, `800` = expired) retained for already-compiled adapters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChallengeProgress {
    Confirmed,
    Expired,
    Other,
}

impl ChallengeProgress {
    pub(crate) fn from_code(code: impl Into<i64>) -> Self {
        match code.into() {
            803 => Self::Confirmed,
            800 => Self::Expired,
            _ => Self::Other,
        }
    }
    pub(crate) fn is_confirmed(code: impl Into<i64>) -> bool {
        Self::from_code(code) == Self::Confirmed
    }
    pub(crate) fn is_expired(code: impl Into<i64>) -> bool {
        Self::from_code(code) == Self::Expired
    }
    pub(crate) fn is_terminal(code: impl Into<i64>) -> bool {
        matches!(Self::from_code(code), Self::Confirmed | Self::Expired)
    }
}

use super::*;

impl AdapterManager {
    pub fn descriptors(&self) -> MusicResult<Vec<SourceDescriptor>> {
        Ok(self
            .entries
            .lock()
            .inspect_err(|error| {
                crate::infrastructure::diagnostics::warn("music.descriptors_lock", error);
            })
            .map_err(|_| ErrorCode::Internal)?
            .values()
            .map(|e| e.adapter.descriptor().clone())
            .collect())
    }
    pub async fn business(
        &self,
        source: &SourceId,
        request: &super::super::business::BusinessRequest,
    ) -> MusicResult<super::super::business::BusinessResponse> {
        self.business_call(source, request, true).await
    }
    pub(crate) async fn business_raw(
        &self,
        source: &SourceId,
        request: &super::super::business::BusinessRequest,
    ) -> MusicResult<super::super::business::BusinessResponse> {
        self.business_call(source, request, false).await
    }
    async fn business_call(
        &self,
        source: &SourceId,
        request: &super::super::business::BusinessRequest,
        rewrite_covers: bool,
    ) -> MusicResult<super::super::business::BusinessResponse> {
        self.observe(source.as_str(), request.operation(), async {
            let entry = self.entry(source)?;
            let context = Self::context(&entry);
            if request.is_write() {
                return self
                    .business_inner(&entry, &context, source, request, rewrite_covers)
                    .await;
            }
            self.run(
                &entry,
                &context,
                retry::rate_limited_or(
                    || self.business_inner(&entry, &context, source, request, rewrite_covers),
                    |response| matches!(response,
                        super::super::business::BusinessResponse::Summary(summary)
                        if summary.liked_error.as_ref().is_some_and(|error| error.code == ErrorCode::RateLimited)
                    ),
                ),
            )
            .await
        })
        .await
    }
    async fn business_inner(
        &self,
        entry: &Entry,
        context: &RequestContext,
        source: &SourceId,
        request: &super::super::business::BusinessRequest,
        rewrite_covers: bool,
    ) -> MusicResult<super::super::business::BusinessResponse> {
        use super::super::business::*;
        request.validate(source)?;
        entry.check(context)?;
        if !request.supported_by(&entry.adapter.descriptor().capabilities) {
            return Err(ErrorCode::Unsupported.into());
        }
        if request.requires_account() && context.session.account.is_none() {
            return Err(ErrorCode::Unauthenticated.into());
        }
        let _permit = entry
            .admit(&entry.reads, context, "music.business_read_admission")
            .await?;
        let revision = entry.revision.load(Ordering::Acquire);
        let scope = format!("{}-{revision}", cursor_scope(request, context)?);
        let internal = decode_cursor(request, &scope)?;
        let mut result = self
            .run(entry, context, entry.adapter.business(&internal, context))
            .await?;
        Self::probe_library_collections(source, request, &result);
        Self::probe_playlist_tracks(source, request, &result);
        result.validate(request, source)?;
        if rewrite_covers {
            self.rewrite_business_covers(&mut result, source, context);
        }
        if let BusinessResponse::Summary(summary) = &result {
            if context.session.account.as_ref() != Some(&summary.account.reference.id) {
                return Err(ErrorCode::InvalidData.into());
            }
        }
        if !request.is_write() && entry.revision.load(Ordering::Acquire) != revision {
            return Err(ErrorCode::StaleContext.into());
        }
        match &mut result {
            BusinessResponse::Tracks(p) => encode_cursor(&mut p.page.next_cursor, &scope)?,
            BusinessResponse::Entities(p) => encode_cursor(&mut p.next_cursor, &scope)?,
            BusinessResponse::FavoritesPage(p) => encode_cursor(&mut p.next_cursor, &scope)?,
            _ => (),
        }
        entry.check(context)?;
        if request.is_write() {
            entry.revision.fetch_add(1, Ordering::AcqRel);
        }
        Ok(result)
    }
    pub(super) fn probe_library_collections(
        source: &SourceId,
        request: &super::super::business::BusinessRequest,
        result: &super::super::business::BusinessResponse,
    ) {
        let super::super::business::BusinessRequest::LibraryCollections {
            kind,
            filter,
            page: request_page,
        } = request
        else {
            return;
        };
        let super::super::business::BusinessResponse::Entities(response_page) = result else {
            return;
        };
        let kind = match kind {
            EntityKind::Track => "track",
            EntityKind::Playlist => "playlist",
            EntityKind::Album => "album",
            EntityKind::Artist => "artist",
        };
        let filter = match filter.as_str() {
            "all" | "mine" | "liked" | "created" | "collected" => filter.as_str(),
            _ => "other",
        };
        log::info!(
            target: "nons::music",
            "source={} operation=libraryCollections stage=adapter_response kind={} filter={} limit={} cursor_present={} items={} next_cursor_present={}",
            crate::infrastructure::diagnostics::field(source.as_str()),
            kind,
            filter,
            request_page.limit,
            request_page.cursor.is_some(),
            response_page.items.len(),
            response_page.next_cursor.is_some(),
        );
    }
    pub(super) fn probe_playlist_tracks(
        source: &SourceId,
        request: &super::super::business::BusinessRequest,
        result: &super::super::business::BusinessResponse,
    ) {
        let super::super::business::BusinessRequest::Tracks {
            entity,
            page: request_page,
        } = request
        else {
            return;
        };
        if entity.kind != EntityKind::Playlist {
            return;
        }
        let super::super::business::BusinessResponse::Tracks(response_page) = result else {
            return;
        };
        log::info!(
            target: "nons::music",
            "source={} operation=tracks stage=adapter_response kind=playlist limit={} cursor_present={} items={} total_present={} total={:?} next_cursor_present={}",
            crate::infrastructure::diagnostics::field(source.as_str()),
            request_page.limit,
            request_page.cursor.is_some(),
            response_page.page.items.len(),
            response_page.total.is_some(),
            response_page.total,
            response_page.page.next_cursor.is_some(),
        );
    }
    pub async fn account(
        &self,
        source: &SourceId,
        request: &super::super::business::AccountRequest,
        accounts: &Arc<super::super::accounts::AccountManager>,
    ) -> MusicResult<super::super::business::AccountPresentation> {
        use super::super::business::AccountRequest;
        let operation = match request {
            AccountRequest::BeginLogin { .. } => "beginLogin",
            AccountRequest::PollLogin { .. } => "pollLogin",
            AccountRequest::Profile => "profile",
            AccountRequest::Logout => "logout",
        };
        self.observe(
            source.as_str(),
            operation,
            self.account_inner(source, request, accounts),
        )
        .await
    }
    pub async fn connection(
        &self,
        source: &SourceId,
        request: &ConnectionRequest,
        accounts: &Arc<super::super::accounts::AccountManager>,
    ) -> MusicResult<ConnectionPresentation> {
        let entry = self.entry(source)?;
        let context = Self::context(&entry);
        entry.check(&context)?;
        let methods = entry.adapter.connection_methods();
        if methods.is_empty() {
            return Err(ErrorCode::Unsupported.into());
        }
        if let ConnectionRequest::Begin {
            method: Some(method),
        } = request
        {
            if !methods.iter().any(|candidate| &candidate.id == method) {
                return Err(ErrorCode::Unsupported.into());
            }
        }
        if let ConnectionRequest::Submit { values, .. } = request {
            if values.len() > 16
                || values.iter().any(|(key, value)| {
                    key.is_empty()
                        || key.len() > 64
                        || !key
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
                        || value.len() > 4096
                })
            {
                return Err(ErrorCode::InvalidData.into());
            }
        }
        if let ConnectionRequest::Submit { key, .. } | ConnectionRequest::Poll { key } = request {
            let mut challenges = entry
                .login_challenges
                .lock()
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "music.connection_challenge_lock",
                        error,
                    );
                })
                .map_err(|_| ErrorCode::Internal)?;
            challenges.retain(|key, (_, _, expires)| {
                let valid = Instant::now() < *expires;
                if !valid {
                    log::info!(
                        target: "nons::adapter",
                        "source={} operation=music.connection_challenge reason=expired",
                        source.as_str()
                    );
                    entry.adapter.cancel_login(key);
                }
                valid
            });
            let Some((session, generation, _)) = challenges.get(key) else {
                log::info!(
                    target: "nons::adapter",
                    "source={} operation=music.connection_challenge reason=missing",
                    source.as_str()
                );
                return Err(ErrorCode::StaleContext.into());
            };
            if session != &context.session || *generation != context.adapter_generation {
                log::info!(
                    target: "nons::adapter",
                    "source={} operation=music.connection_challenge reason=session_mismatch",
                    source.as_str()
                );
                return Err(ErrorCode::StaleContext.into());
            }
        }
        let _permit = entry
            .admit(&entry.accounts, &context, "music.connection_admission")
            .await?;
        let outcome = self
            .run(
                &entry,
                &context,
                entry.adapter.connection(request, &context),
            )
            .await?;
        entry.check(&context)?;
        outcome.presentation.validate()?;
        if outcome
            .credential
            .as_ref()
            .is_some_and(|(record, _)| record.avatar.validate_adapter().is_err())
        {
            return Err(ErrorCode::InvalidData.into());
        }
        let valid = match (request, &outcome.presentation) {
            (ConnectionRequest::Begin { .. }, ConnectionPresentation::Challenge { .. })
            | (ConnectionRequest::Begin { .. }, ConnectionPresentation::Form { .. }) => {
                outcome.credential.is_none()
            }
            (
                ConnectionRequest::Submit { .. } | ConnectionRequest::Poll { .. },
                ConnectionPresentation::Challenge { .. },
            )
            | (
                ConnectionRequest::Submit { .. } | ConnectionRequest::Poll { .. },
                ConnectionPresentation::Form { .. },
            ) => outcome.credential.is_none(),
            (
                ConnectionRequest::Submit { .. } | ConnectionRequest::Poll { .. },
                ConnectionPresentation::Progress { code, .. },
            ) => ChallengeProgress::is_confirmed(*code) == outcome.credential.is_some(),
            _ => false,
        };
        if !valid {
            return Err(ErrorCode::InvalidData.into());
        }
        if let (
            ConnectionRequest::Submit { key: expected, .. }
            | ConnectionRequest::Poll { key: expected },
            Some(key),
        ) = (
            request,
            match &outcome.presentation {
                ConnectionPresentation::Challenge { key, .. }
                | ConnectionPresentation::Form { key, .. } => Some(key),
                ConnectionPresentation::Progress { .. } => None,
            },
        ) {
            if expected != key {
                entry.adapter.cancel_login(key);
                return Err(ErrorCode::InvalidData.into());
            }
        }
        if let Some(key) = match &outcome.presentation {
            ConnectionPresentation::Challenge { key, .. }
            | ConnectionPresentation::Form { key, .. } => Some(key),
            ConnectionPresentation::Progress { .. } => None,
        } {
            let mut challenges = entry
                .login_challenges
                .lock()
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "music.connection_challenge_insert_lock",
                        error,
                    );
                })
                .map_err(|_| ErrorCode::Internal)?;
            challenges.retain(|key, (_, _, expires)| {
                let valid = Instant::now() < *expires;
                if !valid {
                    entry.adapter.cancel_login(key);
                }
                valid
            });
            if challenges.len() >= 4 && !challenges.contains_key(key) {
                log::warn!(
                    target: "nons::adapter",
                    "source={} operation=music.connection_challenges reason=capacity_limit active={}",
                    source.as_str(),
                    challenges.len()
                );
                entry.adapter.cancel_login(key);
                return Err(ErrorCode::RateLimited.into());
            }
            challenges.insert(
                key.to_owned(),
                (
                    context.session.clone(),
                    context.adapter_generation,
                    Instant::now() + Duration::from_secs(180),
                ),
            );
        }
        if let Some((record, credential)) = outcome.credential {
            let worker = accounts.clone();
            let mutation_context = context.clone();
            let connection_entry = entry.clone();
            let login_key = match request {
                ConnectionRequest::Submit { key, .. } | ConnectionRequest::Poll { key } => {
                    Some(key.clone())
                }
                ConnectionRequest::Begin { .. } => None,
            };
            worker
                .blocking(move |accounts| {
                    let challenges = connection_entry
                        .login_challenges
                        .lock()
                        .inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "music.connection_publication_check_lock",
                                error,
                            );
                        })
                        .map_err(|_| ErrorCode::Internal)?;
                    if login_key
                        .as_ref()
                        .is_some_and(|key| !challenges.contains_key(key))
                    {
                        return Err(ErrorCode::Cancelled.into());
                    }
                    accounts.accept_context(&mutation_context, record, credential)
                })
                .await?;
        }
        if let ConnectionRequest::Submit { key, .. } | ConnectionRequest::Poll { key } = request {
            if matches!(
                outcome.presentation,
                ConnectionPresentation::Progress { code, .. }
                    if ChallengeProgress::is_terminal(code)
            ) {
                entry
                    .login_challenges
                    .lock()
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "music.connection_publication_cleanup_lock",
                            error,
                        );
                    })
                    .map_err(|_| ErrorCode::Internal)?
                    .remove(key);
                entry.adapter.cancel_login(key);
            }
        }
        Ok(outcome.presentation)
    }
    async fn account_inner(
        &self,
        source: &SourceId,
        request: &super::super::business::AccountRequest,
        accounts: &Arc<super::super::accounts::AccountManager>,
    ) -> MusicResult<super::super::business::AccountPresentation> {
        use super::super::business::*;
        let entry = self.entry(source)?;
        let context = Self::context(&entry);
        entry.check(&context)?;
        let _permit = entry
            .admit(&entry.accounts, &context, "music.account_admission")
            .await?;
        if !entry
            .adapter
            .descriptor()
            .capabilities
            .contains(&Capability::Account)
        {
            return Err(ErrorCode::Unsupported.into());
        }
        if let AccountRequest::PollLogin { key } = request {
            // A challenge is meaningful only within this account and adapter generation.
            let mut challenges = entry
                .login_challenges
                .lock()
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "music.login_challenge_insert_lock",
                        error,
                    );
                })
                .map_err(|_| ErrorCode::Internal)?;
            challenges.retain(|key, (_, _, expires)| {
                let valid = Instant::now() < *expires;
                if !valid {
                    log::info!(
                        target: "nons::adapter",
                        "source={} operation=music.login_challenge reason=expired",
                        source.as_str()
                    );
                    entry.adapter.cancel_login(key);
                }
                valid
            });
            let Some((session, generation, _)) = challenges.get(key) else {
                log::info!(
                    target: "nons::adapter",
                    "source={} operation=music.login_challenge reason=missing",
                    source.as_str()
                );
                return Err(ErrorCode::StaleContext.into());
            };
            if session != &context.session || *generation != context.adapter_generation {
                log::info!(
                    target: "nons::adapter",
                    "source={} operation=music.login_challenge reason=session_mismatch",
                    source.as_str()
                );
                return Err(ErrorCode::StaleContext.into());
            }
        }
        if let AccountRequest::BeginLogin {
            method: Some(method),
        } = request
        {
            if !entry
                .adapter
                .descriptor()
                .login_methods
                .iter()
                .any(|candidate| &candidate.id == method)
            {
                return Err(ErrorCode::Unsupported.into());
            }
        }
        if matches!(request, AccountRequest::BeginLogin { .. }) {
            let mut challenges = entry
                .login_challenges
                .lock()
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "music.login_challenge_check_lock",
                        error,
                    );
                })
                .map_err(|_| ErrorCode::Internal)?;
            challenges.retain(|key, (_, _, expires)| {
                let valid = Instant::now() < *expires;
                if !valid {
                    entry.adapter.cancel_login(key);
                }
                valid
            });
            if challenges.len() >= 4 {
                return Err(ErrorCode::RateLimited.into());
            }
        }
        if matches!(request, AccountRequest::BeginLogin { .. }) {
            const LOGIN_CREATE_INTERVAL: Duration = Duration::from_secs(3);
            let mut created = entry
                .login_created
                .lock()
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("music.login_create_lock", error);
                })
                .map_err(|_| ErrorCode::Internal)?;
            if let Some(previous) = *created {
                let elapsed = previous.elapsed();
                if elapsed < LOGIN_CREATE_INTERVAL {
                    return Err(crate::music::MusicError {
                        code: ErrorCode::RateLimited,
                        retry_after_ms: Some((LOGIN_CREATE_INTERVAL - elapsed).as_millis() as u64),
                    });
                }
            }
            *created = Some(Instant::now());
        }
        if matches!(request, AccountRequest::Logout) {
            // Deselect locally. A platform logout could revoke the saved credential,
            // preventing the user from selecting this account again.
            entry.check(&context)?;
            let worker = accounts.clone();
            let expected = context.session.clone();
            let local_error = worker
                .blocking(move |accounts| accounts.clear_expected(&expected))
                .await
                .err();
            let local_cleared = accounts.session(source) != context.session
                && accounts.session(source).account.is_none();
            if !local_cleared {
                return Ok(AccountPresentation::Logout(LogoutReport {
                    local_cleared,
                    local_error,
                    remote_error: None,
                }));
            }
            return Ok(AccountPresentation::Logout(LogoutReport {
                local_cleared,
                local_error,
                remote_error: None,
            }));
        }
        let outcome = self
            .run(&entry, &context, entry.adapter.account(request, &context))
            .await?;
        entry.check(&context)?;
        if let AccountPresentation::Profile(Some(record)) = &outcome.presentation {
            record.avatar.validate_adapter()?;
        }
        if let Some((record, _)) = &outcome.credential {
            record.avatar.validate_adapter()?;
        }
        let valid = match (request, &outcome.presentation) {
            (AccountRequest::BeginLogin { .. }, AccountPresentation::Challenge { key, image }) => {
                !key.is_empty()
                    && key.len() <= 256
                    && image.len() <= 64 * 1024
                    && outcome.credential.is_none()
            }
            (AccountRequest::PollLogin { .. }, AccountPresentation::Progress { code, .. }) => {
                ChallengeProgress::is_confirmed(*code) == outcome.credential.is_some()
            }
            (AccountRequest::Profile, AccountPresentation::Profile(record)) => {
                record.as_ref().is_none_or(|r| {
                    &r.reference.source == source
                        && (context.session.account.is_none()
                            || context.session.account.as_ref() == Some(&r.reference.id))
                })
            }
            _ => false,
        };
        if !valid {
            return Err(ErrorCode::InvalidData.into());
        }
        if let AccountPresentation::Challenge { key, .. } = &outcome.presentation {
            let mut challenges = entry
                .login_challenges
                .lock()
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn(
                        "music.login_challenge_remove_lock",
                        error,
                    );
                })
                .map_err(|_| ErrorCode::Internal)?;
            challenges.retain(|key, (_, _, expires)| {
                let valid = Instant::now() < *expires;
                if !valid {
                    entry.adapter.cancel_login(key);
                }
                valid
            });
            if challenges.len() >= 4 {
                entry.adapter.cancel_login(key);
                return Err(ErrorCode::RateLimited.into());
            }
            challenges.insert(
                key.clone(),
                (
                    context.session.clone(),
                    context.adapter_generation,
                    Instant::now() + Duration::from_secs(180),
                ),
            );
        }
        if let Some((record, credential)) = outcome.credential {
            let worker = accounts.clone();
            let mutation_context = context.clone();
            let login_entry = entry.clone();
            let login_key = match request {
                AccountRequest::PollLogin { key } => Some(key.clone()),
                _ => None,
            };
            worker
                .blocking(move |accounts| {
                    // Cancellation also guards the backend persistence boundary, not
                    // only the WebUI callback. Keep the challenge locked until saved.
                    let challenges = login_entry
                        .login_challenges
                        .lock()
                        .inspect_err(|error| {
                            crate::infrastructure::diagnostics::warn(
                                "music.login_publication_check_lock",
                                error,
                            );
                        })
                        .map_err(|_| ErrorCode::Internal)?;
                    if login_key
                        .as_ref()
                        .is_some_and(|key| !challenges.contains_key(key))
                    {
                        return Err(ErrorCode::Cancelled.into());
                    }
                    accounts.accept_context(&mutation_context, record, credential)
                })
                .await?;
        } else if matches!(outcome.presentation, AccountPresentation::Profile(None))
            && context.session.account.is_some()
        {
            let expected = context.session.clone();
            accounts
                .blocking(move |accounts| accounts.invalidate(&expected))
                .await?;
        }
        if let AccountRequest::PollLogin { key } = request {
            if matches!(
                outcome.presentation,
                AccountPresentation::Progress { code, .. }
                    if ChallengeProgress::is_terminal(code)
            ) {
                entry
                    .login_challenges
                    .lock()
                    .inspect_err(|error| {
                        crate::infrastructure::diagnostics::warn(
                            "music.login_publication_cleanup_lock",
                            error,
                        );
                    })
                    .map_err(|_| ErrorCode::Internal)?
                    .remove(key);
                entry.adapter.cancel_login(key);
            }
        }
        Ok(outcome.presentation)
    }
    pub async fn read_track(&self, reference: &EntityRef) -> MusicResult<MusicTrack> {
        self.read_track_call(reference, true).await
    }
    pub(crate) async fn read_track_raw(&self, reference: &EntityRef) -> MusicResult<MusicTrack> {
        self.read_track_call(reference, false).await
    }
    async fn read_track_call(
        &self,
        reference: &EntityRef,
        rewrite_covers: bool,
    ) -> MusicResult<MusicTrack> {
        self.observe(reference.source.as_str(), "readTrack", async {
            let entry = self.entry(&reference.source)?;
            let context = Self::context(&entry);
            self.run(
                &entry,
                &context,
                retry::rate_limited(|| {
                    self.read_track_inner(&entry, &context, reference, rewrite_covers)
                }),
            )
            .await
        })
        .await
    }
    async fn read_track_inner(
        &self,
        entry: &Entry,
        original: &RequestContext,
        reference: &EntityRef,
        rewrite_covers: bool,
    ) -> MusicResult<MusicTrack> {
        let context = original.clone();
        entry.check(&context)?;
        context.check_reference(reference)?;
        let _permit = entry
            .admit(&entry.reads, &context, "music.track_read_admission")
            .await?;
        let mut track = self
            .run(
                entry,
                &context,
                entry.adapter.read_track(reference, &context),
            )
            .await?;
        track.validate(reference)?;
        track.cover.validate_adapter()?;
        if rewrite_covers {
            track.cover = self.cover_handles.rewrite_cover(
                track.cover,
                &reference.source,
                context.session.account.as_ref(),
                context.session.generation,
            );
        }
        entry.check(&context)?;
        Ok(track)
    }
}

fn cursor_scope(
    request: &super::super::business::BusinessRequest,
    context: &RequestContext,
) -> MusicResult<String> {
    use sha2::{Digest, Sha256};
    let mut value = serde_json::to_value(request)
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("music.cursor_request_encode", error);
        })
        .map_err(|_| ErrorCode::InvalidData)?;
    if let Some(page) = value.get_mut("page") {
        page["cursor"] = serde_json::Value::Null;
    }
    let bytes = serde_json::to_vec(&(
        value,
        &context.session.source,
        &context.session.account,
        context.session.generation,
        context.adapter_generation,
    ))
    .inspect_err(|error| {
        crate::infrastructure::diagnostics::warn("music.cursor_scope_encode", error);
    })
    .map_err(|_| ErrorCode::InvalidData)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}
fn decode_cursor(
    request: &super::super::business::BusinessRequest,
    scope: &str,
) -> MusicResult<super::super::business::BusinessRequest> {
    let mut value = serde_json::to_value(request)
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("music.cursor_restore_request_encode", error);
        })
        .map_err(|_| ErrorCode::InvalidData)?;
    if let Some(page) = value.get_mut("page") {
        if let Some(cursor) = page["cursor"].as_str() {
            let (binding, raw): (String, String) = serde_json::from_str(cursor)
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("music.cursor_envelope_decode", error);
                })
                .map_err(|_| ErrorCode::InvalidData)?;
            if binding != scope {
                return Err(ErrorCode::StaleContext.into());
            }
            page["cursor"] = serde_json::Value::String(raw);
        }
    }
    serde_json::from_value(value)
        .inspect_err(|error| {
            crate::infrastructure::diagnostics::warn("music.cursor_request_decode", error);
        })
        .map_err(|_| ErrorCode::InvalidData.into())
}
pub(super) fn encode_cursor(cursor: &mut Option<Cursor>, scope: &str) -> MusicResult<()> {
    if let Some(raw) = cursor.take() {
        *cursor = Some(Cursor::try_from(
            serde_json::to_string(&(scope, raw.as_str()))
                .inspect_err(|error| {
                    crate::infrastructure::diagnostics::warn("music.cursor_envelope_encode", error);
                })
                .map_err(|_| ErrorCode::InvalidData)?,
        )?);
    }
    Ok(())
}
