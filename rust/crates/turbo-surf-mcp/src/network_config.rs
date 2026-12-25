//! Atomic admission for the session's two independent network policies.
use crate::Session;
use serde_json::{json, Value};
use turbo_surf_core::tracker_policy::TrackerConfig;

const ENTRY_TOOLS: &[&str] = &[
    "network_policy",
    "session_create",
    "session_restore",
    "create_page",
    "goto",
    "load",
    "render",
    "eval_js",
    "crawl",
    "batch",
    "fetch_raw",
    "fetch_json",
    "web_search",
    "detect_strategy",
    "mint_cookie",
    "provision_browser_sidecar",
];
const LISTS: &[&str] = &[
    "allowedHosts",
    "trackerHosts",
    "extraTrackerHosts",
    "trackerAllowHosts",
];
fn has_configuration(args: &Value) -> bool {
    LISTS.iter().any(|field| args.get(field).is_some()) || args.get("blockTrackers").is_some()
}
/// Busy controls and normal dispatch share the same configuration boundary.
pub(super) fn validate_tool(name: &str, args: &Value) -> Result<(), String> {
    if !ENTRY_TOOLS.contains(&name) && has_configuration(args) {
        return Err(
            "Network policy fields are unsupported for this tool; configure network_policy first"
                .into(),
        );
    }
    Ok(())
}
/// Keep policy fields off host controls that can bypass mutable session work.
pub(super) fn schemas(tools: &mut [Value]) {
    for tool in tools {
        if ENTRY_TOOLS.contains(&tool["name"].as_str().unwrap_or_default()) {
            tool["inputSchema"]["properties"]
                .as_object_mut()
                .unwrap()
                .extend(schema().as_object().unwrap().clone());
        }
    }
}
fn hosts(args: &Value, field: &str, nonempty: bool) -> Result<Option<Vec<String>>, String> {
    let Some(value) = args.get(field) else {
        return Ok(None);
    };
    let list = value
        .as_array()
        .ok_or_else(|| format!("{field} must be an array of host strings"))?;
    if list.len() > 256 || (nonempty && list.is_empty()) {
        return Err(format!(
            "{field} must contain {}..256 host strings",
            usize::from(nonempty)
        ));
    }
    let mut total = 0;
    let mut out = Vec::with_capacity(list.len());
    for value in list {
        let host = value
            .as_str()
            .ok_or_else(|| format!("{field} entries must be strings"))?;
        total += host.len();
        if host.len() > 4096 || total > 65536 {
            return Err(format!("{field} exceeds host input byte bounds"));
        }
        out.push(host.to_owned());
    }
    Ok(Some(out))
}
fn trackers(args: &Value, mut current: TrackerConfig) -> Result<Option<TrackerConfig>, String> {
    let mut changed = false;
    if let Some(value) = args.get("blockTrackers") {
        current.enabled = value.as_bool().ok_or("blockTrackers must be a boolean")?;
        changed = true;
    }
    if let Some(hosts) = hosts(args, "trackerHosts", false)? {
        current.replace_hosts = Some(hosts);
        changed = true;
    }
    if let Some(hosts) = hosts(args, "extraTrackerHosts", false)? {
        current.extra_hosts = hosts;
        changed = true;
    }
    if let Some(hosts) = hosts(args, "trackerAllowHosts", false)? {
        current.allow_hosts = hosts;
        changed = true;
    }
    Ok(changed.then_some(current))
}
pub(super) fn apply(session: &mut Session, args: &Value) -> Result<(), String> {
    if !args.is_object() {
        return Err("Network policy arguments must be an object".into());
    }
    if !has_configuration(args) {
        return Ok(());
    }
    let access = session.client_hints.network_conditions().access();
    let allowed = hosts(args, "allowedHosts", true)?;
    let trackers = trackers(args, access.tracker_config())?;
    access.configure(allowed.as_deref(), trackers)?;
    if access.domain_restricted() {
        session.background_tasks = crate::background_tasks::Registry::default();
    }
    Ok(())
}
/// Read host policy without entering a live Page or draining guest work.
pub(super) fn status(session: &Session) -> Value {
    let access = session.client_hints.network_conditions().access();
    json!({"domainRestricted":access.domain_restricted(), "blockTrackers":access.tracker_config().enabled,
        "blockedTrackers":access.blocked_tracker_count(), "trackerListVersion":turbo_surf_core::tracker_policy::TRACKER_LIST_VERSION})
}

