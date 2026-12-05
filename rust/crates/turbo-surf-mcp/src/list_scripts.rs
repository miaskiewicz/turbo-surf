//! `list_scripts` MCP tool (issue #562): page-wide, optionally frame-scoped
//! inventory of every `<script>` with full per-script metadata in one call.
//!
//! Static DOM metadata (resolved `src` / inline hash+length, type, the
//! async/defer/nomodule/crossorigin/integrity/referrerpolicy/fetchpriority
//! flags, every attribute, DOM order) comes from [`turbo_surf_view::scripts`]
//! and is **exact**. The ad/tracker/analytics `classification` is a
//! **heuristic** over an overridable pattern table. Execution evidence
//! (loaded/errored/executed, source hash/bytes) is merged from the render-tier
//! `ScriptInventory` snapshot when one was captured (`tier: "render"`); on the
//! no-JS tier every execution field is an honest `null` — never fabricated.

use crate::view;
use serde_json::{json, Value};

/// Per-field exactness, surfaced in the response so a consumer never confuses a
/// heuristic or best-effort value for exact evidence.
fn field_exactness() -> Value {
    json!({
        "src": "exact",
        "inline": "exact",
        "content_sha256": "exact",
        "content_length": "exact",
        "type": "exact",
        "is_module": "exact",
        "is_async": "exact",
        "defer": "exact",
        "nomodule": "exact",
        "crossorigin": "exact",
        "integrity": "exact",
        "referrerpolicy": "exact",
        "fetchpriority": "exact",
        "attributes": "exact",
        "index": "exact",
        "static_in_html": "exact",
        "frame": "best-effort",
        "classification": "heuristic",
        "execution": "exact-on-render-tier; null on no-js",
        "execution.sourceBytes": "best-effort",
    })
}

// Does an inventory record describe this DOM script? External scripts match on
// resolved src URL; inline scripts match on content hash.
fn inventory_matches(record: &view::ScriptRecord, inv: &Value) -> bool {
    match &record.src {
        Some(url) => inv["url"] == Value::String(url.clone()),
        None => record
            .content_sha256
            .as_deref()
            .is_some_and(|hash| inv["sourceHash"] == Value::String(hash.to_string())),
    }
}

// Execution evidence for one script: `null` on the no-JS tier; an exact record
// when the inspector observed a matching program; `not-observed` when the
// script is in the DOM but the inspector saw no matching compile (e.g. an inert
// data block, or a program the tier never ran).
fn execution_for(record: &view::ScriptRecord, inventory: Option<&[Value]>) -> Value {
    let Some(rows) = inventory else {
        return Value::Null;
    };
    match rows.iter().find(|inv| inventory_matches(record, inv)) {
        Some(inv) => json!({
            "evidence": "exact",
            "loaded": inv["loaded"],
            "errored": inv["errored"],
            "executed": inv["executed"],
            "sourceHash": inv["sourceHash"],
            "sourceBytes": inv["sourceBytes"],
        }),
        None => json!({
            "evidence": "not-observed",
            "loaded": Value::Null,
            "errored": Value::Null,
            "executed": Value::Null,
            "sourceHash": Value::Null,
            "sourceBytes": Value::Null,
        }),
    }
}

/// Build the tool response from the static records and an optional render-tier
/// inventory snapshot. Pure (no session) so the merge is unit-tested directly.
pub(crate) fn build(records: Vec<view::ScriptRecord>, inventory: Option<&Value>) -> Value {
    let inv_scripts = inventory.and_then(|v| v["scripts"].as_array());
    let tier = if inventory.is_some() {
        "render"
    } else {
        "no-js"
    };
    let scripts: Vec<Value> = records
        .iter()
        .map(|record| {
            let mut row = serde_json::to_value(record).unwrap_or(Value::Null);
            row["execution"] = execution_for(record, inv_scripts.map(Vec::as_slice));
            row
        })
        .collect();
    json!({
        "tier": tier,
        "count": scripts.len(),
        "scripts": scripts,
        "fieldExactness": field_exactness(),
    })
}

/// Parse the optional `classifiers` argument (an array of `{pattern, category,
/// vendor?}`), which takes precedence over the built-in table.
fn parse_classifiers(args: &Value) -> Result<Vec<view::Classifier>, String> {
    match args.get("classifiers") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(value) => serde_json::from_value(value.clone())
            .map_err(|e| format!("list_scripts: invalid 'classifiers': {e}")),
    }
}

