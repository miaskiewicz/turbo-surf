use super::*;

fn report(html: &str, args: Value) -> Value {
    audit(
        &Tree::parse(html),
        json!({"kind":"unit"}),
        &options(&args).unwrap(),
    )
    .unwrap()
}

fn rules(report: &Value) -> Vec<&str> {
    report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| finding["ruleId"].as_str().unwrap())
        .collect()
}

fn count(report: &Value, rule: &str) -> usize {
    rules(report).iter().filter(|&&id| id == rule).count()
}

const GOOD: &str = "<!doctype html><html lang=en><head><title>Good</title></head><body><main><h1>Page</h1><label for=q>Query</label><input id=q><button>Search</button><a href='/next'>Next</a><img alt='Company logo'><iframe title=Embedded></iframe></main></body></html>";

#[test]
fn options_schema_and_numeric_edges_are_strict() {
    let defaults = options(&json!({})).unwrap();
    assert!(defaults.selector.is_none());
    assert_eq!(
        (
            defaults.max_nodes,
            defaults.max_findings,
            defaults.max_bytes
        ),
        (10000, 100, 32768)
    );
    assert!(handles("a11y_audit"));
    assert!(!handles("accessibility_tree"));
    for (key, min, max) in [
        ("max_nodes", 1, 20000),
        ("max_findings", 1, 200),
        ("max_bytes", 2048, 65536),
    ] {
        for value in [
            json!(-1),
            json!(null),
            json!(false),
            json!("2"),
            json!(1.5),
            json!(min - 1),
            json!(max + 1),
            json!(u64::MAX),
        ] {
            assert!(options(&json!({key:value})).is_err(), "{key}={value}");
        }
        assert!(options(&json!({key:min})).is_ok());
        assert!(options(&json!({key:max})).is_ok());
    }
    for selector in [
        json!(null),
        json!(3),
        json!(""),
        json!("  "),
        json!("x".repeat(4097)),
    ] {
        assert!(options(&json!({"selector":selector})).is_err());
    }
    assert_eq!(
        options(&json!({"selector":"main"}))
            .unwrap()
            .selector
            .as_deref(),
        Some("main")
    );
    assert!(options(&json!({"selector":"x".repeat(4096)})).is_ok());
    let mut list = Vec::new();
    schemas(&mut list);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["name"], "a11y_audit");
    assert_eq!(list[0]["inputSchema"]["additionalProperties"], false);
    assert_eq!(
        list[0]["inputSchema"]["properties"]["max_nodes"]["maximum"],
        20000
    );
}

#[test]
fn names_labels_alternatives_and_explicit_states_find_real_defects() {
    let result=report("<button></button><a href=/></a><img><input placeholder='Not a label' value='Not a label'><textarea></textarea><select></select><iframe></iframe><div role=checkbox></div><div role=radio aria-checked=mixed></div><div role=switch aria-checked=wrong></div>",json!({"selector":"body"}));
    for (rule, total) in [
        ("button-name", 1),
        ("link-name", 1),
        ("image-alt", 1),
        ("label", 3),
        ("frame-title", 1),
        ("aria-checked", 3),
    ] {
        assert_eq!(count(&result, rule), total, "{result}");
    }
    assert!(result["scanComplete"].as_bool().unwrap());
    assert_eq!(result["totalFindings"], 10);
    for finding in result["findings"].as_array().unwrap() {
        assert!(!finding["help"].as_str().unwrap().is_empty());
        assert!(!finding["impact"].as_str().unwrap().is_empty());
        assert_eq!(finding["nodes"][0]["ref"], Value::Null);
        assert!(finding["nodes"][0]["selector"]
            .as_str()
            .unwrap()
            .starts_with("*:nth-child("));
    }
    assert_eq!(result["notEvaluated"][0]["ruleId"], "color-contrast");
    assert!(!result["evaluatedRules"]
        .as_array()
        .unwrap()
        .contains(&json!("document-title")));
}

