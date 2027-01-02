//! Bounded crawl decisions over the current session's actual navigation state.
use crate::strategy_profile::{self, Action};
use crate::Session;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::ops::{Deref, DerefMut};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use turbo_surf_core::challenge::ChallengeSolver;
use turbo_surf_page::strategy::{self, Mode, Recommendation, Signals};
#[path = "strategy_profile_apply.rs"]
mod profile_apply;

/// A per-host verdict stays fresh for 10 minutes; a fresh denial on the same
/// host or an explicit `detect_strategy` call evicts and rewrites it.
pub(super) const VERDICT_TTL: Duration = Duration::from_secs(600);
/// Keep the cache small so one session cannot grow it unbounded.
pub(super) const VERDICT_CAPACITY: usize = 128;

#[derive(Clone)]
pub(super) struct Verdict {
    pub captured_at: Instant,
    pub recommendation: Value,
}

#[derive(Clone)]
pub(super) struct State {
    pub allow_browser: bool,
    pub probe: bool,
    pub deadline_ms: u64,
    pub last: Option<Value>,
    pub profiles: crate::session_profiles::ProfileOverrides,
    pub profile_stage_allowed: bool,
    pub verdicts: HashMap<String, Verdict>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            allow_browser: false,
            probe: true,
            deadline_ms: 30_000,
            last: None,
            profiles: Default::default(),
            profile_stage_allowed: true,
            verdicts: HashMap::new(),
        }
    }
}

/// Origin of an HTTP(S) URL (`https://host:port`), rejecting creds and junk.
/// Verdicts are keyed per-origin so two paths on the same host share a decision.
pub(super) fn verdict_origin(target: &str) -> Option<String> {
    let parsed = url::Url::parse(target).ok()?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return None;
    }
    Some(parsed.origin().ascii_serialization())
}

fn store_verdict(state: &mut State, origin: String, recommendation: Value) {
    // Drop expired first so a steady stream of hosts never grows the cache.
    state
        .verdicts
        .retain(|_, verdict| verdict.captured_at.elapsed() < VERDICT_TTL);
    if state.verdicts.len() >= VERDICT_CAPACITY && !state.verdicts.contains_key(&origin) {
        if let Some(oldest) = state
            .verdicts
            .iter()
            .min_by_key(|entry| entry.1.captured_at)
            .map(|entry| entry.0.clone())
        {
            state.verdicts.remove(&oldest);
        }
    }
    state.verdicts.insert(
        origin,
        Verdict {
            captured_at: Instant::now(),
            recommendation,
        },
    );
}

#[derive(Clone, Copy)]
struct Settings {
    allow_browser: bool,
    probe: bool,
    deadline_ms: u64,
}
impl Settings {
    fn current(state: &State) -> Self {
        Self {
            allow_browser: state.allow_browser,
            probe: state.probe,
            deadline_ms: state.deadline_ms,
        }
    }
    fn apply(self, state: &mut State) {
        state.allow_browser = self.allow_browser;
        state.probe = self.probe;
        state.deadline_ms = self.deadline_ms;
    }
    fn parse(state: &State, args: &Value) -> Result<Self, String> {
        if !args.is_object() {
            return Err("detect_strategy: arguments must be an object".into());
        }
        let mut result = Self::current(state);
        result.allow_browser = boolean(args, "allowBrowser", result.allow_browser)?;
        result.probe = boolean(args, "probe", result.probe)?;
        if let Some(value) = args.get("deadlineMs") {
            result.deadline_ms = value
                .as_u64()
                .filter(|ms| (1..=120_000).contains(ms))
                .ok_or("detect_strategy: deadlineMs must be an integer between 1 and 120000")?;
        }
        Ok(result)
    }
}
fn boolean(args: &Value, name: &str, default: bool) -> Result<bool, String> {
    args.get(name).map_or(Ok(default), |value| {
        value
            .as_bool()
            .ok_or_else(|| format!("detect_strategy: {name} must be a boolean"))
    })
}
/// Validate all options before changing the persistent auto-mode settings.
pub(super) fn configure(session: &mut Session, args: &Value) -> Result<(), String> {
    Settings::parse(&session.strategy, args)?.apply(&mut session.strategy);
    Ok(())
}

