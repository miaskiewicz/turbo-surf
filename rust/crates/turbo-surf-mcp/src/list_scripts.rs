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

use crate::retained::LiveCommand;
use crate::view;
use serde_json::{json, Value};
use turbo_dom_parser::rtdom::Tree;

use super::Session;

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
///
/// `nested` (#581) asks for same-origin child-frame scripts too. The static
/// tier cannot see child frames, so a nested call here returns only the main
/// frame and says so honestly (`nestedFrames.sameOriginChildrenSupported:
/// false`); the retained path ([`retained`]) is what actually descends.
pub(crate) fn tool_list_scripts(
    tree: &Tree,
    base: &str,
    inventory: Option<&Value>,
    args: &Value,
) -> Result<Value, String> {
    let extra = parse_classifiers(args)?;
    let records = view::list_scripts(tree, base, &extra);
    // ===== list_scripts nested frames (#581) =====
    if wants_nested(args) {
        let main = FrameGroup {
            id: "main".to_string(),
            url: base.to_string(),
            origin: Value::Null,
            main: true,
            path: vec!["main".to_string()],
            records,
        };
        return Ok(build_frames(vec![main], inventory, false));
    }
    // ===== end list_scripts nested frames (#581) =====
    let mut records = records;
    if let Some(frame) = args.get("frame").and_then(Value::as_str) {
        records.retain(|record| record.frame == frame);
    }
    Ok(build(records, inventory))
}

// ===== list_scripts nested frames (#581) =====

/// True when the caller opted into same-origin child-frame inspection. Only the
/// retained tier can honor it; the static tier reports it unsupported.
pub(crate) fn wants_nested(args: &Value) -> bool {
    args.get("nested").and_then(Value::as_bool).unwrap_or(false)
}

/// One frame's script inventory: its identity/url/origin, the id path from the
/// main frame down to it, and the `<script>` records parsed from its own
/// serialized DOM. `id` is `"main"` for the top frame, else the opaque frame id.
#[derive(Debug)]
struct FrameGroup {
    id: String,
    url: String,
    origin: Value,
    main: bool,
    path: Vec<String>,
    records: Vec<view::ScriptRecord>,
}

/// Parse a serialized frame document and extract its `<script>` records, tagged
/// with the owning `frame` label. Reuses the exact same extractor the main
/// frame uses — the only difference is the tree it runs over.
fn records_from_html(
    html: &str,
    base: &str,
    extra: &[view::Classifier],
    frame: &str,
) -> Vec<view::ScriptRecord> {
    let tree = Tree::parse(html);
    let mut records = view::list_scripts(&tree, base, extra);
    for record in &mut records {
        record.frame = frame.to_string();
    }
    records
}

/// Per-field exactness for a nested response: the static map plus the honest
/// labels for the frame-provenance fields a nested row carries.
fn field_exactness_nested() -> Value {
    let mut value = field_exactness();
    let map = value.as_object_mut().expect("field exactness object");
    map.insert("frameUrl".into(), json!("exact"));
    map.insert("frameOrigin".into(), json!("exact"));
    map.insert("framePath".into(), json!("exact"));
    value
}

/// Build the nested response from one group per readable frame. Each script row
/// carries its frame id, url, origin and the id path to it; `frames` summarizes
/// the per-frame counts. `same_origin_children` records whether the tier could
/// actually descend into child frames, so a consumer never mistakes the static
/// tier's main-only view for "no child frames present".
fn build_frames(
    groups: Vec<FrameGroup>,
    inventory: Option<&Value>,
    same_origin_children: bool,
) -> Value {
    let inv_scripts = inventory.and_then(|v| v["scripts"].as_array());
    let tier = if inventory.is_some() {
        "render"
    } else {
        "no-js"
    };
    let mut scripts = Vec::new();
    let mut frames = Vec::new();
    for group in &groups {
        frames.push(json!({
            "frame": group.id,
            "url": group.url,
            "origin": group.origin,
            "main": group.main,
            "path": group.path,
            "count": group.records.len(),
        }));
        for record in &group.records {
            let mut row = serde_json::to_value(record).unwrap_or(Value::Null);
            row["frameUrl"] = json!(group.url);
            row["frameOrigin"] = group.origin.clone();
            row["framePath"] = json!(group.path);
            row["execution"] = execution_for(record, inv_scripts.map(Vec::as_slice));
            scripts.push(row);
        }
    }
    let note = if same_origin_children {
        "Same-origin child-frame scripts are included, each tagged with its frame. \
         Cross-origin child frames stay invisible — their DOM is unreadable."
    } else {
        "Retained-only: child frames are invisible on the static tier. Open a Page \
         with create_page to inspect same-origin child frames."
    };
    json!({
        "tier": tier,
        "count": scripts.len(),
        "frames": frames,
        "scripts": scripts,
        "nestedFrames": {
            "requested": true,
            "sameOriginChildrenSupported": same_origin_children,
            "note": note,
        },
        "fieldExactness": field_exactness_nested(),
    })
}

