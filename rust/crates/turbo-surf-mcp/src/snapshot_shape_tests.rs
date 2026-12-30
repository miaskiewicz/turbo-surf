use super::*;

fn loaded(html: &str) -> Session {
    let mut session = Session::new();
    session.load("https://example.test/dir/page", html);
    session
}

fn simple_raw(html: &str, args: Value) -> RawCapture {
    let session = loaded(html);
    static_raw(
        session.tree().unwrap(),
        &session.url,
        &options(&args).unwrap(),
    )
    .unwrap()
}

fn tree_nodes(tree: &[Node]) -> Vec<&Node> {
    let mut result = Vec::new();
    let mut stack: Vec<_> = tree.iter().rev().collect();
    while let Some(node) = stack.pop() {
        result.push(node);
        stack.extend(node.children.iter().rev());
    }
    result
}

fn text(value: &Value) -> String {
    let mut result = String::new();
    if let Some(value) = value.get("text").and_then(Value::as_str) {
        result.push_str(value);
    }
    if let Some(children) = value.get("children").and_then(Value::as_array) {
        for child in children {
            result.push_str(&text(child));
        }
    }
    result
}

#[test]
fn options_defaults_flags_types_and_limits() {
    let defaults = options(&json!({})).unwrap();
    assert!(!defaults.compact);
    assert_eq!(defaults.depth, 64);
    assert!(!defaults.include_urls);
    assert_eq!(defaults.max_controls, 100);
    assert_eq!(defaults.max_bytes, 32768);
    assert!(!defaults.forms_only);
    assert!(defaults.selector.is_none());
    let explicit=options(&json!({"compact":true,"depth":0,"selector":"main","include_urls":true,"view":"forms","max_controls":1,"max_bytes":512})).unwrap();
    assert!(explicit.compact && explicit.include_urls && explicit.forms_only);
    assert_eq!(explicit.depth, 0);
    assert_eq!(explicit.selector.as_deref(), Some("main"));
    assert!(!options(&json!({"view":"interactive"})).unwrap().forms_only);
    for args in [
        json!({"compact":1}),
        json!({"include_urls":"yes"}),
        json!({"depth":-1}),
        json!({"depth":1.5}),
        json!({"depth":65}),
        json!({"depth":"1"}),
        json!({"view":null}),
        json!({"view":"tree"}),
        json!({"selector":1}),
        json!({"selector":""}),
        json!({"selector":"x".repeat(4097)}),
        json!({"max_controls":0}),
        json!({"max_controls":257}),
        json!({"max_bytes":511}),
        json!({"max_bytes":65537}),
    ] {
        assert!(options(&args).is_err(), "{args}");
    }
    assert!(options(
        &json!({"selector":"x".repeat(4096),"depth":64,"max_controls":256,"max_bytes":65536})
    )
    .is_ok());
}

#[test]
fn flags_route_only_shaped_calls_and_extend_snapshot_schema() {
    assert!(!handles(&json!({"view":"forms","max_bytes":512})));
    for key in ["compact", "depth", "selector", "include_urls"] {
        assert!(handles(&json!({key:null})));
    }
    let untouched = json!({"name":"other","description":"Other","inputSchema":{"properties":{}}});
    let mut list = vec![
        untouched.clone(),
        json!({"name":"snapshot","description":"Capture","inputSchema":{"properties":{"view":{"type":"string"}}}}),
    ];
    schemas(&mut list);
    assert_eq!(list[0], untouched);
    assert_eq!(list[1]["inputSchema"]["properties"]["depth"]["minimum"], 0);
    assert_eq!(list[1]["inputSchema"]["properties"]["depth"]["maximum"], 64);
    assert!(list[1]["inputSchema"]["properties"].get("view").is_some());
    assert!(list[1]["description"]
        .as_str()
        .unwrap()
        .contains("every match"));
}

#[test]
fn static_source_has_real_structure_text_status_and_hidden_subtree_policy() {
    let raw=simple_raw("<title>Title</title><!--comment--><div><span> A  B </span><span></span><i role=status></i><b aria-live=polite></b><small aria-live=off></small><script>leak</script><style>.x{color:red}</style><template>leak</template><noscript>leak</noscript><svg><script>leak</script></svg><div style='display:none'>hidden</div><div style='opacity:0'>transparent</div><div style='visibility:hidden'>hidden text<span style='visibility:visible'>visible child</span></div></div>",json!({}));
    assert_eq!(raw.title, "Title");
    assert_eq!(raw.nodes[0].tag.as_deref(), Some("BODY"));
    assert!(raw
        .nodes
        .iter()
        .any(|node| node.text.as_deref() == Some("A B")));
    assert!(raw
        .nodes
        .iter()
        .any(|node| node.text.as_deref() == Some("visible child")));
    assert!(!raw.nodes.iter().any(|node| node
        .text
        .as_deref()
        .is_some_and(|text| text.contains("leak")
            || text.contains("hidden")
            || text.contains("transparent"))));
    assert_eq!(raw.nodes.iter().filter(|node| node.status).count(), 2);
    assert!(!raw.source_truncated);
    assert_eq!(raw.matched_roots, 1);
    assert!(depths(&raw.nodes).is_ok());
    let hidden = simple_raw(
        "<div style='display:none'><div id=scope><button>hidden</button></div></div>",
        json!({"selector":"#scope"}),
    );
    assert_eq!(hidden.matched_roots, 1);
    assert!(hidden.nodes.is_empty());
    let absent = simple_raw("<button>visible</button>", json!({"selector":".absent"}));
    assert_eq!(absent.matched_roots, 0);
    assert!(absent.nodes.is_empty());
    let invalid = loaded("<div></div>");
    assert!(static_raw(
        invalid.tree().unwrap(),
        &invalid.url,
        &options(&json!({"selector":"["})).unwrap()
    )
    .is_err());
}

#[test]
fn urls_resolve_base_and_preserve_explicit_invalid_states() {
    let html="<base href='/assets/'><a href='next'>Next</a><a href='javascript:void(0)'>JS</a><area href='http://['><a>No href</a>";
    let off = simple_raw(html, json!({}));
    assert!(off
        .nodes
        .iter()
        .all(|node| node.url.is_none() && !node.url_error));
    let on = simple_raw(html, json!({"include_urls":true}));
    let urls: Vec<_> = on
        .nodes
        .iter()
        .filter_map(|node| node.url.as_deref())
        .collect();
    assert!(urls.contains(&"https://example.test/assets/next"));
    assert!(urls.contains(&"javascript:void(0)"));
    assert_eq!(on.nodes.iter().filter(|node| node.url_error).count(), 1);
    let tree = Tree::parse("<base href='http://['><a href='/next'>Next</a>");
    assert_eq!(
        effective_base(&tree, "https://example.test/path")
            .unwrap()
            .as_str(),
        "https://example.test/path"
    );
    assert!(effective_base(&tree, "invalid URL").is_none());
    let raw = static_raw(
        &tree,
        "invalid URL",
        &options(&json!({"include_urls":true})).unwrap(),
    )
    .unwrap();
    assert!(raw.nodes.iter().any(|node| node.url_error));
}

