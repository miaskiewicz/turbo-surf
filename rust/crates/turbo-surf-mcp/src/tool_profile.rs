//! Optional compact MCP tool profile + version-matched guidance (#552).
//!
//! The server advertises every registered tool by default (the `Full` profile).
//! A client that wants a smaller schema footprint can opt into the `Compact`
//! profile — a curated typed browsing + extraction subset, one tool per core
//! agent step. The compact profile only changes what `tools/list` *advertises*;
//! every full-profile tool stays callable through `tools/call`, so the full
//! capability surface is preserved (an agent can still reach a hidden tool by
//! name). This trades discoverability for fewer tool-schema tokens.
//!
//! Guidance is served two ways that cost nothing until needed:
//!   * a short, version-stamped `initialize` `instructions` string naming the
//!     active profile and the workflow resource, and
//!   * an on-demand `turbo-surf://workflow` MCP resource carrying the
//!     step-by-step browsing+extraction loop (read via `resources/read`).
use crate::VERSION;
use serde_json::{json, Value};

/// Environment variable that selects the advertised profile at launch.
pub(crate) const ENV: &str = "TURBO_SURF_MCP_PROFILE";

/// URI of the on-demand workflow resource.
pub(crate) const WORKFLOW_URI: &str = "turbo-surf://workflow";

/// The curated compact surface: one tool per core agent step (navigate, open,
/// read, extract, act, wait, search). Every name here is advertised by the full
/// profile too; the compact profile simply hides the rest.
pub(crate) const COMPACT_TOOLS: &[&str] = &[
    // navigation
    "goto",
    "reload",
    "go_back",
    "go_forward",
    // retained live Page
    "create_page",
    // reads
    "markdown",
    "text",
    "html",
    "links",
    "interactive_elements",
    "accessibility_tree",
    "snapshot",
    "screenshot",
    // typed extraction
    "query",
    "find_text",
    "extract",
    // actions
    "click",
    "fill",
    "submit",
    "select_option",
    // real-time waits
    "wait_for_selector",
    "wait_for_text",
    "wait_for_load_state",
    // search
    "web_search",
];

/// Which advertised tool surface `tools/list` returns.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum Profile {
    /// Every registered tool (the historical default; full capability).
    #[default]
    Full,
    /// A curated typed browsing + extraction subset — fewer schema tokens.
    Compact,
}

impl Profile {
    /// Read the profile from [`ENV`]. Unset / unknown values stay [`Profile::Full`].
    pub(crate) fn from_env() -> Self {
        Self::parse(std::env::var(ENV).ok().as_deref())
    }

    /// Parse a profile selector. Only an exact (whitespace-trimmed) `"compact"`
    /// selects the compact surface; everything else (including `None`, `"full"`
    /// and typos) stays [`Profile::Full`] so an unrecognized value never hides
    /// tools silently.
    pub(crate) fn parse(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some("compact") => Self::Compact,
            _ => Self::Full,
        }
    }

    /// Stable lowercase label used in guidance and diagnostics.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Compact => "compact",
        }
    }
}

/// Filter a `tools/list` result down to the active profile. `Full` returns the
/// list unchanged; `Compact` retains only [`COMPACT_TOOLS`].
pub(crate) fn apply(mut tools: Value, profile: Profile) -> Value {
    if profile == Profile::Full {
        return tools;
    }
    if let Some(list) = tools.get_mut("tools").and_then(Value::as_array_mut) {
        list.retain(|tool| COMPACT_TOOLS.contains(&tool["name"].as_str().unwrap_or_default()));
    }
    tools
}

/// Short, version-stamped `initialize` guidance: what the server is, which
/// profile is active, how to switch, and where the workflow resource lives.
pub(crate) fn instructions(profile: Profile) -> String {
    format!(
        "turbo-surf {VERSION} — browserless, native-speed crawler + extractor (no Chromium). \
         Active tool profile: {label}. The compact profile advertises a curated typed \
         browsing + extraction subset ({count} tools) to cut tool-schema tokens; every \
         full-profile tool stays callable by name regardless of profile. Select the surface \
         at launch with {ENV}=compact|full. For the step-by-step browsing + extraction loop, \
         read the resource {WORKFLOW_URI} on demand (resources/read) rather than paying for it \
         in every schema.",
        label = profile.label(),
        count = COMPACT_TOOLS.len(),
    )
}

/// The one advertised MCP resource descriptor (`resources/list`).
fn descriptor() -> Value {
    json!({
        "uri": WORKFLOW_URI,
        "name": "Browsing + extraction workflow",
        "description": "Version-matched, step-by-step guidance for driving turbo-surf \
                        with the compact tool profile.",
        "mimeType": "text/markdown",
    })
}

/// `resources/list`: the server advertises exactly one on-demand resource.
pub(crate) fn resources_list() -> Value {
    json!({ "resources": [descriptor()] })
}

/// Version-matched workflow guidance body (the `turbo-surf://workflow` contents).
fn workflow_markdown() -> String {
    let steps = COMPACT_TOOLS.join(", ");
    format!(
        "# turbo-surf browsing + extraction workflow ({VERSION})\n\n\
         Compact profile tools, in loop order: {steps}.\n\n\
         1. Navigate: `goto` for a one-shot fetch+parse, or `create_page` for a retained \
         live Page when you need waits and actions.\n\
         2. Read: `markdown` / `text` / `html` / `links` for content; \
         `interactive_elements` / `accessibility_tree` / `snapshot` to see affordances; \
         `screenshot` for pixels.\n\
         3. Extract: `query` (typed selector reads), `find_text`, or `extract` \
         (schema-driven records).\n\
         4. Act: `click` / `fill` / `select_option` / `submit` on the live Page.\n\
         5. Wait: `wait_for_selector` / `wait_for_text` / `wait_for_load_state` before \
         the next read.\n\
         6. Search the web with `web_search`.\n\n\
         Any full-profile tool (e.g. `eval_js`, `workflow`, `form_plan`) remains callable \
         by name even under the compact profile."
    )
}

