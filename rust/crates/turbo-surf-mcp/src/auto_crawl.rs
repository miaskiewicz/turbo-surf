//! Drive bulk auto navigation through the caller's local session owner.
use crate::{arg_str, crawl_tools, serialize_doc, Session};
use async_trait::async_trait;
use futures_util::stream::{self, StreamExt};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use turbo_surf_core::cookies::CookieJar;
use turbo_surf_core::crawl::{self, Nav, Navigator, SharedRobots};
use turbo_surf_core::net::{fetch_html, FetchOptions};
use turbo_surf_core::request_context::{Destination, RequestContext, RequestMode};
use turbo_surf_core::robots::{RobotsCache, RobotsFetcher};

const QUEUE_CAPACITY: usize = 32;
const MAX_BATCH_URLS: usize = 10_000;
const MAX_COOKIE_STATE: usize = 16 * 1024 * 1024;
const MAX_COOKIES: usize = 20_000;

/// Internal snapshots; the host applies their delta to the latest native jar.
#[derive(Clone, Debug)]
pub(crate) struct CookieDelta {
    pub before: String,
    pub after: String,
}

type CookieKey = (String, String, String);

fn validate_cookie_fields(value: &Value) -> Result<(), String> {
    for field in ["value", "same_site"] {
        if !value[field].is_string() {
            return Err(format!("Auto crawl cookie {field} must be a string"));
        }
    }
    for field in ["host_only", "secure", "http_only"] {
        if !value[field].is_boolean() {
            return Err(format!("Auto crawl cookie {field} must be a boolean"));
        }
    }
    let expiry = value
        .get("expires_at")
        .ok_or("Auto crawl cookie has no expires_at")?;
    if !expiry.is_null() && expiry.as_f64().is_none() {
        return Err("Auto crawl cookie expires_at must be a number or null".into());
    }
    Ok(())
}

fn cookie_state(state: &str) -> Result<BTreeMap<CookieKey, Value>, String> {
    if state.len() > MAX_COOKIE_STATE {
        return Err("Auto crawl cookie state exceeds 16 MiB".into());
    }
    let values: Vec<Value> =
        serde_json::from_str(state).map_err(|_| "Auto crawl cookie state must be an array")?;
    if values.len() > MAX_COOKIES {
        return Err("Auto crawl cookie state exceeds 20000 cookies".into());
    }
    let mut cookies = BTreeMap::new();
    for value in values {
        validate_cookie_fields(&value)?;
        let text = |field: &str| -> Result<String, String> {
            value[field]
                .as_str()
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| format!("Auto crawl cookie has no {field}"))
        };
        let key = (text("domain")?, text("path")?, text("name")?);
        if cookies.insert(key, value).is_some() {
            return Err("Auto crawl cookie state contains duplicate keys".into());
        }
    }
    Ok(cookies)
}

/// Preserve unrelated concurrent cookie writes; a changed bulk key wins once.
pub(crate) fn merge_cookie_delta(current: &str, delta: &CookieDelta) -> Result<String, String> {
    let before = cookie_state(&delta.before)?;
    let after = cookie_state(&delta.after)?;
    let mut current = cookie_state(current)?;
    for key in before.keys().filter(|key| !after.contains_key(*key)) {
        current.remove(key);
    }
    for (key, value) in after {
        if before.get(&key) != Some(&value) {
            current.insert(key, value);
        }
    }
    let result = serde_json::to_string(&current.into_values().collect::<Vec<_>>())
        .map_err(|error| format!("Auto crawl cookie merge failed: {error}"))?;
    cookie_state(&result)?;
    Ok(result)
}

/// A lightweight owner shares session authority and storage, never its live UI.
pub(super) struct WorkSession {
    pub session: Session,
    before: String,
}