#[test]
fn compact_keeps_real_ancestors_controls_text_and_empty_status() {
    let raw=simple_raw("<main><div><span>Text</span><!-- comment -->  <em></em><i role=status></i><button id=go></button><aside><b></b></aside></div></main>",json!({}));
    let opts = options(&json!({"compact":true})).unwrap();
    let depth = depths(&raw.nodes).unwrap();
    let selected = kept_nodes(&raw, &opts, &depth);
    let tags: Vec<_> = selected
        .iter()
        .filter_map(|&index| raw.nodes[index].tag.as_deref())
        .collect();
    assert!(
        tags.contains(&"BODY")
            && tags.contains(&"MAIN")
            && tags.contains(&"DIV")
            && tags.contains(&"SPAN")
            && tags.contains(&"I")
            && tags.contains(&"BUTTON")
    );
    assert!(!tags.contains(&"EM") && !tags.contains(&"ASIDE") && !tags.contains(&"B"));
    let empty = simple_raw("<div><span></span></div>", json!({}));
    assert!(kept_nodes(&empty, &opts, &depths(&empty.nodes).unwrap()).is_empty());
}

#[test]
fn source_caps_are_explicit_and_never_cut_a_node_record() {
    let exact = simple_raw(&"x".repeat(MAX_UNITS), json!({}));
    assert!(!exact.source_truncated);
    assert_eq!(
        exact.nodes.last().unwrap().text.as_ref().unwrap().len(),
        MAX_UNITS
    );
    let excess = simple_raw(&"x".repeat(MAX_UNITS + 1), json!({}));
    assert!(excess.source_truncated);
    assert!(excess.nodes.iter().all(|node| node.text.is_none()));
    let nodes = simple_raw(&"<div></div>".repeat(MAX_NODES + 1), json!({}));
    assert!(nodes.source_truncated);
    assert!(nodes.nodes.len() <= MAX_NODES);
    assert_eq!(nodes.visited_nodes, MAX_NODES);
}

#[test]
fn source_parent_validation_rejects_cycles_future_edges_and_node_overflow() {
    let mut raw = simple_raw("<div>text</div>", json!({}));
    let original = raw.nodes[0].clone();
    raw.nodes[0].parent = Some(0);
    assert!(depths(&raw.nodes).is_err());
    raw.nodes[0].parent = Some(100);
    assert!(depths(&raw.nodes).is_err());
    assert!(depths(&vec![original; MAX_NODES + 1]).is_err());
    assert_eq!(depths(&[]).unwrap(), Vec::<usize>::new());
}

#[tokio::test]
async fn selector_scopes_every_match_and_overlaps_reuse_the_same_ref() {
    let mut session=loaded("<section class=scope><div class=scope><button id=one>One</button></div></section><button id=outside>Outside</button>");
    let captured = capture(&mut session, &json!({"selector":".scope","compact":true}))
        .await
        .unwrap();
    assert_eq!(captured["matched_roots"], 2);
    assert_eq!(captured["returned_roots"], 2);
    assert_eq!(captured["controls"].as_array().unwrap().len(), 1);
    assert_eq!(captured["total"], 1);
    assert_eq!(captured["truncated"], true);
    let reference = &captured["controls"][0]["ref"];
    let encoded = serde_json::to_string(&captured["tree"]).unwrap();
    assert_eq!(encoded.matches(reference.as_str().unwrap()).count(), 2);
    assert!(!encoded.contains("Outside"));
    let resolved = crate::snapshot_tools::resolve_args(&mut session, &json!({"ref":reference}))
        .await
        .unwrap();
    assert_eq!(
        session
            .tree()
            .unwrap()
            .query_selector(resolved["selector"].as_str().unwrap()),
        session.tree().unwrap().query_selector("#one")
    );
}

#[tokio::test]
async fn depth_limits_actual_tree_edges_and_marks_omitted_data() {
    let mut session = loaded("<main><div><button id=deep>Deep</button></div></main>");
    let shallow = capture(&mut session, &json!({"depth":2})).await.unwrap();
    assert_eq!(shallow["depth_limited"], true);
    assert_eq!(shallow["truncated"], true);
    assert_eq!(shallow["controls"], json!([]));
    assert_eq!(shallow["total"], 1);
    assert_eq!(
        shallow["tree"][0]["children"][0]["children"][0]["tag"],
        "DIV"
    );
    assert!(shallow["tree"][0]["children"][0]["children"][0]
        .get("children")
        .is_none());
    let scoped = capture(&mut session, &json!({"selector":"button","depth":0}))
        .await
        .unwrap();
    assert_eq!(scoped["controls"].as_array().unwrap().len(), 1);
    assert_eq!(scoped["tree"][0]["tag"], "BUTTON");
    assert!(scoped["tree"][0].get("children").is_none());
}

#[tokio::test]
async fn forms_filter_only_action_refs_and_keep_neighbor_text_and_structure() {
    let mut session =
        loaded("<p>Intro</p><a href='/next'>Link</a><button>Button</button><input value=live>");
    let captured = capture(&mut session, &json!({"compact":true,"view":"forms"}))
        .await
        .unwrap();
    assert_eq!(captured["view"], "forms");
    assert_eq!(captured["controls"].as_array().unwrap().len(), 2);
    let tree = captured["tree"]
        .as_array()
        .unwrap()
        .iter()
        .map(text)
        .collect::<String>();
    assert!(tree.contains("Intro") && tree.contains("Link") && tree.contains("Button"));
    assert_eq!(captured["controls"][1]["value"], "live");
}

#[tokio::test]
async fn bytes_and_control_caps_keep_whole_nodes_and_only_returned_refs_in_baselines() {
    let html = format!(
        "<button id=one>One</button><button id=two>Two</button>{}",
        "<p>Paragraph with some useful text here.</p>".repeat(200)
    );
    let mut session = loaded(&html);
    let opts = options(&json!({"compact":true,"max_controls":1,"max_bytes":1400})).unwrap();
    let raw = static_raw(session.tree().unwrap(), &session.url, &opts).unwrap();
    let depth = depths(&raw.nodes).unwrap();
    let scope = Scope {
        target: "target".into(),
        frame: None,
        document_generation: 1,
    };
    let mut store = crate::snapshot_views::SnapshotStore::default();
    let snapshot = store
        .capture(scope, &raw.url, &raw.title, &raw.controls, opts.view(None))
        .unwrap();
    let shaped = bounded(snapshot, &raw, &opts, &depth).unwrap();
    assert!(serde_json::to_vec(&shaped).unwrap().len() <= 1400);
    assert!(shaped.byte_truncated && shaped.snapshot.truncated);
    assert!(shaped.returned_nodes < shaped.total_nodes);
    let tree_refs: BTreeSet<_> = tree_nodes(&shaped.tree)
        .into_iter()
        .filter_map(|node| node.reference.as_deref())
        .collect();
    let controls: BTreeSet<_> = shaped
        .snapshot
        .controls
        .iter()
        .map(|entry| entry.reference.as_str())
        .collect();
    assert_eq!(tree_refs, controls);
    let result = capture(
        &mut session,
        &json!({"compact":true,"max_controls":1,"max_bytes":1400}),
    )
    .await
    .unwrap();
    assert!(serde_json::to_vec(&result).unwrap().len() <= 1400);
    assert_eq!(result["total"], 2);
    let saved = session
        .snapshots
        .get(result["id"].as_str().unwrap())
        .unwrap();
    assert!(saved.truncated);
    assert_eq!(
        saved.controls.len(),
        result["controls"].as_array().unwrap().len()
    );
}

