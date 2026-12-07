//! Bounded MCP workflows (#549): compose navigation, reads, waits, filling and
//! extraction on the retained target (#523) as one ordered, bounded run.
//!
//! A workflow is an ordered list of steps, each naming an existing retained-tier
//! tool plus its arguments and an optional declared postcondition. The steps run
//! in order against the live Page, reusing the #543 ordered-input dispatch for
//! each one, and the run returns a per-step receipt, the declared postcondition
//! outcome and a compact snapshot delta.
//!
//! Three properties bound the run honestly:
//!   * Non-idempotent steps (clicks, submits, key/mouse input, script eval) stay
//!     blocked until explicitly approved — the side effect is never executed on
//!     the agent's behalf without a yes.
//!   * The run stops at the first failing step (error or unmet postcondition),
//!     the first blocked step, or the deadline; completed-step receipts are
//!     preserved and the remaining steps are reported as cancelled.
//!   * The serialized response is bounded: when it exceeds `max_bytes`, the
//!     largest per-step results are dropped (newest first) while every receipt's
//!     status and postcondition are kept.
use crate::Session;
use serde_json::{json, Map, Value};
use std::time::Instant;

const MAX_STEPS: usize = 50;
const MAX_BYTES_DEFAULT: u64 = 256 * 1024;
const MAX_BYTES_CAP: u64 = 4 * 1024 * 1024;
const MAX_DEADLINE_MS: u64 = 600_000;

/// How a composed tool is treated inside a workflow.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// Reads, waits, navigation and form-value setters: safe to compose with no
    /// approval (replaying the same value yields the same state).
    Idempotent,
    /// Clicks, submits, native input and script eval: a side effect that needs
    /// explicit approval before it runs.
    SideEffect,
    /// Not composable in a workflow (session lifecycle, bulk fetches, binary
    /// captures, …).
    Rejected,
}

/// Classify a composed tool. The sets are explicit so an unlisted tool is
/// rejected rather than silently run.
fn classify(tool: &str) -> Kind {
    match tool {
        // navigation + waits + reads + extraction + form-value setters
        "goto"
        | "reload"
        | "go_back"
        | "go_forward"
        | "wait_for_selector"
        | "wait_for_url"
        | "wait_for_load_state"
        | "markdown"
        | "text"
        | "html"
        | "links"
        | "interactive_elements"
        | "accessibility_tree"
        | "aria_snapshot"
        | "hydration_state"
        | "query"
        | "get_by"
        | "extract"
        | "detect"
        | "scan_affordances"
        | "element_handlers"
        | "frame_map"
        | "text_content"
        | "inner_html"
        | "input_value"
        | "is_checked"
        | "is_visible"
        | "is_enabled"
        | "is_focused"
        | "is_empty"
        | "latest_dom"
        | "list_targets"
        | "fill"
        | "fill_selector"
        | "fill_many"
        | "check"
        | "uncheck"
        | "select_option" => Kind::Idempotent,
        // mutating actions with observable side effects
        "click" | "click_selector" | "submit" | "keyboard_press" | "keyboard" | "gestures"
        | "mouse" | "mouse_actions" | "drag" | "eval_js" | "evaluate" | "inject_js" | "render"
        | "human_interact" => Kind::SideEffect,
        _ => Kind::Rejected,
    }
}

/// A declared postcondition checked against the live state after a step runs.
#[derive(Clone, Debug)]
enum Expect {
    UrlContains(String),
    Selector { selector: String, present: bool },
}

impl Expect {
    fn declared(&self) -> Value {
        match self {
            Expect::UrlContains(value) => json!({ "url_contains": value }),
            Expect::Selector { selector, present } => {
                json!({ "selector": selector, "present": present })
            }
        }
    }
}

/// One resolved workflow step.
struct Step {
    tool: String,
    args: Value,
    expect: Option<Expect>,
    idempotent: bool,
    approved: bool,
    label: Option<String>,
}

/// The validated, bounded plan.
struct Plan {
    steps: Vec<Step>,
    deadline_ms: Option<u64>,
    max_bytes: usize,
}