/// The selected page's frame tree, reduced to what nested extraction needs: the
/// main frame's id/url/origin plus one entry per **same-origin** child frame.
/// Cross-origin children (and any child on an opaque origin, which is never
/// same-origin with the main frame) are dropped here, so their DOM is never
/// read — honest by construction.
#[derive(Debug)]
struct FrameTree {
    main_id: String,
    main_url: String,
    main_origin: Value,
    children: Vec<ChildFrame>,
}

#[derive(Debug)]
struct ChildFrame {
    id: String,
    url: String,
    origin: Value,
    path: Vec<String>,
}

/// Resolve `id` back to the main frame through each frame's `parent`, returning
/// the id path from the main frame down to `id` (inclusive). Bounded by the
/// frame count so a malformed parent cycle can never loop forever.
fn frame_path(frames: &[Value], id: &str, main_id: &str) -> Vec<String> {
    let parent = |fid: &str| {
        frames
            .iter()
            .find(|frame| frame["id"] == json!(fid))
            .and_then(|frame| frame["parent"].as_str())
            .map(str::to_owned)
    };
    let mut chain = vec![id.to_string()];
    let mut current = id.to_string();
    for _ in 0..frames.len() {
        if current == main_id {
            break;
        }
        match parent(&current) {
            Some(parent) => {
                chain.push(parent.clone());
                current = parent;
            }
            None => break,
        }
    }
    chain.reverse();
    chain
}

/// Parse the selected page's frame tree out of a retained snapshot (the main
/// snapshot carries the full `targets` list, each page with its `frames`).
fn frame_tree(snapshot: &Value) -> Result<FrameTree, String> {
    let selected = snapshot["target"]
        .as_str()
        .ok_or("Frame snapshot is missing its target id")?;
    let pages = snapshot["targets"]
        .as_array()
        .ok_or("Frame snapshot is missing the targets list")?;
    let page = pages
        .iter()
        .find(|page| page["id"] == json!(selected))
        .ok_or("Selected target is absent from the snapshot targets")?;
    let frames = page["frames"]
        .as_array()
        .ok_or("Selected target exposes no frame tree")?;
    let main = frames
        .iter()
        .find(|frame| frame["main"] == json!(true))
        .ok_or("Selected target has no main frame")?;
    let main_id = main["id"]
        .as_str()
        .ok_or("Main frame is missing its id")?
        .to_string();
    let main_origin = main["origin"].clone();
    // Same-origin requires a concrete, matching origin: an opaque (`null`)
    // origin is never same-origin with anything, so such children are excluded.
    let same_origin = |origin: &Value| main_origin.is_string() && origin == &main_origin;
    let mut children = Vec::new();
    for frame in frames {
        if frame["main"] == json!(true) || !same_origin(&frame["origin"]) {
            continue;
        }
        let id = frame["id"]
            .as_str()
            .ok_or("Child frame is missing its id")?
            .to_string();
        let path = frame_path(frames, &id, &main_id);
        children.push(ChildFrame {
            id,
            url: frame["url"].as_str().unwrap_or("").to_string(),
            origin: frame["origin"].clone(),
            path,
        });
    }
    Ok(FrameTree {
        main_id,
        main_url: snapshot["url"].as_str().unwrap_or("").to_string(),
        main_origin,
        children,
    })
}

