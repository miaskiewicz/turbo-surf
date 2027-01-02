//! scan_affordances + element_handlers (#560): the grouped actionable-element
//! taxonomy MCP surface.
//!
//! The taxonomy itself is `turbo_surf_view::scan_affordances`. When a retained
//! Page is live, the render tier runs it over the live rtdom tree with honest
//! listener classification and optional live-layout geometry (via
//! [`ReadCommand::Affordances`](crate::retained::ReadCommand)); the static/no-JS
//! tier runs the same pass over the parsed tree with no live enrichment, so
//! handler effects fall back to the `onclick`-attribute heuristic.
use crate::retained::{LiveCommand, ReadCommand};
use crate::Session;
use serde_json::Value;
use turbo_dom_parser::rtdom::Tree;
use turbo_surf_view as view;

const MAX_ITEMS_DEFAULT: u64 = 200;
const MAX_ITEMS_CAP: u64 = 2000;
const MAX_BYTES_DEFAULT: u64 = 256 * 1024;
const MAX_BYTES_CAP: u64 = 4 * 1024 * 1024;

// Resolve the wire inputs into the view pass options, honoring the #547-style
// max_items / max_bytes bounds.
fn options(args: &Value) -> Result<view::ScanOptions, String> {
    Ok(view::ScanOptions {
        view: view::View::parse(args.get("view").and_then(Value::as_str)),
        include_handlers: args.get("include_handlers").and_then(Value::as_bool) == Some(true),
        include_geometry: args.get("include_geometry").and_then(Value::as_bool) == Some(true),
        max_items: bounded(args, "max_items", MAX_ITEMS_DEFAULT, MAX_ITEMS_CAP)? as usize,
        max_bytes: bounded(args, "max_bytes", MAX_BYTES_DEFAULT, MAX_BYTES_CAP)? as usize,
    })
}

fn bounded(args: &Value, key: &str, default: u64, cap: u64) -> Result<u64, String> {
    match args.get(key) {
        None => Ok(default),
        Some(value) => {
            let number = value
                .as_u64()
                .ok_or_else(|| format!("{key} must be an unsigned integer"))?;
            if number == 0 || number > cap {
                Err(format!("{key} must be between 1 and {cap}"))
            } else {
                Ok(number)
            }
        }
    }
}

fn selector(args: &Value) -> Result<String, String> {
    crate::arg_str(args, "selector")
        .map(str::to_owned)
        .ok_or_else(|| "element_handlers: missing 'selector'".to_string())
}

/// Live-tier scan: the render tier runs the pass with listeners + geometry.
pub(super) async fn run(session: &mut Session, args: &Value) -> Result<Value, String> {
    session
        .live_command(
            args,
            LiveCommand::NativeRead(ReadCommand::Affordances(options(args)?)),
        )
        .await
}

/// Live-tier element_handlers: the registered listeners on one element.
pub(super) async fn handlers(session: &mut Session, args: &Value) -> Result<Value, String> {
    session
        .live_command(
            args,
            LiveCommand::NativeRead(ReadCommand::ElementHandlers(selector(args)?)),
        )
        .await
}

/// Static/no-JS scan: the same pass with no live enrichment (heuristic effects).
pub(super) fn static_scan(tree: &Tree, base: &str, args: &Value) -> Result<Value, String> {
    Ok(view::scan_affordances(
        tree,
        base,
        options(args)?,
        None,
        None,
    ))
}