/// A navigation may be dropped at any await. Mode, solver and temporary options
/// must restore through Drop, rather than through a success-only tail.
struct Navigation<'a> {
    session: &'a mut Session,
    previous_mode: String,
    previous_solver: Option<Option<Box<dyn ChallengeSolver>>>,
    previous_settings: Option<Settings>,
}
impl<'a> Navigation<'a> {
    fn enter(
        session: &'a mut Session,
        mode: &str,
        quiet_solver: bool,
        settings: Option<Settings>,
    ) -> Self {
        let previous = std::mem::replace(&mut session.mode, mode.into());
        let solver = quiet_solver.then(|| session.solver.take());
        let settings = settings.map(|next| {
            let previous = Settings::current(&session.strategy);
            next.apply(&mut session.strategy);
            previous
        });
        Self {
            session,
            previous_mode: previous,
            previous_solver: solver,
            previous_settings: settings,
        }
    }
}
impl Deref for Navigation<'_> {
    type Target = Session;
    fn deref(&self) -> &Session {
        self.session
    }
}
impl DerefMut for Navigation<'_> {
    fn deref_mut(&mut self) -> &mut Session {
        self.session
    }
}
impl Drop for Navigation<'_> {
    fn drop(&mut self) {
        self.session.mode = std::mem::take(&mut self.previous_mode);
        if let Some(solver) = self.previous_solver.take() {
            self.session.solver = solver;
        }
        if let Some(settings) = self.previous_settings.take() {
            settings.apply(&mut self.session.strategy);
        }
    }
}

fn url(session: &Session, args: &Value) -> Result<String, String> {
    let target = args.get("url").map_or(Ok(session.url.as_str()), |value| {
        value
            .as_str()
            .ok_or("detect_strategy: url must be a string")
    })?;
    let parsed =
        url::Url::parse(target).map_err(|_| "detect_strategy: missing or invalid HTTP URL")?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || target.len() > 16_384
    {
        return Err("detect_strategy: URL must use http or https without credentials".into());
    }
    Ok(parsed.to_string())
}
/// Read-only lookup of the per-host verdict cache. Returns the most recent
/// `detect_strategy` recommendation for the host of `url` (or the current page
/// URL) when it is still fresh; otherwise returns `{ cached: false }`. No
/// network traffic, no navigation, no probing.
pub(super) fn verdict(session: &Session, args: &Value) -> Result<Value, String> {
    if !args.is_object() {
        return Err("strategy_verdict: arguments must be an object".into());
    }
    for key in ["target", "frame", "document_generation", "ref"] {
        if args.get(key).is_some() {
            return Err("strategy_verdict: session-wide cache; omit document addresses".into());
        }
    }
    let target = match args.get("url") {
        Some(value) => value
            .as_str()
            .ok_or("strategy_verdict: url must be a string")?,
        None => session.url.as_str(),
    };
    let origin =
        verdict_origin(target).ok_or("strategy_verdict: url must be a valid HTTP(S) URL")?;
    if let Some(verdict) = session.strategy.verdicts.get(&origin) {
        let age_ms = verdict.captured_at.elapsed().as_millis() as u64;
        if verdict.captured_at.elapsed() < VERDICT_TTL {
            return Ok(json!({
                "cached": true,
                "origin": origin,
                "ageMs": age_ms,
                "ttlMs": VERDICT_TTL.as_millis() as u64,
                "recommendation": verdict.recommendation,
            }));
        }
    }
    Ok(json!({
        "cached": false,
        "origin": origin,
        "ttlMs": VERDICT_TTL.as_millis() as u64,
    }))
}

