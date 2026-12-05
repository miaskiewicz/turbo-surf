//! Contract-validated structured extraction (#553).
//!
//! Wraps the selector-bound `extract` schema (see `turbo_surf_view::schema`)
//! with an optional JSON-Schema output contract and per-field source evidence,
//! returning an explicit `complete | partial | error` status. This is an
//! *additive sibling* of the `extract` tool — the existing `extract` handler and
//! `view::extract_schema` are untouched, so existing callers stay compatible.
//!
//! For every field we report the bound selector, the source URL and the document
//! revision (the session's monotonic snapshot generation, #523's revision seam),
//! so a caller can tell *where* a missing or invalid value came from. The four
//! failure modes the issue calls out are each a distinct, honest status:
//!
//! * **type violation** — a declared contract `type` the extracted value fails
//!   → `invalid`.
//! * **ambiguous selector** — a scalar (non-list) field whose selector matched
//!   more than one element → `ambiguous` (the first match's value is still
//!   returned, but the ambiguity is surfaced, never hidden).
//! * **stale evidence** — the caller passed `expect_revision` and the current
//!   document revision differs → the whole result is `error` and every field is
//!   flagged `stale`; we do not pretend the values are current.
//! * **bounded partial results** — `max_fields` / `max_items` cap the work, and
//!   any truncation forces an overall `partial` status with `truncated: true`.

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use turbo_dom_parser::rtdom::Tree;
use turbo_surf_view::schema::{extract_schema, Field};

/// The optional JSON-Schema output contract, reduced to the parts we enforce:
/// a per-field declared `type` and a `required` list. Anything else in the
/// contract object is ignored (honest: we only claim to check what we check).
#[derive(Default)]
struct Contract {
    /// field name → declared JSON type (only fields that declare a `type`).
    types: BTreeMap<String, String>,
    /// field names the contract marks required.
    required: Vec<String>,
}

impl Contract {
    fn type_of(&self, field: &str) -> Option<&str> {
        self.types.get(field).map(String::as_str)
    }
}

/// Parse the `contract` argument. Absent/null → an empty contract; a non-object
/// is a caller error (we will not silently ignore a malformed contract).
fn parse_contract(arg: Option<&Value>) -> Result<Contract, String> {
    let obj = match arg {
        None | Some(Value::Null) => return Ok(Contract::default()),
        Some(Value::Object(o)) => o,
        Some(_) => return Err("extract_contract: 'contract' must be an object".into()),
    };
    let types = obj
        .get("properties")
        .and_then(Value::as_object)
        .map(parse_property_types)
        .unwrap_or_default();
    let required = obj
        .get("required")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    Ok(Contract { types, required })
}

// Map each JSON-Schema property that declares a string `type` to (name, type).
fn parse_property_types(props: &Map<String, Value>) -> BTreeMap<String, String> {
    props
        .iter()
        .filter_map(|(name, spec)| {
            let ty = spec.get("type").and_then(Value::as_str)?;
            Some((name.clone(), ty.to_string()))
        })
        .collect()
}

/// Does `value` satisfy the declared JSON-Schema `ty`? An unknown type name is
/// not something we can check, so we accept it rather than invent a violation.
fn type_matches(value: &Value, ty: &str) -> bool {
    match ty {
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => value.is_i64() || value.is_u64(),
        "boolean" => value.is_boolean(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        "null" => value.is_null(),
        _ => true,
    }
}

// Document-scope match count for a top-level field's selector (used only to
// detect an ambiguous scalar). A container field (no selector) resolves to the
// document itself → exactly one.
fn match_count(tree: &Tree, spec: &Field) -> usize {
    match &spec.selector {
        Some(sel) => tree.query_selector_all(sel).iter().count(),
        None => 1,
    }
}

/// Truncate an array value to `max_items` in place; return whether it was cut.
/// A non-array value or an absent bound is left untouched.
fn apply_item_bound(value: &mut Value, max_items: Option<u64>) -> bool {
    let Some(max) = max_items else {
        return false;
    };
    let max = max as usize;
    let Some(arr) = value.as_array_mut() else {
        return false;
    };
    if arr.len() > max {
        arr.truncate(max);
        true
    } else {
        false
    }
}

/// Status for one field. Order matters: a stale document poisons everything, a
/// missing value is reported before we judge its shape, and ambiguity is a
/// selector problem reported before a type check that would read the wrong node.
fn field_status(
    spec: &Field,
    value: &Value,
    matches: usize,
    expected_type: Option<&str>,
    stale: bool,
) -> &'static str {
    if stale {
        return "stale";
    }
    if value.is_null() {
        return "missing";
    }
    if !spec.list && matches > 1 {
        return "ambiguous";
    }
    match expected_type {
        Some(ty) if !type_matches(value, ty) => "invalid",
        _ => "present",
    }
}

