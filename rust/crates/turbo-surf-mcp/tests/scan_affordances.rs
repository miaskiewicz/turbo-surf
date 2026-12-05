//! scan_affordances + element_handlers (#560) over real documents: the live
//! tier (real addEventListener / property / delegated handlers, forms, links,
//! ARIA widgets, an overlay, geometry) and the static/no-JS heuristic fallback.
use serde_json::{json, Value};
use turbo_surf_mcp::{call_tool, Session};

async fn call(session: &mut Session, name: &str, args: Value) -> Value {
    call_tool(session, name, &args)
        .await
        .unwrap_or_else(|error| panic!("{name} failed: {error}; args={args}"))
}

const PAGE: &str = "<body>\
 <form id='f' action='/submit' method='post'>\
   <input id='name' name='name' type='text' required>\
   <select id='choice' name='choice'><option value='a'>A</option><option value='b' selected>B</option></select>\
   <input id='agree' name='agree' type='checkbox' required>\
   <button id='send' type='submit'>Send</button>\
 </form>\
 <a id='internal' href='/about'>About</a>\
 <a id='external' href='https://other.test/x'>Ext</a>\
 <a id='frag' href='#section'>Jump</a>\
 <a id='mail' href='mailto:a@b.test'>Mail</a>\
 <button id='add'>Added</button>\
 <button id='prop'>Prop</button>\
 <button id='attr' onclick='void 0'>Attr</button>\
 <ul id='menu'><li><button id='leaf'>Leaf</button></li></ul>\
 <div id='tabw' role='tab' tabindex='0' aria-selected='false'>Tab</div>\
 <div id='modal' role='dialog' aria-modal='true'>Modal</div>\
 <div id='cookie-bar'>We use cookies</div>\
 <button id='more'>Load more</button>\
 <script>\
   document.getElementById('add').addEventListener('click', function(){});\
   document.getElementById('prop').onclick = function(){};\
   document.getElementById('menu').addEventListener('click', function(){});\
   window.__ready = true;\
 </script>\
 </body>";

fn flat<'a>(report: &'a Value, group: &str, id: &str) -> &'a Value {
    report["groups"][group]
        .as_array()
        .unwrap_or_else(|| panic!("group {group} missing"))
        .iter()
        .find(|entry| entry["ref"] == json!(format!("id:{id}")))
        .unwrap_or_else(|| panic!("no {group} entry id:{id}"))
}

async fn ready(session: &mut Session) {
    for _ in 0..60 {
        if call(
            session,
            "evaluate",
            json!({"script":"window.__ready===true"}),
        )
        .await
            == Value::Bool(true)
        {
            return;
        }
        let _ = call_tool(
            session,
            "wait_for_load_state",
            &json!({"state":"networkidle","timeout_ms":500}),
        )
        .await;
    }
    panic!("page script never signalled ready");
}