/// Static/no-JS element_handlers: listeners are unknowable off the live tier.
pub(super) fn static_handlers(tree: &Tree, args: &Value) -> Result<Value, String> {
    let selector = selector(args)?;
    let node = tree
        .query_selector(&selector)
        .ok_or_else(|| format!("No element matches selector: {selector}"))?;
    Ok(view::element_handlers(tree, node, None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn options_defaults_and_bounds() {
        let opts = options(&json!({})).unwrap();
        assert_eq!(opts.view, view::View::All);
        assert!(!opts.include_handlers);
        assert_eq!(opts.max_items, MAX_ITEMS_DEFAULT as usize);
        assert_eq!(opts.max_bytes, MAX_BYTES_DEFAULT as usize);
        let opts = options(&json!({
            "view":"forms","include_handlers":true,"include_geometry":true,
            "max_items":5,"max_bytes":1024
        }))
        .unwrap();
        assert_eq!(opts.view, view::View::Forms);
        assert!(opts.include_handlers);
        assert!(opts.include_geometry);
        assert_eq!(opts.max_items, 5);
        assert_eq!(opts.max_bytes, 1024);
    }

    #[test]
    fn bounds_reject_bad_values() {
        assert!(options(&json!({"max_items":0})).is_err());
        assert!(options(&json!({"max_items":"x"})).is_err());
        assert!(options(&json!({"max_items": MAX_ITEMS_CAP + 1})).is_err());
        assert!(options(&json!({"max_bytes":0})).is_err());
    }

    #[test]
    fn static_scan_groups_and_handlers() {
        let tree = Tree::parse("<a href='/p'>l</a><button id='b' onclick='x()'>b</button>");
        let report = static_scan(&tree, "https://x.test/", &json!({})).unwrap();
        assert_eq!(report["groups"]["links"].as_array().unwrap().len(), 1);
        assert_eq!(report["groups"]["buttons"][0]["effect"], json!("heuristic"));
        let handlers = static_handlers(&tree, &json!({"selector":"#b"})).unwrap();
        assert_eq!(handlers["ref"], json!("id:b"));
        assert_eq!(handlers["listeners"], Value::Null);
    }

    #[test]
    fn static_handlers_missing_and_unknown() {
        let tree = Tree::parse("<button>b</button>");
        assert!(static_handlers(&tree, &json!({})).is_err());
        assert!(static_handlers(&tree, &json!({"selector":"#nope"})).is_err());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn retained_tools_read_actual_live_handlers_geometry_and_reuse_after_errors() {
        let mut session = Session::new();
        crate::call_tool(&mut session,"create_page",&json!({
            "url":"https://affordances.test/base/",
            "html":"<a id=next href=/next>Next</a><button id=action style='display:block;width:44px;height:24px'>Old</button><script>window.hits=0;document.querySelector('#action').addEventListener('click',()=>window.hits++,{capture:true})</script>"
        })).await.unwrap();
        crate::call_tool(
            &mut session,
            "evaluate",
            &json!({
                "script":"document.querySelector('#action').textContent='Live action';true"
            }),
        )
        .await
        .unwrap();
        let report = crate::call_tool(
            &mut session,
            "scan_affordances",
            &json!({
                "include_handlers":true,"include_geometry":true
            }),
        )
        .await
        .unwrap();
        let button = report["groups"]["buttons"]
            .as_array()
            .unwrap()
            .iter()
            .find(|button| button["ref"] == "id:action")
            .unwrap();
        assert_eq!(button["name"], "Live action");
        assert_eq!(button["effect"], "exact");
        assert!(button["geometry"]["rect"]["width"].as_f64().unwrap() > 0.0);
        assert_eq!(button["geometry"]["visible"], true);
        assert_eq!(
            report["groups"]["links"][0]["href"],
            "https://affordances.test/next"
        );
        let handlers = crate::call_tool(
            &mut session,
            "element_handlers",
            &json!({"selector":"#action"}),
        )
        .await
        .unwrap();
        assert_eq!(handlers["ref"], "id:action");
        let click = handlers["listeners"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["event_type"] == "click")
            .unwrap();
        assert_eq!(click["count"], 1);
        assert_eq!(click["capture"], true);
        assert_eq!(click["source"], "addEventListener");
        for (name, args, expected) in [
            (
                "scan_affordances",
                json!({"max_items":0}),
                "max_items must be between",
            ),
            ("element_handlers", json!({}), "missing 'selector'"),
            (
                "element_handlers",
                json!({"selector":"#missing"}),
                "No element matches selector",
            ),
        ] {
            let error = crate::call_tool(&mut session, name, &args)
                .await
                .unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
        crate::call_tool(&mut session, "click", &json!({"selector":"#action"}))
            .await
            .unwrap();
        assert_eq!(
            crate::call_tool(&mut session, "evaluate", &json!({"script":"window.hits"}))
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            crate::call_tool(
                &mut session,
                "element_handlers",
                &json!({"selector":"#action"})
            )
            .await
            .unwrap()["listeners"],
            handlers["listeners"]
        );
        crate::call_tool(&mut session, "close_session", &json!({}))
            .await
            .unwrap();
    }
}