/// Explicit recon changes the loaded page, but not the caller's persistent mode.
pub(super) async fn detect(session: &mut Session, args: &Value) -> Result<Value, String> {
    if session.live.is_some() {
        let mut work = crate::auto_crawl::working_session(session).await?;
        let result = detect_inner(&mut work.session, args).await?;
        crate::auto_crawl::finish_work(session, work).await?;
        return Ok(result);
    }
    detect_inner(session, args).await
}
async fn detect_inner(session: &mut Session, args: &Value) -> Result<Value, String> {
    let target = url(session, args)?;
    let settings = Settings::parse(&session.strategy, args)?;
    let mut navigation = Navigation::enter(session, "auto", false, Some(settings));
    navigation.strategy.last = None;
    let budget = Duration::from_millis(settings.deadline_ms);
    tokio::time::timeout(budget, navigation.goto(&target))
        .await
        .map_err(|_| "detect_strategy: navigation deadline exceeded")??;
    navigation
        .strategy
        .last
        .clone()
        .ok_or_else(|| "detect_strategy: navigation returned no decision".into())
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
        * 1000.0
}
fn inspect(session: &Session, status: u16) -> Result<Signals, String> {
    let html = crate::serialize_doc(session.tree()?);
    let names = session
        .jar
        .cookies_for(&session.url, now_ms())
        .into_iter()
        .map(|c| c.name)
        .collect::<Vec<_>>();
    strategy::inspect(strategy::Response {
        url: &session.url,
        status,
        headers: &session.response_headers,
        cookie_names: &names,
        html: &html,
    })
}
fn cookie_stamp(session: &Session) -> Result<BTreeSet<String>, String> {
    let storage = session.jar.storage_state();
    if storage.len() > 8 * 1024 * 1024 {
        return Err("detect_strategy: cookie state exceeds 8 MiB".into());
    }
    let rows: Vec<Value> =
        serde_json::from_str(&storage).map_err(|_| "detect_strategy: invalid cookie state")?;
    Ok(rows.into_iter().map(|row| row.to_string()).collect())
}
fn error_text(error: &str) -> String {
    error.chars().take(512).collect()
}
fn status(session: &Session, previous: u16) -> u16 {
    if session.last_render_navigation_count > 0 {
        session.response_metadata.status
    } else {
        previous
    }
}
fn reads(report: Value) -> Value {
    fn rows(value: Option<&Value>) -> Value {
        let Some(array) = value.and_then(Value::as_array) else {
            return Value::Null;
        };
        json!(array
            .iter()
            .take(128)
            .map(|row| {
                let text = row.to_string();
                if text.len() > 1024 {
                    json!({"truncated":true})
                } else {
                    row.clone()
                }
            })
            .collect::<Vec<_>>())
    }
    let mut result = json!({"accesses": rows(report.get("accesses")), "shim_needed":rows(report.get("shim_needed")),
        "bounded":true,"maxRecordsPerList":128,"maxRecordBytes":1024,"context":report.get("context").cloned().unwrap_or(Value::Null)});
    // Native metadata already has diagnostic owner/source/output bounds. Keep its
    // actual failures and source joins rather than converting partial work to success.
    for key in [
        "reads",
        "sources",
        "budget",
        "execution",
        "partial",
        "unsupported",
        "errors",
        "completeScriptExecutionVerified",
    ] {
        if let Some(value) = report.get(key) {
            result[key] = value.clone();
        }
    }
    result
}