pub(super) async fn working_session(original: &mut Session) -> Result<WorkSession, String> {
    original.refresh_live_state().await?;
    let before = original.jar.storage_state();
    cookie_state(&before)?;
    let mut session = Session {
        url: original.url.clone(),
        ua: original.ua.clone(),
        headers: original.headers.clone(),
        jar: CookieJar::from_storage_state(&before),
        client_hints: original.client_hints.clone(),
        browsing_storage: original.browsing_storage.clone(),
        response_headers: original.response_headers.clone(),
        response_metadata: original.response_metadata.clone(),
        mode: original.mode.clone(),
        fingerprint: original.fingerprint.clone(),
        viewport: original.viewport,
        bypass_consent: original.bypass_consent,
        consent_socs: original.consent_socs.clone(),
        timezone: original.timezone.clone(),
        timezone_status: original.timezone_status.clone(),
        init_scripts: original.init_scripts.clone(),
        strategy: original.strategy.clone(),
        sidecar: original.sidecar.clone(),
        ..Default::default()
    };
    session.strategy.profile_stage_allowed = false;
    Ok(WorkSession { session, before })
}

/// Commit only completed host work; native concurrent cookie writes survive.
pub(super) async fn finish_work(original: &mut Session, work: WorkSession) -> Result<(), String> {
    let delta = CookieDelta {
        before: work.before,
        after: work.session.jar.storage_state(),
    };
    let cookies = if original.live.is_some() {
        let result = original
            .live_command(&json!({}), crate::retained::LiveCommand::CookieDelta(delta))
            .await?;
        result["cookies"]
            .as_str()
            .ok_or("Native cookie merge returned no cookies")?
            .to_owned()
    } else {
        merge_cookie_delta(&original.jar.storage_state(), &delta)?
    };
    cookie_state(&cookies)?;
    original.jar = CookieJar::from_storage_state(&cookies);
    let profile_stage_allowed = original.strategy.profile_stage_allowed;
    original.strategy = work.session.strategy;
    original.strategy.profile_stage_allowed = profile_stage_allowed;
    original.sidecar = work.session.sidecar;
    original.requests.extend(work.session.requests);
    Ok(())
}

#[derive(Debug)]
enum Request {
    Navigate {
        url: String,
        reply: oneshot::Sender<Result<Nav, String>>,
    },
    Robots {
        url: String,
        reply: oneshot::Sender<Result<(u16, String), ()>>,
    },
}

#[derive(Clone)]
struct SessionNavigator(mpsc::Sender<Request>);

#[derive(Default)]
struct HostPacing {
    robots_delay: Duration,
    last_started: Option<tokio::time::Instant>,
}

#[derive(Default)]
struct Pacing {
    minimum: Duration,
    hosts: BTreeMap<String, HostPacing>,
}

struct RobotsResponse(u16, String);

#[async_trait]
impl RobotsFetcher for RobotsResponse {
    async fn fetch_text(&self, _url: &str) -> Result<(u16, String), ()> {
        Ok((self.0, self.1.clone()))
    }
}

impl Pacing {
    fn new(minimum_ms: u64) -> Self {
        Self {
            minimum: Duration::from_millis(minimum_ms),
            ..Default::default()
        }
    }

    async fn before(&mut self, url: &str) {
        let Some(host) = turbo_surf_core::url::host_of(url) else {
            return;
        };
        let state = self.hosts.entry(host).or_default();
        let delay = self.minimum.max(state.robots_delay);
        if let Some(started) = state.last_started {
            tokio::time::sleep_until(started + delay).await;
        }
        state.last_started = Some(tokio::time::Instant::now());
    }

    async fn observe_robots(&mut self, url: &str, user_agent: &str, response: &(u16, String)) {
        let Some(origin) = turbo_surf_core::url::origin_of(url) else {
            return;
        };
        let Some(host) = turbo_surf_core::url::host_of(url) else {
            return;
        };
        let mut cache = RobotsCache::new(RobotsResponse(response.0, response.1.clone()));
        let delay = cache
            .crawl_delay(&origin, user_agent, 0)
            .await
            .filter(|seconds| (0.0..=86_400.0).contains(seconds))
            .map(|seconds| Duration::from_millis((seconds * 1000.0).ceil() as u64))
            .unwrap_or_default();
        let state = self.hosts.entry(host).or_default();
        state.robots_delay = state.robots_delay.max(delay);
        // A resolved robots response starts the newly learned delay window.
        state.last_started = Some(tokio::time::Instant::now());
    }
}