#[test]
fn existing_names_native_defaults_and_labels_avoid_false_positives() {
    assert!(rules(&report(GOOD, json!({}))).is_empty());
    let html = r#"<span id=label>Known</span><button aria-labelledby='missing label'></button><button title=Known></button><button aria-label=Known></button><a>Not a link</a><div role=link aria-label=Known></div><input type=submit><input type=RESET><input type=hidden><img alt=''><img role=presentation><img role=none><img title=Known><img aria-label=Known><img aria-labelledby=label><label for=x>Explicit</label><input id=x><label>Wrap<input></label><input title=Known><input aria-label=Known><input aria-labelledby=label><div role=checkbox aria-checked=mixed></div><div role=checkbox aria-checked=true></div><div role=radio aria-checked=false></div><div role=switch aria-checked=true></div><input type=checkbox role=checkbox aria-label=Choice><input type=radio role=radio aria-label=Choice><div role=generic></div>"#;
    assert!(rules(&report(html, json!({"selector":"body"}))).is_empty());
    assert!(rules(&report(
        "<label for=outside>Outside scope</label><input id=outside>",
        json!({"selector":"input"})
    ))
    .is_empty());
    let empty_id = report(
        "<label for=''>Wrong<label></label></label><input id=''>",
        json!({"selector":"input"}),
    );
    assert_eq!(count(&empty_id, "label"), 1);

    let failed=report("<label for=''>Not wrapping<input id=x></label><label for=missing>Unresolved</label><label for=y>  </label><input id=y><input aria-labelledby=absent><button aria-labelledby=absent></button><input type=submit value=''><img aria-label=' '>",json!({"selector":"body"}));
    assert_eq!(count(&failed, "label"), 3);
    assert_eq!(count(&failed, "button-name"), 2);
    assert_eq!(count(&failed, "image-alt"), 1);
}

#[test]
fn declared_hidden_ancestors_are_excluded_but_opacity_is_not_accessibility_hiding() {
    let result=report("<div hidden><button></button></div><div aria-hidden=true><a href=/></a></div><div style='display:none'><img></div><button style='visibility:hidden'></button><button style='visibility:collapse'></button><input type=hidden role=button><template><button></button></template><style>button{color:red}</style><button style='opacity:0'></button><button aria-hidden=false></button>",json!({"selector":"body"}));
    assert_eq!(count(&result, "button-name"), 2);
    assert_eq!(count(&result, "link-name"), 0);
    assert_eq!(count(&result, "image-alt"), 0);
}

#[test]
fn selector_scope_includes_every_root_and_deduplicates_overlap() {
    let html="<section class=scope><div class=scope><button></button></div></section><section class=scope><button></button></section><button></button>";
    let result = report(html, json!({"selector":".scope"}));
    assert_eq!(count(&result, "button-name"), 2);
    assert_eq!(result["selectedNodes"], 5);
    let missing = report(html, json!({"selector":".missing"}));
    assert_eq!(missing["selectedNodes"], 0);
    assert!(rules(&missing).is_empty());
    let tree = Tree::parse(html);
    assert!(selected(&tree, Some("a > > b")).is_err());
    assert_eq!(
        selected(&tree, None).unwrap().len(),
        tree.query_selector_all("*").len()
    );
}

#[test]
fn landmarks_and_document_checks_are_scoped_and_named() {
    let result=report("<main></main><main></main><nav></nav><nav></nav><nav aria-label=Unique></nav><div role=search aria-label=Find></div><div role=search aria-label=Find></div><div role=generic></div>",json!({}));
    assert_eq!(count(&result, "landmark-one-main"), 2);
    assert_eq!(count(&result, "landmark-unique"), 4);
    assert_eq!(count(&result, "document-title"), 1);
    assert_eq!(count(&result, "html-has-lang"), 1);
    let named=report("<html lang=en><title>Named</title><nav aria-label=One></nav><nav aria-label=Two></nav><div role=main></div><div role=banner></div><div role=contentinfo></div><div role=complementary></div><div role=region></div>",json!({}));
    assert!(rules(&named).is_empty());
    let empty = report("<html lang=' '><title> </title><p>x</p>", json!({}));
    assert_eq!(count(&empty, "document-title"), 1);
    assert_eq!(count(&empty, "html-has-lang"), 1);
}