struct Flow {
    fetched: Signals,
    rendered: Option<Signals>,
    replayed: Option<Signals>,
    steps: Vec<Value>,
    env: Option<Value>,
}
impl Flow {
    fn decision(&self) -> Recommendation {
        let evidence = self.replayed.as_ref().unwrap_or(&self.fetched);
        let mut result = strategy::recommend(evidence, self.rendered.as_ref());
        if self.replayed.as_ref().is_some_and(Signals::usable) {
            result.reason = if self.compatibility_retry() {
                "ordinary native replay returns usable content with the measured baseline".into()
            } else {
                "native replay returns usable content after session cookie changes".into()
            };
        }
        result
    }
    fn compatibility_retry(&self) -> bool {
        self.steps
            .iter()
            .any(|step| step["via"] == "profile-compatibility-retry")
    }
    fn usable(&self) -> bool {
        self.replayed.as_ref().is_some_and(Signals::usable)
            || self.rendered.as_ref().is_some_and(Signals::usable)
            || self.fetched.usable()
    }
}
async fn probe(session: &mut Session, flow: &mut Flow, deadline: tokio::time::Instant) {
    if !session.strategy.probe {
        return;
    }
    match crate::strategy_probe::probe_until(session, deadline.into_std()).await {
        Ok(report) => flow.env = Some(reads(report)),
        Err(error) => flow
            .steps
            .push(json!({"via":"probe","ok":false,"error":error_text(&error)})),
    }
}
async fn plain_replay(
    session: &mut Session,
    flow: &mut Flow,
    deadline: tokio::time::Instant,
) -> Result<u16, String> {
    remaining_ms(deadline)?;
    let target = session.url.clone();
    let mut navigation = Navigation::enter(session, "no-js", true, None);
    let response = navigation.fetch_into(&target, None, None).await?;
    let status = response["status"]
        .as_u64()
        .and_then(|value| u16::try_from(value).ok())
        .ok_or("detect_strategy: native replay returned an invalid status")?;
    let evidence = inspect(&navigation, status)?;
    flow.steps
        .push(json!({"via":"browserless-replay","status":status,"ok":evidence.usable()}));
    flow.replayed = Some(evidence);
    Ok(status)
}
async fn browserless(
    session: &mut Session,
    flow: &mut Flow,
    original_status: u16,
    deadline: tokio::time::Instant,
) -> Result<u16, String> {
    if flow.fetched.scripts == 0 {
        return Ok(original_status);
    }
    let before = cookie_stamp(session)?;
    probe(session, flow, deadline).await;
    remaining_ms(deadline)?;
    let rendered = session.render_current_before(deadline).await;
    remaining_ms(deadline)?;
    let status = status(session, original_status);
    match rendered {
        Ok(()) => {
            let evidence = inspect(session, status)?;
            flow.steps
                .push(json!({"via":"render","ok":evidence.usable(),"status":status}));
            flow.rendered = Some(evidence);
        }
        Err(error) => flow
            .steps
            .push(json!({"via":"render","ok":false,"error":error_text(&error)})),
    }
    if !flow.usable() && !flow.compatibility_retry() && cookie_stamp(session)? != before {
        return plain_replay(session, flow, deadline).await;
    }
    Ok(status)
}
fn remaining_ms(deadline: tokio::time::Instant) -> Result<u64, String> {
    let ms = deadline
        .saturating_duration_since(tokio::time::Instant::now())
        .as_millis();
    if ms == 0 {
        return Err("detect_strategy: navigation deadline exceeded".into());
    }
    Ok(ms.min(120_000) as u64)
}
async fn sidecar(
    session: &mut Session,
    flow: &mut Flow,
    deadline: tokio::time::Instant,
    prior_status: u16,
) -> Result<u16, String> {
    if !session.strategy.allow_browser {
        flow.steps
            .push(json!({"via":"browser","attempted":false,"reason":"caller did not opt in"}));
        return Ok(prior_status);
    }
    let vendor = flow
        .rendered
        .as_ref()
        .filter(|signal| signal.challenge || signal.denied)
        .unwrap_or(&flow.fetched)
        .vendors
        .first()
        .cloned();
    let mut args = json!({"url":session.url,"timeoutMs":remaining_ms(deadline)?});
    if let Some(vendor) = vendor {
        args["vendor"] = json!(vendor);
    }
    match crate::sidecar_tools::mint(session, &args).await {
        Ok(result) => {
            let ok = result["ok"] == true;
            flow.steps.push(json!({"via":"browser","attempted":true,"ok":ok,
                "replay":result.get("replay"),"identity":result.get("identity"),
                "reason":result.get("reason"),"cookieCount":result["cookies"].as_array().map(Vec::len)}));
            if ok {
                let status = result["replay"]["status"]
                    .as_u64()
                    .and_then(|value| u16::try_from(value).ok())
                    .ok_or("detect_strategy: browser replay returned an invalid status")?;
                flow.replayed = Some(inspect(session, status)?);
                return Ok(status);
            }
        }
        Err(error) => flow
            .steps
            .push(json!({"via":"browser","attempted":true,"ok":false,"error":error_text(&error)})),
    }
    Ok(prior_status)
}
fn output(session: &Session, flow: Flow) -> Result<Value, String> {
    let decision = flow.decision();
    let profile = session.profile_for(&session.url);
    let mut result = serde_json::to_value(&decision).map_err(|error| error.to_string())?;
    result["fingerprint"] = json!(format!("chrome{}", profile.chrome_major));
    result["fingerprintEvidence"] = json!({"nativeMajor":profile.chrome_major,"nativeFullVersion":profile.full_version,
        "customUserAgent":session.ua.is_some(),"renderOverrides":!session.fingerprint.is_empty(),"crossEngineCoherenceCertified":false});
    result["signals"]["initialFetch"] = json!(flow.fetched);
    result["signals"]["nativeReplay"] = json!(flow.replayed);
    result["attempts"] = json!(flow.steps);
    let context = flow
        .env
        .as_ref()
        .and_then(|report| report.get("context"))
        .cloned()
        .unwrap_or(Value::Null);
    let bound = matches!(
        context["execution"].as_str(),
        Some("bounded-classic-program" | "native-document")
    ) && context["cookieEffects"] == "isolated-discarded"
        && context["liveStateImported"] == false;
    result["environmentReads"] = flow.env.unwrap_or(Value::Null);
    result["environmentReadContext"] = json!({"whenPresent":"isolated selected-session diagnostic","completeScriptExecutionVerified":false,"samePageOriginAndFingerprint":bound,"bindingTime":"diagnostic admission","snapshot":context,"readsAreObservedNotExhaustive":true});
    result["sidecarOptIn"] = json!(session.strategy.allow_browser);
    if decision.mode == Mode::Blocked {
        result["escalation"] = if session.strategy.allow_browser {
            json!({"action":"external_solver_or_manual","automaticProviderCall":false,
                "reason":"browserless work and the opted-in sidecar action did not establish usable content"})
        } else {
            json!({"action":"browser_opt_in_required","automaticProviderCall":false,
                "reason":"browserless work did not establish usable content; browser execution requires caller opt-in"})
        };
    }
    Ok(result)
}
fn ordinary_compatibility_result(
    session: &Session,
    replayed: &Signals,
    origin: &str,
) -> Result<bool, String> {
    Ok(strategy_profile::origin(&session.url)? == origin
        && !replayed.challenge
        && !replayed.denied
        && (200..300).contains(&replayed.status)
        && !profile_apply::rate_limited(&session.response_headers, SystemTime::now()))
}

