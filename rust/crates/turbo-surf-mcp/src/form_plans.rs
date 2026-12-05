//! Verified live form plans (#548): fill a live form's typed fields, read back
//! each field's ACTUAL value + validity, and commit the submission under an
//! explicit approval bound to the planned Page target and document generation.
//!
//! `form_plan` builds on `fill_many` with typed fields and per-field value
//! readback, then registers a plan WITHOUT submitting. `form_commit` submits the
//! bound form exactly once — the native owner's generation guard turns a stale
//! confirmation (something navigated the Page after the plan) into a clear
//! rejection, and a second commit of the same plan is refused — then verifies the
//! plan's declared URL / text / selector postconditions into a receipt. File
//! fields reuse the #525 upload path; the fill itself is the native input device
//! (not script-dispatched replay), preserving #543 non-replay semantics.
use crate::retained::LiveCommand;
use crate::{arg_str, file_payloads, Session};
use serde_json::{json, Value};
use turbo_dom_parser::rtdom::Tree;
use turbo_surf_view as view;

/// Hard cap on fields per plan (mirrors the native input step budget).
const MAX_FIELDS: usize = 256;
/// Hard cap on declared postconditions per plan.
const MAX_EXPECT: usize = 32;

/// A registered, not-yet-committed form plan held on the session.
#[derive(Clone)]
pub(crate) struct FormPlan {
    page_target: String,
    document_generation: u64,
    form: String,
    expect: Vec<Postcondition>,
    committed: bool,
}

/// One declared commit postcondition (exactly one of URL / text / selector).
#[derive(Clone)]
struct Postcondition {
    kind: Kind,
    expected: String,
    contains: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Url,
    Text,
    Selector,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Url => "url",
            Kind::Text => "text",
            Kind::Selector => "selector",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum FieldKind {
    Text,
    Checkbox,
    Select,
    File,
}

impl FieldKind {
    fn as_str(self) -> &'static str {
        match self {
            FieldKind::Text => "text",
            FieldKind::Checkbox => "checkbox",
            FieldKind::Select => "select",
            FieldKind::File => "file",
        }
    }
}

/// A parsed typed field: the native input step to apply plus the value to
/// compare the live readback against.
struct PlannedField {
    selector: String,
    kind: FieldKind,
    requested: Value,
    step: Value,
}

/// `form_plan`: fill the typed fields live, read back each actual value, and
/// register a plan bound to the resolved Page target + document generation.
pub(crate) async fn plan(session: &mut Session, args: &Value) -> Result<Value, String> {
    let form = arg_str(args, "form").unwrap_or("form").to_owned();
    let fields = parse_fields(session, args)?;
    let expect = parse_expect(args)?;
    let snapshot = if fields.is_empty() {
        session.live_command(args, LiveCommand::Snapshot).await?
    } else {
        let steps: Vec<Value> = fields.iter().map(|field| field.step.clone()).collect();
        session
            .live_command(args, LiveCommand::Input(json!(steps)))
            .await?
    };
    let (page_target, document_generation, url) = snapshot_binding(&snapshot)?;
    let field_results = if fields.is_empty() {
        Vec::new()
    } else {
        let actual = session
            .live_command(args, LiveCommand::Eval(readback_script(&fields)))
            .await?;
        merge_readback(&fields, &actual)?
    };
    let valid = field_results
        .iter()
        .all(|result| result["found"] == true && result["valid"] == true);
    let applied = field_results.iter().all(|result| result["applied"] == true);
    session.form_plan_seq += 1;
    let plan_id = format!("plan-{}", session.form_plan_seq);
    session.form_plans.insert(
        plan_id.clone(),
        FormPlan {
            page_target: page_target.clone(),
            document_generation,
            form: form.clone(),
            expect: expect.clone(),
            committed: false,
        },
    );
    Ok(json!({
        "plan_id": plan_id,
        "form": form,
        "page_target": page_target,
        "document_generation": document_generation,
        "url": url,
        "fields": field_results,
        "valid": valid,
        "applied": applied,
        "expect": expect_summary(&expect),
        "committed": false,
    }))
}