// One field's evidence record.
#[allow(clippy::too_many_arguments)]
fn evidence_entry(
    name: &str,
    spec: &Field,
    base: &str,
    revision: u64,
    matches: usize,
    value: &Value,
    expected_type: Option<&str>,
    status: &str,
    item_truncated: bool,
) -> Value {
    json!({
        "field": name,
        "selector": spec.selector,
        "attr": spec.attr,
        "source_url": base,
        "document_revision": revision,
        "matches": matches,
        "status": status,
        "value": value,
        "expected_type": expected_type,
        "item_truncated": item_truncated,
    })
}

// A contract-required field that the schema never asked to extract: honest
// `missing` evidence with no selector to point at.
fn missing_required_entry(name: &str, base: &str, revision: u64) -> Value {
    json!({
        "field": name,
        "selector": Value::Null,
        "attr": Value::Null,
        "source_url": base,
        "document_revision": revision,
        "matches": 0,
        "status": "missing",
        "value": Value::Null,
        "expected_type": Value::Null,
        "item_truncated": false,
        "note": "required by contract but absent from schema",
    })
}

/// Collapse the per-field statuses into the one explicit verdict. `error` is
/// reserved for "nothing usable came back": a stale document, an empty schema,
/// or every field missing. A field that extracted a value but failed a check
/// (ambiguous / invalid) still produced data, so it degrades `complete` to
/// `partial` rather than to `error`.
fn overall_status(statuses: &[&str], stale: bool, truncated: bool) -> &'static str {
    if stale {
        return "error";
    }
    if statuses.is_empty() {
        return "error";
    }
    if statuses.iter().all(|s| *s == "missing") {
        return "error";
    }
    if statuses.iter().all(|s| *s == "present") && !truncated {
        "complete"
    } else {
        "partial"
    }
}

/// Run contract-validated extraction over the parsed document.
///
/// `schema` is the already-parsed selector-bound schema (same shape the
/// `extract` tool consumes); `revision` is the session's current document
/// generation. Arguments honored: `contract`, `max_fields`, `max_items`,
/// `expect_revision`.
pub fn run(
    tree: &Tree,
    schema: &BTreeMap<String, Field>,
    base: &str,
    revision: u64,
    args: &Value,
) -> Result<Value, String> {
    let contract = parse_contract(args.get("contract"))?;
    let max_items = args.get("max_items").and_then(Value::as_u64);
    let expect_revision = args.get("expect_revision").and_then(Value::as_u64);
    let stale = matches!(expect_revision, Some(e) if e != revision);

    // Full extraction via the existing view pass, then evidence on top.
    let data_full = extract_schema(tree, schema, base);

    let names: Vec<&String> = schema.keys().collect();
    let total = names.len();
    let limit = args
        .get("max_fields")
        .and_then(Value::as_u64)
        .map_or(total, |m| (m as usize).min(total));
    let fields_truncated = limit < total;

    let mut data = Map::new();
    let mut evidence = Vec::new();
    let mut statuses: Vec<&str> = Vec::new();
    let mut items_truncated = false;

    for name in &names[..limit] {
        let spec = &schema[*name];
        // `extract_schema` always emits every schema key, so index (Null sentinel
        // on absence) rather than an unwrap_or arm that can never be taken.
        let mut value = data_full[name.as_str()].clone();
        let item_truncated = apply_item_bound(&mut value, max_items);
        items_truncated |= item_truncated;
        let matches = match_count(tree, spec);
        let expected_type = contract.type_of(name);
        let status = field_status(spec, &value, matches, expected_type, stale);
        statuses.push(status);
        data.insert((*name).clone(), value.clone());
        evidence.push(evidence_entry(
            name,
            spec,
            base,
            revision,
            matches,
            &value,
            expected_type,
            status,
            item_truncated,
        ));
    }

    // Contract-required fields the schema never extracted are flagged missing.
    for req in &contract.required {
        if !names.iter().any(|n| n.as_str() == req) {
            evidence.push(missing_required_entry(req, base, revision));
            statuses.push("missing");
        }
    }

    let truncated = fields_truncated || items_truncated;
    let status = overall_status(&statuses, stale, truncated);

    Ok(json!({
        "status": status,
        "data": data,
        "evidence": evidence,
        "source_url": base,
        "document_revision": revision,
        "expected_revision": expect_revision,
        "truncated": truncated,
        "summary": summarize(&statuses, total),
    }))
}

