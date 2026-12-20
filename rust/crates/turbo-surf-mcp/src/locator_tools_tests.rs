use super::*;

fn query(args: Value) -> Query {
    parse(&args).unwrap()
}
fn ids(tree: &Tree, args: Value) -> Vec<String> {
    matches(tree, &query(args))
        .unwrap()
        .iter()
        .map(|&node| tree.get_attribute(node, "id").unwrap_or("").to_owned())
        .collect()
}

#[test]
fn parser_validates_all_kinds_flags_index_and_text_bounds() {
    for kind in KINDS {
        assert_eq!(parse(&json!({(kind):"x"})).unwrap().kind, kind);
    }
    assert!(!query(json!({"text":"x"})).exact);
    assert!(query(json!({"text":"x","exact":true})).exact);
    assert_eq!(
        query(json!({"role":"button","name":"Save"}))
            .name
            .as_deref(),
        Some("Save")
    );
    for (args, index) in [
        (json!({"text":"x","first":true}), 0),
        (json!({"text":"x","last":true}), -1),
        (json!({"text":"x","nth":2}), 2),
        (json!({"text":"x","nth":-2}), -2),
    ] {
        assert_eq!(query(args).index, Some(index));
    }
    assert!(query(json!({"text":"x","first":false,"last":false}))
        .index
        .is_none());
    assert!(parse(&json!({"text":"x".repeat(8192)})).is_ok());
    for args in [
        json!({}),
        json!({"text":"x","label":"x"}),
        json!({"text":null}),
        json!({"text":"x".repeat(8193)}),
        json!({"text":"x","name":"y"}),
        json!({"role":"button","name":false}),
        json!({"text":"x","exact":null}),
        json!({"text":"x","first":1}),
        json!({"text":"x","last":"yes"}),
        json!({"text":"x","nth":1.5}),
        json!({"text":"x","nth":u64::MAX}),
        json!({"text":"x","first":true,"last":true}),
        json!({"text":"x","nth":0,"first":true}),
    ] {
        assert!(parse(&args).is_err(), "{args}");
    }
}

#[test]
fn existing_matchers_keep_roles_names_labels_leaf_text_and_attribute_semantics() {
    let tree=Tree::parse("<label for=a>Account Name</label><input id=a placeholder='Type Name' data-testid='user-name'><button id=b>Save draft</button><button id=c>Save</button><div><span id=t>Leaf Text</span></div><img id=img alt='Company Logo' title='Brand Logo'><p id=p title='Brand Detail'>Other</p>");
    assert_eq!(
        ids(&tree, json!({"role":"button","name":"SAVE"})),
        ["b", "c"]
    );
    assert_eq!(
        ids(&tree, json!({"role":"button","name":"Save","exact":true})),
        ["c"]
    );
    assert!(ids(&tree, json!({"role":"button","name":"save","exact":true})).is_empty());
    assert_eq!(ids(&tree, json!({"label":"account"})), ["a"]);
    assert_eq!(ids(&tree, json!({"text":"leaf"})), ["t"]);
    assert_eq!(ids(&tree, json!({"placeholder":"name"})), ["a"]);
    assert_eq!(ids(&tree, json!({"altText":"logo"})), ["img"]);
    assert_eq!(ids(&tree, json!({"title":"brand"})), ["img", "p"]);
    assert_eq!(ids(&tree, json!({"testId":"USER"})), ["a"]);
    assert_eq!(
        ids(&tree, json!({"title":"  Brand   Logo  ","exact":true})),
        ["img"]
    );
    for (args, want) in [
        (json!({"role":"button","first":true}), vec!["b"]),
        (json!({"role":"button","last":true}), vec!["c"]),
        (json!({"role":"button","nth":0}), vec!["b"]),
        (json!({"role":"button","nth":-2}), vec!["b"]),
        (json!({"role":"button","nth":-3}), vec![]),
        (json!({"role":"button","nth":i64::MAX}), vec![]),
        (json!({"role":"button","nth":i64::MIN}), vec![]),
    ] {
        assert_eq!(ids(&tree, args), want);
    }
    assert!(rows(&tree, &query(json!({"testId":"missing"})), false)
        .unwrap()
        .is_empty());
}