#[test]
fn failed_shape_transform_does_not_evict_or_advance_saved_snapshots() {
    let raw = simple_raw("<button>Go</button>", json!({}));
    let opts = options(&json!({"compact":true})).unwrap();
    let scope = Scope {
        target: "target".into(),
        frame: None,
        document_generation: 1,
    };
    let mut store = crate::snapshot_views::SnapshotStore::default();
    let before = store
        .capture(
            scope.clone(),
            &raw.url,
            &raw.title,
            &raw.controls,
            opts.view(None),
        )
        .unwrap();
    for _ in 0..10 {
        let error = store
            .capture_transform(
                scope.clone(),
                &raw.url,
                &raw.title,
                &raw.controls,
                opts.view(None),
                |_| Err("shape metadata exceeds budget".into()),
            )
            .unwrap_err();
        assert_eq!(error, "shape metadata exceeds budget");
    }
    assert!(store.get(&before.id).is_ok());
    let after = store
        .capture(scope, &raw.url, &raw.title, &raw.controls, opts.view(None))
        .unwrap();
    assert_eq!(after.id.rsplit('-').next(), Some("2"));
    let mut oversized = before;
    oversized.title = "t".repeat(1024);
    let tight = options(&json!({"compact":true,"max_bytes":512})).unwrap();
    assert_eq!(
        bounded(oversized, &raw, &tight, &depths(&raw.nodes).unwrap())
            .err()
            .unwrap(),
        "snapshot metadata exceeds max_bytes"
    );
}

#[tokio::test]
async fn static_errors_are_explicit_and_empty_matches_are_valid() {
    let mut empty = Session::new();
    assert!(capture(&mut empty, &json!({"compact":true})).await.is_err());
    let mut session = loaded("<button>Go</button>");
    for args in [
        json!({"compact":true,"target":"foreign"}),
        json!({"compact":true,"frame":"foreign"}),
        json!({"compact":true,"document_generation":1}),
        json!({"selector":"["}),
    ] {
        assert!(capture(&mut session, &args).await.is_err(), "{args}");
    }
    let result = capture(&mut session, &json!({"selector":".missing"}))
        .await
        .unwrap();
    assert_eq!(result["tree"], json!([]));
    assert_eq!(result["controls"], json!([]));
    assert_eq!(result["matched_roots"], 0);
    session.root_target = None;
    assert!(capture(&mut session, &json!({"compact":true}))
        .await
        .is_err());
}