/// `form_commit`: submit the bound form exactly once under the plan's generation
/// guard, then verify the declared postconditions into a receipt.
pub(crate) async fn commit(session: &mut Session, args: &Value) -> Result<Value, String> {
    let plan_id = arg_str(args, "plan_id")
        .ok_or("form_commit: missing 'plan_id'")?
        .to_owned();
    let plan = session
        .form_plans
        .get(&plan_id)
        .ok_or_else(|| format!("form_commit: unknown plan_id '{plan_id}'"))?
        .clone();
    if plan.committed {
        return Err(format!(
            "form_commit: plan '{plan_id}' was already committed"
        ));
    }
    // Bind the approval to the planned Page target + document generation. The
    // native owner rejects a stale generation (the Page navigated after the plan)
    // before any submit runs, so the plan stays open for a re-plan.
    let mut scoped = args.clone();
    let object = scoped
        .as_object_mut()
        .expect("tool arguments are an object");
    object.insert("target".into(), json!(plan.page_target));
    object.insert(
        "document_generation".into(),
        json!(plan.document_generation),
    );
    let steps = json!([{ "submit": plan.form }]);
    let snapshot = session
        .live_command(&scoped, LiveCommand::Input(steps))
        .await?;
    // The submit landed: record the one-shot commit before verification so a
    // retry is refused even if a postcondition is unmet.
    session
        .form_plans
        .get_mut(&plan_id)
        .expect("planned entry present")
        .committed = true;
    let url = snapshot
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let document_generation = snapshot.get("document_generation").and_then(Value::as_u64);
    let html = snapshot
        .get("html")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let tree = Tree::parse(html);
    let (postconditions, verified) = verify(&plan.expect, &url, &tree);
    Ok(json!({
        "plan_id": plan_id,
        "committed": true,
        "verified": verified,
        "url": url,
        "document_generation": document_generation,
        "postconditions": postconditions,
    }))
}

fn parse_fields(session: &Session, args: &Value) -> Result<Vec<PlannedField>, String> {
    let raw = args
        .get("fields")
        .and_then(Value::as_array)
        .ok_or("form_plan: 'fields' must be an array")?;
    if raw.len() > MAX_FIELDS {
        return Err(format!("form_plan: at most {MAX_FIELDS} fields"));
    }
    raw.iter()
        .map(|field| parse_field(session, field))
        .collect()
}

fn parse_field(session: &Session, raw: &Value) -> Result<PlannedField, String> {
    let selector = raw
        .get("selector")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or("form_plan: each field needs a nonempty 'selector'")?
        .to_owned();
    match raw.get("type").and_then(Value::as_str).unwrap_or("text") {
        "text" => {
            let value = raw
                .get("value")
                .and_then(Value::as_str)
                .ok_or("form_plan: text field needs a string 'value'")?;
            Ok(PlannedField {
                step: json!({"fill":{"selector":selector,"value":value}}),
                requested: json!(value),
                kind: FieldKind::Text,
                selector,
            })
        }
        "checkbox" | "radio" => {
            let checked = raw
                .get("checked")
                .and_then(Value::as_bool)
                .ok_or("form_plan: checkbox/radio field needs a boolean 'checked'")?;
            Ok(PlannedField {
                step: json!({"check":{"selector":selector,"checked":checked}}),
                requested: json!(checked),
                kind: FieldKind::Checkbox,
                selector,
            })
        }
        "select" => {
            let value = raw
                .get("value")
                .and_then(Value::as_str)
                .ok_or("form_plan: select field needs a string 'value'")?;
            Ok(PlannedField {
                step: json!({"select":{"selector":selector,"value":value}}),
                requested: json!(value),
                kind: FieldKind::Select,
                selector,
            })
        }
        "file" => {
            let files = raw
                .get("files")
                .and_then(Value::as_array)
                .ok_or("form_plan: file field needs a 'files' array")?;
            // #525 upload path: validates caller bytes / artifact IDs + byte caps.
            let step =
                file_payloads::input_steps(session, &json!({"selector":selector,"files":files}))?
                    .as_array()
                    .and_then(|steps| steps.first().cloned())
                    .expect("file upload produces one input step");
            Ok(PlannedField {
                requested: json!(files.len()),
                kind: FieldKind::File,
                selector,
                step,
            })
        }
        other => Err(format!("form_plan: unknown field type '{other}'")),
    }
}