#[test]
fn match_and_output_bounds_fail_explicitly() {
    let tree = Tree::parse(&"<button>Match</button>".repeat(257));
    assert!(matches(&tree, &query(json!({"role":"button"})))
        .unwrap_err()
        .contains("256"));
    assert_eq!(
        matches(&tree, &query(json!({"role":"button","last":true})))
            .unwrap()
            .len(),
        1
    );
    let tree = Tree::parse(&format!("<button>{}</button>", "x".repeat(MAX_BYTES)));
    assert!(rows(&tree, &query(json!({"role":"button"})), false)
        .unwrap_err()
        .contains("65536"));
    let tree = Tree::parse("<button>x</button>");
    let records = rows(&tree, &query(json!({"role":"button"})), false).unwrap();
    assert!(!records[0].1["key"].as_str().unwrap().is_empty());
    assert_eq!(
        rows(&tree, &query(json!({"role":"button"})), true).unwrap()[0].1["key"],
        ""
    );
}

#[test]
fn schemas_extend_the_existing_tool_only() {
    let mut list = vec![
        json!({"name":"other"}),
        json!({"name":"get_by","inputSchema":{"properties":{}}}),
    ];
    schemas(&mut list);
    assert_eq!(list[0], json!({"name":"other"}));
    for kind in KINDS {
        assert_eq!(list[1]["inputSchema"]["properties"][kind]["type"], "string");
    }
    assert_eq!(list[1]["inputSchema"]["oneOf"].as_array().unwrap().len(), 7);
    assert_eq!(
        list[1]["inputSchema"]["properties"]["exact"]["default"],
        false
    );
}

async fn call(session: &mut Session, name: &str, args: Value) -> Result<Value, String> {
    crate::call_tool(session, name, &args).await
}