#[test]
fn node_finding_and_byte_caps_keep_observed_counts_and_incompleteness() {
    let html = format!("<section>{}</section>", "<button></button>".repeat(30));
    let full = report(&html, json!({"selector":"section"}));
    let limited = report(&html, json!({"selector":"section","max_findings":1}));
    assert_eq!(full["totalFindings"], 30);
    assert_eq!(limited["totalFindings"], 30);
    assert_eq!(limited["findings"].as_array().unwrap().len(), 1);
    assert_eq!(limited["truncated"], true);
    assert_eq!(limited["scanComplete"], true);
    let partial = report(&html, json!({"selector":"section","max_nodes":2}));
    assert_eq!(partial["scanComplete"], false);
    assert_eq!(partial["scannedNodes"], 2);
    assert_eq!(partial["selectedNodes"], 31);
    assert_eq!(partial["totalFindings"], 1);
    let bounded = report(&html, json!({"selector":"section","max_bytes":2048}));
    assert!(bounded.to_string().len() <= 2048);
    assert_eq!(bounded["truncated"], true);
    assert_eq!(bounded["totalFindings"], 30);
    let options = options(&json!({"selector":"section","max_bytes":2048})).unwrap();
    assert!(audit(
        &Tree::parse(&html),
        json!({"oversize":"x".repeat(3000)}),
        &options
    )
    .unwrap_err()
    .contains("metadata"));
}

#[test]
fn oversized_and_deep_documents_fail_before_recursive_semantic_work() {
    let huge = Tree::parse(&"<i></i>".repeat(MAX_DOCUMENT_NODES));
    assert!(selected(&huge, None).unwrap_err().contains("20000"));
    let deep = Tree::parse(&format!(
        "{}<button></button>{}",
        "<div>".repeat(130),
        "</div>".repeat(130)
    ));
    assert!(selected(&deep, None).unwrap_err().contains("128"));
    let button = deep.query_selector("button").unwrap();
    assert_eq!(diagnostic_selector(&deep, button), None);
}

#[test]
fn diagnostic_metadata_is_bounded_and_each_reported_selector_resolves() {
    let long = "x".repeat(300);
    let tree = Tree::parse(&format!("<input placeholder='{long}' role='{long}'>"));
    let result = audit(
        &tree,
        json!({}),
        &options(&json!({"selector":"input"})).unwrap(),
    )
    .unwrap();
    let node = &result["findings"][0]["nodes"][0];
    assert_eq!(node["name"].as_str().unwrap().len(), 256);
    assert_eq!(node["role"].as_str().unwrap().len(), 128);
    assert_eq!(node["nameTruncated"], true);
    assert_eq!(node["roleTruncated"], true);
    assert_eq!(node["tagTruncated"], false);
    assert_eq!(
        tree.query_selector(node["selector"].as_str().unwrap()),
        tree.query_selector("input")
    );
    let tag = format!("x-{}", "y".repeat(150));
    let tree = Tree::parse(&format!("<{tag} role=checkbox></{tag}>"));
    let result = audit(
        &tree,
        json!({}),
        &options(&json!({"selector":"[role]"})).unwrap(),
    )
    .unwrap();
    assert_eq!(result["findings"][0]["nodes"][0]["tagTruncated"], true);
}

#[tokio::test]
async fn static_tool_checks_source_limits_absent_page_and_addressing() {
    let mut session = Session::new();
    assert!(run(&mut session, &json!({})).await.is_err());
    session.load("https://example.test/", GOOD);
    let report = run(&mut session, &json!({})).await.unwrap();
    assert_eq!(report["scope"]["kind"], "static");
    assert!(rules(&report).is_empty());
    for args in [
        json!({"target":"x"}),
        json!({"frame":"x"}),
        json!({"document_generation":1}),
        json!({"max_nodes":0}),
    ] {
        assert!(run(&mut session, &args).await.is_err());
    }
    session.load("https://example.test/", &"x".repeat(MAX_DOCUMENT_BYTES + 1));
    assert!(run(&mut session, &json!({}))
        .await
        .unwrap_err()
        .contains("2 MiB"));
}

