//! Resource-bounded environment-read diagnostics for automatic navigation.
use crate::Session;
use std::time::{Duration, Instant};
#[path = "strategy_probe_snapshot.rs"]
mod snapshot;
use serde_json::Value;
use turbo_dom_parser::rtdom::{tree::Handle, NodeRef, Tree};
use turbo_surf_core::net::{fetch_html, FetchOptions, FetchResult};
use turbo_surf_core::request_context::{Destination, RequestContext, RequestMode};

const MAX_SCRIPTS: usize = 32;
const MAX_SOURCE: usize = 1024 * 1024;
const MAX_HTML: usize = 4 * 1024 * 1024;
const MAX_ANCESTRY: usize = 512;

fn javascript_mime(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "application/javascript"
            | "text/javascript"
            | "application/ecmascript"
            | "text/ecmascript"
            | "application/x-javascript"
            | "application/x-ecmascript"
            | "text/jscript"
            | "text/livescript"
            | "text/javascript1.0"
            | "text/javascript1.1"
            | "text/javascript1.2"
            | "text/javascript1.3"
            | "text/javascript1.4"
            | "text/javascript1.5"
            | "text/x-javascript"
            | "text/x-ecmascript"
    )
}
fn classic(tree: &Tree, node: Handle) -> Result<bool, String> {
    if tree.has_attribute(node, "nomodule") {
        return Ok(false);
    }
    if let Some(kind) = tree.get_attribute(node, "type") {
        let kind = kind.trim();
        if kind.eq_ignore_ascii_case("module") {
            return Err("Automatic environment probe unavailable for module scripts; normal module rendering remains enabled".into());
        }
        return Ok(kind.is_empty() || javascript_mime(kind));
    }
    Ok(tree
        .get_attribute(node, "language")
        .is_none_or(|language| language.is_empty() || javascript_mime(&format!("text/{language}"))))
}
fn active(tree: &Tree, node: Handle) -> Result<bool, String> {
    let mut ancestor = NodeRef::new(tree, node).parent();
    let mut depth = 0;
    while let Some(parent) = ancestor {
        depth += 1;
        if depth > MAX_ANCESTRY {
            return Err("Automatic environment probe exceeds ancestor budget".into());
        }
        if tree.tag_name(parent.handle()).is_some_and(|name| {
            name.eq_ignore_ascii_case("template") || name.eq_ignore_ascii_case("noscript")
        }) {
            return Ok(false);
        }
        ancestor = parent.parent();
    }
    Ok(true)
}

#[derive(Debug)]
enum Source {
    Inline(String),
    External { url: String, suffix: String },
}
#[derive(Debug)]
struct Plan {
    scripts: Vec<Source>,
    reserved: usize,
}
fn reserve(total: &mut usize, bytes: usize) -> Result<(), String> {
    *total = total
        .checked_add(bytes)
        .filter(|total| *total <= MAX_SOURCE)
        .ok_or("Automatic environment probe exceeds 1 MiB aggregate script budget")?;
    Ok(())
}
fn external(base: &str, src: &str) -> Result<Source, String> {
    let url = turbo_surf_core::url::resolve(base, src)
        .filter(|url| turbo_surf_core::url::is_http_url(url))
        .filter(|url| url.len() <= 16_384)
        .ok_or("Automatic environment probe requires a nonempty HTTP(S) script URL")?;
    let suffix = format!("\n//# sourceURL={url}");
    Ok(Source::External { url, suffix })
}
fn plan(tree: &Tree, base: &str) -> Result<Plan, String> {
    if tree.query_selector("base").is_some() {
        return Err("Automatic environment probe unavailable for documents with a base element; effective base under CSP is not certified".into());
    }
    let mut scripts = Vec::new();
    let mut reserved = 0;
    for &node in tree.query_selector_all("script").iter() {
        if !active(tree, node)? || !classic(tree, node)? {
            continue;
        }
        if scripts.len() == MAX_SCRIPTS {
            return Err("Automatic environment probe exceeds 32 script budget".into());
        }
        if !scripts.is_empty() {
            reserve(&mut reserved, turbo_surf_render::SCRIPT_BOUNDARY.len())?;
        }
        let source = match tree.get_attribute(node, "src") {
            Some(src) => external(base, src)?,
            None => Source::Inline(tree.text_content(node)),
        };
        reserve(
            &mut reserved,
            match &source {
                Source::Inline(text) => text.len(),
                Source::External { suffix, .. } => suffix.len(),
            },
        )?;
        scripts.push(source);
    }
    Ok(Plan { scripts, reserved })
}
fn response_allowed(response: &FetchResult) -> Result<(), String> {
    if !(200..300).contains(&response.status) {
        return Err(format!(
            "Automatic environment probe script returned HTTP {}",
            response.status
        ));
    }
    let mime = response
        .content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let nosniff = response
        .headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("x-content-type-options"))
        .and_then(|(_, value)| value.split(',').next())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("nosniff"));
    if (nosniff && !javascript_mime(&mime))
        || ["image/", "audio/", "video/"]
            .iter()
            .any(|prefix| mime.starts_with(prefix))
        || mime == "text/csv"
    {
        return Err(
            "Automatic environment probe script is blocked by its response MIME type".into(),
        );
    }
    Ok(())
}
fn policy_available(tree: &Tree, headers: &[(String, String)]) -> Result<(), String> {
    let header_policy = headers.iter().any(|(name, _)| {
        matches!(
            name.to_ascii_lowercase().as_str(),
            "content-security-policy" | "content-security-policy-report-only"
        )
    });
    let meta_policy = tree.query_selector_all("meta").iter().any(|&node| {
        tree.get_attribute(node, "http-equiv").is_some_and(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "content-security-policy" | "content-security-policy-report-only"
            )
        })
    });
    if header_policy || meta_policy {
        return Err("Automatic environment probe unavailable for CSP documents; native policy diagnostic admission is not certified".into());
    }
    Ok(())
}