#[inline(never)]
fn run_flow<'a>(
    session: &'a mut Session,
    fetched: Signals,
    initial_status: u16,
    deadline: tokio::time::Instant,
    prior_attempt: Option<Value>,
) -> futures_util::future::LocalBoxFuture<'a, Result<(u16, Flow), String>> {
    Box::pin(run_flow_inner(
        session,
        fetched,
        initial_status,
        deadline,
        prior_attempt,
    ))
}

async fn run_flow_inner(
    session: &mut Session,
    fetched: Signals,
    initial_status: u16,
    deadline: tokio::time::Instant,
    prior_attempt: Option<Value>,
) -> Result<(u16, Flow), String> {
    let mut flow = Flow {
        fetched,
        rendered: None,
        replayed: None,
        steps: Vec::new(),
        env: None,
    };
    flow.steps
        .push(json!({"via":"fetch","ok":flow.fetched.usable(),"status":initial_status}));
    if let Some(attempt) = prior_attempt {
        flow.steps.push(attempt);
    }
    let mut status = initial_status;
    if !flow.usable() {
        status = browserless(session, &mut flow, status, deadline).await?;
    }
    if !flow.compatibility_retry() && !flow.usable() && flow.decision().mode == Mode::Blocked {
        status = sidecar(session, &mut flow, deadline, status).await?;
    }
    Ok((status, flow))
}