fn parse_expect(args: &Value) -> Result<Vec<Postcondition>, String> {
    let raw = match args.get("expect") {
        None => return Ok(Vec::new()),
        Some(value) => value
            .as_array()
            .ok_or("form_plan: 'expect' must be an array")?,
    };
    if raw.len() > MAX_EXPECT {
        return Err(format!("form_plan: at most {MAX_EXPECT} postconditions"));
    }
    raw.iter().map(parse_postcondition).collect()
}

fn parse_postcondition(raw: &Value) -> Result<Postcondition, String> {
    let contains = raw
        .get("contains")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let pick = |key| raw.get(key).and_then(Value::as_str).map(str::to_owned);
    let (kind, expected) = match (pick("url"), pick("text"), pick("selector")) {
        (Some(url), None, None) => (Kind::Url, url),
        (None, Some(text), None) => (Kind::Text, text),
        (None, None, Some(selector)) => (Kind::Selector, selector),
        _ => {
            return Err(
                "form_plan: each postcondition needs exactly one of url/text/selector".into(),
            )
        }
    };
    Ok(Postcondition {
        kind,
        expected,
        contains,
    })
}

/// JS read-back over the planned selectors → one record per field with the live
/// value / checked / file count and the constraint-validation verdict.
fn readback_script(fields: &[PlannedField]) -> String {
    let selectors: Vec<&str> = fields.iter().map(|field| field.selector.as_str()).collect();
    // `eval_in_document` evaluates a script and returns its completion value, so
    // the read-back is an IIFE expression (a top-level `return` would be illegal).
    format!(
        "(function(s){{var o=[];for(var i=0;i<s.length;i++){{\
         var e=document.querySelector(s[i]);\
         if(!e){{o.push({{found:false}});continue;}}\
         var v=('value' in e)?e.value:null;\
         var c=('checked' in e)?!!e.checked:null;\
         var f=(e.files)?e.files.length:null;\
         var ok=(e.validity)?!!e.validity.valid:true;\
         var m=(typeof e.validationMessage==='string')?e.validationMessage:'';\
         o.push({{found:true,value:v,checked:c,fileCount:f,valid:ok,validationMessage:m}});}}\
         return o;}})({});",
        json!(selectors)
    )
}

fn merge_readback(fields: &[PlannedField], actual: &Value) -> Result<Vec<Value>, String> {
    let actual = actual
        .as_array()
        .ok_or("form_plan: live readback did not return an array")?;
    Ok(fields
        .iter()
        .zip(actual)
        .map(|(field, live)| field_result(field, live))
        .collect())
}

fn field_result(field: &PlannedField, actual: &Value) -> Value {
    let found = actual.get("found").and_then(Value::as_bool) == Some(true);
    let applied = found && applied_match(field, actual);
    let valid = found && actual.get("valid").and_then(Value::as_bool) == Some(true);
    json!({
        "selector": field.selector,
        "type": field.kind.as_str(),
        "requested": field.requested,
        "actual": actual_summary(field, actual),
        "found": found,
        "applied": applied,
        "valid": valid,
        "validationMessage": actual.get("validationMessage").cloned().unwrap_or(Value::Null),
    })
}

/// The live value that defines the field, by kind (text/select value, checkbox
/// checked, file count). `Null` when the element was not found.
fn actual_summary(field: &PlannedField, actual: &Value) -> Value {
    let key = match field.kind {
        FieldKind::Text | FieldKind::Select => "value",
        FieldKind::Checkbox => "checked",
        FieldKind::File => "fileCount",
    };
    actual.get(key).cloned().unwrap_or(Value::Null)
}

/// Whether the live readback matches what the field requested.
fn applied_match(field: &PlannedField, actual: &Value) -> bool {
    match field.kind {
        FieldKind::Text | FieldKind::Select => {
            actual.get("value").and_then(Value::as_str) == field.requested.as_str()
        }
        FieldKind::Checkbox => {
            actual.get("checked").and_then(Value::as_bool) == field.requested.as_bool()
        }
        FieldKind::File => {
            actual.get("fileCount").and_then(Value::as_u64) == field.requested.as_u64()
        }
    }
}

