use super::*;
use serde_json::json;

fn report() -> Value {
    json!({
        "view": "all",
        "truncated": false,
        "groups": {
            "links": [
                {"ref":"id:a","role":"link","name":"A",
                 "geometry":{"rect":{"x":1.0,"y":2.0,"width":10.0,"height":5.0},"visible":true}}
            ],
            "buttons": [
                {"ref":"id:b","role":"button","name":"B"}
            ],
            "form_controls": [
                {"form":{"ref":"id:f"},"controls":[
                    {"ref":"id:i","role":"textbox","name":"I",
                     "geometry":{"rect":{"x":0.0,"y":0.0,"width":4.0,"height":4.0}}}
                ]}
            ],
            "submission_points": [
                {"ref":"id:s","role":"button","name":"S",
                 "geometry":{"rect":{"x":5.0,"y":5.0,"width":0.0,"height":3.0}}}
            ]
        }
    })
}

#[test]
fn collect_flattens_groups_and_forms_in_order() {
    let (marks, truncated) = collect_marks(&report(), 50);
    assert!(!truncated);
    assert_eq!(marks.len(), 2);
    // links come before form controls; buttons (no geometry) and the zero-width
    // submission point are skipped.
    assert_eq!(marks[0].reference, "id:a");
    assert_eq!(marks[0].number, 1);
    assert_eq!(marks[1].reference, "id:i");
    assert_eq!(marks[1].number, 2);
    let legend = marks[0].legend();
    assert_eq!(legend["mark"], json!(1));
    assert_eq!(legend["ref"], json!("id:a"));
    assert_eq!(legend["role"], json!("link"));
    assert_eq!(legend["name"], json!("A"));
    assert_eq!(
        legend["bbox"],
        json!({"x":1.0,"y":2.0,"width":10.0,"height":5.0})
    );
    let drawn = marks[0].to_box();
    assert_eq!(drawn.number, 1);
    assert_eq!(drawn.width, 10.0);
}

#[test]
fn collect_caps_and_reports_truncation() {
    let (marks, truncated) = collect_marks(&report(), 1);
    assert!(truncated);
    assert_eq!(marks.len(), 1);
    assert_eq!(marks[0].reference, "id:a");
}

#[test]
fn collect_handles_missing_groups() {
    let (marks, truncated) = collect_marks(&json!({"groups":{}}), 50);
    assert!(marks.is_empty());
    assert!(!truncated);
}

#[test]
fn rect_of_requires_a_positive_box() {
    assert!(rect_of(&json!({"role":"link"})).is_none());
    assert!(rect_of(&json!({"geometry":{}})).is_none());
    assert!(rect_of(&json!({"geometry":{"rect":{"x":0.0,"y":0.0,"height":3.0}}})).is_none());
    assert!(
        rect_of(&json!({"geometry":{"rect":{"x":0.0,"y":0.0,"width":0.0,"height":3.0}}})).is_none()
    );
    assert!(
        rect_of(&json!({"geometry":{"rect":{"x":0.0,"y":0.0,"width":-1.0,"height":3.0}}}))
            .is_none()
    );
    let ok =
        rect_of(&json!({"geometry":{"rect":{"x":1.0,"y":2.0,"width":3.0,"height":4.0}}})).unwrap();
    assert_eq!((ok.x, ok.y, ok.width, ok.height), (1.0, 2.0, 3.0, 4.0));
}

#[test]
fn max_marks_defaults_and_bounds() {
    assert_eq!(max_marks(&json!({})).unwrap(), MAX_MARKS_DEFAULT);
    assert_eq!(max_marks(&json!({"max_marks":10})).unwrap(), 10);
    assert!(max_marks(&json!({"max_marks":0})).is_err());
    assert!(max_marks(&json!({"max_marks":"x"})).is_err());
    assert!(max_marks(&json!({"max_marks": MAX_MARKS_CAP as u64 + 1})).is_err());
}

#[test]
fn scan_view_maps_and_rejects() {
    assert_eq!(scan_view(&json!({})).unwrap(), "all");
    assert_eq!(scan_view(&json!({"view":"affordances"})).unwrap(), "all");
    assert_eq!(scan_view(&json!({"view":"all"})).unwrap(), "all");
    assert_eq!(scan_view(&json!({"view":"forms"})).unwrap(), "forms");
    assert!(scan_view(&json!({"view":"nope"})).is_err());
}

#[test]
fn affordance_args_force_geometry_and_view() {
    let scan = affordance_args(&json!({"view":"forms","target":"t","timeout_ms":500})).unwrap();
    assert_eq!(scan["include_geometry"], json!(true));
    assert_eq!(scan["include_handlers"], json!(false));
    assert_eq!(scan["view"], json!("forms"));
    assert_eq!(scan["target"], json!("t"));
    assert_eq!(scan["timeout_ms"], json!(500));
    assert!(affordance_args(&json!({"view":"bad"})).is_err());
}

#[test]
fn screenshot_args_force_png_and_pass_full_page() {
    let shot = screenshot_args(&json!({"full_page":true,"frame":"f"}));
    assert_eq!(shot["format"], json!("png"));
    assert_eq!(shot["full_page"], json!(true));
    assert_eq!(shot["frame"], json!("f"));
    let plain = screenshot_args(&json!({}));
    assert_eq!(plain["format"], json!("png"));
    assert!(plain.get("full_page").is_none());
}

#[test]
fn static_tier_is_unsupported() {
    assert!(static_unsupported().is_err());
}

#[test]
fn tool_is_registered_with_its_schema() {
    let tools = crate::tools();
    let tool = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == json!("set_of_mark_screenshot"))
        .expect("set_of_mark_screenshot is advertised");
    let properties = &tool["inputSchema"]["properties"];
    assert_eq!(properties["view"]["default"], json!("affordances"));
    assert_eq!(
        properties["view"]["enum"],
        json!(["affordances", "forms", "all"])
    );
    assert_eq!(properties["max_marks"]["maximum"], json!(MAX_MARKS_CAP));
    assert_eq!(properties["full_page"]["type"], json!("boolean"));
    // The shared address schema is applied to every tool.
    assert!(properties.get("target").is_some());
}