fn as_u64(args: &Value, key: &str) -> Result<Option<u64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("{key} must be an unsigned integer")),
    }
}

fn as_bool(args: &Value, key: &str) -> Result<bool, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(value) => value
            .as_bool()
            .ok_or_else(|| format!("{key} must be a boolean")),
    }
}

fn max_bytes(args: &Value) -> Result<usize, String> {
    match as_u64(args, "max_bytes")? {
        None => Ok(MAX_BYTES_DEFAULT as usize),
        Some(value) if value == 0 || value > MAX_BYTES_CAP => {
            Err(format!("max_bytes must be between 1 and {MAX_BYTES_CAP}"))
        }
        Some(value) => Ok(value as usize),
    }
}

fn deadline(args: &Value) -> Result<Option<u64>, String> {
    match as_u64(args, "deadline_ms")? {
        None => Ok(None),
        Some(value) if value == 0 || value > MAX_DEADLINE_MS => Err(format!(
            "deadline_ms must be between 1 and {MAX_DEADLINE_MS}"
        )),
        Some(value) => Ok(Some(value)),
    }
}

fn parse_expect(step: &Value) -> Result<Option<Expect>, String> {
    let value = match step.get("expect") {
        None | Some(Value::Null) => return Ok(None),
        Some(value) => value.as_object().ok_or("step 'expect' must be an object")?,
    };
    let has_url = value.contains_key("url_contains");
    let has_selector = value.contains_key("selector");
    if has_url && has_selector {
        return Err("step 'expect' declares both url_contains and selector".into());
    }
    if has_url {
        let url = value["url_contains"]
            .as_str()
            .ok_or("expect.url_contains must be a string")?;
        return Ok(Some(Expect::UrlContains(url.to_owned())));
    }
    if has_selector {
        let selector = value["selector"]
            .as_str()
            .ok_or("expect.selector must be a string")?;
        let present = match value.get("present") {
            None | Some(Value::Null) => true,
            Some(flag) => flag.as_bool().ok_or("expect.present must be a boolean")?,
        };
        return Ok(Some(Expect::Selector {
            selector: selector.to_owned(),
            present,
        }));
    }
    Err("step 'expect' must declare url_contains or selector".into())
}

fn parse_step(step: &Value, approve_all: bool) -> Result<Step, String> {
    let step = step.as_object().ok_or("each step must be an object")?;
    let tool = step
        .get("tool")
        .and_then(Value::as_str)
        .ok_or("each step needs a string 'tool'")?;
    let kind = classify(tool);
    if kind == Kind::Rejected {
        return Err(format!("tool '{tool}' is not composable in a workflow"));
    }
    let args = match step.get("args") {
        None | Some(Value::Null) => json!({}),
        Some(value) => {
            let object = value.as_object().ok_or("step 'args' must be an object")?;
            if object.contains_key("session_name") {
                return Err("step 'args' may not re-select session_name".into());
            }
            value.clone()
        }
    };
    let label = match step.get("label") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_str()
                .ok_or("step 'label' must be a string")?
                .to_owned(),
        ),
    };
    let approved = approve_all || as_bool(&Value::Object(step.clone()), "approve")?;
    Ok(Step {
        tool: tool.to_owned(),
        args,
        expect: parse_expect(&Value::Object(step.clone()))?,
        idempotent: kind == Kind::Idempotent,
        approved,
        label,
    })
}

fn parse_plan(args: &Value) -> Result<Plan, String> {
    let steps = args
        .get("steps")
        .and_then(Value::as_array)
        .ok_or("workflow needs a 'steps' array")?;
    if steps.is_empty() {
        return Err("workflow 'steps' must not be empty".into());
    }
    if steps.len() > MAX_STEPS {
        return Err(format!("workflow 'steps' exceeds the cap of {MAX_STEPS}"));
    }
    let approve_all = as_bool(args, "approve_side_effects")?;
    let parsed = steps
        .iter()
        .map(|step| parse_step(step, approve_all))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Plan {
        steps: parsed,
        deadline_ms: deadline(args)?,
        max_bytes: max_bytes(args)?,
    })
}