/// Assemble one frame's [`FrameGroup`] from its serialized snapshot. Pure (no
/// session), so the extraction and the missing-HTML guard are unit-tested
/// directly without a live render.
fn group_from_snapshot(
    snapshot: &Value,
    id: &str,
    url: String,
    origin: Value,
    main: bool,
    path: Vec<String>,
    extra: &[view::Classifier],
) -> Result<FrameGroup, String> {
    let html = snapshot["html"]
        .as_str()
        .ok_or("Frame snapshot is missing HTML")?;
    let records = records_from_html(html, &url, extra, id);
    Ok(FrameGroup {
        id: id.to_string(),
        url,
        origin,
        main,
        path,
        records,
    })
}

/// Retained-mode `list_scripts` with `nested` (#581): the selected page's main
/// frame plus every same-origin child document. Each child's serialized DOM is
/// obtained through the same retained snapshot resolver #564's frame reads use,
/// parsed into a tree, and run through the identical script extractor; cross-
/// origin children are never read. Reached only when a retained Page is live.
pub(crate) async fn retained(session: &mut Session, args: &Value) -> Result<Value, String> {
    let extra = parse_classifiers(args)?;
    let inventory = session.rendered_script_inventory.clone();
    let main = session.live_command(args, LiveCommand::Snapshot).await?;
    let tree = frame_tree(&main)?;
    let mut groups = vec![group_from_snapshot(
        &main,
        "main",
        tree.main_url,
        tree.main_origin,
        true,
        vec![tree.main_id],
        &extra,
    )?];
    for child in tree.children {
        let mut child_args = args.clone();
        child_args["frame"] = json!(child.id);
        let snapshot = session
            .live_command(&child_args, LiveCommand::Snapshot)
            .await?;
        groups.push(group_from_snapshot(
            &snapshot,
            &child.id,
            child.url,
            child.origin,
            false,
            child.path,
            &extra,
        )?);
    }
    Ok(build_frames(groups, inventory.as_ref(), true))
}

/// Advertise the optional `nested` flag and the `classifiers` override on the
/// `list_scripts` tool. `nested` is honored only on a retained Page; the static
/// tier reports it unsupported rather than silently ignoring it.
pub(crate) fn schemas(list: &mut [Value]) {
    let properties = json!({
        "nested": {"type":"boolean","description":"Also report scripts from same-origin child frames (friendly-iframe / ad frames), each row tagged with its frame id, url, origin and the id path from the main frame. Requires a retained Page (create_page); on the static tier the response says sameOriginChildrenSupported:false and returns the main frame only. Cross-origin child frames stay invisible."},
        "classifiers": {"type":"array","description":"Caller ad/tracker/analytics classifiers ([{pattern, category, vendor?}]); highest precedence over the built-in table.","items":{"type":"object","properties":{"pattern":{"type":"string"},"category":{"type":"string"},"vendor":{"type":"string"}},"required":["pattern","category"]}}
    });
    for tool in list
        .iter_mut()
        .filter(|tool| tool["name"] == "list_scripts")
    {
        tool["inputSchema"]["properties"]
            .as_object_mut()
            .expect("list_scripts properties")
            .extend(properties.as_object().expect("schema properties").clone());
    }
}
// ===== end list_scripts nested frames (#581) =====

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

// ===== list_scripts nested frames (#581) =====
#[cfg(test)]
mod nested_tests {
    use super::*;
    use crate::{call_tool, Session};
    use turbo_dom_parser::rtdom::Tree;

    fn tree(html: &str) -> Tree {
        Tree::parse(html)
    }

    #[test]
    fn wants_nested_reads_the_flag() {
        assert!(wants_nested(&json!({"nested": true})));
        assert!(!wants_nested(&json!({"nested": false})));
        assert!(!wants_nested(&json!({"nested": "yes"})));
        assert!(!wants_nested(&json!({})));
    }