#[async_trait]
impl Navigator for SessionNavigator {
    async fn goto(&self, url: &str) -> Result<Nav, String> {
        let (reply, result) = oneshot::channel();
        self.0
            .send(Request::Navigate {
                url: url.into(),
                reply,
            })
            .await
            .map_err(|_| "Auto crawl session owner is closed")?;
        result
            .await
            .map_err(|_| "Auto crawl navigation was canceled")?
    }
}

#[async_trait]
impl RobotsFetcher for SessionNavigator {
    async fn fetch_text(&self, url: &str) -> Result<(u16, String), ()> {
        let (reply, result) = oneshot::channel();
        self.0
            .send(Request::Robots {
                url: url.into(),
                reply,
            })
            .await
            .map_err(|_| ())?;
        result.await.map_err(|_| ())?
    }
}

/// Restore the caller's UA even when a canceled bulk future drops its service.
struct Owner<'a> {
    session: &'a mut Session,
    previous_user_agent: Option<Option<String>>,
    robots_user_agent: String,
    pacing: Pacing,
}

impl<'a> Owner<'a> {
    fn new(session: &'a mut Session, user_agent: String) -> Self {
        let previous_user_agent = Some(session.ua.replace(user_agent.clone()));
        Self {
            session,
            previous_user_agent,
            robots_user_agent: user_agent,
            pacing: Pacing::default(),
        }
    }

    fn fallback(session: &'a mut Session, user_agent: String) -> Self {
        Self {
            session,
            previous_user_agent: None,
            robots_user_agent: user_agent,
            pacing: Pacing::default(),
        }
    }

    fn serve<'b>(
        &'b mut self,
        requests: mpsc::Receiver<Request>,
        selector: Option<&'b str>,
    ) -> Pin<Box<dyn Future<Output = ()> + 'b>> {
        Box::pin(self.serve_inner(requests, selector))
    }

    async fn serve_inner(&mut self, mut requests: mpsc::Receiver<Request>, selector: Option<&str>) {
        while let Some(request) = requests.recv().await {
            match request {
                Request::Navigate { url, reply } => self.navigate(&url, reply, selector).await,
                Request::Robots { url, reply } => self.robots(&url, reply).await,
            }
        }
    }

    fn navigate<'b>(
        &'b mut self,
        url: &'b str,
        reply: oneshot::Sender<Result<Nav, String>>,
        selector: Option<&'b str>,
    ) -> Pin<Box<dyn Future<Output = ()> + 'b>> {
        Box::pin(self.navigate_inner(url, reply, selector))
    }

    async fn navigate_inner(
        &mut self,
        url: &str,
        mut reply: oneshot::Sender<Result<Nav, String>>,
        selector: Option<&str>,
    ) {
        let result = {
            let navigation = self.navigate_paced(url);
            tokio::pin!(navigation);
            tokio::select! {
                biased;
                () = reply.closed() => None,
                result = &mut navigation => Some(result),
            }
        };
        if let Some(result) = result {
            let projected = result.and_then(|value| project(self.session, &value, selector));
            let _ = reply.send(projected);
        }
    }

    fn navigate_paced<'b>(
        &'b mut self,
        url: &'b str,
    ) -> Pin<Box<dyn Future<Output = Result<Value, String>> + 'b>> {
        Box::pin(self.navigate_paced_inner(url))
    }

    async fn navigate_paced_inner(&mut self, url: &str) -> Result<Value, String> {
        self.pacing.before(url).await;
        self.session.goto(url).await
    }

    async fn fetch_robots(&mut self, url: &str) -> Result<(u16, String), ()> {
        self.pacing.before(url).await;
        self.session.requests.push(url.to_owned());
        let profile = self.session.profile_for(url);
        let hints = self.session.profile_hints();
        let mut headers = self.session.request_headers_for(url);
        headers.insert("user-agent".into(), self.robots_user_agent.clone());
        let effects = self.session.browsing_storage.response_storage_effects();
        let options = FetchOptions {
            response_side_effects: Some(effects.as_ref()),
            client_hints: Some(&hints),
            headers,
            now: crate::sidecar_tools::now_ms(),
            jar: Some(&mut self.session.jar),
            profile: Some(&profile),
            context: Some(RequestContext::resource(
                url,
                Destination::Empty,
                RequestMode::NoCors,
            )),
            allow_non_html: true,
            ..Default::default()
        };
        let response = fetch_html(url, options).await.map_err(|_| ())?;
        let response = (response.status, response.html);
        self.pacing
            .observe_robots(url, &self.robots_user_agent, &response)
            .await;
        Ok(response)
    }

    async fn robots(&mut self, url: &str, mut reply: oneshot::Sender<Result<(u16, String), ()>>) {
        let result = {
            let fetch = self.fetch_robots(url);
            tokio::pin!(fetch);
            tokio::select! {
                biased;
                () = reply.closed() => None,
                response = &mut fetch => Some(response),
            }
        };
        if let Some(result) = result {
            let _ = reply.send(result);
        }
    }
}

