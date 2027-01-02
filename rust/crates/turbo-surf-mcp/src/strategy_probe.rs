//! Resource-bounded selected-session environment diagnostics.
use crate::Session;
use serde_json::Value;
use std::time::{Duration, Instant};
use turbo_dom_parser::rtdom::Tree;
#[path = "strategy_probe_snapshot.rs"]
mod snapshot;

const MAX_SOURCE: usize = 1024 * 1024;
const MAX_HTML: usize = 4 * 1024 * 1024;

// A supplied classic program has no proven document script-admission provenance.
// The document diagnostic below uses the native loader instead of this path.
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
        return Err("Automatic environment probe unavailable for CSP documents; native policy admission of a supplied classic program is not certified".into());
    }
    Ok(())
}

pub(super) async fn probe(session: &mut Session) -> Result<Value, String> {
    let deadline = Instant::now() + Duration::from_millis(session.strategy.deadline_ms);
    probe_until(session, deadline).await
}

pub(super) async fn probe_until(session: &Session, deadline: Instant) -> Result<Value, String> {
    let html = crate::serialize_doc(session.tree()?);
    if html.len() > MAX_HTML {
        return Err("Automatic environment probe exceeds 4 MiB document budget".into());
    }
    let snapshot = snapshot::capture(session, html, deadline)?;
    let mut provenance = snapshot.provenance.clone();
    provenance["execution"] = serde_json::json!("native-document");
    provenance["responsePolicy"] = serde_json::json!(
        "native document CSP, CORS, integrity, effective-base and response admission"
    );
    provenance["headerLeaseOrigins"] = serde_json::json!(snapshot.requests.lease_count());
    provenance["requestHeaders"] = serde_json::json!("owned base headers and all-origin identity leases, expiry checked at each native network hop");
    let (context, requests) = context(snapshot, String::new());
    let mut report =
        turbo_surf_render::probe_document_with_context(turbo_surf_render::DocumentProbeContext {
            context,
            requests,
        })
        .await?;
    report["context"] = provenance;
    Ok(report)
}

/// A fetched analysis program keeps its selected identity without executing HTML scripts.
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
    let snapshot = snapshot::capture(session, html.to_owned(), deadline)?;
    let mut provenance = snapshot.provenance.clone();
    provenance["sourceRequests"] = serde_json::json!(0);
    let (context, _) = context(snapshot, source.to_owned());
    let report = turbo_surf_render::probe_globals_with_context(context).await?;
    let mut report = serde_json::to_value(report).map_err(|error| error.to_string())?;
    report["context"] = provenance;
    Ok(report)
}

fn context(
    snapshot: snapshot::Snapshot,
    program: String,
) -> (
    turbo_surf_render::ProbeContext,
    turbo_surf_render::diagnostic_request::DiagnosticRequestSnapshot,
) {
    let requests = snapshot.requests;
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
        program,
        event_log: None,
    };
    (context, requests)
}

#[cfg(test)]
#[path = "strategy_probe_tests.rs"]
mod tests;