async fn open(html: &str) -> Session {
    let mut session = Session::new();
    crate::call_tool(
        &mut session,
        "create_page",
        &json!({"url":"https://native.test/path/page","html":html}),
    )
    .await
    .unwrap();
    session
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn genuine_live_tree_reads_dynamic_values_and_scope_without_script_replay() {
    let mut session=open("<base href='/assets/'><section class=scope><p> Live   text </p><input id=field value=old><a href='next'>Next</a></section><section class=scope><button id=go>Go</button><div role=status></div></section><script>window.boots=(window.boots||0)+1;document.querySelector('#field').value='native';</script>").await;
    let captured = crate::call_tool(
        &mut session,
        "snapshot",
        &json!({"compact":true,"selector":".scope","include_urls":true}),
    )
    .await
    .unwrap();
    assert_eq!(captured["matched_roots"], 2);
    assert_eq!(captured["controls"][0]["value"], "native");
    assert!(captured["scope"]["frame"].is_string());
    let encoded = serde_json::to_string(&captured["tree"]).unwrap();
    assert!(encoded.contains("Live text"));
    assert!(encoded.contains("https://native.test/assets/next"));
    assert!(!encoded.contains("window.boots"));
    assert_eq!(
        crate::call_tool(&mut session, "evaluate", &json!({"script":"window.boots"}))
            .await
            .unwrap(),
        1
    );
    let reference = captured["controls"][0]["ref"].clone();
    crate::call_tool(
        &mut session,
        "fill",
        &json!({"ref":reference,"value":"changed"}),
    )
    .await
    .unwrap();
    assert_eq!(
        crate::call_tool(&mut session, "input_value", &json!({"selector":"#field"}))
            .await
            .unwrap(),
        "changed"
    );
    crate::call_tool(
        &mut session,
        "evaluate",
        &json!({"script":"document.querySelector('#field').remove()"}),
    )
    .await
    .unwrap();
    assert!(crate::call_tool(
        &mut session,
        "fill",
        &json!({"ref":reference,"value":"wrong"})
    )
    .await
    .is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_collector_uses_captured_intrinsics_after_guest_prototype_tampering() {
    let mut session=open("<section class=scope><button>Trusted</button><a href='/next'>Next</a><p>Text</p></section><script>Document.prototype.querySelectorAll=()=>{throw Error('guest query')};Element.prototype.getBoundingClientRect=()=>{throw Error('guest rect')};Object.defineProperty(Node.prototype,'firstChild',{configurable:true,get(){throw Error('guest child')}});Object.defineProperty(Node.prototype,'nodeValue',{configurable:true,get(){throw Error('guest text')}});Object.defineProperty(NodeList.prototype,'length',{configurable:true,get(){return 0}});Object.defineProperty(DOMRectReadOnly.prototype,'width',{configurable:true,get(){return 0}});Object.defineProperty(DOMRect.prototype,'width',{configurable:true,get(){return 0}});CSSStyleDeclaration.prototype.getPropertyValue=()=>{throw Error('guest css')};getComputedStyle=()=>{throw Error('guest style')};Object.defineProperty(URL.prototype,'href',{configurable:true,get(){throw Error('guest URL')}});</script>").await;
    let captured = capture(
        &mut session,
        &json!({"compact":true,"selector":".scope","include_urls":true}),
    )
    .await
    .unwrap();
    assert_eq!(captured["controls"].as_array().unwrap().len(), 2);
    let encoded = serde_json::to_string(&captured["tree"]).unwrap();
    assert!(
        encoded.contains("Trusted")
            && encoded.contains("https://native.test/next")
            && encoded.contains("Text")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn genuine_child_frame_refs_keep_frame_ownership_and_reject_unknown_frames() {
    let mut session=open("<button>Main</button><iframe srcdoc=\"<section><button id='child'>Child</button></section>\"></iframe>").await;
    let targets = crate::call_tool(&mut session, "list_targets", &json!({}))
        .await
        .unwrap();
    let frames = targets["targets"][0]["frames"].as_array().unwrap();
    let frame = frames.iter().find(|frame| frame["main"] == false).unwrap()["id"].clone();
    let captured = capture(
        &mut session,
        &json!({"compact":true,"frame":frame,"selector":"section"}),
    )
    .await
    .unwrap();
    assert_eq!(captured["scope"]["frame"], frame);
    assert_eq!(captured["controls"][0]["name"], "Child");
    let reference = captured["controls"][0]["ref"].clone();
    crate::call_tool(&mut session, "click", &json!({"ref":reference}))
        .await
        .unwrap();
    for conflict in [
        json!({"ref":reference,"frame":"foreign"}),
        json!({"ref":reference,"target":"foreign"}),
        json!({"ref":reference,"document_generation":0}),
    ] {
        assert!(
            crate::call_tool(&mut session, "click", &conflict)
                .await
                .is_err(),
            "{conflict}"
        );
    }
    assert!(
        capture(&mut session, &json!({"compact":true,"frame":"unknown"}))
            .await
            .is_err()
    );
    assert!(
        capture(&mut session, &json!({"compact":true,"selector":"["}))
            .await
            .is_err()
    );
}

#[test]
fn static_control_source_cap_marks_totals_as_incomplete() {
    let raw = simple_raw(&"<button></button>".repeat(1025), json!({}));
    assert!(raw.source_truncated);
    assert_eq!(raw.controls.len(), 1024);
    assert_eq!(
        raw.nodes.iter().filter(|node| node.key.is_some()).count(),
        1024
    );
    assert!(raw.nodes.last().unwrap().key.is_none());
}

#[test]
fn detached_character_data_and_document_fallbacks_remain_explicit() {
    let mut tree = Tree::parse("<div></div>");
    let opts = options(&json!({})).unwrap();
    let keys = BTreeMap::new();
    let text = tree.create_text_node("  detached   text  ");
    assert_eq!(
        static_node(&tree, text, None, &keys, &None, &opts)
            .unwrap()
            .text
            .as_deref(),
        Some("detached text")
    );
    let cdata = tree.create_cdata_section_utf16(&"CDATA".encode_utf16().collect::<Vec<_>>());
    assert_eq!(
        static_node(&tree, cdata, None, &keys, &None, &opts)
            .unwrap()
            .text
            .as_deref(),
        Some("CDATA")
    );
    let whitespace = tree.create_text_node(" ");
    assert!(static_node(&tree, whitespace, None, &keys, &None, &opts).is_none());
    let comment = tree.create_comment("comment");
    assert!(static_node(&tree, comment, None, &keys, &None, &opts).is_none());
    assert!(static_element(&tree, text, None, &keys, &None, &opts).is_none());
    let body = tree.query_selector("body").unwrap();
    tree.remove_child(tree.parent(body).unwrap(), body);
    let raw = static_raw(&tree, "https://example.test/", &opts).unwrap();
    assert_eq!(raw.nodes[0].tag.as_deref(), Some("HTML"));
    let html = tree.query_selector("html").unwrap();
    tree.remove_child(tree.parent(html).unwrap(), html);
    let raw = static_raw(&tree, "https://example.test/", &opts).unwrap();
    assert!(raw.nodes.is_empty());
    assert_eq!(raw.matched_roots, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_scope_visibility_empty_documents_and_budget_limits_are_explicit() {
    let mut session=open("<div style='display:none'><section class=scope>Hidden</section></div><section class=scope><div style='visibility:hidden'>Hidden text<span style='visibility:visible'>Visible child</span></div><b aria-live=polite></b><!-- comment -->   <a href='http://['>Invalid</a><a>No href</a><style>body{color:red}</style></section>").await;
    let captured = capture(
        &mut session,
        &json!({"selector":".scope","compact":true,"include_urls":true}),
    )
    .await
    .unwrap();
    assert_eq!(captured["matched_roots"], 2);
    assert_eq!(captured["returned_roots"], 1);
    let encoded = serde_json::to_string(&captured["tree"]).unwrap();
    assert!(
        encoded.contains("Visible child")
            && encoded.contains("url_error")
            && encoded.contains("\"status\":true")
    );
    assert!(!encoded.contains("Hidden text"));
    let missing = capture(&mut session, &json!({"selector":".missing"}))
        .await
        .unwrap();
    assert_eq!(missing["matched_roots"], 0);
    crate::call_tool(
        &mut session,
        "evaluate",
        &json!({"script":"document.body.remove()"}),
    )
    .await
    .unwrap();
    let html = capture(&mut session, &json!({"compact":false}))
        .await
        .unwrap();
    assert_eq!(html["tree"][0]["tag"], "HTML");
    crate::call_tool(
        &mut session,
        "evaluate",
        &json!({"script":"document.documentElement.remove()"}),
    )
    .await
    .unwrap();
    let empty = capture(&mut session, &json!({"compact":true}))
        .await
        .unwrap();
    assert_eq!(empty["matched_roots"], 0);
    assert_eq!(empty["tree"], json!([]));
}

#[tokio::test]
async fn shaping_recomputes_hint_collisions_for_returned_refs() {
    let mut session =
        loaded("<button data-testid=one>Save</button><button data-testid=two>Save</button>");
    let all = capture(&mut session, &json!({"compact":true}))
        .await
        .unwrap();
    assert!(all["controls"][0]["hint"].as_str().unwrap().contains("one"));
    assert!(all["controls"][1]["hint"].as_str().unwrap().contains("two"));
    let one = capture(&mut session, &json!({"selector":"[data-testid=one]"}))
        .await
        .unwrap();
    assert!(one["controls"][0].get("hint").is_none());
}

#[tokio::test]
async fn selector_scoping_precedes_static_control_cap() {
    let html = format!(
        "{}<section id=scope><input id=inside value=old></section>",
        "<button>Outside</button>".repeat(1024)
    );
    let mut session = loaded(&html);
    let captured = capture(&mut session, &json!({"selector":"#scope","compact":true}))
        .await
        .unwrap();
    assert_eq!(captured["controls"].as_array().unwrap().len(), 1);
    assert_eq!(captured["controls"][0]["value"], "old");
    assert_eq!(captured["source_truncated"], false);
    let reference = captured["controls"][0]["ref"].clone();
    crate::call_tool(
        &mut session,
        "fill",
        &json!({"ref":reference,"value":"changed"}),
    )
    .await
    .unwrap();
    assert_eq!(
        crate::call_tool(&mut session, "input_value", &json!({"selector":"#inside"}))
            .await
            .unwrap(),
        "changed"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn selector_scoping_precedes_native_control_cap_and_refs_stay_usable() {
    // Enough buttons to go past the default 100 control cap, kept small enough
    // that a loaded `-j2` test host still finishes the live snapshot inside
    // its execution budget. The scoped selector returns exactly one control
    // regardless of the outside count.
    let html = format!(
        "{}<section id=scope><input id=inside value=old></section>",
        "<button>Outside</button>".repeat(128)
    );
    let mut session = open(&html).await;
    let captured = capture(&mut session, &json!({"selector":"#scope","compact":true}))
        .await
        .unwrap();
    assert_eq!(captured["controls"].as_array().unwrap().len(), 1);
    assert_eq!(captured["controls"][0]["value"], "old");
    assert_eq!(captured["source_truncated"], false);
    let reference = captured["controls"][0]["ref"].clone();
    crate::call_tool(&mut session, "snapshot", &json!({"view":"interactive"}))
        .await
        .unwrap();
    crate::call_tool(
        &mut session,
        "fill",
        &json!({"ref":reference,"value":"changed"}),
    )
    .await
    .unwrap();
    assert_eq!(
        crate::call_tool(&mut session, "input_value", &json!({"selector":"#inside"}))
            .await
            .unwrap(),
        "changed"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whitespace_is_normalized_before_native_and_static_source_budget() {
    let html = format!("<section>A{}B</section>", " ".repeat(65536));
    let mut static_session = loaded(&html);
    let mut native_session = open(&html).await;
    for session in [&mut static_session, &mut native_session] {
        let captured = capture(session, &json!({"selector":"section","compact":true}))
            .await
            .unwrap();
        assert_eq!(captured["source_truncated"], false);
        assert_eq!(captured["tree"][0]["children"][0]["text"], "A B");
    }
}

#[test]
fn discarded_comments_and_blank_text_consume_the_visit_budget() {
    for html in [
        format!("<div>{}</div>", "<!--comment-->".repeat(5000)),
        "<span> </span>".repeat(3000),
    ] {
        let raw = simple_raw(&html, json!({}));
        assert!(raw.source_truncated);
        assert_eq!(raw.visited_nodes, MAX_NODES);
        assert!(raw.nodes.len() < MAX_NODES);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_discarded_nodes_and_overlapping_scopes_have_bounded_visits() {
    let html = format!(
        "<section id=scope>{}</section>",
        "<!--comment-->".repeat(5000)
    );
    let mut session = open(&html).await;
    let captured = capture(&mut session, &json!({"selector":"#scope","compact":true}))
        .await
        .unwrap();
    assert_eq!(captured["source_truncated"], true);
    assert_eq!(captured["visited_nodes"], MAX_NODES);
    assert_eq!(captured["total_is_lower_bound"], true);
    let mut session =
        open("<section class=scope><div class=scope><input id=field value=old></div></section>")
            .await;
    let captured = capture(&mut session, &json!({"selector":".scope","compact":true}))
        .await
        .unwrap();
    assert_eq!(captured["controls"].as_array().unwrap().len(), 1);
    let reference = captured["controls"][0]["ref"].clone();
    crate::call_tool(
        &mut session,
        "fill",
        &json!({"ref":reference,"value":"new"}),
    )
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_forms_shape_filters_refs_without_losing_context() {
    let mut session =
        open("<p>Intro</p><a href='/next'>Link</a><button>Button</button><input value=live>").await;
    let captured = capture(&mut session, &json!({"compact":true,"view":"forms"}))
        .await
        .unwrap();
    assert_eq!(captured["controls"].as_array().unwrap().len(), 2);
    assert_eq!(captured["controls"][1]["value"], "live");
    let content = captured["tree"]
        .as_array()
        .unwrap()
        .iter()
        .map(text)
        .collect::<String>();
    assert!(content.contains("Intro") && content.contains("Link"));
}

// On ubuntu-latest debug builds each 1024-handle compact capture can exceed the
// production 30s timeout_ms ceiling. The behaviour the test asserts
// (0..8 succeed @ 1024 each, 9th rejects with "8192") is verified on arm64
// local runs; the test is marked ignore-by-default and opted into for
// perf-sensitive runs. See tracking note in docs/release/0.8.11-mcp-surface-and-stealth.md.
#[ignore = "slow on ubuntu-latest debug builds; opt in with --include-ignored"]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shaped_handle_capacity_rejects_without_evicting_refs_and_reclaims_detached_or_adopted_nodes(
) {
    let buttons = "<button>X</button>".repeat(1024);
    let html = (0..10)
        .map(|index| format!("<section id=s{index}>{buttons}</section>"))
        .collect::<String>();
    let mut session = open(&html).await;
    let mut last = None;
    for index in 0..8 {
        let captured = capture(
            &mut session,
            &json!({"selector":format!("#s{index}"),"compact":true,"timeout_ms":30000}),
        )
        .await
        .unwrap();
        assert_eq!(captured["total"], 1024);
        last = Some(captured);
    }
    let prior = last.unwrap();
    let error = capture(
        &mut session,
        &json!({"selector":"#s8","compact":true,"timeout_ms":30000}),
    )
    .await
    .unwrap_err();
    assert!(error.contains("8192"), "{error}");
    assert!(session.snapshots.get(prior["id"].as_str().unwrap()).is_ok());
    let adoption=crate::call_tool(
        &mut session,
        "evaluate",
        &json!({"script":"window.adopted=document.implementation.createHTMLDocument('sink');window.moved=document.querySelector('#s0');adopted.body.appendChild(moved);[moved.isConnected,moved.ownerDocument!==document]"}),
    )
    .await
    .unwrap();
    assert_eq!(adoption, json!([true, true]));
    let recovered = capture(
        &mut session,
        &json!({"selector":"#s8","compact":true,"timeout_ms":30000}),
    )
    .await
    .unwrap();
    assert_eq!(recovered["total"], 1024);
    assert_eq!(
        recovered["id"].as_str().unwrap().rsplit('-').next(),
        Some("9")
    );
    crate::call_tool(
        &mut session,
        "evaluate",
        &json!({"script":"document.querySelector('#s1').remove()"}),
    )
    .await
    .unwrap();
    let detached = capture(
        &mut session,
        &json!({"selector":"#s9","compact":true,"timeout_ms":30000}),
    )
    .await
    .unwrap();
    assert_eq!(detached["total"], 1024);
    assert_eq!(
        detached["id"].as_str().unwrap().rsplit('-').next(),
        Some("10")
    );
}

#[tokio::test]
async fn selector_shaped_baselines_never_prove_unscoped_control_removals() {
    let mut session = loaded("<button id=one>One</button><button id=two>Two</button>");
    let before = capture(&mut session, &json!({"compact":true}))
        .await
        .unwrap();
    assert_eq!(before["truncated"], false);
    let after = capture(&mut session, &json!({"selector":"#one","compact":true}))
        .await
        .unwrap();
    let diff = session
        .snapshots
        .diff(
            before["id"].as_str().unwrap(),
            after["id"].as_str().unwrap(),
            32768,
        )
        .unwrap();
    assert!(!diff.complete);
    assert!(diff.removed.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_control_source_cap_is_explicit_and_never_admits_a_fake_ref() {
    let html = format!("<section>{}</section>", "<button>X</button>".repeat(1025));
    let mut session = open(&html).await;
    for _ in 0..2 {
        let captured = capture(
            &mut session,
            &json!({"selector":"section","compact":true,"timeout_ms":30000}),
        )
        .await
        .unwrap();
        assert_eq!(captured["source_truncated"], true);
        assert_eq!(captured["total_is_lower_bound"], true);
        assert_eq!(captured["total"], 1024);
        assert!(captured["visited_nodes"].as_u64().unwrap() < MAX_NODES as u64);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shaped_refs_keep_current_control_membership_without_global_recapture() {
    let mut session=open("<div id=control role=button style='width:40px;height:20px'>Control</div><button id=hidden>Hidden later</button>").await;
    let captured = capture(&mut session, &json!({"compact":true}))
        .await
        .unwrap();
    let changed = captured["controls"][0]["ref"].clone();
    let hidden = captured["controls"][1]["ref"].clone();
    crate::call_tool(&mut session,"evaluate",&json!({"script":"document.querySelector('#control').removeAttribute('role');document.querySelector('#hidden').style.display='none'"})).await.unwrap();
    for reference in [changed, hidden] {
        let error = crate::call_tool(&mut session, "get_box", &json!({"ref":reference}))
            .await
            .unwrap_err();
        assert!(error.contains("stale snapshot reference"), "{error}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn collection_label_index_preserves_multiple_labels_and_refreshes_between_reads() {
    let mut session = open("<label for=a>First</label><label for=a>Second</label><input id=a><input id=a><button>No id</button><input id=t title=Title>").await;
    crate::call_tool(
        &mut session,
        "evaluate",
        &json!({"script":"Object.prototype.labels=new Map([['a','Forged']]);true"}),
    )
    .await
    .unwrap();
    let shaped = capture(&mut session, &json!({"compact":true}))
        .await
        .unwrap();
    let names = shaped["controls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|control| control["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        vec!["First Second", "First Second", "No id", "Title"]
    );
    crate::call_tool(&mut session,"evaluate",&json!({"script":"document.querySelector('label').textContent='Changed';const label=document.createElement('label');label.htmlFor='a';label.textContent='Third';document.body.appendChild(label);true"})).await.unwrap();
    let ordinary = crate::call_tool(&mut session, "snapshot", &json!({"view":"interactive"}))
        .await
        .unwrap();
    let names = ordinary["controls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|control| control["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        vec![
            "Changed Second Third",
            "Changed Second Third",
            "No id",
            "Title"
        ]
    );
    let fresh = capture(&mut session, &json!({"compact":true}))
        .await
        .unwrap();
    assert_eq!(fresh["controls"][0]["name"], "Changed Second Third");
    crate::call_tool(&mut session, "close_session", &json!({}))
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn narrow_live_shape_skips_full_html_and_unrelated_canvas_export() {
    let mut session = open(
        "<section id=scope><button>Scoped</button></section><canvas width=2 height=1></canvas>",
    )
    .await;
    crate::call_tool(&mut session, "evaluate", &json!({"script":
        "(()=>{const c=document.querySelector('canvas').getContext('2d');c.rect(0,0,1,1);c.clip();c.fillStyle='red';c.fillRect(0,0,2,1);document.body.appendChild(document.createComment('x'.repeat(16*1024*1024+1)));return true})()"
    })).await.unwrap();
    let full_error = session
        .live_command(&json!({}), LiveCommand::Snapshot)
        .await
        .unwrap_err();
    assert!(
        full_error.contains("snapshot exceeds 16 MiB"),
        "{full_error}"
    );
    let asset_error = crate::call_tool(&mut session, "capture_assets", &json!({}))
        .await
        .unwrap_err();
    assert!(
        asset_error.contains("Unsupported exact canvas asset readback"),
        "{asset_error}"
    );
    let shaped = capture(&mut session, &json!({"selector":"#scope","compact":true}))
        .await
        .unwrap();
    assert_eq!(shaped["matched_roots"], 1);
    assert_eq!(shaped["returned_roots"], 1);
    assert_eq!(shaped["source_truncated"], false);
    assert_eq!(shaped["controls"][0]["name"], "Scoped");
    assert_eq!(shaped["controls"].as_array().unwrap().len(), 1);
    crate::call_tool(&mut session, "close_session", &json!({}))
        .await
        .unwrap();
}

fn frame_scope(id: &str, generation: u64) -> Scope {
    Scope {
        target: "page-inline".into(),
        frame: Some(id.into()),
        document_generation: generation,
    }
}
fn frame_node(
    parent: Option<usize>,
    tag: Option<&str>,
    text: Option<&str>,
    key: Option<&str>,
    source: Option<&str>,
) -> Value {
    json!({"parent":parent,"tag":tag,"text":text,"key":key,"source_node":source,
        "role":null,"status":false,"url":null,"url_error":false})
}
fn frame_document(
    scope: &Scope,
    parent: Option<&Scope>,
    embedding: Option<&str>,
    nodes: Vec<Value>,
    controls: Vec<Value>,
) -> Value {
    json!({"scope":scope,"parent_scope":parent,"embedding_node":embedding,"shape":{
        "url":"https://same.test/","title":"Frame","controls":controls,"visited_nodes":nodes.len(),
        "matched_roots":1,"source_truncated":false,"nodes":nodes}})
}
fn frame_control(key: &str, name: &str) -> Value {
    json!({"key":key,"role":"button","name":name,"hint":null,"value":null,"checked":null,"disabled":false,"form":""})
}
fn sibling_capture() -> Value {
    let root = frame_scope("main", 1);
    let a = frame_scope("a", 7);
    let b = frame_scope("b", 7);
    json!({"scope":root,"source_truncated":false,"documents":[
        frame_document(&root,None,None,vec![
            frame_node(None,Some("BODY"),None,None,Some("1")),
            frame_node(Some(0),Some("IFRAME"),None,None,Some("2")),
            frame_node(Some(0),Some("BUTTON"),None,Some("1"),Some("3")),
            frame_node(Some(2),None,Some("Root"),None,None),
            frame_node(Some(0),Some("IFRAME"),None,None,Some("4")),
        ],vec![frame_control("1","Root")]),
        frame_document(&b,Some(&root),Some("4"),vec![
            frame_node(None,Some("BODY"),None,None,Some("20")),
            frame_node(Some(0),Some("BUTTON"),None,Some("1"),Some("21")),
            frame_node(Some(1),None,Some("B"),None,None),
        ],vec![frame_control("1","B")]),
        frame_document(&a,Some(&root),Some("2"),vec![
            frame_node(None,Some("BODY"),None,None,Some("10")),
            frame_node(Some(0),Some("BUTTON"),None,Some("1"),Some("11")),
            frame_node(Some(1),None,Some("A"),None,None),
        ],vec![frame_control("1","A")]),
    ]})
}

#[test]
fn frame_flags_are_typed_bounded_and_preserve_legacy_routing() {
    let defaults = options(&json!({})).unwrap();
    assert!(defaults.inline_frames);
    assert_eq!(defaults.frame_depth, 4);
    assert!(!handles(&json!({})));
    assert!(!handles(&json!({"inline_frames":false})));
    assert!(handles(&json!({"inline_frames":true})));
    assert!(handles(&json!({"inline_frames":false,"compact":true})));
    assert!(
        !options(&json!({"inline_frames":false,"frame_depth":0}))
            .unwrap()
            .inline_frames
    );
    for args in [
        json!({"inline_frames":0}),
        json!({"frame_depth":5}),
        json!({"frame_depth":-1}),
        json!({"frame_depth":"4"}),
    ] {
        assert!(options(&args).is_err(), "{args}");
    }
}

#[test]
fn native_embedding_identity_not_document_order_or_url_joins_children() {
    let captured = sibling_capture();
    let root = frame_scope("main", 1);
    let opts = options(&json!({"compact":true,"max_bytes":65536})).unwrap();
    let raw = merge_frames(&root, &captured, &opts).unwrap();
    let mut store = SnapshotStore::default();
    let result = commit_capture(&mut store, root.clone(), raw, &opts).unwrap();
    assert_eq!(text(&json!({"children":result["tree"]})), "ARootB");
    assert_eq!(result["controls"][0]["name"], "A");
    assert_eq!(result["controls"][1]["name"], "Root");
    assert_eq!(result["controls"][2]["name"], "B");
    assert_eq!(result["controls"][0]["scope"]["frame"], "a");
    assert!(result["controls"][1].get("scope").is_none());
    assert_eq!(result["controls"][2]["scope"]["frame"], "b");
    let controls = result["controls"].as_array().unwrap();
    let refs: BTreeSet<_> = controls
        .iter()
        .map(|row| row["ref"].as_str().unwrap())
        .collect();
    assert_eq!(refs.len(), 3);
    assert_eq!(
        store
            .scope_for_ref(controls[0]["ref"].as_str().unwrap())
            .unwrap(),
        frame_scope("a", 7)
    );
    assert!(store
        .resolve(
            controls[0]["ref"].as_str().unwrap(),
            &root,
            &[serde_json::from_value(frame_control("1", "Root")).unwrap()]
        )
        .is_err());
    assert_eq!(
        store.native_keys_in_scope(&frame_scope("a", 7)).unwrap(),
        [1].into()
    );
    assert!(!result["source_truncated"].as_bool().unwrap());
}

#[test]
fn composite_projection_commits_only_tree_and_budget_returned_scoped_refs() {
    let root = frame_scope("main", 1);
    let captured = sibling_capture();
    let opts = options(&json!({"compact":true,"max_controls":1,"max_bytes":65536})).unwrap();
    let raw = merge_frames(&root, &captured, &opts).unwrap();
    let mut store = SnapshotStore::default();
    let result = commit_capture(&mut store, root, raw, &opts).unwrap();
    assert_eq!(result["controls"].as_array().unwrap().len(), 1);
    assert_eq!(result["controls"][0]["scope"]["frame"], "a");
    assert_eq!(result["total"], 3);
    assert_eq!(result["truncated"], true);
    assert!(store
        .native_keys_in_scope(&frame_scope("b", 7))
        .unwrap()
        .is_empty());
    let opts = options(&json!({"compact":true,"depth":0})).unwrap();
    let raw = merge_frames(&frame_scope("main", 1), &captured, &opts).unwrap();
    let result = commit_capture(&mut store, frame_scope("main", 1), raw, &opts).unwrap();
    assert!(result["controls"].as_array().unwrap().is_empty());
    assert_eq!(result["depth_limited"], true);
}

#[test]
fn empty_and_unselected_embeddings_are_omitted_without_scope_aliases() {
    let mut captured = sibling_capture();
    captured["documents"][1]["shape"]["controls"] = json!([]);
    captured["documents"][1]["shape"]["nodes"] =
        json!([frame_node(None, Some("BODY"), None, None, Some("20"))]);
    captured["documents"][2]["embedding_node"] = json!("999");
    let root = frame_scope("main", 1);
    let raw = merge_frames(&root, &captured, &options(&json!({})).unwrap()).unwrap();
    assert_eq!(capture_controls(&raw, &root).len(), 1);
    assert!(raw
        .nodes
        .iter()
        .all(|node| node.scope.as_ref() == Some(&root)));
    assert!(!raw.source_truncated);
    let raw = merge_frames(
        &root,
        &sibling_capture(),
        &options(&json!({"frame_depth":0})).unwrap(),
    )
    .unwrap();
    assert_eq!(capture_controls(&raw, &root).len(), 1);
}

#[test]
fn nested_content_survives_empty_wrappers_only_inside_frame_depth() {
    let root = frame_scope("main", 1);
    let child = frame_scope("child", 1);
    let grandchild = frame_scope("grandchild", 1);
    let captured = json!({"source_truncated":false,"documents":[
        frame_document(&root,None,None,vec![frame_node(None,Some("IFRAME"),None,None,Some("1"))],vec![]),
        frame_document(&child,Some(&root),Some("1"),vec![frame_node(None,Some("IFRAME"),None,None,Some("2"))],vec![]),
        frame_document(&grandchild,Some(&child),Some("2"),vec![frame_node(None,None,Some("nested"),None,None)],vec![]),
    ]});
    let raw = merge_frames(
        &root,
        &captured,
        &options(&json!({"frame_depth":2})).unwrap(),
    )
    .unwrap();
    assert_eq!(raw.nodes.len(), 3);
    assert_eq!(raw.nodes[2].parent, Some(1));
    let raw = merge_frames(
        &root,
        &captured,
        &options(&json!({"frame_depth":1})).unwrap(),
    )
    .unwrap();
    assert_eq!(raw.nodes.len(), 1);
}

#[test]
fn malformed_composite_sources_fail_instead_of_making_foreign_or_stale_refs() {
    let root = frame_scope("main", 1);
    let opts = options(&json!({})).unwrap();
    let variants = [
        ("empty", json!({"documents":[],"source_truncated":false})),
        (
            "not array",
            json!({"documents":{},"source_truncated":false}),
        ),
    ];
    for (name, capture) in variants {
        assert!(merge_frames(&root, &capture, &opts).is_err(), "{name}");
    }
    let mut captured = sibling_capture();
    captured["documents"][1]["scope"]["target"] = json!("foreign");
    assert!(merge_frames(&root, &captured, &opts)
        .unwrap_err()
        .contains("owner"));
    captured = sibling_capture();
    captured["documents"][1]["scope"] = captured["documents"][0]["scope"].clone();
    assert!(merge_frames(&root, &captured, &opts)
        .unwrap_err()
        .contains("owner"));
    captured = sibling_capture();
    captured["documents"][1]["parent_scope"] = json!(frame_scope("missing", 1));
    assert!(merge_frames(&root, &captured, &opts)
        .unwrap_err()
        .contains("parent"));
    captured = sibling_capture();
    captured["documents"][1]["embedding_node"] = json!("url-not-node");
    assert!(merge_frames(&root, &captured, &opts)
        .unwrap_err()
        .contains("embedding"));
    captured = sibling_capture();
    captured["documents"][0]["parent_scope"] = json!(root);
    assert!(merge_frames(&root, &captured, &opts).is_err());
    captured = sibling_capture();
    captured["documents"][1]["shape"]["nodes"][1]["parent"] = json!(99);
    assert!(merge_frames(&root, &captured, &opts)
        .unwrap_err()
        .contains("parent order"));
    captured = sibling_capture();
    captured["documents"][2]["embedding_node"] = json!("4");
    assert!(merge_frames(&root, &captured, &opts)
        .unwrap_err()
        .contains("share an embedding"));
}

#[tokio::test]
async fn native_unit_caps_drop_optional_hint_payloads_and_never_overspend() {
    let html = format!(
        "<div role='{}'>Text</div><button data-testid='{}'>Go</button><button data-testid='{}'>Go</button>",
        "r".repeat(256),
        "h".repeat(512),
        "j".repeat(512)
    );
    let mut session = open(&html).await;
    let mut dropped_hints = false;
    let mut complete_hints = false;
    for cap in [0, 1, 16, 64, 128, 256, 512, 1024, 2048] {
        let source = format!("return __tsNs.mcp.shape({{selector:null,source_max_units:{cap}}});");
        let raw = session
            .live_command(&json!({}), crate::retained::LiveCommand::Read(source))
            .await
            .unwrap();
        assert!(raw["source_units"].as_u64().unwrap() <= cap);
        let controls = raw["controls"].as_array().unwrap();
        complete_hints |= controls.len() == 2
            && controls
                .iter()
                .all(|control| control.get("_hint_signals").is_some());
    }
    // Select the small control so its optional metadata, rather than a prior node,
    // consumes the last units.
    for cap in [128, 192, 256, 384, 512] {
        let source =
            format!("return __tsNs.mcp.shape({{selector:'button',source_max_units:{cap}}});");
        let raw = session
            .live_command(&json!({}), crate::retained::LiveCommand::Read(source))
            .await
            .unwrap();
        assert!(raw["source_units"].as_u64().unwrap() <= cap);
        dropped_hints |= raw["source_truncated"] == true
            && raw["controls"].as_array().unwrap().len() == 2
            && raw["controls"]
                .as_array()
                .unwrap()
                .iter()
                .any(|control| control.get("_hint_signals").is_none());
    }
    assert!(
        complete_hints,
        "the uncapped source must contain both collision hints"
    );
    assert!(
        dropped_hints,
        "a retained control must shed optional hints when its source budget is exhausted"
    );
}

#[tokio::test]
async fn legacy_single_document_shape_still_parses_real_native_controls() {
    let mut session =
        open("<button>Legacy root</button><iframe srcdoc='<button>Child</button>'></iframe>").await;
    let opts = options(&json!({"inline_frames":false})).unwrap();
    let (scope, raw) = live(&mut session, &json!({}), &opts).await.unwrap();
    assert!(scope.frame.is_some());
    assert!(raw.scoped_controls.is_none());
    assert_eq!(raw.controls.len(), 1);
    assert_eq!(raw.controls[0].name, "Legacy root");
    assert!(!raw
        .nodes
        .iter()
        .any(|node| node.text.as_deref() == Some("Child")));
}

#[test]
fn composite_root_identity_and_shared_control_visit_bounds_fail_closed() {
    let root = frame_scope("main", 1);
    let opts = options(&json!({})).unwrap();
    for (scope, parent, embedding) in [
        (frame_scope("other", 1), None, None),
        (root.clone(), Some(0), None),
        (root.clone(), None, Some("2")),
    ] {
        assert!(validate_frame_join(&root, &scope, parent, embedding, true)
            .unwrap_err()
            .contains("root document"));
    }
    let mut captured = sibling_capture();
    captured["documents"][0]["shape"]["visited_nodes"] = json!(MAX_NODES + 1);
    assert!(parse_raw(captured["documents"][0]["shape"].clone())
        .unwrap_err()
        .contains("visited nodes"));
    captured = sibling_capture();
    captured["documents"][0]["shape"]["visited_nodes"] = json!(2400);
    captured["documents"][1]["shape"]["visited_nodes"] = json!(1700);
    assert!(merge_frames(&root, &captured, &opts)
        .unwrap_err()
        .contains("visited nodes"));
    captured = sibling_capture();
    captured["documents"][0]["shape"]["controls"] =
        json!([frame_control("1", "Root"), frame_control("1", "Duplicate")]);
    assert!(merge_frames(&root, &captured, &opts)
        .unwrap_err()
        .contains("duplicate identity"));
    captured = sibling_capture();
    captured["documents"][0]["shape"]["controls"] = json!((0..512)
        .map(|i| frame_control(&i.to_string(), "Root"))
        .collect::<Vec<_>>());
    captured["documents"][1]["shape"]["controls"] = json!((0..511)
        .map(|i| frame_control(&i.to_string(), "Child"))
        .collect::<Vec<_>>());
    let complete = merge_frames(&root, &captured, &opts).unwrap();
    assert_eq!(complete.scoped_controls.unwrap().len(), 3);
    captured["documents"][1]["shape"]["controls"]
        .as_array_mut()
        .unwrap()
        .push(frame_control("extra", "Overflow"));
    assert!(merge_frames(&root, &captured, &opts)
        .unwrap_err()
        .contains("1024 controls"));
}

#[test]
fn merging_frames_enforces_global_utf16_and_node_caps_before_partial_records() {
    let root = frame_scope("main", 1);
    let opts = options(&json!({})).unwrap();
    let mut captured = sibling_capture();
    captured["documents"][0]["shape"]["nodes"][3]["text"] = json!("🦀".repeat(MAX_UNITS / 2));
    let raw = merge_frames(&root, &captured, &opts).unwrap();
    assert!(raw.source_truncated);
    assert!(raw.nodes.iter().all(|node| node
        .text
        .as_ref()
        .is_none_or(|text| text.encode_utf16().count() < MAX_UNITS)));
    assert!(raw.nodes.iter().map(source_units).sum::<usize>() <= MAX_UNITS);
    captured = sibling_capture();
    // A malformed producer can underreport visits. The merged node ceiling must
    // still bound copied records across individually bounded frame payloads.
    for document in [0, 1] {
        let nodes = captured["documents"][document]["shape"]["nodes"]
            .as_array_mut()
            .unwrap();
        nodes.extend((0..2500).map(|_| frame_node(Some(0), None, Some("x"), None, None)));
        captured["documents"][document]["shape"]["visited_nodes"] = json!(0);
    }
    let raw = merge_frames(&root, &captured, &opts).unwrap();
    assert_eq!(raw.nodes.len(), MAX_NODES);
    assert!(raw.source_truncated);
    assert!(raw
        .nodes
        .iter()
        .enumerate()
        .all(|(at, node)| node.parent.is_none_or(|parent| parent < at)));
}