async fn fetch_script(
    snapshot: &mut snapshot::Snapshot,
    url: &str,
    remaining: usize,
) -> Result<String, String> {
    if remaining == 0 {
        return Err(
            "Automatic environment probe exhausted aggregate script budget before fetch".into(),
        );
    }
    if snapshot.deadline <= Instant::now() {
        return Err("Automatic environment probe deadline exceeded before source fetch".into());
    }
    let seed = snapshot
        .seeds
        .get(url)
        .ok_or("Automatic environment probe source was not in the admitted snapshot")?;
    snapshot.requests.push(url.into());
    let effects = snapshot.storage.response_storage_effects();
    let headers = snapshot.storage.request_headers(seed.headers.clone());
    let mut context =
        RequestContext::resource(&snapshot.url, Destination::Script, RequestMode::NoCors);
    context.apply_referrer_policy_headers(&snapshot.response_headers);
    let credentials = snapshot.storage.http_credentials();
    let options = FetchOptions {
        max_bytes: Some(remaining + 1),
        allow_non_html: true,
        response_side_effects: Some(effects.as_ref()),
        context: Some(context),
        network_access: Some(snapshot.hints.network_conditions().access()),
        client_hints: Some(&snapshot.hints),
        headers,
        jar: Some(&mut snapshot.jar),
        profile: Some(&seed.profile),
        http_credentials: credentials.as_ref(),
        now: crate::sidecar_tools::now_ms(),
        ..Default::default()
    };
    let response = tokio::time::timeout_at(
        tokio::time::Instant::from_std(snapshot.deadline),
        fetch_html(url, options),
    )
    .await
    .map_err(|_| "Automatic environment probe source deadline exceeded")?
    .map_err(|error| error.to_string())?;
    response_allowed(&response)?;
    if response.html.len() > remaining {
        return Err("Automatic environment probe exceeds 1 MiB aggregate script budget".into());
    }
    Ok(response.html)
}
async fn program(snapshot: &mut snapshot::Snapshot, plan: Plan) -> Result<String, String> {
    let mut remaining = MAX_SOURCE - plan.reserved;
    let mut output = String::with_capacity(plan.reserved);
    for (index, source) in plan.scripts.into_iter().enumerate() {
        if index > 0 {
            output.push_str(turbo_surf_render::SCRIPT_BOUNDARY);
        }
        match source {
            Source::Inline(text) => output.push_str(&text),
            Source::External { url, suffix } => {
                let text = fetch_script(snapshot, &url, remaining).await?;
                remaining -= text.len();
                output.push_str(&text);
                output.push_str(&suffix);
            }
        }
    }
    Ok(output)
}

pub(super) async fn probe(session: &mut Session) -> Result<Value, String> {
    let deadline = Instant::now() + Duration::from_millis(session.strategy.deadline_ms);
    probe_until(session, deadline).await
}

pub(super) async fn probe_until(session: &Session, deadline: Instant) -> Result<Value, String> {
    let tree = session.tree()?;
    let html = crate::serialize_doc(tree);
    if html.len() > MAX_HTML {
        return Err("Automatic environment probe exceeds 4 MiB document budget".into());
    }
    policy_available(tree, &session.response_headers)?;
    let sources = plan(tree, &session.url)?;
    let mut snapshot = snapshot::capture(session, html, &sources, deadline)?;
    let source = program(&mut snapshot, sources).await?;
    execute(snapshot, source).await
}

/// A fetched analysis program keeps its selected identity without collecting page scripts twice.
pub(super) async fn probe_program(
    session: &Session,
    html: &str,
    source: &str,
) -> Result<Value, String> {
    if html.len() > MAX_HTML || source.len() > MAX_SOURCE {
        return Err("Automatic environment probe exceeds document or source budget".into());
    }
    let tree = Tree::parse(html);
    policy_available(session.tree()?, &session.response_headers)?;
    policy_available(&tree, &session.response_headers)?;
    let deadline = Instant::now() + Duration::from_millis(session.strategy.deadline_ms);
    let empty = Plan {
        scripts: Vec::new(),
        reserved: 0,
    };
    let snapshot = snapshot::capture(session, html.to_owned(), &empty, deadline)?;
    execute(snapshot, source.to_owned()).await
}

async fn execute(snapshot: snapshot::Snapshot, source: String) -> Result<Value, String> {
    let mut provenance = snapshot.provenance.clone();
    provenance["sourceRequests"] = serde_json::json!(snapshot.requests.len());
    let context = turbo_surf_render::ProbeContext {
        html: snapshot.html,
        url: snapshot.url,
        cookies: snapshot.jar.storage_state(),
        ua: snapshot
            .identity
            .request_user_agent()
            .unwrap_or_default()
            .to_owned(),
        client_hints: snapshot.hints,
        response_headers: snapshot.response_headers,
        storage: snapshot.storage,
        response_metadata: snapshot.response_metadata,
        options: snapshot.options,
        deadline: snapshot.deadline,
        program: source,
        event_log: None,
    };
    let report = turbo_surf_render::probe_globals_with_context(context).await?;
    let mut report = serde_json::to_value(report).map_err(|error| error.to_string())?;
    report["context"] = provenance;
    Ok(report)
}

#[cfg(test)]
#[path = "strategy_probe_tests.rs"]
mod tests;