/// `list_scripts` over the session's current DOM. Honors an optional `frame`
/// filter (the static tier exposes only the `main` frame) and `classifiers`
/// overrides. Execution evidence is merged from the last render's inventory
/// snapshot when present.
pub(crate) fn tool_list_scripts(
    tree: &turbo_dom_parser::rtdom::Tree,
    base: &str,
    inventory: Option<&Value>,
    args: &Value,
) -> Result<Value, String> {
    let extra = parse_classifiers(args)?;
    let mut records = view::list_scripts(tree, base, &extra);
    if let Some(frame) = args.get("frame").and_then(Value::as_str) {
        records.retain(|record| record.frame == frame);
    }
    Ok(build(records, inventory))
}

#[cfg(test)]
mod tests {
    use super::*;
    use turbo_dom_parser::rtdom::Tree;

    fn tree(html: &str) -> Tree {
        Tree::parse(html)
    }

    #[test]
    fn no_js_tier_reports_null_execution() {
        let t = tree(r#"<script src="/a.js"></script><script>var x=1;</script>"#);
        let out = tool_list_scripts(&t, "https://host.test/", None, &json!({})).unwrap();
        assert_eq!(out["tier"], "no-js");
        assert_eq!(out["count"], 2);
        for row in out["scripts"].as_array().unwrap() {
            assert_eq!(row["execution"], Value::Null);
        }
        assert_eq!(out["fieldExactness"]["classification"], "heuristic");
        assert_eq!(out["scripts"][0]["src"], "https://host.test/a.js");
    }

    #[test]
    fn render_tier_merges_exact_evidence_by_url_and_hash() {
        let t = tree(r#"<script src="/a.js"></script><script>var x=1;</script>"#);
        // Hash the inline body the way the view does, to match on content.
        let inline_hash = {
            use sha2::{Digest, Sha256};
            format!("{:x}", Sha256::digest(b"var x=1;"))
        };
        let inventory = json!({
            "scripts": [
                {"url": "https://host.test/a.js", "loaded": true, "errored": false,
                 "executed": Value::Null, "sourceHash": "abc", "sourceBytes": 10},
                {"url": "", "loaded": true, "errored": false, "executed": Value::Null,
                 "sourceHash": inline_hash, "sourceBytes": 8},
            ]
        });
        let out =
            tool_list_scripts(&t, "https://host.test/", Some(&inventory), &json!({})).unwrap();
        assert_eq!(out["tier"], "render");
        let external = &out["scripts"][0]["execution"];
        assert_eq!(external["evidence"], "exact");
        assert_eq!(external["loaded"], true);
        assert_eq!(external["sourceBytes"], 10);
        let inline = &out["scripts"][1]["execution"];
        assert_eq!(inline["evidence"], "exact");
        assert_eq!(inline["sourceBytes"], 8);
    }

    #[test]
    fn render_tier_marks_unobserved_scripts() {
        let t = tree(r#"<script src="/missing.js"></script>"#);
        let inventory = json!({ "scripts": [] });
        let out =
            tool_list_scripts(&t, "https://host.test/", Some(&inventory), &json!({})).unwrap();
        let exec = &out["scripts"][0]["execution"];
        assert_eq!(exec["evidence"], "not-observed");
        assert_eq!(exec["loaded"], Value::Null);
    }

    #[test]
    fn inline_without_hash_match_is_not_observed() {
        let t = tree(r#"<script>var y=2;</script>"#);
        let inventory = json!({ "scripts": [{"url": "", "sourceHash": "nomatch"}] });
        let out =
            tool_list_scripts(&t, "https://host.test/", Some(&inventory), &json!({})).unwrap();
        assert_eq!(out["scripts"][0]["execution"]["evidence"], "not-observed");
    }

    #[test]
    fn frame_filter_excludes_non_main_frames() {
        let t = tree(r#"<script src="/a.js"></script>"#);
        let out =
            tool_list_scripts(&t, "https://host.test/", None, &json!({"frame": "child"})).unwrap();
        assert_eq!(out["count"], 0);
        let kept =
            tool_list_scripts(&t, "https://host.test/", None, &json!({"frame": "main"})).unwrap();
        assert_eq!(kept["count"], 1);
    }

    #[test]
    fn classifier_override_is_applied() {
        let t = tree(r#"<script src="https://cdn.example.com/x.js"></script>"#);
        let args = json!({"classifiers": [{"pattern": "cdn.example.com", "category": "ad"}]});
        let out = tool_list_scripts(&t, "https://host.test/", None, &args).unwrap();
        assert_eq!(out["scripts"][0]["classification"]["category"], "ad");
    }

    #[test]
    fn invalid_classifiers_argument_errors() {
        let t = tree("<script></script>");
        let args = json!({"classifiers": "not-an-array"});
        assert!(tool_list_scripts(&t, "https://host.test/", None, &args).is_err());
    }

    #[test]
    fn null_classifiers_argument_is_empty() {
        assert!(parse_classifiers(&json!({"classifiers": Value::Null}))
            .unwrap()
            .is_empty());
        assert!(parse_classifiers(&json!({})).unwrap().is_empty());
    }
}