/// A compact marker of the live state, captured before and after the run.
struct Marker {
    url: String,
    dom_len: usize,
    title: Option<String>,
}

fn marker(session: &Session) -> Marker {
    let title = session.tree().ok().and_then(|tree| {
        tree.query_selector("title")
            .map(|node| tree.text_content(node).trim().to_owned())
            .filter(|text| !text.is_empty())
    });
    Marker {
        url: session.url.clone(),
        dom_len: session.dom_history.last().map(String::len).unwrap_or(0),
        title,
    }
}

fn snapshot_delta(before: &Marker, after: &Marker) -> Value {
    json!({
        "url_before": before.url,
        "url_after": after.url,
        "url_changed": before.url != after.url,
        "dom_len_before": before.dom_len,
        "dom_len_after": after.dom_len,
        "dom_len_delta": after.dom_len as i64 - before.dom_len as i64,
        "title_before": before.title,
        "title_after": after.title,
    })
}

/// Evaluate a declared postcondition against the live state after a step.
/// `None` when the step declared no postcondition.
fn evaluate_expect(session: &Session, expect: Option<&Expect>) -> Option<bool> {
    let expect = expect?;
    Some(match expect {
        Expect::UrlContains(value) => session.url.contains(value.as_str()),
        Expect::Selector { selector, present } => {
            let found = session
                .tree()
                .ok()
                .map(|tree| tree.query_selector(selector).is_some())
                .unwrap_or(false);
            found == *present
        }
    })
}

fn base_receipt(index: usize, step: &Step, status: &str) -> Map<String, Value> {
    let mut receipt = Map::new();
    receipt.insert("index".into(), json!(index));
    receipt.insert("tool".into(), json!(step.tool));
    receipt.insert("idempotent".into(), json!(step.idempotent));
    receipt.insert("status".into(), json!(status));
    if let Some(label) = &step.label {
        receipt.insert("label".into(), json!(label));
    }
    if let Some(expect) = &step.expect {
        receipt.insert(
            "postcondition".into(),
            json!({ "declared": expect.declared() }),
        );
    }
    receipt
}

/// Record the postcondition outcome on a receipt that already declared one.
fn record_postcondition(receipt: &mut Map<String, Value>, held: Option<bool>) {
    if let (Some(slot), Some(held)) = (receipt.get_mut("postcondition"), held) {
        slot["held"] = json!(held);
    }
}

pub(crate) async fn run(session: &mut Session, args: &Value) -> Result<Value, String> {
    let plan = parse_plan(args)?;
    let before = marker(session);
    let start = Instant::now();
    let mut stop_reason: Option<&str> = None;
    let mut completed = 0usize;
    let mut stopped_at: Option<usize> = None;
    let mut receipts: Vec<Value> = Vec::with_capacity(plan.steps.len());

    for (index, step) in plan.steps.iter().enumerate() {
        if stop_reason.is_some() {
            receipts.push(Value::Object(base_receipt(index, step, "cancelled")));
            continue;
        }
        if plan
            .deadline_ms
            .is_some_and(|ms| start.elapsed().as_millis() as u64 >= ms)
        {
            stop_reason = Some("deadline");
            stopped_at = Some(index);
            receipts.push(Value::Object(base_receipt(index, step, "cancelled")));
            continue;
        }
        if !step.idempotent && !step.approved {
            stop_reason = Some("approval_required");
            stopped_at = Some(index);
            let mut receipt = base_receipt(index, step, "blocked");
            receipt.insert(
                "detail".into(),
                json!("non-idempotent step needs approve or approve_side_effects"),
            );
            receipts.push(Value::Object(receipt));
            continue;
        }
        match Box::pin(crate::call_tool(session, &step.tool, &step.args)).await {
            Err(message) => {
                stop_reason = Some("error");
                stopped_at = Some(index);
                let mut receipt = base_receipt(index, step, "error");
                receipt.insert("error".into(), json!(message));
                receipts.push(Value::Object(receipt));
            }
            Ok(result) => {
                let held = evaluate_expect(session, step.expect.as_ref());
                if held == Some(false) {
                    stop_reason = Some("postcondition");
                    stopped_at = Some(index);
                    let mut receipt = base_receipt(index, step, "postcondition_failed");
                    record_postcondition(&mut receipt, held);
                    receipt.insert("result".into(), result);
                    receipts.push(Value::Object(receipt));
                } else {
                    completed += 1;
                    let mut receipt = base_receipt(index, step, "ok");
                    record_postcondition(&mut receipt, held);
                    receipt.insert("result".into(), result);
                    receipts.push(Value::Object(receipt));
                }
            }
        }
    }

    let after = marker(session);
    let mut response = json!({
        "status": if stop_reason.is_some() { "stopped" } else { "completed" },
        "total": plan.steps.len(),
        "completed": completed,
        "stopped_at": stopped_at,
        "stop_reason": stop_reason,
        "steps": receipts,
        "snapshot_delta": snapshot_delta(&before, &after),
    });
    let truncated = enforce_size(&mut response, plan.max_bytes);
    response["truncated"] = json!(truncated);
    Ok(response)
}

