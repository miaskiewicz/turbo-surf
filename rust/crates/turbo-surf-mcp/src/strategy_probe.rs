//! Resource-bounded environment-read diagnostics for automatic navigation.
use crate::Session;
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
async fn fetch_script(
    session: &mut Session,
    url: &str,
    remaining: usize,
) -> Result<String, String> {
    if remaining == 0 {
        return Err(
            "Automatic environment probe exhausted aggregate script budget before fetch".into(),
        );
    }
    session.requests.push(url.into());
    let profile = session.profile_for(url);
    let effects = session.browsing_storage.response_storage_effects();
    let headers = session.request_headers_for(url);
    let options = FetchOptions {
        max_bytes: Some(remaining + 1),
        allow_non_html: true,
        response_side_effects: Some(effects.as_ref()),
        context: Some(RequestContext::resource(
            &session.url,
            Destination::Script,
            RequestMode::NoCors,
        )),
        network_access: Some(session.client_hints.network_conditions().access()),
        client_hints: Some(&session.client_hints),
        headers,
        jar: Some(&mut session.jar),
        profile: Some(&profile),
        now: crate::sidecar_tools::now_ms(),
        ..Default::default()
    };
    let response = fetch_html(url, options)
        .await
        .map_err(|error| error.to_string())?;
    response_allowed(&response)?;
    if response.html.len() > remaining {
        return Err("Automatic environment probe exceeds 1 MiB aggregate script budget".into());
    }
    Ok(response.html)
}
async fn program(session: &mut Session, plan: Plan) -> Result<String, String> {
    let mut remaining = MAX_SOURCE - plan.reserved;
    let mut output = String::with_capacity(plan.reserved);
    for (index, source) in plan.scripts.into_iter().enumerate() {
        if index > 0 {
            output.push_str(turbo_surf_render::SCRIPT_BOUNDARY);
        }
        match source {
            Source::Inline(text) => output.push_str(&text),
            Source::External { url, suffix } => {
                let text = fetch_script(session, &url, remaining).await?;
                remaining -= text.len();
                output.push_str(&text);
                output.push_str(&suffix);
            }
        }
    }
    Ok(output)
}

pub(super) async fn probe(session: &mut Session) -> Result<Value, String> {
    let html = crate::serialize_doc(session.tree()?);
    if html.len() > MAX_HTML {
        return Err("Automatic environment probe exceeds 4 MiB document budget".into());
    }
    let sources = plan(session.tree()?, &session.url)?;
    let source = program(session, sources).await?;
    let report = turbo_surf_render::probe_globals(&html, &source)?;
    serde_json::to_value(report).map_err(|error| error.to_string())
}

#[cfg(test)]
#[path = "strategy_probe_tests.rs"]
mod tests;
