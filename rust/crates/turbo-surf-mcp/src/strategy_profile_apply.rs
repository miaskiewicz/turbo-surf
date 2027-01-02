//! Isolated HTTP-only compatibility candidate. No guest code or shared writes.
use super::Session;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::time::SystemTime;
use turbo_surf_core::net::FetchOptions;
use turbo_surf_core::request_context::RequestContext;
#[path = "strategy_profile_effects.rs"]
mod effects;

pub(super) fn identity_lock(session: &Session) -> Result<Option<&'static str>, String> {
    if !session.strategy.profile_stage_allowed || session.live.is_some() {
        return Ok(Some("shared-or-retained-context"));
    }
    if session.ua.is_some() {
        return Ok(Some("explicit-user-agent"));
    }
    if session.headers.keys().any(|name| identity_header(name)) {
        return Ok(Some("explicit-identity-header"));
    }
    if !session.fingerprint.is_empty() {
        let value: serde_json::Value = serde_json::from_str(&session.fingerprint)
            .map_err(|_| "Invalid stored compatibility fingerprint")?;
        let fields = value
            .as_object()
            .ok_or("Invalid stored compatibility fingerprint")?;
        if !fields.is_empty() {
            return Ok(Some("explicit-fingerprint"));
        }
    }
    if session.browsing_storage.identity_locale().is_some() {
        return Ok(Some("explicit-context-locale"));
    }
    if !session
        .sidecar
        .headers_for(&session.url, super::now_ms())
        .is_empty()
    {
        return Ok(Some("active-browser-identity-lease"));
    }
    Ok(None)
}
fn identity_header(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("sec-ch-")
        || matches!(
            name.as_str(),
            "user-agent"
                | "accept"
                | "accept-language"
                | "device-memory"
                | "dpr"
                | "width"
                | "viewport-width"
        )
}
pub(super) fn rate_limited(headers: &[(String, String)], now: SystemTime) -> bool {
    headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("retry-after"))
        .any(|(_, value)| turbo_surf_core::crawl::retry_after_ms(value, now) != Some(0))
}

pub(super) struct Candidate {
    session: Session,
    before_cookies: String,
    origin: String,
    received: bool,
    attempted: bool,
    journal: Arc<effects::Journal>,
}
impl Candidate {
    pub fn new(source: &Session, origin: &str) -> Result<Self, String> {
        if identity_lock(source)?.is_some() {
            return Err("Compatibility candidate requires an implicit owned context".into());
        }
        let before_cookies = source.jar.storage_state();
        if before_cookies.len() > 8 * 1024 * 1024 {
            return Err("Compatibility cookie snapshot exceeds 8 MiB".into());
        }
        let mut session = Session {
            url: source.url.clone(),
            ua: source.ua.clone(),
            headers: source.headers.clone(),
            jar: source.jar.fork_for_request(),
            client_hints: source.client_hints.isolated_snapshot()?,
            browsing_storage: source.browsing_storage.isolated_snapshot()?,
            response_headers: source.response_headers.clone(),
            response_metadata: source.response_metadata.clone(),
            mode: "no-js".into(),
            fingerprint: source.fingerprint.clone(),
            viewport: source.viewport,
            bypass_consent: source.bypass_consent,
            consent_socs: source.consent_socs.clone(),
            strategy: source.strategy.clone(),
            ..Default::default()
        };
        session.strategy.profiles.select_baseline(origin)?;
        session.strategy.allow_browser = false;
        session.strategy.probe = false;
        Ok(Self {
            session,
            before_cookies,
            origin: crate::strategy_profile::origin(origin)?,
            received: false,
            attempted: false,
            journal: Arc::default(),
        })
    }
    // Retire the native transport constructor frame before a later V8 entry.
    #[inline(never)]
    pub fn replay<'a>(
        &'a mut self,
        deadline: tokio::time::Instant,
    ) -> futures_util::future::LocalBoxFuture<'a, Result<u16, String>> {
        Box::pin(self.replay_inner(deadline))
    }
    async fn replay_inner(&mut self, deadline: tokio::time::Instant) -> Result<u16, String> {
        if self.attempted {
            return Err("Compatibility candidate allows one HTTP attempt".into());
        }
        self.attempted = true;
        super::remaining_ms(deadline)?;
        let target = self.session.url.clone();
        let profile = self.session.profile_for(&target);
        let hints = self.session.profile_hints();
        let mut context = RequestContext::navigation(Some(target.clone()), false);
        context.apply_referrer_policy_headers(&self.session.response_headers);
        let storage = self.session.browsing_storage.response_storage_effects();
        let journal = self.journal.clone();
        let effects =
            move |context: &RequestContext, target: &str, headers: &[(String, String)]| {
                storage(context, target, headers);
                journal.record(context, target, headers);
            };
        let options = FetchOptions {
            context: Some(context),
            client_hints: Some(&hints),
            profile: Some(&profile),
            response_side_effects: Some(&effects),
            headers: self.session.request_headers_for(&target),
            now: super::now_ms(),
            jar: Some(&mut self.session.jar),
            allow_non_html: true,
            bypass_consent: self.session.bypass_consent.unwrap_or(true),
            consent_socs: self.session.consent_socs.clone(),
            ..Default::default()
        };
        let (url, html, status, headers, metadata) =
            crate::fetch_document_with(&target, options).await?;
        self.journal.snapshot()?;
        self.session.load_response(&url, &html, headers, metadata);
        self.session.requests.push(target);
        self.received = true;
        Ok(status)
    }
    pub fn commit(
        self,
        original: &mut Session,
        deadline: tokio::time::Instant,
    ) -> Result<(), String> {
        if identity_lock(original)?.is_some() {
            return Err("Compatibility caller identity changed before commit".into());
        }
        if !self.received {
            return Err("Compatibility candidate has no completed HTTP source".into());
        }
        let status = self.session.response_metadata.status;
        if !super::profile_commit_eligible(&self.session, status, &self.origin)? {
            return Err("Compatibility candidate is not eligible for commit".into());
        }
        let rows = self.journal.snapshot()?;
        if rows.last().is_none_or(|row| row.url != self.session.url)
            || self.session.response_metadata.referrer.len() > 16384
        {
            return Err("Compatibility response metadata is not bounded native source".into());
        }
        let after = self.session.jar.storage_state();
        crate::auto_crawl::merge_cookie_delta(
            &original.jar.storage_state(),
            &crate::auto_crawl::CookieDelta {
                before: self.before_cookies,
                after,
            },
        )?;
        let html = crate::serialize_doc(self.session.tree()?);
        super::remaining_ms(deadline)?;
        // Every fallible check is above. Keep the original backing and all owners.
        original.jar.merge_request_changes(self.session.jar);
        original.strategy.profiles = self.session.strategy.profiles;
        original.load_response(
            &self.session.url,
            &html,
            self.session.response_headers,
            self.session.response_metadata,
        );
        original.requests.extend(self.session.requests);
        let effects = original.browsing_storage.response_storage_effects();
        for row in rows {
            effects(&row.context, &row.url, &row.headers);
            original.client_hints.observe_response_headers(
                Some(&row.context),
                &row.url,
                row.headers
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.as_str())),
            );
        }
        Ok(())
    }
}
impl Deref for Candidate {
    type Target = Session;
    fn deref(&self) -> &Session {
        &self.session
    }
}
impl DerefMut for Candidate {
    fn deref_mut(&mut self) -> &mut Session {
        &mut self.session
    }
}