/// `resources/read`: resolve a `uri` param to its contents. Only
/// [`WORKFLOW_URI`] is known; any other (or missing) uri is an explicit error.
pub(crate) fn read(params: &Value) -> Result<Value, String> {
    let uri = params
        .get("uri")
        .and_then(Value::as_str)
        .ok_or("resources/read: missing 'uri'")?;
    if uri != WORKFLOW_URI {
        return Err(format!("resources/read: unknown resource '{uri}'"));
    }
    Ok(json!({
        "contents": [{
            "uri": WORKFLOW_URI,
            "mimeType": "text/markdown",
            "text": workflow_markdown(),
        }],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_selects_compact_only_on_exact_trimmed_token() {
        assert_eq!(Profile::parse(Some("compact")), Profile::Compact);
        assert_eq!(Profile::parse(Some("  compact\n")), Profile::Compact);
        assert_eq!(Profile::parse(Some("full")), Profile::Full);
        assert_eq!(Profile::parse(Some("Compact")), Profile::Full);
        assert_eq!(Profile::parse(Some("")), Profile::Full);
        assert_eq!(Profile::parse(None), Profile::Full);
    }

    #[test]
    fn from_env_defaults_to_full_without_the_variable() {
        // The variable is unset in the offline test environment, so this both
        // exercises `from_env` and asserts the safe default.
        assert_eq!(Profile::from_env(), Profile::Full);
    }

    #[test]
    fn labels_are_stable() {
        assert_eq!(Profile::Full.label(), "full");
        assert_eq!(Profile::Compact.label(), "compact");
        assert_eq!(Profile::default(), Profile::Full);
    }

    #[test]
    fn apply_full_returns_the_list_unchanged() {
        let full = json!({ "tools": [{ "name": "goto" }, { "name": "eval_js" }] });
        assert_eq!(apply(full.clone(), Profile::Full), full);
    }

    #[test]
    fn apply_compact_retains_only_curated_named_tools() {
        let list = json!({ "tools": [
            { "name": "goto" },      // curated
            { "name": "eval_js" },   // full-only, dropped
            { "name": null },        // no string name, dropped
            { "no_name": 1 },        // missing name, dropped
        ] });
        let compact = apply(list, Profile::Compact);
        let names: Vec<&str> = compact["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["goto"]);
    }

    #[test]
    fn apply_compact_tolerates_a_missing_tools_array() {
        // No `tools` array → `as_array_mut` is None; the value is returned as-is.
        assert_eq!(apply(json!({}), Profile::Compact), json!({}));
    }

    #[test]
    fn apply_compact_strictly_shrinks_the_schema_payload() {
        // The measured property behind the issue: the compact schema is a strict
        // subset and serializes to fewer bytes than the full surface.
        let full = crate::tools();
        let full_len = full["tools"].as_array().unwrap().len();
        let compact = apply(full.clone(), Profile::Compact);
        let compact_list = compact["tools"].as_array().unwrap();
        assert!(compact_list.len() < full_len);
        assert!(!compact_list.is_empty());
        // Every curated name that the full surface advertises survives the filter.
        let advertised: std::collections::HashSet<&str> = full["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        let kept: std::collections::HashSet<&str> = compact_list
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        for name in COMPACT_TOOLS {
            assert!(
                advertised.contains(name),
                "{name} must exist in the full surface"
            );
            assert!(
                kept.contains(name),
                "{name} must survive the compact filter"
            );
        }
        let full_bytes = serde_json::to_string(&full).unwrap().len();
        let compact_bytes = serde_json::to_string(&compact).unwrap().len();
        assert!(compact_bytes < full_bytes);
    }

    #[test]
    fn instructions_are_version_stamped_and_name_the_active_profile() {
        let full = instructions(Profile::Full);
        assert!(full.contains(VERSION));
        assert!(full.contains("full"));
        assert!(full.contains(ENV));
        assert!(full.contains(WORKFLOW_URI));
        let compact = instructions(Profile::Compact);
        assert!(compact.contains("compact"));
        assert!(compact.contains(&COMPACT_TOOLS.len().to_string()));
    }

    #[test]
    fn resources_list_advertises_the_workflow_resource() {
        let list = resources_list();
        let resources = list["resources"].as_array().unwrap();
        assert_eq!(resources.len(), 1);
        assert_eq!(resources[0]["uri"], WORKFLOW_URI);
        assert_eq!(resources[0]["mimeType"], "text/markdown");
    }

    #[test]
    fn read_returns_version_matched_markdown_for_the_known_uri() {
        let ok = read(&json!({ "uri": WORKFLOW_URI })).unwrap();
        let text = ok["contents"][0]["text"].as_str().unwrap();
        assert!(text.contains(VERSION));
        assert!(text.contains("goto"));
        assert_eq!(ok["contents"][0]["uri"], WORKFLOW_URI);
    }

    #[test]
    fn read_rejects_a_missing_or_unknown_uri() {
        let missing = read(&json!({})).unwrap_err();
        assert!(missing.contains("missing 'uri'"));
        let unknown = read(&json!({ "uri": "turbo-surf://nope" })).unwrap_err();
        assert!(unknown.contains("unknown resource"));
    }
}