/// Additive properties for policy configuration and named-session creation.
pub(super) fn schema() -> Value {
    let list = json!({"type":"array","maxItems":256,"items":{"type":"string","maxLength":4096}});
    let mut allowed = list.clone();
    allowed["minItems"] = json!(1);
    json!({
        "allowedHosts":allowed,
        "blockTrackers":{"type":"boolean","default":false,"description":"Enable only the tracker blocklist; other browser settings stay independent. Omission preserves the current setting."},
        "trackerHosts":list,
        "extraTrackerHosts":list,
        "trackerAllowHosts":list
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn access(session: &Session) -> turbo_surf_core::network_access::NetworkAccess {
        session.client_hints.network_conditions().access()
    }
    fn configuration(session: &Session) -> Value {
        let config = access(session).tracker_config();
        json!({"enabled":config.enabled,"replace":config.replace_hosts,"extra":config.extra_hosts,"allow":config.allow_hosts})
    }
    #[test]
    fn default_and_partial_updates_preserve_browser_state_and_tracker_overrides() {
        let mut session = Session {
            mode: "fast".into(),
            ua: Some("custom-agent".into()),
            headers: std::collections::BTreeMap::from([("x-kept".into(), "value".into())]),
            solver: Some(Box::new(turbo_surf_core::challenge::BrowserSolver::new(
                "unused".into(),
            ))),
            ..Default::default()
        };
        session.jar.add("kept", "secret", "app.test", "/", None);
        session.client_hints.set_offline(true);
        let cookies = session.jar.storage_state();
        assert!(!access(&session).tracker_config().enabled);
        apply(&mut session, &json!({"unrelated":true})).unwrap();
        assert!(!access(&session).domain_restricted());
        apply(&mut session, &json!({"trackerHosts":["blocked.test"],"extraTrackerHosts":["extra.test"],"trackerAllowHosts":["safe.test"]})).unwrap();
        assert!(!access(&session).tracker_config().enabled);
        let stored = configuration(&session);
        for enabled in [true, false, true] {
            apply(&mut session, &json!({"blockTrackers":enabled})).unwrap();
            let mut expected = stored.clone();
            expected["enabled"] = json!(enabled);
            assert_eq!(configuration(&session), expected);
        }
        apply(&mut session, &json!({"allowedHosts":["*.test"]})).unwrap();
        assert!(access(&session).tracker_config().enabled);
        assert!(access(&session).check("https://blocked.test/").is_err());
        assert_eq!(session.mode, "fast");
        assert_eq!(session.ua.as_deref(), Some("custom-agent"));
        assert_eq!(session.headers.get("x-kept").unwrap(), "value");
        assert_eq!(session.jar.storage_state(), cookies);
        assert_eq!(session.solver.as_ref().unwrap().name(), "browser");
        assert!(session.client_hints.is_offline());
    }
    #[test]
    fn all_known_field_types_and_list_byte_bounds_reject_before_mutation() {
        let mut session = Session::default();
        for args in [Value::Null, json!([]), json!(true)] {
            assert!(apply(&mut session, &args).is_err());
        }
        for invalid in [Value::Null, json!("on"), json!(1), json!([])] {
            assert!(apply(&mut session, &json!({"blockTrackers":invalid}))
                .unwrap_err()
                .contains("blockTrackers"));
        }
        for &field in LISTS {
            for invalid in [
                Value::Null,
                json!("host.test"),
                json!(true),
                json!([7]),
                json!(vec!["a.test"; 257]),
                json!(["x".repeat(4097)]),
                json!(vec!["a".repeat(4096); 17]),
            ] {
                assert!(
                    apply(&mut session, &json!({field:invalid,"blockTrackers":true}))
                        .unwrap_err()
                        .contains(field),
                    "{field}"
                );
                assert!(!access(&session).tracker_config().enabled);
                assert!(!access(&session).domain_restricted());
            }
        }
        assert!(apply(&mut session, &json!({"allowedHosts":[]})).is_err());
    }
    #[test]
    fn empty_tracker_lists_are_explicit_and_omitted_fields_stay_unchanged() {
        let mut session = Session::default();
        apply(&mut session,&json!({"blockTrackers":true,"trackerHosts":[],"extraTrackerHosts":["blocked.test"],"trackerAllowHosts":["safe.test"]})).unwrap();
        apply(&mut session, &json!({"extraTrackerHosts":[]})).unwrap();
        assert_eq!(
            configuration(&session),
            json!({"enabled":true,"replace":[],"extra":[],"allow":["safe.test"]})
        );
        apply(&mut session, &json!({"trackerAllowHosts":[]})).unwrap();
        assert_eq!(
            access(&session).tracker_config().allow_hosts,
            Vec::<String>::new()
        );
        assert!(access(&session)
            .check("https://google-analytics.com/")
            .is_ok());
    }
    #[test]
    fn invalid_hosts_and_frozen_domain_updates_cannot_partially_toggle_trackers() {
        let mut session = Session::default();
        for &field in LISTS {
            assert!(apply(
                &mut session,
                &json!({field:["https://bad.test/path"],"blockTrackers":true})
            )
            .is_err());
            assert!(!access(&session).tracker_config().enabled);
            assert!(!access(&session).domain_restricted());
        }
        apply(&mut session, &json!({"allowedHosts":["allowed.test"]})).unwrap();
        assert!(access(&session).check("https://allowed.test/").is_ok());
        assert!(apply(
            &mut session,
            &json!({"allowedHosts":["other.test"],"blockTrackers":true})
        )
        .is_err());
        assert!(!access(&session).tracker_config().enabled);
        assert!(access(&session).check("https://other.test/").is_err());
        apply(
            &mut session,
            &json!({"allowedHosts":["allowed.test"],"blockTrackers":true}),
        )
        .unwrap();
        assert!(access(&session).tracker_config().enabled);
    }
    #[test]
    fn schema_matches_public_names_and_independent_flag_default() {
        let schema = schema();
        assert_eq!(schema["blockTrackers"]["default"], false);
        assert_eq!(schema["allowedHosts"]["minItems"], 1);
        for &field in LISTS {
            assert_eq!(schema[field]["maxItems"], 256);
            assert_eq!(schema[field]["items"]["type"], "string");
        }
    }
}
