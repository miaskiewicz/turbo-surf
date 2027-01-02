//! Configure automatic navigation and probe an already selected HTTP URL.
use crate::Session;
use serde_json::{json, Value};

fn target(value: &str) -> Result<String, String> {
    let parsed = url::Url::parse(value).map_err(|_| "set_mode: url must be an HTTP(S) URL")?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || value.len() > 16_384
    {
        return Err(
            "set_mode: url must use HTTP(S) without credentials, at most 16384 bytes".into(),
        );
    }
    Ok(parsed.to_string())
}
fn selected(session: &Session, args: &Value) -> Result<Option<String>, String> {
    match args.get("url") {
        Some(value) => target(value.as_str().ok_or("set_mode: url must be a string")?).map(Some),
        None if turbo_surf_core::url::is_http_url(&session.url) => target(&session.url).map(Some),
        None => Ok(None),
    }
}

pub(super) async fn set(session: &mut Session, args: &Value) -> Result<Value, String> {
    if args.get("mode").and_then(Value::as_str) != Some("auto") {
        return Err("Automatic mode configuration requires mode:auto".into());
    }
    if ["target", "frame", "ref", "document_generation"]
        .iter()
        .any(|field| args.get(field).is_some())
    {
        return Err("set_mode:auto is session-wide; omit document addresses".into());
    }
    // Validate the target before the settings transaction. Network errors after
    // configuration retain the caller's explicit intent to use auto mode.
    let target = selected(session, args)?;
    let mut result = crate::render_policy::set_mode(session, args)?;
    let Some(target) = target else {
        result["pending_navigation"] = json!(true);
        return Ok(result);
    };
    let mut probe = args.clone();
    probe["url"] = json!(target);
    let decision = crate::strategy_tools::detect(session, &probe)
        .await
        .map_err(|error| format!("Auto mode is configured; strategy detection failed: {error}"))?;
    result["strategy"] = decision;
    Ok(result)
}

#[cfg(test)]
#[path = "auto_mode_tests.rs"]
mod tests;