// Status tally for a quick machine-readable overview.
fn summarize(statuses: &[&str], schema_fields: usize) -> Value {
    let count = |want: &str| statuses.iter().filter(|s| **s == want).count();
    json!({
        "schema_fields": schema_fields,
        "evaluated": statuses.len(),
        "present": count("present"),
        "missing": count("missing"),
        "invalid": count("invalid"),
        "ambiguous": count("ambiguous"),
        "stale": count("stale"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use turbo_surf_view::schema::FieldType;

    const BASE: &str = "https://x.test/";

    fn sel_field(selector: &str) -> Field {
        Field {
            selector: Some(selector.to_string()),
            ..Default::default()
        }
    }

    fn schema(pairs: Vec<(&str, Field)>) -> BTreeMap<String, Field> {
        pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
    }

    // ---- parse_contract --------------------------------------------------

    #[test]
    fn contract_absent_or_null_is_empty() {
        assert!(parse_contract(None).unwrap().types.is_empty());
        assert!(parse_contract(Some(&Value::Null))
            .unwrap()
            .required
            .is_empty());
    }

    #[test]
    fn contract_non_object_errors() {
        assert!(parse_contract(Some(&json!(5))).is_err());
    }

    #[test]
    fn contract_parses_types_and_required() {
        let c = parse_contract(Some(&json!({
            "properties": {
                "price": { "type": "number" },
                "name": { "type": "string" },
                "noType": { "description": "x" }
            },
            "required": ["name", 7]
        })))
        .unwrap();
        assert_eq!(c.type_of("price"), Some("number"));
        assert_eq!(c.type_of("noType"), None); // no declared type → skipped
        assert_eq!(c.required, vec!["name".to_string()]); // non-string dropped
    }

    #[test]
    fn contract_without_properties_or_required() {
        let c = parse_contract(Some(&json!({ "title": "ignored" }))).unwrap();
        assert!(c.types.is_empty());
        assert!(c.required.is_empty());
    }

    // ---- type_matches (every arm) ---------------------------------------

    #[test]
    fn type_matches_all_arms() {
        assert!(type_matches(&json!("s"), "string"));
        assert!(!type_matches(&json!(1), "string"));
        assert!(type_matches(&json!(1.5), "number"));
        assert!(type_matches(&json!(3), "integer"));
        assert!(!type_matches(&json!(3.5), "integer"));
        assert!(type_matches(&json!(-3), "integer")); // i64 branch
        assert!(type_matches(&json!(true), "boolean"));
        assert!(type_matches(&json!([1]), "array"));
        assert!(type_matches(&json!({"a":1}), "object"));
        assert!(type_matches(&Value::Null, "null"));
        assert!(type_matches(&json!("x"), "weird-unknown")); // unknown → accept
    }

    // ---- match_count -----------------------------------------------------

    #[test]
    fn match_count_selector_vs_container() {
        let tree = Tree::parse("<p>a</p><p>b</p>");
        assert_eq!(match_count(&tree, &sel_field("p")), 2);
        assert_eq!(match_count(&tree, &Field::default()), 1); // no selector
    }

    // ---- apply_item_bound ------------------------------------------------

    #[test]
    fn item_bound_variants() {
        let mut v = json!([1, 2, 3]);
        assert!(!apply_item_bound(&mut v, None)); // no bound
        let mut v = json!("not-array");
        assert!(!apply_item_bound(&mut v, Some(1))); // non-array
        let mut v = json!([1, 2]);
        assert!(!apply_item_bound(&mut v, Some(5))); // within bound
        let mut v = json!([1, 2, 3, 4]);
        assert!(apply_item_bound(&mut v, Some(2))); // truncated
        assert_eq!(v, json!([1, 2]));
    }

    // ---- field_status (every branch) ------------------------------------

    #[test]
    fn status_stale_wins() {
        assert_eq!(
            field_status(&sel_field("p"), &json!("x"), 1, None, true),
            "stale"
        );
    }

    #[test]
    fn status_missing_on_null() {
        assert_eq!(
            field_status(&sel_field("p"), &Value::Null, 0, None, false),
            "missing"
        );
    }

    #[test]
    fn status_ambiguous_scalar() {
        assert_eq!(
            field_status(&sel_field("p"), &json!("x"), 2, None, false),
            "ambiguous"
        );
    }

    #[test]
    fn status_list_not_ambiguous() {
        let f = Field {
            selector: Some("p".into()),
            list: true,
            ..Default::default()
        };
        assert_eq!(
            field_status(&f, &json!(["a", "b"]), 2, None, false),
            "present"
        );
    }

    #[test]
    fn status_invalid_type_and_present() {
        assert_eq!(
            field_status(&sel_field("p"), &json!("x"), 1, Some("number"), false),
            "invalid"
        );
        assert_eq!(
            field_status(&sel_field("p"), &json!("x"), 1, Some("string"), false),
            "present"
        );
        // no contract type → present
        assert_eq!(
            field_status(&sel_field("p"), &json!("x"), 1, None, false),
            "present"
        );
    }

    // ---- overall_status --------------------------------------------------

    #[test]
    fn overall_status_rules() {
        assert_eq!(overall_status(&["present"], true, false), "error"); // stale
        assert_eq!(overall_status(&[], false, false), "error"); // empty
        assert_eq!(overall_status(&["missing"], false, false), "error"); // all missing
        assert_eq!(
            overall_status(&["missing", "missing"], false, false),
            "error"
        );
        assert_eq!(
            overall_status(&["present", "present"], false, false),
            "complete"
        );
        assert_eq!(overall_status(&["present"], false, true), "partial"); // truncated
        assert_eq!(
            overall_status(&["present", "missing"], false, false),
            "partial"
        );
        // extracted-but-failed fields degrade to partial, never error.
        assert_eq!(overall_status(&["invalid"], false, false), "partial");
        assert_eq!(overall_status(&["ambiguous"], false, false), "partial");
    }

    // ---- run: end-to-end acceptance -------------------------------------

    fn run_on(html: &str, schema: &BTreeMap<String, Field>, revision: u64, args: &Value) -> Value {
        let tree = Tree::parse(html);
        run(&tree, schema, BASE, revision, args).unwrap()
    }

    #[test]
    fn run_rejects_malformed_contract() {
        let tree = Tree::parse("<h1>x</h1>");
        let s = schema(vec![("name", sel_field("h1"))]);
        // a non-object contract propagates parse_contract's error through run.
        let err = run(&tree, &s, BASE, 1, &json!({ "contract": 5 }));
        assert!(err.is_err());
    }

    #[test]
    fn run_complete() {
        let s = schema(vec![("name", sel_field("h1"))]);
        let out = run_on("<h1>Widget</h1>", &s, 3, &json!({}));
        assert_eq!(out["status"], "complete");
        assert_eq!(out["data"]["name"], "Widget");
        assert_eq!(out["document_revision"], 3);
        assert_eq!(out["evidence"][0]["selector"], "h1");
        assert_eq!(out["evidence"][0]["source_url"], BASE);
        assert_eq!(out["evidence"][0]["status"], "present");
        assert_eq!(out["truncated"], false);
        assert_eq!(out["summary"]["present"], 1);
    }

    #[test]
    fn run_partial_on_missing() {
        let s = schema(vec![
            ("name", sel_field("h1")),
            ("gone", sel_field(".nope")),
        ]);
        let out = run_on("<h1>Widget</h1>", &s, 1, &json!({}));
        assert_eq!(out["status"], "partial");
        let ev = out["evidence"].as_array().unwrap();
        let missing = ev.iter().find(|e| e["field"] == "gone").unwrap();
        assert_eq!(missing["status"], "missing");
        assert_eq!(missing["selector"], ".nope");
    }

    #[test]
    fn run_error_when_all_missing() {
        let s = schema(vec![("gone", sel_field(".nope"))]);
        let out = run_on("<h1>x</h1>", &s, 1, &json!({}));
        assert_eq!(out["status"], "error");
    }

    #[test]
    fn run_error_on_empty_schema() {
        let s: BTreeMap<String, Field> = BTreeMap::new();
        let out = run_on("<h1>x</h1>", &s, 1, &json!({}));
        assert_eq!(out["status"], "error");
        assert_eq!(out["summary"]["schema_fields"], 0);
    }

    #[test]
    fn run_type_violation_is_invalid() {
        // schema field is string-typed; contract demands number → violation.
        let s = schema(vec![("price", sel_field(".p"))]);
        let out = run_on(
            "<span class='p'>cheap</span>",
            &s,
            1,
            &json!({ "contract": { "properties": { "price": { "type": "number" } } } }),
        );
        assert_eq!(out["status"], "partial"); // a value came back but failed the type
        assert_eq!(out["evidence"][0]["status"], "invalid");
        assert_eq!(out["evidence"][0]["expected_type"], "number");
        assert_eq!(out["summary"]["invalid"], 1);
    }

    #[test]
    fn run_type_ok_when_number_coerces() {
        let s = schema(vec![(
            "price",
            Field {
                selector: Some(".p".into()),
                ftype: FieldType::Number,
                ..Default::default()
            },
        )]);
        let out = run_on(
            "<span class='p'>$19.99</span>",
            &s,
            1,
            &json!({ "contract": { "properties": { "price": { "type": "number" } } } }),
        );
        assert_eq!(out["status"], "complete");
        assert_eq!(out["data"]["price"], 19.99);
    }

    #[test]
    fn run_ambiguous_selector() {
        let s = schema(vec![("item", sel_field("li"))]);
        let out = run_on("<ul><li>a</li><li>b</li></ul>", &s, 1, &json!({}));
        assert_eq!(out["status"], "partial");
        assert_eq!(out["evidence"][0]["status"], "ambiguous");
        assert_eq!(out["evidence"][0]["matches"], 2);
        assert_eq!(out["summary"]["ambiguous"], 1);
    }

    #[test]
    fn run_stale_revision_is_error() {
        let s = schema(vec![("name", sel_field("h1"))]);
        let out = run_on("<h1>Widget</h1>", &s, 5, &json!({ "expect_revision": 4 }));
        assert_eq!(out["status"], "error");
        assert_eq!(out["evidence"][0]["status"], "stale");
        assert_eq!(out["expected_revision"], 4);
        assert_eq!(out["document_revision"], 5);
    }

    #[test]
    fn run_fresh_revision_not_stale() {
        let s = schema(vec![("name", sel_field("h1"))]);
        let out = run_on("<h1>Widget</h1>", &s, 5, &json!({ "expect_revision": 5 }));
        assert_eq!(out["status"], "complete");
    }

    #[test]
    fn run_bounded_max_fields() {
        let s = schema(vec![("a", sel_field("h1")), ("b", sel_field("h2"))]);
        let out = run_on("<h1>A</h1><h2>B</h2>", &s, 1, &json!({ "max_fields": 1 }));
        assert_eq!(out["status"], "partial");
        assert_eq!(out["truncated"], true);
        assert_eq!(out["evidence"].as_array().unwrap().len(), 1); // only first field
        assert_eq!(out["summary"]["evaluated"], 1);
        assert_eq!(out["summary"]["schema_fields"], 2);
    }

    #[test]
    fn run_bounded_max_items() {
        let s = schema(vec![(
            "items",
            Field {
                selector: Some("li".into()),
                list: true,
                ..Default::default()
            },
        )]);
        let out = run_on(
            "<ul><li>a</li><li>b</li><li>c</li></ul>",
            &s,
            1,
            &json!({ "max_items": 2 }),
        );
        assert_eq!(out["status"], "partial"); // truncation forces partial
        assert_eq!(out["truncated"], true);
        assert_eq!(out["data"]["items"], json!(["a", "b"]));
        assert_eq!(out["evidence"][0]["item_truncated"], true);
    }

    #[test]
    fn run_required_field_absent_from_schema() {
        let s = schema(vec![("name", sel_field("h1"))]);
        let out = run_on(
            "<h1>Widget</h1>",
            &s,
            1,
            &json!({ "contract": { "required": ["price"] } }),
        );
        assert_eq!(out["status"], "partial"); // name present, price missing
        let ev = out["evidence"].as_array().unwrap();
        let price = ev.iter().find(|e| e["field"] == "price").unwrap();
        assert_eq!(price["status"], "missing");
        assert_eq!(price["selector"], Value::Null);
        assert_eq!(price["note"], "required by contract but absent from schema");
    }

    #[test]
    fn run_required_field_present_in_schema_not_duplicated() {
        let s = schema(vec![("name", sel_field("h1"))]);
        let out = run_on(
            "<h1>Widget</h1>",
            &s,
            1,
            &json!({ "contract": { "required": ["name"] } }),
        );
        assert_eq!(out["status"], "complete");
        assert_eq!(out["evidence"].as_array().unwrap().len(), 1); // no synthetic dup
    }
}