async fn call(session: &mut Session, name: &str, args: Value) -> Value {
    crate::call_tool(session, name, &args).await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_audit_uses_current_document_and_survives_guest_method_overrides() {
    let mut session = Session::new();
    let opened=call(&mut session,"create_page",json!({"url":"https://audit.test/","html":"<html lang=en><title>Native</title><button id=x></button>"})).await;
    let before = call(&mut session, "a11y_audit", json!({})).await;
    assert_eq!(count(&before, "button-name"), 1);
    assert_eq!(before["scope"]["target"], opened["target"]);
    assert_eq!(
        before["scope"]["document_generation"],
        opened["document_generation"]
    );
    call(&mut session,"evaluate",json!({"script":"document.querySelector('#x').textContent='Named';Document.prototype.querySelector=()=>{throw Error('guest')};Element.prototype.getAttribute=()=>{throw Error('guest')};true"})).await;
    let after = call(&mut session, "a11y_audit", json!({})).await;
    assert_eq!(count(&after, "button-name"), 0);
    assert_eq!(after["notEvaluated"][0]["ruleId"], "color-contrast");
    for args in [
        json!({"target":"foreign"}),
        json!({"document_generation":999}),
        json!({"timeout_ms":0}),
    ] {
        assert!(crate::call_tool(&mut session, "a11y_audit", &args)
            .await
            .is_err());
    }
    call(&mut session, "close_session", json!({})).await;
    assert!(crate::call_tool(&mut session, "a11y_audit", &json!({}))
        .await
        .is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_audit_frame_scope_isolated_and_retired_frames_reject() {
    let mut session = Session::new();
    let opened=call(&mut session,"create_page",json!({"url":"https://audit.test/","html":r#"<html lang=en><title>Main</title><button>Main</button><iframe title=Child srcdoc="<html lang=en><title>Child</title><button></button>"></iframe>"#})).await;
    let frame = opened["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["main"] == false)
        .unwrap()["id"]
        .clone();
    let main = call(&mut session, "a11y_audit", json!({})).await;
    let child = call(&mut session, "a11y_audit", json!({"frame":frame})).await;
    assert_eq!(count(&main, "button-name"), 0);
    assert_eq!(count(&child, "button-name"), 1);
    assert_eq!(child["scope"]["frame"], frame);
    call(
        &mut session,
        "evaluate",
        json!({"script":"document.querySelector('iframe').remove();true"}),
    )
    .await;
    assert!(
        crate::call_tool(&mut session, "a11y_audit", &json!({"frame":frame}))
            .await
            .is_err()
    );
    call(&mut session, "close_session", json!({})).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_audit_refuses_oversized_serialized_documents() {
    let mut session = Session::new();
    let html = format!(
        "<html lang=en><title>Large</title><p>{}</p>",
        "x".repeat(MAX_DOCUMENT_BYTES)
    );
    call(
        &mut session,
        "create_page",
        json!({"url":"https://audit.test/","html":html,"timeout_ms":15000}),
    )
    .await;
    assert!(
        crate::call_tool(&mut session, "a11y_audit", &json!({"timeout_ms":15000}))
            .await
            .unwrap_err()
            .contains("2 MiB")
    );
    call(&mut session, "close_session", json!({})).await;
}

#[test]
fn shared_label_sources_preserve_precedence_and_exact_native_ownership() {
    let html = r#"<span id=empty></span><label aria-label=Name for=good></label><input id=good><label>Wrap<input id=first><input id=second></label><input id=bad aria-labelledby=empty aria-label=Fallback title=Fallback placeholder=Fallback value=Fallback><input id=invalid aria-labelledby=missing aria-label=Fallback><label for=native-empty></label><input id=native-empty title=Fallback>"#;
    let tree = Tree::parse(html);
    let result = audit(
        &tree,
        json!({}),
        &options(&json!({"selector":"input"})).unwrap(),
    )
    .unwrap();
    assert_eq!(count(&result, "label"), 3);
    let bad_nodes = result["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| {
            tree.query_selector(finding["nodes"][0]["selector"].as_str().unwrap())
                .unwrap()
        })
        .collect::<HashSet<_>>();
    for id in ["second", "bad", "native-empty"] {
        assert!(bad_nodes.contains(&tree.get_element_by_id(id).unwrap()));
    }
    for id in ["good", "first", "invalid"] {
        assert!(!bad_nodes.contains(&tree.get_element_by_id(id).unwrap()));
    }
    assert_eq!(
        view::accessible_name(&tree, tree.get_element_by_id("bad").unwrap()),
        ""
    );
    let submit=report("<span id=empty></span><input type=submit aria-labelledby=empty><input type=reset aria-labelledby=missing>",json!({"selector":"body"}));
    assert_eq!(count(&submit, "button-name"), 1);
}

#[test]
fn role_fallback_is_unmeasured_and_explicit_link_names_apply_without_href() {
    let result=report("<img role='none img'><img role='presentation img'><img role='img none' aria-label=Named><img role=none><img role=presentation><a role=link></a><a></a><a role=link aria-label=Named></a>",json!({"selector":"body"}));
    assert_eq!(count(&result, "image-alt"), 0);
    assert_eq!(count(&result, "link-name"), 1);
    assert_eq!(result["unmeasuredRoleFallbackNodes"], 3);
    let images=report("<span id=empty></span><img aria-labelledby=empty aria-label=Fallback><img aria-labelledby=empty alt=Fallback><img aria-labelledby=absent aria-label=Named><img alt=''>",json!({"selector":"img"}));
    assert_eq!(count(&images, "image-alt"), 2);
}

#[test]
fn document_title_uses_only_an_html_title_in_the_document_head() {
    let mut tree = Tree::parse(
        "<html lang=en><head></head><body><svg><title>SVG title</title></svg></body></html>",
    );
    let html = tree.query_selector("html").unwrap();
    let head = tree.query_selector("head").unwrap();
    let body = tree.query_selector("body").unwrap();
    let svg_title = tree.query_selector("svg > title").unwrap();
    assert_eq!(
        tree.namespace_uri(svg_title),
        Some("http://www.w3.org/2000/svg")
    );
    assert_eq!(document_title(&tree, html), None);
    tree.append_child(head, svg_title);
    assert_eq!(document_title(&tree, html), None);
    let title = tree.create_element("title");
    let text = tree.create_text_node("HTML title");
    tree.append_child(title, text);
    tree.append_child(body, title);
    assert_eq!(document_title(&tree, html), None);
    let options = options(&json!({})).unwrap();
    assert_eq!(
        count(
            &audit(&tree, json!({}), &options).unwrap(),
            "document-title"
        ),
        1
    );
    tree.append_child(head, title);
    assert_eq!(document_title(&tree, html).as_deref(), Some("HTML title"));
    assert_eq!(
        count(
            &audit(&tree, json!({}), &options).unwrap(),
            "document-title"
        ),
        0
    );
    tree.append_child(body, head);
    assert_eq!(document_title(&tree, html), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_audit_keeps_reviewed_label_title_and_role_cases_honest() {
    let mut session = Session::new();
    let html = r#"<html lang=en><head></head><body><span id=empty></span><label aria-label=Name for=good></label><input id=good><label>Wrap<input id=first><input id=second></label><input id=bad aria-labelledby=empty aria-label=Fallback title=Fallback><img aria-labelledby=empty aria-label=Fallback alt=Fallback><img role='none img'><a role=link></a><svg><title>Only SVG</title></svg></body></html>"#;
    call(
        &mut session,
        "create_page",
        json!({"url":"https://audit.test/","html":html}),
    )
    .await;
    let result = call(&mut session, "a11y_audit", json!({})).await;
    assert_eq!(count(&result, "label"), 2);
    assert_eq!(count(&result, "image-alt"), 1);
    assert_eq!(count(&result, "link-name"), 1);
    assert_eq!(count(&result, "document-title"), 1);
    assert_eq!(result["unmeasuredRoleFallbackNodes"], 1);
    call(&mut session, "close_session", json!({})).await;
}

#[test]
fn native_image_buttons_and_invalid_button_names_are_audited() {
    let result = report(
        r#"<button placeholder=NotName value=NotName></button><input type=button placeholder=NotName><input type=image><input type=image alt=''><input type=image alt='Send photo'><input type=image alt=' ' title=Send><input type=button value=Send><button title=Send></button>"#,
        json!({"selector":"body"}),
    );
    assert_eq!(count(&result, "button-name"), 4, "{result}");
    assert_eq!(count(&result, "label"), 0, "{result}");
}