#[tokio::test]
async fn live_scan_classifies_handlers_forms_links_widgets_and_overlays() {
    let mut session = Session::new();
    call(
        &mut session,
        "create_page",
        json!({"url":"http://site.test/","html":PAGE}),
    )
    .await;
    ready(&mut session).await;

    let report = call(
        &mut session,
        "scan_affordances",
        json!({"include_handlers":true,"include_geometry":true}),
    )
    .await;

    // Links, classified by kind.
    assert_eq!(report["groups"]["links"].as_array().unwrap().len(), 4);
    assert_eq!(
        flat(&report, "links", "internal")["link_kind"],
        json!("navigation")
    );
    assert_eq!(flat(&report, "links", "internal")["effect"], json!("exact"));
    assert_eq!(flat(&report, "links", "frag")["link_kind"], json!("anchor"));
    assert_eq!(flat(&report, "links", "mail")["link_kind"], json!("mailto"));
    assert_eq!(
        flat(&report, "links", "internal")["href"],
        json!("http://site.test/about")
    );

    // Forms grouped by owner; native controls are exact.
    let forms = report["groups"]["form_controls"].as_array().unwrap();
    let form = forms
        .iter()
        .find(|g| g["form"]["ref"] == json!("id:f"))
        .unwrap();
    assert_eq!(form["form"]["method"], json!("post"));
    let names: Vec<&str> = form["controls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["ref"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"id:name") && names.contains(&"id:choice") && names.contains(&"id:agree")
    );
    let choice = form["controls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["ref"] == json!("id:choice"))
        .unwrap();
    assert_eq!(choice["invoke"], json!("select"));
    assert_eq!(choice["value"], json!(["b"]));
    assert_eq!(choice["options"].as_array().unwrap().len(), 2);
    let name = form["controls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["ref"] == json!("id:name"))
        .unwrap();
    assert_eq!(name["effect"], json!("exact"));
    assert_eq!(name["validity"]["value_missing"], json!(true));

    // Submission point tied to its form.
    assert_eq!(
        flat(&report, "submission_points", "send")["form"],
        json!("id:f")
    );
    assert_eq!(
        flat(&report, "submission_points", "send")["effect"],
        json!("exact")
    );

    // Handler classification across all three sources + delegation.
    let add = flat(&report, "buttons", "add");
    assert_eq!(add["effect"], json!("exact"));
    assert!(add["effect_reason"]
        .as_str()
        .unwrap()
        .contains("addEventListener"));
    assert_eq!(add["listeners"][0]["event_type"], json!("click"));
    assert_eq!(add["listeners"][0]["source"], json!("addEventListener"));
    assert!(add["geometry"]["rect"].is_object());

    let prop = flat(&report, "buttons", "prop");
    assert_eq!(prop["effect"], json!("exact"));
    assert!(prop["effect_reason"].as_str().unwrap().contains("property"));
    assert_eq!(prop["listeners"][0]["source"], json!("property"));

    let attr = flat(&report, "buttons", "attr");
    assert_eq!(attr["effect"], json!("heuristic"));
    assert!(attr["effect_reason"].as_str().unwrap().contains("onclick"));

    let leaf = flat(&report, "buttons", "leaf");
    assert_eq!(leaf["effect"], json!("exact"));
    assert_eq!(leaf["delegated"]["ancestor_ref"], json!("id:menu"));
    assert!(leaf["effect_reason"]
        .as_str()
        .unwrap()
        .contains("delegated"));

    // ARIA widget, load-more and overlays.
    assert_eq!(
        flat(&report, "aria_widgets", "tabw")["invoke"],
        json!("click")
    );
    assert_eq!(flat(&report, "load_more", "more")["ref"], json!("id:more"));
    let overlays = report["overlays"].as_array().unwrap();
    assert!(overlays.iter().any(|o| o["kind"] == json!("dialog")));
    assert!(overlays.iter().any(|o| o["kind"] == json!("consent")));
}

#[tokio::test]
async fn live_element_handlers_reports_sources() {
    let mut session = Session::new();
    call(
        &mut session,
        "create_page",
        json!({"url":"http://site.test/","html":PAGE}),
    )
    .await;
    ready(&mut session).await;

    let added = call(&mut session, "element_handlers", json!({"selector":"#add"})).await;
    assert_eq!(added["ref"], json!("id:add"));
    assert_eq!(added["listeners"][0]["event_type"], json!("click"));
    assert_eq!(added["listeners"][0]["source"], json!("addEventListener"));
    assert_eq!(added["listeners"][0]["count"], json!(1));

    let prop = call(
        &mut session,
        "element_handlers",
        json!({"selector":"#prop"}),
    )
    .await;
    assert_eq!(prop["listeners"][0]["source"], json!("property"));

    // A node with no listeners reports an empty list, not null, on the live tier.
    let none = call(
        &mut session,
        "element_handlers",
        json!({"selector":"#attr"}),
    )
    .await;
    assert_eq!(none["listeners"], json!([]));

    // A missing selector errors.
    assert!(call_tool(
        &mut session,
        "element_handlers",
        &json!({"selector":"#missing"})
    )
    .await
    .is_err());
}

#[tokio::test]
async fn static_tier_falls_back_to_heuristics() {
    let mut session = Session::new();
    session.load("http://site.test/", PAGE);

    let report = call(&mut session, "scan_affordances", json!({"view":"all"})).await;
    // Native nav/submit/control stay exact even with no JS tier.
    assert_eq!(flat(&report, "links", "internal")["effect"], json!("exact"));
    assert_eq!(
        flat(&report, "submission_points", "send")["effect"],
        json!("exact")
    );
    // Listener-backed buttons are unknowable statically → heuristic.
    assert_eq!(
        flat(&report, "buttons", "add")["effect"],
        json!("heuristic")
    );
    assert_eq!(
        flat(&report, "buttons", "attr")["effect"],
        json!("heuristic")
    );
    // The leaf cannot be attributed to its ancestor without the live table.
    assert!(flat(&report, "buttons", "leaf").get("delegated").is_none());

    // element_handlers off the live tier reports null listeners.
    let handlers = call(&mut session, "element_handlers", json!({"selector":"#add"})).await;
    assert_eq!(handlers["listeners"], Value::Null);
}

#[tokio::test]
async fn views_and_bounds_shape_the_payload() {
    let mut session = Session::new();
    session.load("http://site.test/", PAGE);

    let links = call(&mut session, "scan_affordances", json!({"view":"links"})).await;
    assert!(links["groups"].get("buttons").is_none());
    assert_eq!(links["overlays"].as_array().unwrap().len(), 0);

    let bounded = call(&mut session, "scan_affordances", json!({"max_items":1})).await;
    assert_eq!(bounded["returned"], json!(1));
    assert_eq!(bounded["truncated"], json!(true));

    // Invalid bound is rejected.
    assert!(
        call_tool(&mut session, "scan_affordances", &json!({"max_items":0}))
            .await
            .is_err()
    );
}