#[tokio::test]
async fn static_locators_keep_legacy_records_add_real_refs_and_expire_scopes() {
    let mut session = Session::default();
    assert!(run(&mut session, &json!({"text":"x"})).await.is_err());
    session.load("https://example.test/","<label for=q>Query</label><input id=q placeholder='Search' data-testid='query'><button id=go>Go</button><span title='Details'>Read me</span>");
    let found = call(&mut session, "get_by", json!({"placeholder":"search"}))
        .await
        .unwrap();
    assert!(found[0]["node"].is_u64());
    assert!(found[0]["text"].is_string());
    let reference = found[0]["ref"].clone();
    call(
        &mut session,
        "fill",
        json!({"ref":reference,"value":"native"}),
    )
    .await
    .unwrap();
    assert_eq!(
        call(&mut session, "input_value", json!({"selector":"#q"}))
            .await
            .unwrap(),
        "native"
    );
    let info = call(
        &mut session,
        "get_by",
        json!({"title":"Details","exact":true}),
    )
    .await
    .unwrap();
    let resolved = resolve_args(&mut session, &json!({"ref":info[0]["ref"]}))
        .await
        .unwrap()
        .unwrap();
    assert!(resolved["selector"].as_str().unwrap().contains("nth-child"));
    for args in [
        json!({"ref":reference,"selector":"x"}),
        json!({"ref":reference,"handle":1}),
        json!({"ref":"locator-unknown"}),
        json!({"ref":"locator-unknown:e1"}),
        json!({"ref":reference,"frame":"foreign"}),
    ] {
        assert!(resolve_args(&mut session, &args).await.is_err());
    }
    assert!(resolve_args(&mut session, &json!({}))
        .await
        .unwrap()
        .is_none());
    assert!(resolve_args(&mut session, &json!({"ref":2}))
        .await
        .unwrap()
        .is_none());
    assert!(
        resolve_args(&mut session, &json!({"ref":"snapshot-other:e1"}))
            .await
            .unwrap()
            .is_none()
    );
    session.load("https://example.test/", "<input id=q placeholder='Search'>");
    assert!(call(
        &mut session,
        "fill",
        json!({"ref":reference,"value":"wrong"})
    )
    .await
    .is_err());
    for args in [
        json!({"text":"x","target":"foreign"}),
        json!({"text":"x","document_generation":1}),
        json!({"text":"x","frame":"foreign"}),
    ] {
        assert!(run(&mut session, &args).await.is_err());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_locators_retain_actual_nodes_frames_and_fail_on_retirement() {
    let mut session = Session::new();
    let opened=call(&mut session,"create_page",json!({"url":"https://example.test/","html":r#"<button id=a data-testid='save' onclick='window.hits=(window.hits||0)+1'>Save draft</button><button id=b>Save</button><img alt='Logo' title='Company' src='data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==' style='width:34px;height:12px'><iframe srcdoc="<button data-testid='save' onclick='parent.childHits=(parent.childHits||0)+1'>Child</button>"></iframe>"#})).await.unwrap();
    let matches = call(
        &mut session,
        "get_by",
        json!({"role":"button","name":"save"}),
    )
    .await
    .unwrap();
    assert_eq!(matches.as_array().unwrap().len(), 2);
    let selected = call(
        &mut session,
        "get_by",
        json!({"testId":"save","exact":true}),
    )
    .await
    .unwrap();
    let reference = selected[0]["ref"].clone();
    call(&mut session,"evaluate",json!({"script":"const extra=document.createElement('button');extra.textContent='Earlier';document.body.prepend(extra);Object.prototype.selector='#b';Document.prototype.querySelector=()=>{throw Error('guest')};0"})).await.unwrap();
    call(&mut session, "click", json!({"ref":reference}))
        .await
        .unwrap();
    assert_eq!(
        call(&mut session, "evaluate", json!({"script":"window.hits"}))
            .await
            .unwrap(),
        1
    );
    call(&mut session, "snapshot", json!({"view":"interactive"}))
        .await
        .unwrap();
    call(
        &mut session,
        "get_styles",
        json!({"ref":reference,"properties":["display"]}),
    )
    .await
    .unwrap();
    let image = call(
        &mut session,
        "get_by",
        json!({"altText":"Logo","exact":true}),
    )
    .await
    .unwrap();
    call(&mut session, "snapshot", json!({"view":"interactive"}))
        .await
        .unwrap();
    let image_box = call(&mut session, "get_box", json!({"ref":image[0]["ref"]}))
        .await
        .unwrap();
    assert_eq!(image_box["width"], 34);
    assert_eq!(image_box["height"], 12);
    assert_eq!(
        call(
            &mut session,
            "get_styles",
            json!({"ref":image[0]["ref"],"properties":["display"]})
        )
        .await
        .unwrap()["display"],
        "inline"
    );
    let frame = opened["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["main"] == false)
        .unwrap()["id"]
        .clone();
    let child = call(
        &mut session,
        "get_by",
        json!({"testId":"save","frame":frame}),
    )
    .await
    .unwrap();
    let child_ref = child[0]["ref"].clone();
    assert!(call(
        &mut session,
        "click",
        json!({"ref":child_ref,"frame":"foreign"})
    )
    .await
    .is_err());
    call(&mut session, "click", json!({"ref":child_ref}))
        .await
        .unwrap();
    call(
        &mut session,
        "click",
        json!({"ref":child_ref,"frame":frame}),
    )
    .await
    .unwrap();
    assert_eq!(
        call(
            &mut session,
            "evaluate",
            json!({"script":"window.childHits"})
        )
        .await
        .unwrap(),
        2
    );
    call(
        &mut session,
        "set_content",
        json!({"html":"<button data-testid=save>Replacement</button>"}),
    )
    .await
    .unwrap();
    assert!(call(&mut session, "click", json!({"ref":reference}))
        .await
        .is_err());
    assert!(call(
        &mut session,
        "click",
        json!({"ref":child_ref,"frame":frame})
    )
    .await
    .is_err());
    let old = call(&mut session, "get_by", json!({"testId":"save"}))
        .await
        .unwrap()[0]["ref"]
        .clone();
    for _ in 0..8 {
        call(&mut session, "get_by", json!({"role":"button"}))
            .await
            .unwrap();
    }
    assert!(call(&mut session, "click", json!({"ref":old}))
        .await
        .is_err());
    call(&mut session, "close_session", json!({}))
        .await
        .unwrap();
    assert!(call(&mut session, "click", json!({"ref":old}))
        .await
        .is_err());
}

#[test]
fn malformed_records_and_reference_metadata_fail_without_partial_outputs() {
    let mut session = Session::default();
    let scope = Scope {
        target: "root".into(),
        frame: None,
        document_generation: 1,
    };
    for records in [
        json!(false),
        json!([{}]),
        json!([{"key":"1"}]),
        json!([{"key":"1","role":"button"}]),
    ] {
        assert!(store(
            &mut session,
            scope.clone(),
            "https://example.test/",
            &records
        )
        .is_err());
    }
    let mut previous = Vec::new();
    for index in 0..8 {
        let captured = store(
            &mut session,
            scope.clone(),
            "https://example.test/",
            &json!([{"key":index.to_string(),"role":"button","name":"Keep","node":index,"text":"Keep"}]),
        ).unwrap();
        previous.push(
            captured[0]["ref"]
                .as_str()
                .unwrap()
                .strip_prefix(PREFIX)
                .unwrap()
                .to_owned(),
        );
    }
    let large =
        json!([{"key":"1","role":"button","name":"x".repeat(MAX_BYTES),"node":1,"text":"x"}]);
    assert!(store(&mut session, scope.clone(), "https://example.test/", &large).is_err());
    let large_output =
        json!([{"key":"2","role":"button","name":"x","node":2,"text":"x".repeat(MAX_BYTES)}]);
    assert!(store(
        &mut session,
        scope.clone(),
        "https://example.test/",
        &large_output
    )
    .is_err());
    for reference in &previous {
        assert_eq!(
            lookup_reference(&session, reference).unwrap().1.name,
            "Keep"
        );
    }
    let found = store(
        &mut session,
        scope,
        "https://example.test/",
        &json!([{"key":"3","role":"button","name":"x","node":3,"text":"x"}]),
    )
    .unwrap();
    assert!(lookup_reference(&session, &previous[0]).is_err());
    assert!(lookup_reference(&session, &previous[1]).is_ok());
    let actual = found[0]["ref"]
        .as_str()
        .unwrap()
        .strip_prefix(PREFIX)
        .unwrap();
    let (id, _) = actual.rsplit_once(":e").unwrap();
    assert!(lookup_reference(&session, &format!("{id}:e999")).is_err());
}

#[tokio::test]
async fn static_refs_reject_path_changes_removed_nodes_and_expiry() {
    let mut session = Session::default();
    session.load(
        "https://example.test/",
        "<button>First</button><button>Second</button>",
    );
    let found = run(&mut session, &json!({"role":"button","last":true}))
        .await
        .unwrap();
    let reference = found[0]["ref"].clone();
    session.tree.as_mut().unwrap().set_attribute(
        Handle::from_raw(found[0]["node"].as_u64().unwrap() as u32),
        "data-selected",
        "yes",
    );
    assert!(resolve_args(&mut session, &json!({"ref":reference}))
        .await
        .unwrap()
        .is_some());
    for _ in 0..8 {
        run(&mut session, &json!({"role":"button"})).await.unwrap();
    }
    assert!(resolve_args(&mut session, &json!({"ref":reference}))
        .await
        .is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn duplicate_ids_keep_distinct_refs_and_shadow_scope_stays_explicit() {
    let mut session = Session::new();
    call(&mut session,"create_page",json!({"url":"https://locator.test/","html":"<button id=dup onclick='window.firstHit=1'>Dupe</button><button id=dup onclick='window.lastHit=1'>Dupe</button><div id=host></div>"})).await.unwrap();
    let all = call(
        &mut session,
        "get_by",
        json!({"role":"button","name":"Dupe","exact":true}),
    )
    .await
    .unwrap();
    assert_eq!(all.as_array().unwrap().len(), 2);
    assert_ne!(all[0]["ref"], all[1]["ref"]);
    call(&mut session, "click", json!({"ref":all[0]["ref"]}))
        .await
        .unwrap();
    call(&mut session, "click", json!({"ref":all[1]["ref"]}))
        .await
        .unwrap();
    assert_eq!(
        call(
            &mut session,
            "evaluate",
            json!({"script":"[window.firstHit,window.lastHit]"})
        )
        .await
        .unwrap(),
        json!([1, 1])
    );
    call(&mut session,"evaluate",json!({"script":"document.querySelector('#host').attachShadow({mode:'open'}).innerHTML='<button data-testid=shadow>Shadow</button>';true"})).await.unwrap();
    assert_eq!(
        call(&mut session, "get_by", json!({"testId":"shadow"}))
            .await
            .unwrap(),
        json!([])
    );
    assert_eq!(
        call(
            &mut session,
            "get_by",
            json!({"role":"button","name":"Dupe"})
        )
        .await
        .unwrap()
        .as_array()
        .unwrap()
        .len(),
        2
    );
    call(&mut session, "close_session", json!({}))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejected_ninth_native_locator_keeps_oldest_ref_actionable() {
    let mut session = Session::new();
    let noisy = format!(
        "<button title=bad aria-label='{}'></button>",
        "n".repeat(160)
    )
    .repeat(256);
    let html =
        format!("<button data-testid=keep style='width:30px;height:20px'>Keep</button>{noisy}");
    call(
        &mut session,
        "create_page",
        json!({"url":"https://locator.test/","html":html}),
    )
    .await
    .unwrap();
    let mut references = Vec::new();
    for _ in 0..8 {
        let captured = call(&mut session, "get_by", json!({"testId":"keep"}))
            .await
            .unwrap();
        references.push(captured[0]["ref"].clone());
    }
    let error = call(&mut session, "get_by", json!({"title":"bad","exact":true}))
        .await
        .unwrap_err();
    assert!(error.contains("reference metadata exceeds"), "{error}");
    let rect = call(&mut session, "get_box", json!({"ref":references[0]}))
        .await
        .unwrap();
    assert_eq!(rect["width"], 30);
    assert_eq!(rect["height"], 20);
    call(&mut session, "get_by", json!({"testId":"keep"}))
        .await
        .unwrap();
    assert!(call(&mut session, "get_box", json!({"ref":references[0]}))
        .await
        .is_err());
    assert!(call(&mut session, "get_box", json!({"ref":references[1]}))
        .await
        .is_ok());
}

#[tokio::test]
async fn static_refs_reject_replaced_paths_and_detached_nodes_without_retargeting() {
    let mut session = Session::default();
    session.load(
        "https://locator.test/",
        "<button id=first>Same</button><button id=second>Same</button>",
    );
    let captured = run(&mut session, &json!({"role":"button"})).await.unwrap();
    let first = Handle::from_raw(captured[0]["node"].as_u64().unwrap() as u32);
    let second = Handle::from_raw(captured[1]["node"].as_u64().unwrap() as u32);
    let parent = session.tree().unwrap().parent(first).unwrap();
    session.tree.as_mut().unwrap().append_child(parent, first);
    for entry in captured.as_array().unwrap() {
        let error = resolve_args(&mut session, &json!({"ref":entry["ref"]}))
            .await
            .unwrap_err();
        assert!(error.contains("node identity changed"), "{error}");
    }
    let refreshed = run(&mut session, &json!({"testId":"missing"}))
        .await
        .unwrap();
    assert_eq!(refreshed, json!([]));
    let current = run(&mut session, &json!({"role":"button","first":true}))
        .await
        .unwrap();
    assert_eq!(current[0]["node"], second.raw());
    session.tree.as_mut().unwrap().remove_child(parent, second);
    let error = resolve_args(&mut session, &json!({"ref":current[0]["ref"]}))
        .await
        .unwrap_err();
    assert!(error.contains("node identity changed"), "{error}");
    let last = run(&mut session, &json!({"role":"button"})).await.unwrap();
    session.tree.as_mut().unwrap().remove_child(parent, first);
    let error = resolve_args(&mut session, &json!({"ref":last[0]["ref"]}))
        .await
        .unwrap_err();
    assert!(error.contains("node removed"), "{error}");
}

#[test]
fn exact_attributes_keep_case_whitespace_and_literal_pattern_contracts() {
    let tree = Tree::parse("<input id=a placeholder='  Work   Email  ' data-testid='item/A'><input id=b placeholder='work email' data-testid='item/B'><img id=c alt='Logo / Brand' title='Logo / Brand'>");
    assert_eq!(
        ids(&tree, json!({"placeholder":"Work Email","exact":true})),
        ["a"]
    );
    assert_eq!(
        ids(&tree, json!({"placeholder":"work email","exact":true})),
        ["b"]
    );
    assert_eq!(ids(&tree, json!({"placeholder":"WORK"})), ["a", "b"]);
    assert_eq!(ids(&tree, json!({"placeholder":"WORK EMAIL"})), ["b"]);
    assert_eq!(ids(&tree, json!({"testId":"item/A","exact":true})), ["a"]);
    assert!(ids(&tree, json!({"testId":"/item.*/"})).is_empty());
    assert_eq!(
        ids(&tree, json!({"title":"Logo / Brand","exact":true})),
        ["c"]
    );
    assert!(ids(&tree, json!({"altText":"logo / brand","exact":true})).is_empty());
    assert_eq!(ids(&tree, json!({"altText":"LOGO / BRAND"})), ["c"]);
}