    #[test]
    fn records_from_html_tags_the_owning_frame() {
        let records = records_from_html(
            r#"<script src="/a.js"></script>"#,
            "https://child.test/",
            &[],
            "frame-7",
        );
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].frame, "frame-7");
        assert_eq!(records[0].src.as_deref(), Some("https://child.test/a.js"));
    }

    #[test]
    fn field_exactness_nested_adds_frame_provenance() {
        let value = field_exactness_nested();
        assert_eq!(value["frameUrl"], "exact");
        assert_eq!(value["frameOrigin"], "exact");
        assert_eq!(value["framePath"], "exact");
        // inherited static fields are still present
        assert_eq!(value["src"], "exact");
    }

    #[test]
    fn frame_path_walks_parents_to_the_main_frame() {
        let frames = json!([
            {"id":"main","parent":Value::Null,"main":true},
            {"id":"a","parent":"main","main":false},
            {"id":"b","parent":"a","main":false},
        ]);
        let frames = frames.as_array().unwrap();
        assert_eq!(frame_path(frames, "b", "main"), vec!["main", "a", "b"]);
        // immediate: the frame is itself the main frame.
        assert_eq!(frame_path(frames, "main", "main"), vec!["main"]);
        // a dangling parent stops the walk rather than looping.
        assert_eq!(frame_path(frames, "a", "missing-main"), vec!["main", "a"]);
    }

    fn page_snapshot(main_origin: &str, children: Value) -> Value {
        let mut frames = vec![json!({
            "id":"frame-main","parent":Value::Null,"main":true,
            "url":"https://host.test/","origin":main_origin,
        })];
        frames.extend(children.as_array().unwrap().iter().cloned());
        json!({
            "target":"page-1","url":"https://host.test/","html":"<p>main</p>",
            "targets":[{"id":"page-1","frames":frames}],
        })
    }

    #[test]
    fn frame_tree_keeps_only_same_origin_children() {
        let snapshot = page_snapshot(
            "https://host.test",
            json!([
                {"id":"same","parent":"frame-main","main":false,
                 "url":"https://host.test/ad","origin":"https://host.test"},
                {"id":"cross","parent":"frame-main","main":false,
                 "url":"https://ads.example/","origin":"https://ads.example"},
                {"id":"opaque","parent":"frame-main","main":false,
                 "url":"about:srcdoc","origin":Value::Null},
            ]),
        );
        let tree = frame_tree(&snapshot).unwrap();
        assert_eq!(tree.main_id, "frame-main");
        assert_eq!(tree.main_url, "https://host.test/");
        assert_eq!(tree.main_origin, json!("https://host.test"));
        let ids: Vec<&str> = tree.children.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec!["same"]);
        assert_eq!(tree.children[0].url, "https://host.test/ad");
        assert_eq!(tree.children[0].path, vec!["frame-main", "same"]);
    }

    #[test]
    fn frame_tree_with_opaque_main_origin_exposes_no_children() {
        // An opaque main origin is never same-origin with anything.
        let snapshot = page_snapshot(
            "null",
            json!([{"id":"x","parent":"frame-main","main":false,
                    "url":"about:srcdoc","origin":"null"}]),
        );
        // origin "null" is a string here; make it a real opaque value instead.
        let mut snapshot = snapshot;
        snapshot["targets"][0]["frames"][0]["origin"] = Value::Null;
        snapshot["targets"][0]["frames"][1]["origin"] = Value::Null;
        let tree = frame_tree(&snapshot).unwrap();
        assert!(tree.children.is_empty());
    }

    #[test]
    fn frame_tree_surfaces_each_malformed_shape() {
        assert!(frame_tree(&json!({})).unwrap_err().contains("target id"));
        assert!(frame_tree(&json!({"target":"p"}))
            .unwrap_err()
            .contains("targets list"));
        assert!(frame_tree(&json!({"target":"p","targets":[]}))
            .unwrap_err()
            .contains("absent"));
        assert!(frame_tree(&json!({"target":"p","targets":[{"id":"p"}]}))
            .unwrap_err()
            .contains("frame tree"));
        assert!(
            frame_tree(&json!({"target":"p","targets":[{"id":"p","frames":[]}]}))
                .unwrap_err()
                .contains("no main frame")
        );
    }

    #[test]
    fn frame_tree_rejects_main_without_id_and_child_without_id() {
        let no_main_id = json!({"target":"p","targets":[{"id":"p","frames":[{"main":true,"origin":"https://h"}]}]});
        assert!(frame_tree(&no_main_id).unwrap_err().contains("Main frame"));
        let child_no_id = json!({"target":"p","url":"https://h/","targets":[{"id":"p","frames":[
            {"id":"m","main":true,"origin":"https://h","url":"https://h/"},
            {"main":false,"origin":"https://h","url":"https://h/c"}
        ]}]});
        assert!(frame_tree(&child_no_id)
            .unwrap_err()
            .contains("Child frame is missing"));
    }

    #[test]
    fn group_from_snapshot_extracts_or_rejects_missing_html() {
        let ok = group_from_snapshot(
            &json!({"html":r#"<script src="/x.js"></script>"#}),
            "frame-3",
            "https://child.test/".to_string(),
            json!("https://child.test"),
            false,
            vec!["main".to_string(), "frame-3".to_string()],
            &[],
        )
        .unwrap();
        assert_eq!(ok.id, "frame-3");
        assert_eq!(ok.records.len(), 1);
        assert_eq!(ok.records[0].frame, "frame-3");
        assert!(group_from_snapshot(
            &json!({}),
            "frame-3",
            "u".to_string(),
            Value::Null,
            false,
            vec![],
            &[],
        )
        .unwrap_err()
        .contains("missing HTML"));
    }

    fn group(id: &str, main: bool, html: &str) -> FrameGroup {
        FrameGroup {
            id: id.to_string(),
            url: format!("https://host.test/{id}"),
            origin: json!("https://host.test"),
            main,
            path: vec![id.to_string()],
            records: records_from_html(html, "https://host.test/", &[], id),
        }
    }

    #[test]
    fn build_frames_no_js_tier_tags_rows_and_marks_support() {
        let groups = vec![
            group("main", true, r#"<script src="/m.js"></script>"#),
            group("frame-a", false, r#"<script src="/a.js"></script>"#),
        ];
        let out = build_frames(groups, None, true);
        assert_eq!(out["tier"], "no-js");
        assert_eq!(out["count"], 2);
        assert_eq!(out["nestedFrames"]["sameOriginChildrenSupported"], true);
        assert!(out["nestedFrames"]["note"]
            .as_str()
            .unwrap()
            .contains("Cross-origin"));
        assert_eq!(out["frames"].as_array().unwrap().len(), 2);
        let child = &out["scripts"][1];
        assert_eq!(child["frame"], "frame-a");
        assert_eq!(child["frameUrl"], "https://host.test/frame-a");
        assert_eq!(child["frameOrigin"], "https://host.test");
        assert_eq!(child["framePath"], json!(["frame-a"]));
        assert_eq!(child["execution"], Value::Null);
    }

    #[test]
    fn build_frames_render_tier_merges_execution_and_static_note() {
        let groups = vec![group("main", true, r#"<script src="/m.js"></script>"#)];
        let inventory = json!({"scripts":[
            {"url":"https://host.test/m.js","loaded":true,"errored":false,
             "executed":true,"sourceHash":"h","sourceBytes":5}
        ]});
        let out = build_frames(groups, Some(&inventory), false);
        assert_eq!(out["tier"], "render");
        assert_eq!(out["nestedFrames"]["sameOriginChildrenSupported"], false);
        assert!(out["nestedFrames"]["note"]
            .as_str()
            .unwrap()
            .contains("Retained-only"));
        assert_eq!(out["scripts"][0]["execution"]["evidence"], "exact");
        assert_eq!(out["scripts"][0]["execution"]["loaded"], true);
    }

    #[test]
    fn static_tier_nested_reports_main_only_and_unsupported() {
        let t = tree(r#"<script src="/a.js"></script>"#);
        let out =
            tool_list_scripts(&t, "https://host.test/", None, &json!({"nested": true})).unwrap();
        assert_eq!(out["count"], 1);
        assert_eq!(out["frames"].as_array().unwrap().len(), 1);
        assert_eq!(out["frames"][0]["frame"], "main");
        assert_eq!(out["nestedFrames"]["sameOriginChildrenSupported"], false);
        assert_eq!(out["scripts"][0]["frame"], "main");
    }

    #[test]
    fn list_scripts_tool_is_listed_with_nested_schema() {
        let listing = crate::tools();
        let tool = listing["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "list_scripts")
            .unwrap();
        assert_eq!(
            tool["inputSchema"]["properties"]["nested"]["type"],
            "boolean"
        );
        assert!(tool["inputSchema"]["properties"]["classifiers"]["type"] == "array");
    }

    const SCRIPT_FRAME_APP: &str = r#"<main><h1>Parent</h1><script src="/main.js"></script>
<script>window.__p=1;</script></main>
<iframe srcdoc="<main><h2>Ad frame</h2><script src='https://cdn.host.test/ad.js'></script><script>window.__c=2;</script></main>"></iframe>"#;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn retained_nested_reports_same_origin_child_scripts_tagged_per_frame() {
        let mut session = Session::new();
        let opened = call_tool(
            &mut session,
            "create_page",
            &json!({"url":"https://host.test/","html":SCRIPT_FRAME_APP}),
        )
        .await
        .unwrap();
        let child_frames: Vec<&Value> = opened["targets"][0]["frames"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["main"] == false)
            .collect();
        assert_eq!(child_frames.len(), 1);
        let child_id = child_frames[0]["id"].as_str().unwrap().to_string();

        // nested=false still works and sees only the main frame (dispatch guard
        // false → the unchanged observe path).
        let plain = call_tool(&mut session, "list_scripts", &json!({}))
            .await
            .unwrap();
        for row in plain["scripts"].as_array().unwrap() {
            assert_eq!(row["frame"], "main");
        }

        // nested=true descends into the same-origin child frame.
        let out = call_tool(&mut session, "list_scripts", &json!({"nested": true}))
            .await
            .unwrap();
        assert_eq!(out["nestedFrames"]["sameOriginChildrenSupported"], true);
        let frames = out["frames"].as_array().unwrap();
        assert_eq!(frames.len(), 2, "main + one same-origin child");
        let child_scripts: Vec<&Value> = out["scripts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["frame"] == json!(child_id))
            .collect();
        assert_eq!(child_scripts.len(), 2, "ad.js + inline");
        assert!(child_scripts
            .iter()
            .any(|row| row["src"] == "https://cdn.host.test/ad.js"));
        assert!(child_scripts.iter().any(|row| row["frameUrl"].is_string()));
        // the main frame's scripts are still present and tagged main.
        assert!(out["scripts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["frame"] == "main" && row["src"] == "https://host.test/main.js"));
        call_tool(&mut session, "close_session", &json!({}))
            .await
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn retained_nested_with_no_child_frames_is_main_only() {
        let mut session = Session::new();
        call_tool(
            &mut session,
            "create_page",
            &json!({"url":"https://host.test/","html":"<main><script src=\"/only.js\"></script></main>"}),
        )
        .await
        .unwrap();
        let out = call_tool(&mut session, "list_scripts", &json!({"nested": true}))
            .await
            .unwrap();
        assert_eq!(out["frames"].as_array().unwrap().len(), 1);
        assert_eq!(out["frames"][0]["frame"], "main");
        assert_eq!(out["nestedFrames"]["sameOriginChildrenSupported"], true);
        call_tool(&mut session, "close_session", &json!({}))
            .await
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn retained_nested_excludes_cross_origin_child_scripts() {
        // A sandboxed iframe (no allow-same-origin) renders on an opaque origin;
        // its scripts must never appear in the same-origin nested inventory.
        const SANDBOXED: &str = r#"<main><script src="/main.js"></script></main>
<iframe sandbox="allow-scripts" srcdoc="<script src='https://evil.example/x.js'></script>"></iframe>"#;
        let mut session = Session::new();
        call_tool(
            &mut session,
            "create_page",
            &json!({"url":"https://host.test/","html":SANDBOXED}),
        )
        .await
        .unwrap();
        let out = call_tool(&mut session, "list_scripts", &json!({"nested": true}))
            .await
            .unwrap();
        assert!(!out["scripts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["src"] == "https://evil.example/x.js"));
        call_tool(&mut session, "close_session", &json!({}))
            .await
            .unwrap();
    }
}
// ===== end list_scripts nested frames (#581) =====