fn verify(conditions: &[Postcondition], url: &str, tree: &Tree) -> (Vec<Value>, bool) {
    let text = view::text(tree, tree.root());
    let mut records = Vec::with_capacity(conditions.len());
    let mut all = true;
    for condition in conditions {
        let satisfied = match condition.kind {
            Kind::Url if condition.contains => url.contains(&condition.expected),
            Kind::Url => url == condition.expected,
            Kind::Text => text.contains(&condition.expected),
            Kind::Selector => tree.query_selector(&condition.expected).is_some(),
        };
        all &= satisfied;
        records.push(json!({
            "kind": condition.kind.as_str(),
            "expected": condition.expected,
            "contains": condition.contains,
            "satisfied": satisfied,
        }));
    }
    (records, all)
}

fn snapshot_binding(snapshot: &Value) -> Result<(String, u64, String), String> {
    let target = snapshot
        .get("target")
        .and_then(Value::as_str)
        .ok_or("form_plan: live snapshot missing target id")?
        .to_owned();
    let generation = snapshot
        .get("document_generation")
        .and_then(Value::as_u64)
        .ok_or("form_plan: live snapshot missing document_generation")?;
    let url = snapshot
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    Ok((target, generation, url))
}

fn expect_summary(expect: &[Postcondition]) -> Vec<Value> {
    expect
        .iter()
        .map(|condition| {
            json!({
                "kind": condition.kind.as_str(),
                "expected": condition.expected,
                "contains": condition.contains,
            })
        })
        .collect()
}