fn profile_commit_eligible(session: &Session, status: u16, origin: &str) -> Result<bool, String> {
    let final_response = inspect(session, status)?;
    Ok(final_response.usable() && ordinary_compatibility_result(session, &final_response, origin)?)
}
fn profile_rollback_reason(
    candidate: &Session,
    status: u16,
    origin: &str,
) -> Result<&'static str, String> {
    if profile_apply::rate_limited(&candidate.response_headers, SystemTime::now()) || status == 429
    {
        return Ok("retry-after-or-rate-limit");
    }
    if strategy_profile::origin(&candidate.url)? != origin {
        return Ok("different-final-origin");
    }
    let evidence = inspect(candidate, status)?;
    if evidence.challenge || evidence.denied || !(200..300).contains(&status) {
        return Ok("access-control-not-compatibility");
    }
    Ok("no-usable-same-origin-result")
}
#[inline(never)]
fn profile_fallback<'a>(
    session: &'a mut Session,
    fetched: Signals,
    status: u16,
    deadline: tokio::time::Instant,
    decision: strategy_profile::Decision,
    attempt: Value,
) -> futures_util::future::LocalBoxFuture<'a, Result<(u16, Value), String>> {
    Box::pin(profile_fallback_inner(
        session, fetched, status, deadline, decision, attempt,
    ))
}

async fn profile_fallback_inner(
    session: &mut Session,
    fetched: Signals,
    status: u16,
    deadline: tokio::time::Instant,
    decision: strategy_profile::Decision,
    attempt: Value,
) -> Result<(u16, Value), String> {
    remaining_ms(deadline)?;
    let (status, flow) = run_flow(session, fetched, status, deadline, Some(attempt)).await?;
    let mut result = output(session, flow)?;
    result["profileSelection"] = json!(decision);
    Ok((status, result))
}
#[inline(never)]
fn selected_flow<'a>(
    session: &'a mut Session,
    fetched: Signals,
    status: u16,
    deadline: tokio::time::Instant,
    decision: strategy_profile::Decision,
) -> futures_util::future::LocalBoxFuture<'a, Result<(u16, Value), String>> {
    Box::pin(selected_flow_inner(
        session, fetched, status, deadline, decision,
    ))
}

async fn selected_flow_inner(
    session: &mut Session,
    fetched: Signals,
    status: u16,
    deadline: tokio::time::Instant,
    mut decision: strategy_profile::Decision,
) -> Result<(u16, Value), String> {
    let mut candidate = profile_apply::Candidate::new(session, &decision.origin)?;
    decision.applied = true;
    decision.attempted_compatibility_retry = true;
    let next = match candidate.replay(deadline).await {
        Ok(status) => status,
        Err(error) => {
            decision.rollback = Some("candidate-request-failed");
            drop(candidate);
            let attempt =
                json!({"via":"profile-compatibility-retry","ok":false,"error":error_text(&error)});
            return profile_fallback(session, fetched, status, deadline, decision, attempt).await;
        }
    };
    if !profile_commit_eligible(&candidate, next, &decision.origin)? {
        decision.rollback = Some(profile_rollback_reason(&candidate, next, &decision.origin)?);
        let attempt = json!({"via":"profile-compatibility-retry","ok":false,"status":next,"rollback":decision.rollback});
        drop(candidate);
        return profile_fallback(session, fetched, status, deadline, decision, attempt).await;
    }
    let replayed = inspect(&candidate, next)?;
    let flow = Flow {
        fetched,
        rendered: None,
        replayed: Some(replayed),
        env: None,
        steps: vec![
            json!({"via":"fetch","status":status,"ok":false}),
            json!({"via":"profile-compatibility-retry","status":next,"ok":true}),
        ],
    };
    // Prepare all result data before the synchronous owner commit.
    let mut result = output(&candidate, flow)?;
    result["sidecarOptIn"] = json!(session.strategy.allow_browser);
    decision.committed = true;
    result["profileSelection"] = json!(decision);
    candidate.commit(session, deadline)?;
    Ok((next, result))
}