impl Drop for Owner<'_> {
    fn drop(&mut self) {
        if let Some(previous) = self.previous_user_agent.take() {
            self.session.ua = previous;
        }
    }
}

fn project(session: &Session, value: &Value, selector: Option<&str>) -> Result<Nav, String> {
    let status = value["status"]
        .as_u64()
        .and_then(|status| u16::try_from(status).ok())
        .ok_or("Auto crawl navigation returned no HTTP status")?;
    let html = serialize_doc(session.tree()?);
    let mut nav = turbo_surf_page::parse_nav_with_items(&html, &session.url, status, selector);
    nav.error = strategy_error(value);
    nav.retry_after = session
        .response_headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("retry-after"))
        .map(|(_, value)| value.clone());
    Ok(nav)
}

fn strategy_error(value: &Value) -> Option<String> {
    let strategy = value.get("strategy")?;
    let mode = strategy["mode"].as_str()?;
    if !matches!(mode, "blocked" | "undetermined") {
        return None;
    }
    let reason = strategy["reason"]
        .as_str()
        .unwrap_or("usable content was not established");
    let mut message = format!(
        "Automatic crawl is {mode}: {}",
        reason.chars().take(512).collect::<String>()
    );
    let error = strategy["attempts"]
        .as_array()
        .and_then(|steps| steps.iter().rev().find_map(|step| step["error"].as_str()));
    if let Some(error) = error {
        message.push_str(": ");
        message.extend(error.chars().take(512));
    }
    Some(message)
}

fn user_agent(session: &Session, start: &[String]) -> String {
    session.ua.clone().unwrap_or_else(|| {
        session
            .profile_for(start.first().map(String::as_str).unwrap_or("about:blank"))
            .user_agent
    })
}

// Drop large construction frames before the service enters a native JS runtime.
pub(super) fn crawl<'a>(
    session: &'a mut Session,
    args: &'a Value,
) -> Pin<Box<dyn Future<Output = Result<Value, String>> + 'a>> {
    Box::pin(crawl_inner(session, args))
}

async fn crawl_inner(session: &mut Session, args: &Value) -> Result<Value, String> {
    let options = crawl_tools::options(args)?;
    if options.start.is_empty() || options.max_pages == 0 {
        return Ok(json!([]));
    }
    if session.live.is_some() {
        let mut work = working_session(session).await?;
        let result = crawl_owned(&mut work.session, args, options).await?;
        finish_work(session, work).await?;
        Ok(result)
    } else {
        crawl_owned(session, args, options).await
    }
}

async fn crawl_owned(
    session: &mut Session,
    args: &Value,
    mut options: crawl::CrawlOptions,
) -> Result<Value, String> {
    if args.get("userAgent").is_none() {
        options.user_agent = user_agent(session, &options.start);
    }
    let (sender, receiver) = mpsc::channel(QUEUE_CAPACITY);
    let navigator = SessionNavigator(sender);
    if options.robots.is_some() {
        options.robots = Some(Arc::new(SharedRobots::new(
            RobotsCache::new(navigator.clone()).with_unreachable_disallow(),
        )));
    }
    let mut owner = if args.get("userAgent").is_some() {
        Owner::new(session, options.user_agent.clone())
    } else {
        Owner::fallback(session, options.user_agent.clone())
    };
    owner.pacing = Pacing::new(options.politeness_ms);
    let mut drive = crawl_driver(options, navigator);
    let mut service = owner.serve(receiver, arg_str(args, "itemSelector"));
    let records = tokio::select! {
        records = &mut drive => records,
        () = &mut service => drive.await,
    };
    Ok(json!(records
        .iter()
        .map(|record| json!({
            "url": record.url, "status": record.status, "title": record.title,
            "items": record.items, "error": record.error,
        }))
        .collect::<Vec<_>>()))
}