/// Add the detailed input schemas + result contracts to the tool listing
/// (called from `retained_tools::schemas`, after the address block is applied).
pub(crate) fn schemas(list: &mut [Value]) {
    for tool in list.iter_mut().filter(|tool| tool["name"] == "form_plan") {
        let properties = tool["inputSchema"]["properties"]
            .as_object_mut()
            .expect("form_plan properties");
        properties.insert(
            "form".into(),
            json!({"type":"string","default":"form","description":"CSS selector for the form the plan will submit at commit."}),
        );
        properties.insert(
            "fields".into(),
            json!({"type":"array","maxItems":256,"items":{"type":"object"},"description":"Typed fields {selector, type:text|checkbox|radio|select|file, value|checked|files}, filled through the native input device. File fields take a #525 files array."}),
        );
        properties.insert(
            "expect".into(),
            json!({"type":"array","maxItems":32,"items":{"type":"object"},"description":"Commit postconditions, each exactly one of {url}, {text} or {selector} (url also honors contains:true for substring vs equality); verified in form_commit."}),
        );
        tool["inputSchema"]
            .as_object_mut()
            .expect("form_plan schema")
            .insert("required".into(), json!(["fields"]));
        let description = tool["description"].as_str().unwrap_or_default();
        tool["description"] = json!(format!(
            "{description} Returns {{plan_id, form, page_target, document_generation, url, fields:[{{selector,type,requested,actual,found,applied,valid,validationMessage}}], valid, applied, expect, committed:false}}."
        ));
    }
    for tool in list.iter_mut().filter(|tool| tool["name"] == "form_commit") {
        let properties = tool["inputSchema"]["properties"]
            .as_object_mut()
            .expect("form_commit properties");
        properties.insert(
            "plan_id".into(),
            json!({"type":"string","description":"The plan_id returned by form_plan."}),
        );
        tool["inputSchema"]
            .as_object_mut()
            .expect("form_commit schema")
            .insert("required".into(), json!(["plan_id"]));
        let description = tool["description"].as_str().unwrap_or_default();
        tool["description"] = json!(format!(
            "{description} Returns {{plan_id, committed:true, verified, url, document_generation, postconditions:[{{kind,expected,contains,satisfied}}]}}."
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{call_tool, tools, Session};

    // ---- pure parsing / merging (no live Page) ----

    #[test]
    fn parse_field_covers_every_typed_branch() {
        let session = Session::default();
        let text = parse_field(&session, &json!({"selector":"#a","value":"hi"})).unwrap();
        assert_eq!(text.kind, FieldKind::Text);
        assert_eq!(text.step, json!({"fill":{"selector":"#a","value":"hi"}}));
        assert_eq!(text.requested, json!("hi"));
        let check = parse_field(
            &session,
            &json!({"selector":"#b","type":"checkbox","checked":true}),
        )
        .unwrap();
        assert_eq!(check.kind, FieldKind::Checkbox);
        assert_eq!(
            check.step,
            json!({"check":{"selector":"#b","checked":true}})
        );
        let radio = parse_field(
            &session,
            &json!({"selector":"#r","type":"radio","checked":false}),
        )
        .unwrap();
        assert_eq!(radio.kind, FieldKind::Checkbox);
        let select = parse_field(
            &session,
            &json!({"selector":"#c","type":"select","value":"two"}),
        )
        .unwrap();
        assert_eq!(select.kind, FieldKind::Select);
        assert_eq!(
            select.step,
            json!({"select":{"selector":"#c","value":"two"}})
        );
        let file = parse_field(
            &session,
            &json!({"selector":"#f","type":"file","files":[{"name":"a.txt","bytesBase64":""}]}),
        )
        .unwrap();
        assert_eq!(file.kind, FieldKind::File);
        assert_eq!(file.requested, json!(1));
        assert_eq!(file.step["files"]["selector"], "#f");
    }

    #[test]
    fn parse_field_rejects_bad_shapes() {
        let session = Session::default();
        for bad in [
            json!({}),
            json!({"selector":""}),
            json!({"selector":"#a"}),
            json!({"selector":"#a","value":5}),
            json!({"selector":"#b","type":"checkbox"}),
            json!({"selector":"#b","type":"checkbox","checked":"yes"}),
            json!({"selector":"#c","type":"select"}),
            json!({"selector":"#f","type":"file"}),
            json!({"selector":"#f","type":"file","files":[{"artifactId":"missing"}]}),
            json!({"selector":"#x","type":"color"}),
        ] {
            assert!(parse_field(&session, &bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn parse_fields_enforces_array_and_cap() {
        let session = Session::default();
        assert!(parse_fields(&session, &json!({})).is_err());
        assert!(parse_fields(&session, &json!({"fields":"x"})).is_err());
        let many = json!({"fields": vec![json!({"selector":"#a","value":"v"}); MAX_FIELDS + 1]});
        assert!(parse_fields(&session, &many).is_err());
        let ok =
            parse_fields(&session, &json!({"fields":[{"selector":"#a","value":"v"}]})).unwrap();
        assert_eq!(ok.len(), 1);
    }

    #[test]
    fn parse_expect_and_postconditions() {
        assert!(parse_expect(&json!({})).unwrap().is_empty());
        assert!(parse_expect(&json!({"expect":"x"})).is_err());
        let many = json!({"expect": vec![json!({"text":"t"}); MAX_EXPECT + 1]});
        assert!(parse_expect(&many).is_err());
        let ok = parse_expect(&json!({"expect":[
            {"url":"https://x/","contains":true},
            {"text":"done"},
            {"selector":"#ok"}
        ]}))
        .unwrap();
        assert_eq!(ok.len(), 3);
        assert_eq!(ok[0].kind, Kind::Url);
        assert!(ok[0].contains);
        assert_eq!(ok[1].kind, Kind::Text);
        assert!(!ok[1].contains);
        assert_eq!(ok[2].kind, Kind::Selector);
        for bad in [
            json!({}),
            json!({"url":"a","text":"b"}),
            json!({"contains":true}),
        ] {
            assert!(parse_postcondition(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn field_result_and_applied_match_by_kind() {
        let session = Session::default();
        let text = parse_field(&session, &json!({"selector":"#a","value":"hi"})).unwrap();
        let hit = field_result(
            &text,
            &json!({"found":true,"value":"hi","valid":true,"validationMessage":""}),
        );
        assert_eq!(hit["applied"], true);
        assert_eq!(hit["valid"], true);
        assert_eq!(hit["actual"], "hi");
        let miss = field_result(
            &text,
            &json!({"found":true,"value":"no","valid":false,"validationMessage":"bad"}),
        );
        assert_eq!(miss["applied"], false);
        assert_eq!(miss["valid"], false);
        assert_eq!(miss["validationMessage"], "bad");
        let absent = field_result(&text, &json!({"found":false}));
        assert_eq!(absent["found"], false);
        assert_eq!(absent["applied"], false);
        assert_eq!(absent["valid"], false);
        assert_eq!(absent["actual"], Value::Null);
        let check = parse_field(
            &session,
            &json!({"selector":"#b","type":"checkbox","checked":true}),
        )
        .unwrap();
        assert!(applied_match(&check, &json!({"checked":true})));
        assert!(!applied_match(&check, &json!({"checked":false})));
        let file = parse_field(
            &session,
            &json!({"selector":"#f","type":"file","files":[{"name":"a.txt","bytesBase64":""}]}),
        )
        .unwrap();
        assert!(applied_match(&file, &json!({"fileCount":1})));
        assert!(!applied_match(&file, &json!({"fileCount":0})));
        assert_eq!(actual_summary(&file, &json!({"fileCount":1})), json!(1));
    }

    #[test]
    fn merge_readback_requires_an_array() {
        let session = Session::default();
        let fields =
            parse_fields(&session, &json!({"fields":[{"selector":"#a","value":"v"}]})).unwrap();
        assert!(merge_readback(&fields, &json!({"x":1})).is_err());
        let merged =
            merge_readback(&fields, &json!([{"found":true,"value":"v","valid":true}])).unwrap();
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0]["applied"], true);
    }

    #[test]
    fn verify_covers_every_postcondition_kind() {
        let tree = Tree::parse("<html><body><div id='ok'>done here</div></body></html>");
        let conditions = vec![
            Postcondition {
                kind: Kind::Url,
                expected: "https://x/".into(),
                contains: false,
            },
            Postcondition {
                kind: Kind::Url,
                expected: "//x".into(),
                contains: true,
            },
            Postcondition {
                kind: Kind::Text,
                expected: "done".into(),
                contains: false,
            },
            Postcondition {
                kind: Kind::Selector,
                expected: "#ok".into(),
                contains: false,
            },
        ];
        let (records, all) = verify(&conditions, "https://x/", &tree);
        assert!(all);
        assert!(records.iter().all(|r| r["satisfied"] == true));
        let failing = vec![
            Postcondition {
                kind: Kind::Url,
                expected: "https://y/".into(),
                contains: false,
            },
            Postcondition {
                kind: Kind::Url,
                expected: "zzz".into(),
                contains: true,
            },
            Postcondition {
                kind: Kind::Text,
                expected: "absent".into(),
                contains: false,
            },
            Postcondition {
                kind: Kind::Selector,
                expected: "#gone".into(),
                contains: false,
            },
        ];
        let (records, all) = verify(&failing, "https://x/", &tree);
        assert!(!all);
        assert!(records.iter().all(|r| r["satisfied"] == false));
        assert!(verify(&[], "https://x/", &tree).1);
    }

    #[test]
    fn snapshot_binding_requires_target_and_generation() {
        assert!(snapshot_binding(&json!({"document_generation":1,"url":"u"})).is_err());
        assert!(snapshot_binding(&json!({"target":"page-1","url":"u"})).is_err());
        let (target, generation, url) =
            snapshot_binding(&json!({"target":"page-1","document_generation":3})).unwrap();
        assert_eq!(target, "page-1");
        assert_eq!(generation, 3);
        assert_eq!(url, "");
    }

    #[test]
    fn readback_script_embeds_selectors() {
        let session = Session::default();
        let fields = parse_fields(
            &session,
            &json!({"fields":[{"selector":"#a","value":"v"},{"selector":"#b","value":"w"}]}),
        )
        .unwrap();
        let script = readback_script(&fields);
        assert!(script.contains("[\"#a\",\"#b\"]"));
        assert!(script.contains("validationMessage"));
    }

    #[test]
    fn tools_are_listed_with_scoped_schemas() {
        let listing = tools();
        for name in ["form_plan", "form_commit"] {
            let tool = listing["tools"]
                .as_array()
                .unwrap()
                .iter()
                .find(|tool| tool["name"] == name)
                .unwrap_or_else(|| panic!("missing {name}"));
            assert_eq!(
                tool["inputSchema"]["properties"]["session_name"]["type"],
                "string"
            );
            assert!(tool["description"].as_str().unwrap().contains("Returns"));
        }
        let plan = listing["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "form_plan")
            .unwrap();
        assert_eq!(plan["inputSchema"]["required"], json!(["fields"]));
        assert_eq!(plan["inputSchema"]["properties"]["fields"]["type"], "array");
        let commit = listing["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "form_commit")
            .unwrap();
        assert_eq!(commit["inputSchema"]["required"], json!(["plan_id"]));
    }

    #[tokio::test]
    async fn form_tools_require_a_retained_page() {
        let mut session = Session::new();
        for name in ["form_plan", "form_commit"] {
            let error = call_tool(&mut session, name, &json!({})).await.unwrap_err();
            assert!(error.contains("create_page"), "{name}: {error}");
        }
    }

    // ---- live acceptance over a retained Page (no Chromium, no network) ----

    const FORM: &str = "<html><body><form id='f'>\
        <input id='name' name='name' pattern='[a-z]+' required>\
        <input id='agree' type='checkbox'>\
        <select id='plan'><option value='free'>free</option><option value='pro'>pro</option></select>\
        <input id='doc' type='file'>\
        <button type='submit'>go</button></form>\
        <script>document.getElementById('f').addEventListener('submit',function(e){\
            e.preventDefault();var d=document.createElement('div');d.id='ok';\
            d.textContent='submitted';document.body.appendChild(d);document.title='done';});\
        </script></body></html>";

    async fn live_session() -> Session {
        let mut session = Session::new();
        call_tool(&mut session, "create_page", &json!({ "html": FORM }))
            .await
            .unwrap();
        session
    }

    #[tokio::test]
    async fn plan_reads_back_typed_fields_then_commit_verifies_postconditions() {
        let mut session = live_session().await;
        let planned = call_tool(
            &mut session,
            "form_plan",
            &json!({
                "form":"#f",
                "fields":[
                    {"selector":"#name","value":"ada"},
                    {"selector":"#agree","type":"checkbox","checked":true},
                    {"selector":"#plan","type":"select","value":"pro"},
                    {"selector":"#doc","type":"file","files":[{"name":"cv.txt","bytesBase64":"QUJD"}]}
                ],
                "expect":[
                    {"selector":"#ok"},
                    {"text":"submitted"}
                ]
            }),
        )
        .await
        .unwrap();
        assert!(planned["plan_id"].as_str().unwrap().starts_with("plan-"));
        assert_eq!(planned["committed"], false);
        assert_eq!(planned["valid"], true);
        assert_eq!(planned["applied"], true);
        let fields = planned["fields"].as_array().unwrap();
        assert_eq!(fields.len(), 4);
        assert_eq!(fields[0]["actual"], "ada");
        assert_eq!(fields[0]["applied"], true);
        assert_eq!(fields[1]["actual"], true);
        assert_eq!(fields[2]["actual"], "pro");
        assert_eq!(fields[3]["actual"], 1);
        assert!(planned["page_target"]
            .as_str()
            .unwrap()
            .starts_with("page-"));
        // Not submitted yet.
        let before = call_tool(&mut session, "query", &json!({"selector":"#ok"}))
            .await
            .unwrap();
        assert!(before.as_array().map(|m| m.is_empty()).unwrap_or(true));
        let plan_id = planned["plan_id"].as_str().unwrap().to_owned();
        let receipt = call_tool(&mut session, "form_commit", &json!({ "plan_id": plan_id }))
            .await
            .unwrap();
        assert_eq!(receipt["committed"], true);
        assert_eq!(receipt["verified"], true);
        let conditions = receipt["postconditions"].as_array().unwrap();
        assert_eq!(conditions.len(), 2);
        assert!(conditions.iter().all(|c| c["satisfied"] == true));
    }

    #[tokio::test]
    async fn plan_surfaces_validation_errors_without_submitting() {
        let mut session = live_session().await;
        let planned = call_tool(
            &mut session,
            "form_plan",
            &json!({"form":"#f","fields":[{"selector":"#name","value":"ABC123"}]}),
        )
        .await
        .unwrap();
        assert_eq!(planned["valid"], false);
        let field = &planned["fields"].as_array().unwrap()[0];
        assert_eq!(field["applied"], true);
        assert_eq!(field["valid"], false);
        assert!(!field["validationMessage"].as_str().unwrap().is_empty());
    }

    #[tokio::test]
    async fn empty_field_plan_binds_the_current_document() {
        let mut session = live_session().await;
        let planned = call_tool(&mut session, "form_plan", &json!({"form":"#f","fields":[]}))
            .await
            .unwrap();
        assert!(planned["fields"].as_array().unwrap().is_empty());
        assert_eq!(planned["valid"], true);
        assert_eq!(planned["applied"], true);
        assert!(planned["document_generation"].as_u64().is_some());
    }

    #[tokio::test]
    async fn commit_refuses_unknown_missing_and_duplicate_plans() {
        let mut session = live_session().await;
        assert!(call_tool(&mut session, "form_commit", &json!({}))
            .await
            .unwrap_err()
            .contains("missing 'plan_id'"));
        assert!(
            call_tool(&mut session, "form_commit", &json!({"plan_id":"plan-999"}))
                .await
                .unwrap_err()
                .contains("unknown plan_id")
        );
        let planned = call_tool(
            &mut session,
            "form_plan",
            &json!({"form":"#f","fields":[{"selector":"#name","value":"ada"}]}),
        )
        .await
        .unwrap();
        let plan_id = planned["plan_id"].as_str().unwrap().to_owned();
        call_tool(
            &mut session,
            "form_commit",
            &json!({ "plan_id": plan_id.clone() }),
        )
        .await
        .unwrap();
        assert!(
            call_tool(&mut session, "form_commit", &json!({ "plan_id": plan_id }))
                .await
                .unwrap_err()
                .contains("already committed")
        );
    }

    // A localhost server with a form page and a second page, so a retained goto is
    // a real navigation that bumps the document generation (no Chromium, no live
    // network). Serves as the offline live acceptance test for the stale guard.
    async fn spawn_nav_server() -> u16 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buffer = [0u8; 4096];
                    let read = sock.read(&mut buffer).await.unwrap_or(0);
                    let request = String::from_utf8_lossy(&buffer[..read]);
                    let path = request
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let body = if path.starts_with("/other") {
                        "<html><body><p>fresh page</p></body></html>".to_string()
                    } else {
                        "<html><body><form id='f' action='/other' method='get'>\
                         <input id='q' name='q' type='text'>\
                         <button type='submit'>Go</button></form></body></html>"
                            .to_string()
                    };
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(response.as_bytes()).await;
                    let _ = sock.flush().await;
                });
            }
        });
        port
    }

    #[tokio::test]
    async fn commit_rejects_a_stale_confirmation_after_navigation() {
        let port = spawn_nav_server().await;
        let base = format!("http://127.0.0.1:{port}/");
        let mut session = Session::new();
        call_tool(&mut session, "create_page", &json!({ "url": base }))
            .await
            .unwrap();
        let planned = call_tool(
            &mut session,
            "form_plan",
            &json!({"form":"#f","fields":[{"selector":"#q","value":"ada"}]}),
        )
        .await
        .unwrap();
        let plan_id = planned["plan_id"].as_str().unwrap().to_owned();
        // A real navigation replaces the main document, so the planned generation
        // goes stale; the owner's guard must refuse the commit before any submit.
        call_tool(
            &mut session,
            "goto",
            &json!({ "url": format!("http://127.0.0.1:{port}/other") }),
        )
        .await
        .unwrap();
        let error = call_tool(&mut session, "form_commit", &json!({ "plan_id": plan_id }))
            .await
            .unwrap_err();
        assert!(error.contains("Stale document_generation"), "{error}");
        assert!(!session.form_plans.get("plan-1").unwrap().committed);
    }
}