/// Keep the serialized response within `max_bytes` by dropping the largest
/// remaining per-step result (newest first). Receipts and postcondition
/// outcomes are always preserved; only the heavy `result` bodies are shed.
fn enforce_size(response: &mut Value, max_bytes: usize) -> bool {
    let mut truncated = false;
    loop {
        let len = serde_json::to_string(response)
            .map(|text| text.len())
            .unwrap_or(0);
        if len <= max_bytes {
            return truncated;
        }
        let steps = match response["steps"].as_array_mut() {
            Some(steps) => steps,
            None => return truncated,
        };
        let victim = steps.iter_mut().rev().find(|step| {
            step.get("result").is_some_and(|value| !value.is_null())
                && step.get("result_omitted").is_none()
        });
        let step = match victim {
            Some(step) => step,
            None => return truncated,
        };
        let bytes = serde_json::to_string(&step["result"])
            .map(|text| text.len())
            .unwrap_or(0);
        let object = step.as_object_mut().expect("receipt is an object");
        object.insert("result".into(), Value::Null);
        object.insert("result_omitted".into(), json!(true));
        object.insert("result_bytes".into(), json!(bytes));
        truncated = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_covers_every_kind() {
        assert_eq!(classify("markdown"), Kind::Idempotent);
        assert_eq!(classify("goto"), Kind::Idempotent);
        assert_eq!(classify("fill"), Kind::Idempotent);
        assert_eq!(classify("click"), Kind::SideEffect);
        assert_eq!(classify("evaluate"), Kind::SideEffect);
        assert_eq!(classify("create_page"), Kind::Rejected);
        assert_eq!(classify("screenshot"), Kind::Rejected);
    }

    #[test]
    fn scalar_argument_parsers_reject_bad_shapes() {
        assert_eq!(as_u64(&json!({}), "k").unwrap(), None);
        assert_eq!(as_u64(&json!({ "k": Value::Null }), "k").unwrap(), None);
        assert_eq!(as_u64(&json!({ "k": 3 }), "k").unwrap(), Some(3));
        assert!(as_u64(&json!({ "k": "x" }), "k").is_err());
        assert!(!as_bool(&json!({}), "k").unwrap());
        assert!(as_bool(&json!({ "k": true }), "k").unwrap());
        assert!(as_bool(&json!({ "k": 1 }), "k").is_err());
        assert_eq!(max_bytes(&json!({})).unwrap(), MAX_BYTES_DEFAULT as usize);
        assert_eq!(max_bytes(&json!({ "max_bytes": 1024 })).unwrap(), 1024);
        assert!(max_bytes(&json!({ "max_bytes": 0 })).is_err());
        assert!(max_bytes(&json!({ "max_bytes": MAX_BYTES_CAP + 1 })).is_err());
        assert_eq!(deadline(&json!({})).unwrap(), None);
        assert_eq!(deadline(&json!({ "deadline_ms": 50 })).unwrap(), Some(50));
        assert!(deadline(&json!({ "deadline_ms": 0 })).is_err());
        assert!(deadline(&json!({ "deadline_ms": MAX_DEADLINE_MS + 1 })).is_err());
    }

    #[test]
    fn parse_expect_handles_every_branch() {
        assert!(parse_expect(&json!({})).unwrap().is_none());
        assert!(parse_expect(&json!({ "expect": Value::Null }))
            .unwrap()
            .is_none());
        assert!(parse_expect(&json!({ "expect": 3 })).is_err());
        assert!(parse_expect(&json!({ "expect": {} })).is_err());
        assert!(parse_expect(&json!({ "expect": { "url_contains": 3 } })).is_err());
        assert!(
            parse_expect(&json!({ "expect": { "url_contains": "a", "selector": "b" } })).is_err()
        );
        assert!(parse_expect(&json!({ "expect": { "selector": 3 } })).is_err());
        assert!(parse_expect(&json!({ "expect": { "selector": "a", "present": 3 } })).is_err());
        match parse_expect(&json!({ "expect": { "url_contains": "ok" } }))
            .unwrap()
            .unwrap()
        {
            Expect::UrlContains(value) => assert_eq!(value, "ok"),
            other => panic!("{other:?}"),
        }
        match parse_expect(&json!({ "expect": { "selector": "#a" } }))
            .unwrap()
            .unwrap()
        {
            Expect::Selector { selector, present } => {
                assert_eq!(selector, "#a");
                assert!(present);
            }
            other => panic!("{other:?}"),
        }
        match parse_expect(&json!({ "expect": { "selector": "#a", "present": false } }))
            .unwrap()
            .unwrap()
        {
            Expect::Selector { present, .. } => assert!(!present),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn parse_step_validates_shape_and_approval() {
        assert!(parse_step(&json!(3), false).is_err());
        assert!(parse_step(&json!({}), false).is_err());
        assert!(parse_step(&json!({ "tool": "nope" }), false).is_err());
        assert!(parse_step(&json!({ "tool": "fill", "args": 3 }), false).is_err());
        assert!(parse_step(
            &json!({ "tool": "fill", "args": { "session_name": "x" } }),
            false
        )
        .is_err());
        assert!(parse_step(&json!({ "tool": "fill", "label": 3 }), false).is_err());
        let read = parse_step(&json!({ "tool": "markdown" }), false).unwrap();
        assert!(read.idempotent);
        assert!(!read.approved); // approval tracks the flag; idempotent steps run regardless
        assert_eq!(read.args, json!({}));
        let click = parse_step(&json!({ "tool": "click" }), false).unwrap();
        assert!(!click.idempotent);
        assert!(!click.approved);
        let approved_step =
            parse_step(&json!({ "tool": "click", "approve": true }), false).unwrap();
        assert!(approved_step.approved);
        let global = parse_step(&json!({ "tool": "click" }), true).unwrap();
        assert!(global.approved);
        let labelled = parse_step(&json!({ "tool": "markdown", "label": "read" }), false).unwrap();
        assert_eq!(labelled.label.as_deref(), Some("read"));
    }

    #[test]
    fn parse_plan_validates_bounds() {
        assert!(parse_plan(&json!({})).is_err());
        assert!(parse_plan(&json!({ "steps": {} })).is_err());
        assert!(parse_plan(&json!({ "steps": [] })).is_err());
        let many: Vec<Value> = (0..=MAX_STEPS)
            .map(|_| json!({ "tool": "markdown" }))
            .collect();
        assert!(parse_plan(&json!({ "steps": many })).is_err());
        assert!(parse_plan(&json!({ "steps": [{ "tool": "x" }] })).is_err());
        assert!(parse_plan(
            &json!({ "steps": [{ "tool": "markdown" }], "approve_side_effects": 1 })
        )
        .is_err());
        let plan = parse_plan(&json!({
            "steps": [{ "tool": "markdown" }, { "tool": "click", "approve": true }],
            "deadline_ms": 100,
            "max_bytes": 2048
        }))
        .unwrap();
        assert_eq!(plan.steps.len(), 2);
        assert_eq!(plan.deadline_ms, Some(100));
        assert_eq!(plan.max_bytes, 2048);
    }

    #[test]
    fn marker_and_delta_report_url_dom_and_title() {
        let mut session = Session::new();
        session.load("https://a.test/", "<title>One</title><p>x</p>");
        let before = marker(&session);
        assert_eq!(before.url, "https://a.test/");
        assert_eq!(before.dom_len, 0); // load() does not push rendered history
        assert_eq!(before.title.as_deref(), Some("One"));
        session.dom_history.push("<html></html>".into());
        session.load("https://b.test/", "<p>no title here</p>");
        let after = marker(&session);
        assert_eq!(after.title, None);
        // A session with no tree yields no title and a zero dom length.
        let fresh = marker(&Session::new());
        assert_eq!(fresh.title, None);
        assert_eq!(fresh.dom_len, 0);
        let delta = snapshot_delta(&before, &after);
        assert_eq!(delta["url_changed"], json!(true));
        // before had no rendered history (0); after sees the pushed 13-byte entry.
        assert_eq!(delta["dom_len_delta"], json!(13));
        assert_eq!(delta["title_after"], Value::Null);
    }

    #[test]
    fn evaluate_expect_checks_url_and_selector_presence() {
        let mut session = Session::new();
        session.load("https://shop.test/cart", "<div id='ok'></div>");
        assert_eq!(evaluate_expect(&session, None), None);
        assert_eq!(
            evaluate_expect(&session, Some(&Expect::UrlContains("cart".into()))),
            Some(true)
        );
        assert_eq!(
            evaluate_expect(&session, Some(&Expect::UrlContains("checkout".into()))),
            Some(false)
        );
        assert_eq!(
            evaluate_expect(
                &session,
                Some(&Expect::Selector {
                    selector: "#ok".into(),
                    present: true
                })
            ),
            Some(true)
        );
        assert_eq!(
            evaluate_expect(
                &session,
                Some(&Expect::Selector {
                    selector: "#missing".into(),
                    present: true
                })
            ),
            Some(false)
        );
        assert_eq!(
            evaluate_expect(
                &session,
                Some(&Expect::Selector {
                    selector: "#missing".into(),
                    present: false
                })
            ),
            Some(true)
        );
        // No tree loaded: selector is treated as absent.
        let empty = Session::new();
        assert_eq!(
            evaluate_expect(
                &empty,
                Some(&Expect::Selector {
                    selector: "#ok".into(),
                    present: false
                })
            ),
            Some(true)
        );
    }

    #[test]
    fn record_postcondition_only_writes_when_declared_and_known() {
        let step = parse_step(&json!({ "tool": "markdown" }), false).unwrap();
        let mut plain = base_receipt(0, &step, "ok");
        record_postcondition(&mut plain, Some(true));
        assert!(plain.get("postcondition").is_none());
        let declared = parse_step(
            &json!({ "tool": "markdown", "expect": { "url_contains": "x" } }),
            false,
        )
        .unwrap();
        let mut receipt = base_receipt(0, &declared, "ok");
        record_postcondition(&mut receipt, None);
        assert!(receipt["postcondition"].get("held").is_none());
        record_postcondition(&mut receipt, Some(true));
        assert_eq!(receipt["postcondition"]["held"], json!(true));
    }

    #[test]
    fn enforce_size_sheds_largest_results_but_keeps_receipts() {
        let big = "x".repeat(4096);
        let mut response = json!({
            "steps": [
                { "index": 0, "status": "ok", "result": big },
                { "index": 1, "status": "ok", "result": Value::Null },
                { "index": 2, "status": "cancelled" }
            ]
        });
        assert!(enforce_size(&mut response, 512));
        assert_eq!(response["steps"][0]["result"], Value::Null);
        assert_eq!(response["steps"][0]["result_omitted"], json!(true));
        assert!(response["steps"][0]["result_bytes"].as_u64().unwrap() > 0);
        // Receipt frame is preserved.
        assert_eq!(response["steps"][0]["status"], json!("ok"));
        assert_eq!(response["steps"][2]["status"], json!("cancelled"));
    }

    #[test]
    fn enforce_size_is_a_noop_under_budget() {
        let mut response = json!({ "steps": [{ "index": 0, "result": "small" }] });
        assert!(!enforce_size(&mut response, 1_000_000));
        assert_eq!(response["steps"][0]["result"], json!("small"));
    }

    #[test]
    fn enforce_size_stops_when_nothing_left_to_shed() {
        // Over budget but every result is already null/absent: no infinite loop.
        let mut response = json!({ "steps": [{ "index": 0, "result": Value::Null }] });
        let padded = json!({ "steps": response["steps"], "pad": "y".repeat(2048) });
        let mut padded = padded;
        assert!(!enforce_size(&mut padded, 16));
        // Also exercise the missing-steps-array guard.
        let mut no_steps = json!({ "pad": "z".repeat(64) });
        assert!(!enforce_size(&mut no_steps, 1));
        let _ = &mut response;
    }

    #[test]
    fn workflow_tool_is_listed_with_its_schema() {
        let listing = crate::tools();
        let tool = listing["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "workflow")
            .expect("workflow tool is advertised");
        let properties = &tool["inputSchema"]["properties"];
        assert_eq!(properties["steps"]["type"], json!("array"));
        assert_eq!(properties["steps"]["maxItems"], json!(50));
        assert_eq!(properties["approve_side_effects"]["type"], json!("boolean"));
        assert_eq!(properties["deadline_ms"]["maximum"], json!(600000));
        assert_eq!(properties["max_bytes"]["default"], json!(262144));
        // address routing is merged in for every tool.
        assert_eq!(properties["session_name"]["type"], json!("string"));
    }

    // --- live-tier orchestration (retained Page over the V8 isolate) ---------

    const FORM: &str =
        "<title>Shop</title><body><form id=f><input id=name></form><button id=go>Go</button></body>";

    async fn workflow(session: &mut Session, args: Value) -> Result<Value, String> {
        crate::call_tool(session, "workflow", &args).await
    }

    async fn page(session: &mut Session, html: &str) {
        crate::call_tool(session, "create_page", &json!({ "html": html }))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn requires_a_retained_page() {
        let mut session = Session::new();
        let error = workflow(&mut session, json!({ "steps": [{ "tool": "markdown" }] }))
            .await
            .unwrap_err();
        assert!(error.contains("create_page first"), "{error}");
    }

    #[tokio::test]
    async fn completes_idempotent_steps_with_postcondition_and_delta() {
        let mut session = Session::new();
        page(&mut session, FORM).await;
        let out = workflow(
            &mut session,
            json!({ "steps": [
                { "tool": "fill", "args": { "selector": "#name", "value": "amy" }, "label": "type name" },
                { "tool": "markdown", "expect": { "selector": "#f", "present": true } }
            ]}),
        )
        .await
        .unwrap();
        assert_eq!(out["status"], json!("completed"));
        assert_eq!(out["completed"], json!(2));
        assert_eq!(out["total"], json!(2));
        assert_eq!(out["stop_reason"], Value::Null);
        assert_eq!(out["stopped_at"], Value::Null);
        assert_eq!(out["steps"][0]["label"], json!("type name"));
        assert_eq!(out["steps"][1]["postcondition"]["held"], json!(true));
        assert_eq!(out["snapshot_delta"]["title_after"], json!("Shop"));
        assert_eq!(out["truncated"], json!(false));
    }

    #[tokio::test]
    async fn blocks_side_effects_until_approved() {
        let mut session = Session::new();
        page(&mut session, FORM).await;
        let blocked = workflow(
            &mut session,
            json!({ "steps": [
                { "tool": "markdown" },
                { "tool": "click", "args": { "selector": "#go" } }
            ]}),
        )
        .await
        .unwrap();
        assert_eq!(blocked["status"], json!("stopped"));
        assert_eq!(blocked["stop_reason"], json!("approval_required"));
        assert_eq!(blocked["stopped_at"], json!(1));
        assert_eq!(blocked["completed"], json!(1));
        assert_eq!(blocked["steps"][1]["status"], json!("blocked"));
        assert_eq!(blocked["steps"][1]["idempotent"], json!(false));

        let approved = workflow(
            &mut session,
            json!({ "steps": [
                { "tool": "markdown" },
                { "tool": "click", "args": { "selector": "#go" } }
            ], "approve_side_effects": true }),
        )
        .await
        .unwrap();
        assert_eq!(approved["status"], json!("completed"));
        assert_eq!(approved["completed"], json!(2));
        assert_eq!(approved["steps"][1]["status"], json!("ok"));
    }

    #[tokio::test]
    async fn stops_on_unmet_postcondition() {
        let mut session = Session::new();
        page(&mut session, FORM).await;
        let out = workflow(
            &mut session,
            json!({ "steps": [
                { "tool": "markdown", "expect": { "url_contains": "checkout" } },
                { "tool": "markdown" }
            ]}),
        )
        .await
        .unwrap();
        assert_eq!(out["stop_reason"], json!("postcondition"));
        assert_eq!(out["steps"][0]["status"], json!("postcondition_failed"));
        assert_eq!(out["steps"][0]["postcondition"]["held"], json!(false));
        assert!(out["steps"][0].get("result").is_some());
        assert_eq!(out["steps"][1]["status"], json!("cancelled"));
    }

    #[tokio::test]
    async fn stops_on_invalid_target_and_cancels_the_rest() {
        let mut session = Session::new();
        page(&mut session, FORM).await;
        let out = workflow(
            &mut session,
            json!({ "steps": [
                { "tool": "markdown", "args": { "target": "bogus" } },
                { "tool": "markdown" }
            ]}),
        )
        .await
        .unwrap();
        assert_eq!(out["stop_reason"], json!("error"));
        assert_eq!(out["stopped_at"], json!(0));
        assert_eq!(out["completed"], json!(0));
        assert_eq!(out["steps"][0]["status"], json!("error"));
        assert!(out["steps"][0]["error"].is_string());
        assert_eq!(out["steps"][1]["status"], json!("cancelled"));
    }

    #[tokio::test]
    async fn bounds_the_response_size() {
        let mut session = Session::new();
        let html = format!("<body>{}</body>", "x".repeat(6000));
        page(&mut session, &html).await;
        let out = workflow(
            &mut session,
            json!({ "steps": [{ "tool": "html" }], "max_bytes": 400 }),
        )
        .await
        .unwrap();
        assert_eq!(out["truncated"], json!(true));
        assert_eq!(out["steps"][0]["status"], json!("ok"));
        assert_eq!(out["steps"][0]["result"], Value::Null);
        assert_eq!(out["steps"][0]["result_omitted"], json!(true));
    }

    #[tokio::test]
    async fn cancels_steps_past_the_deadline() {
        let mut session = Session::new();
        page(&mut session, FORM).await;
        let out = workflow(
            &mut session,
            json!({ "steps": [
                { "tool": "wait_for_load_state", "args": { "state": "networkidle", "timeout_ms": 1500 } },
                { "tool": "markdown" }
            ], "deadline_ms": 50 }),
        )
        .await
        .unwrap();
        assert_eq!(out["stop_reason"], json!("deadline"));
        assert_eq!(out["stopped_at"], json!(1));
        assert_eq!(out["completed"], json!(1));
        assert_eq!(out["steps"][1]["status"], json!("cancelled"));
    }

    #[tokio::test]
    async fn rejects_a_malformed_plan_on_a_live_page() {
        let mut session = Session::new();
        page(&mut session, FORM).await;
        assert!(workflow(&mut session, json!({ "steps": [] }))
            .await
            .is_err());
    }
}
