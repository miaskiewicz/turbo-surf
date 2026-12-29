//! Owned diagnostic state. No mutable selected-session backing crosses an await.
use super::{Plan, Source};
use crate::Session;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;
use turbo_surf_core::{cookies::CookieJar, fingerprint::Profile, request_context::ClientHints};

const MAX_COOKIES: usize = 8 * 1024 * 1024;
const MAX_HEADERS: usize = 64 * 1024;

pub(super) struct RequestSeed {
    pub headers: BTreeMap<String, String>,
    pub profile: Profile,
}

pub(super) struct Snapshot {
    pub html: String,
    pub url: String,
    pub response_headers: Vec<(String, String)>,
    pub response_metadata: turbo_surf_render::DocumentResponseMetadata,
    pub jar: CookieJar,
    pub hints: ClientHints,
    pub storage: turbo_surf_render::BrowserStorage,
    pub identity: Arc<turbo_surf_render::RenderIdentity>,
    pub options: turbo_surf_render::PageSessionOptions,
    pub deadline: Instant,
    pub seeds: BTreeMap<String, RequestSeed>,
    pub requests: Vec<String>,
    pub provenance: Value,
}

fn page_url(value: &str) -> Result<String, String> {
    let parsed = url::Url::parse(value)
        .map_err(|_| "Automatic environment probe requires a loaded HTTP(S) document")?;
    if value.len() > 16_384
        || !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(
            "Automatic environment probe requires an HTTP(S) document without URL credentials"
                .into(),
        );
    }
    Ok(parsed.to_string())
}

fn header_bytes<'a>(
    headers: impl IntoIterator<Item = (&'a String, &'a String)>,
) -> Result<usize, String> {
    headers
        .into_iter()
        .try_fold(0usize, |total, (name, value)| {
            total
                .checked_add(name.len())
                .and_then(|sum| sum.checked_add(value.len()))
                .filter(|sum| *sum <= MAX_HEADERS)
                .ok_or_else(|| "Automatic environment probe headers exceed 64 KiB".into())
        })
}

pub(super) fn capture(
    session: &Session,
    html: String,
    plan: &Plan,
    deadline: Instant,
) -> Result<Snapshot, String> {
    if deadline <= Instant::now() {
        return Err("Automatic environment probe deadline exceeded before snapshot".into());
    }
    let url = page_url(&session.url)?;
    let identity = Arc::new(turbo_surf_render::RenderIdentity::new(
        session.ua.as_deref(),
        (!session.fingerprint.is_empty()).then_some(session.fingerprint.as_str()),
    )?);
    let cookies = session.jar.storage_state();
    if cookies.len() > MAX_COOKIES {
        return Err("Automatic environment probe cookie state exceeds 8 MiB".into());
    }
    header_bytes(
        session
            .response_headers
            .iter()
            .map(|(key, value)| (key, value)),
    )?;
    let storage = session.browsing_storage.isolated_snapshot()?;
    let hints = storage.client_hints(session.client_hints.isolated_snapshot()?);
    let admitted_at = crate::sidecar_tools::now_ms();
    let mut seeds = BTreeMap::new();
    // Lease values are eligible at admission, with no managed-browser owner retained.
    for source in &plan.scripts {
        if let Source::External { url, .. } = source {
            let mut headers = session.request_headers();
            headers.extend(session.sidecar.headers_for(url, admitted_at));
            header_bytes(&headers)?;
            seeds.insert(
                url.clone(),
                RequestSeed {
                    headers,
                    profile: session.profile_for(url),
                },
            );
        }
    }
    let provenance = json!({
        "execution":"bounded-classic-program",
        "url":url,
        "documentGeneration":session.snapshot_document_generation,
        "snapshotAt":admitted_at,
        "identity":identity.provenance_with_locale(storage.identity_locale().as_deref()),
        "origin":"selected-session fetched document",
        "cookieCount":session.jar.size(),
        "cookieEffects":"isolated-discarded",
        "storage":{
            "webStorage":"ordinary partition-zero localStorage and selected-tab sessionStorage snapshot",
            "ephemeralPartitions":"fresh",
            "indexedDB":"fresh",
            "cacheStorage":"fresh",
            "httpCache":"cold"
        },
        "requestHeaders":"eligible values frozen at diagnostic admission",
        "responsePolicy":"captured from the fetched document; CSP diagnostic unavailable",
        "liveStateImported":false
    });
    let options = turbo_surf_render::PageSessionOptions {
        timezone: session.timezone.get(),
        identity: Some(identity.clone()),
        ..Default::default()
    };
    Ok(Snapshot {
        html,
        url,
        response_headers: session.response_headers.clone(),
        response_metadata: session.response_metadata.clone(),
        jar: session.jar.fork_for_request(),
        hints,
        storage,
        identity,
        options,
        deadline,
        seeds,
        requests: Vec::new(),
        provenance,
    })
}

#[cfg(test)]
#[path = "strategy_probe_snapshot_tests.rs"]
mod tests;