async fn run_after_fetch(
    session: &mut Session,
    initial_status: u16,
    deadline: tokio::time::Instant,
) -> Result<(u16, Value), String> {
    let fetched = inspect(session, initial_status)?;
    let mut decision = strategy_profile::decide(
        &fetched,
        &session.profile_for(&session.url),
        profile_apply::identity_lock(session)?,
        profile_apply::rate_limited(&session.response_headers, SystemTime::now()),
    )?;
    if decision.action == Action::Selected {
        let mut candidate = session.strategy.profiles.clone();
        if candidate.select_baseline(&decision.origin).is_err() {
            decision.unavailable("profile-application-unavailable");
        }
    }
    if decision.action == Action::Selected {
        return selected_flow(session, fetched, initial_status, deadline, decision).await;
    }
    let (status, flow) = run_flow(session, fetched, initial_status, deadline, None).await?;
    let mut result = output(session, flow)?;
    result["profileSelection"] = json!(decision);
    Ok((status, result))
}
/// The in-house solver scaffolds (`cloudflare`, `awswaf`, `akamai`, `recaptcha`)
/// are experimental and stay opt-in via `TURBO_SURF_SOLVER`. Auto-apply picks
/// only the reliable production paths: the managed browser sidecar when a
/// browser command is configured, and keyed third-party providers when their
/// API keys are set.
fn maybe_install_solver(session: &mut Session, recommended: &str) -> Option<&'static str> {
    if session.solver.is_some() {
        return None;
    }
    match recommended {
        "browser" => {
            let cmd = std::env::var("TURBO_SURF_BROWSER_CMD")
                .ok()
                .filter(|value| !value.trim().is_empty())?;
            session.solver = Some(Box::new(turbo_surf_core::challenge::BrowserSolver::new(
                cmd,
            )));
            Some("browser")
        }
        "hyper" => {
            let key = std::env::var("HYPER_API_KEY").ok().filter(|value| {
                !value.is_empty() && !value.starts_with("your_") && !value.contains("_here")
            })?;
            session.solver = Some(Box::new(turbo_surf_core::challenge::HyperSolver::new(key)));
            Some("hyper")
        }
        "scrapfly" => {
            let key = std::env::var("SCRAPFLY_API_KEY").ok().filter(|value| {
                !value.is_empty() && !value.starts_with("your_") && !value.contains("_here")
            })?;
            session.solver = Some(Box::new(turbo_surf_core::challenge::ScrapflySolver::new(
                key,
            )));
            Some("scrapfly")
        }
        // `cloudflare`, `awswaf`, `akamai`, `recaptcha` are experimental and
        // never auto-installed. The caller opts in via TURBO_SURF_SOLVER.
        _ => None,
    }
}

/// The initial fetch is already in the session. Apply only bounded, evidence-led work.
pub(super) fn after_fetch<'a>(
    session: &'a mut Session,
    status: u16,
) -> futures_util::future::LocalBoxFuture<'a, Result<(u16, Value), String>> {
    Box::pin(async move {
        session.strategy.last = None;
        let deadline =
            tokio::time::Instant::now() + Duration::from_millis(session.strategy.deadline_ms);
        let (status, mut result) =
            tokio::time::timeout_at(deadline, run_after_fetch(session, status, deadline))
                .await
                .map_err(|_| "detect_strategy: navigation deadline exceeded")??;
        if let Some(recommended) = result["solver"].as_str().map(str::to_owned) {
            if let Some(installed) = maybe_install_solver(session, &recommended) {
                result["appliedSolver"] = json!({
                    "name": installed,
                    "scope": "session",
                    "sourcedFrom": if installed == "browser" {
                        "TURBO_SURF_BROWSER_CMD"
                    } else if installed == "hyper" {
                        "HYPER_API_KEY"
                    } else {
                        "SCRAPFLY_API_KEY"
                    },
                });
            } else {
                let experimental = matches!(
                    recommended.as_str(),
                    "cloudflare" | "awswaf" | "aws" | "akamai" | "recaptcha"
                );
                result["appliedSolver"] = json!({
                    "name": Value::Null,
                    "recommended": recommended,
                    "skipped": if experimental {
                        "experimental-opt-in-only"
                    } else if session.solver.is_some() {
                        "caller-already-configured"
                    } else {
                        "no-provider-key-or-browser-command"
                    },
                });
            }
        }
        if let Some(origin) = verdict_origin(&session.url) {
            store_verdict(&mut session.strategy, origin, result.clone());
        }
        session.strategy.last = Some(result.clone());
        Ok((status, result))
    })
}

#[cfg(test)]
#[path = "strategy_tools_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "strategy_native_projection_tests.rs"]
mod native_projection_tests;

#[cfg(test)]
#[path = "strategy_profile_flow_tests.rs"]
mod profile_flow_tests;