fn batch_options(args: &Value) -> Result<(Vec<String>, usize), String> {
    crawl_tools::reject_batch_policy(args)?;
    let values = args
        .get("urls")
        .and_then(Value::as_array)
        .ok_or("batch: missing 'urls' array")?;
    if values.len() > MAX_BATCH_URLS {
        return Err("batch: at most 10000 URLs are allowed".into());
    }
    // Preserve the existing batch filter and its duplicate/order semantics.
    let urls = values
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let concurrency = args.get("concurrency").map_or(Ok(4), |value| {
        value
            .as_u64()
            .filter(|value| (1..=256).contains(value))
            .map(|value| value as usize)
            .ok_or("batch: concurrency must be an integer between 1 and 256")
    })?;
    Ok((urls, concurrency))
}

pub(super) fn batch<'a>(
    session: &'a mut Session,
    args: &'a Value,
) -> Pin<Box<dyn Future<Output = Result<Value, String>> + 'a>> {
    Box::pin(batch_inner(session, args))
}

async fn batch_inner(session: &mut Session, args: &Value) -> Result<Value, String> {
    let (urls, concurrency) = batch_options(args)?;
    if urls.is_empty() {
        return Ok(json!([]));
    }
    if session.live.is_some() {
        let mut work = working_session(session).await?;
        let result = batch_owned(&mut work.session, urls, concurrency).await?;
        finish_work(session, work).await?;
        Ok(result)
    } else {
        batch_owned(session, urls, concurrency).await
    }
}

async fn batch_owned(
    session: &mut Session,
    urls: Vec<String>,
    concurrency: usize,
) -> Result<Value, String> {
    let agent = user_agent(session, &urls);
    let (sender, receiver) = mpsc::channel(QUEUE_CAPACITY);
    let navigator = SessionNavigator(sender);
    let mut owner = Owner::fallback(session, agent);
    let mut drive = batch_driver(navigator, urls, concurrency);
    let mut service = owner.serve(receiver, None);
    let records = tokio::select! {
        records = &mut drive => records,
        () = &mut service => drive.await,
    };
    Ok(json!(records
        .iter()
        .map(|(url, result)| batch_row(url, result))
        .collect::<Vec<_>>()))
}

fn batch_row(url: &str, result: &Result<Nav, String>) -> Value {
    match result {
        Ok(nav) => {
            let mut row = json!({"url":url,"status":nav.status,"title":nav.title});
            if let Some(error) = &nav.error {
                row["error"] = json!(error);
            }
            row
        }
        Err(error) => json!({"url":url,"error":error}),
    }
}

fn crawl_driver(
    options: crawl::CrawlOptions,
    navigator: SessionNavigator,
) -> Pin<Box<dyn Future<Output = Vec<crawl::Record>> + Send>> {
    Box::pin(crawl::crawl(options, Arc::new(navigator)))
}

type BatchResult = Vec<(String, Result<Nav, String>)>;

fn batch_driver(
    navigator: SessionNavigator,
    urls: Vec<String>,
    concurrency: usize,
) -> Pin<Box<dyn Future<Output = BatchResult> + Send>> {
    Box::pin(async move {
        stream::iter(urls)
            .map(|url| {
                let navigator = navigator.clone();
                async move {
                    let result = navigator.goto(&url).await;
                    (url, result)
                }
            })
            .buffered(concurrency)
            .collect::<BatchResult>()
            .await
    })
}

#[cfg(test)]
#[path = "auto_crawl_tests.rs"]
mod tests;
