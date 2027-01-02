use super::*;

#[test]
fn inspection_arguments_cover_locator_and_property_edges() {
    assert!(handles("get_box"));
    assert!(handles("get_styles"));
    assert!(!handles("html"));
    assert_eq!(
        locator(&json!({"selector":"#x"})).unwrap(),
        json!({"selector":"#x"})
    );
    for id in [1, u32::MAX as u64] {
        assert_eq!(
            locator(&json!({"handle":id})).unwrap(),
            json!({"handle":id})
        );
    }
    for args in [
        json!({}),
        json!({"selector":""}),
        json!({"selector":3}),
        json!({"handle":0}),
        json!({"handle":-1}),
        json!({"handle":u32::MAX as u64+1}),
        json!({"handle":"1"}),
        json!({"handle":1.5}),
        json!({"handle":null}),
        json!({"selector":"x","handle":1}),
    ] {
        assert!(locator(&args).is_err(), "{args}");
    }
    assert_eq!(properties(&json!({})).unwrap(), Value::Null);
    for list in [
        json!([]),
        json!(["color", "--x"]),
        json!(vec!["x"; 128]),
        json!(["x".repeat(256)]),
        json!(["é".repeat(128)]),
    ] {
        assert_eq!(properties(&json!({"properties":list})).unwrap(), list);
    }
    for list in [
        json!(false),
        json!(vec!["x"; 129]),
        json!([3]),
        json!([""]),
        json!(["x".repeat(257)]),
        json!(["é".repeat(129)]),
    ] {
        assert!(properties(&json!({"properties":list})).is_err());
    }
    assert!(source("get_styles", &json!({"selector":"x","properties":false})).is_err());
    assert!(source("get_box", &json!({})).is_err());
    assert_eq!(
        source(
            "get_styles",
            &json!({"selector":"x'\\y","properties":["color"]})
        )
        .unwrap(),
        "return __tsNs.mcp.inspect({\"selector\":\"x'\\\\y\"},\"get_styles\",[\"color\"]);"
    );
    assert!(source("get_box", &json!({"selector":"x"}))
        .unwrap()
        .ends_with(",null);"));
}

#[test]
fn inspection_schemas_are_advertised_with_exclusive_locators() {
    let mut list = Vec::new();
    schemas(&mut list);
    assert_eq!(list.len(), 2);
    for tool in &list {
        assert_eq!(
            tool["inputSchema"]["oneOf"],
            json!([{"required":["selector"]},{"required":["ref"]}])
        );
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    }
    assert!(list[0]["inputSchema"]["properties"]
        .get("properties")
        .is_none());
    assert_eq!(
        list[1]["inputSchema"]["properties"]["properties"]["maxItems"],
        128
    );
    let advertised = crate::tools();
    assert!(advertised["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| tool["name"] == "get_box"));
}

async fn call(session: &mut Session, name: &str, args: Value) -> Value {
    crate::call_tool(session, name, &args)
        .await
        .unwrap_or_else(|error| panic!("{name}({args}) failed: {error}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inspection_reads_real_geometry_styles_refs_and_mutations() {
    let mut session = Session::new();
    assert!(
        crate::call_tool(&mut session, "get_box", &json!({"selector":"x"}))
            .await
            .unwrap_err()
            .contains("create_page")
    );
    call(&mut session,"create_page",json!({"url":"https://example.test/","html":"<style>body{margin:0}button{padding:0;border:0;box-sizing:content-box;position:absolute;left:12px;top:23px;width:40px;height:20px;color:rgb(1,2,3);--test:hello}#hidden{display:none}</style><button id=x>Go</button><button id=hidden>Hidden</button>"})).await;
    let rect = call(&mut session, "get_box", json!({"selector":"#x"})).await;
    assert_eq!(
        rect,
        json!({"x":12,"y":23,"width":40,"height":20,"top":23,"right":52,"bottom":43,"left":12})
    );
    let css = call(
        &mut session,
        "get_styles",
        json!({"selector":"#x","properties":["color","width","--test","unknown-prop","opacity"]}),
    )
    .await;
    assert_eq!(
        css,
        json!({"color":"rgb(1, 2, 3)","width":"40px","--test":"hello","unknown-prop":"","opacity":"1"})
    );
    assert_eq!(
        call(
            &mut session,
            "get_styles",
            json!({"selector":"#x","properties":[]})
        )
        .await,
        json!({})
    );
    let all = call(&mut session, "get_styles", json!({"selector":"#x"})).await;
    assert_eq!(all["color"], css["color"]);
    assert_eq!(
        call(&mut session, "get_box", json!({"selector":"#hidden"})).await["width"],
        0
    );
    for name in ["get_box", "get_styles"] {
        assert_eq!(
            call(&mut session, name, json!({"selector":"#missing"})).await,
            Value::Null
        );
        assert!(
            crate::call_tool(&mut session, name, &json!({"selector":"["}))
                .await
                .is_err()
        );
    }
    let snapshot = call(&mut session, "snapshot", json!({"view":"interactive"})).await;
    let reference = &snapshot["controls"][0]["ref"];
    assert_eq!(
        call(&mut session, "get_box", json!({"ref":reference})).await,
        rect
    );
    assert_eq!(
        call(
            &mut session,
            "get_styles",
            json!({"ref":reference,"properties":["color"]})
        )
        .await["color"],
        css["color"]
    );
    call(&mut session,"evaluate",json!({"script":"document.querySelector('#x').style.left='50px';window.getComputedStyle=()=>{throw Error('guest')};Element.prototype.getBoundingClientRect=()=>{throw Error('guest')};Document.prototype.querySelector=()=>{throw Error('guest')};CSSStyleDeclaration.prototype.getPropertyValue=()=>{throw Error('guest')};Object.defineProperty(NodeList.prototype,'length',{get(){throw Error('guest list')}});NodeList.prototype.item=()=>{throw Error('guest item')};Object.defineProperty(DOMRectReadOnly.prototype,'x',{get(){throw Error('guest')}});Object.defineProperty(DOMRect.prototype,'x',{get(){throw Error('guest')}});for(const p of [DOMRect.prototype,DOMRectReadOnly.prototype])for(const k of ['width','height'])Object.defineProperty(p,k,{get(){throw Error('guest box')}});Object.defineProperty(CSSStyleDeclaration.prototype,'visibility',{get(){throw Error('guest visibility')}});0;"})).await;
    assert_eq!(
        call(&mut session, "get_box", json!({"selector":"#x"})).await["x"],
        50
    );
    assert_eq!(
        call(&mut session, "get_box", json!({"ref":reference})).await["x"],
        50
    );
    assert_eq!(
        call(
            &mut session,
            "get_styles",
            json!({"ref":reference,"properties":["color"]})
        )
        .await["color"],
        css["color"]
    );

    assert_eq!(
        call(
            &mut session,
            "get_styles",
            json!({"selector":"#x","properties":["color"]})
        )
        .await["color"],
        css["color"]
    );
    call(&mut session, "close_session", json!({})).await;
    assert!(
        crate::call_tool(&mut session, "get_styles", &json!({"selector":"#x"}))
            .await
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inspection_rejects_stale_refs_and_frame_identity() {
    let mut session = Session::new();
    let opened=call(&mut session,"create_page",json!({"url":"https://example.test/","html":"<button id=x>Main</button><iframe srcdoc=\"<button style='width:33px'>Child</button>\"></iframe>"})).await;
    let frame = opened["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["main"] == false)
        .unwrap()["id"]
        .clone();
    assert_eq!(
        call(
            &mut session,
            "get_box",
            json!({"selector":"button","frame":frame})
        )
        .await["width"],
        33
    );
    let child_snapshot = call(
        &mut session,
        "snapshot",
        json!({"view":"interactive","frame":frame}),
    )
    .await;
    let child_ref = child_snapshot["controls"][0]["ref"].clone();
    assert_eq!(
        call(&mut session, "get_box", json!({"ref":child_ref})).await["width"],
        33
    );
    assert!(crate::call_tool(
        &mut session,
        "get_box",
        &json!({"ref":child_ref,"frame":"foreign"})
    )
    .await
    .unwrap_err()
    .contains("conflicts"));
    for args in [
        json!({"selector":"button","frame":"foreign"}),
        json!({"selector":"button","document_generation":999}),
        json!({"selector":"button","timeout_ms":0}),
    ] {
        assert!(crate::call_tool(&mut session, "get_box", &args)
            .await
            .is_err());
    }
    let snapshot = call(&mut session, "snapshot", json!({"view":"interactive"})).await;
    let reference = snapshot["controls"][0]["ref"].clone();
    call(
        &mut session,
        "evaluate",
        json!({"script":"document.querySelector('#x').remove()"}),
    )
    .await;
    assert!(
        crate::call_tool(&mut session, "get_box", &json!({"ref":reference}))
            .await
            .unwrap_err()
            .contains("stale")
    );
    call(&mut session, "close_session", json!({})).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inspection_refs_ignore_inherited_locators_and_bound_native_css_text() {
    let mut session = Session::new();
    call(&mut session,"create_page",json!({"url":"https://example.test/","html":"<style>button{padding:0;border:0;position:absolute;top:7px;width:40px;height:20px}#x{left:5px}#decoy{left:100px}</style><button id=x>Original</button><button id=decoy>Decoy</button>"})).await;
    let snapshot = call(&mut session, "snapshot", json!({"view":"interactive"})).await;
    let reference = &snapshot["controls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|control| control["name"] == "Original")
        .unwrap()["ref"];
    call(
        &mut session,
        "evaluate",
        json!({"script":"Object.prototype.selector='#decoy';true"}),
    )
    .await;
    assert_eq!(
        call(&mut session, "get_box", json!({"ref":reference})).await["x"],
        5
    );
    call(&mut session,"evaluate",json!({"script":"delete Object.prototype.selector;document.querySelector('#x').style.setProperty('--large','x'.repeat(65529));true"})).await;
    let css = call(
        &mut session,
        "get_styles",
        json!({"selector":"#x","properties":["--large"]}),
    )
    .await;
    assert_eq!(css["--large"].as_str().unwrap().len(), 65529);
    assert!(
        crate::call_tool(&mut session, "get_styles", &json!({"selector":"#x"}))
            .await
            .unwrap_err()
            .contains("65536")
    );
    call(&mut session,"evaluate",json!({"script":"document.querySelector('#x').style.setProperty('--large','x'.repeat(65530));window.Error=()=>{throw 'guest Error called'};true"})).await;
    assert!(crate::call_tool(
        &mut session,
        "get_styles",
        &json!({"selector":"#x","properties":["--large"]})
    )
    .await
    .unwrap_err()
    .contains("65536"));
    call(&mut session, "close_session", json!({})).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inspection_rechecks_physical_document_after_a_handle_was_resolved() {
    let mut session = Session::new();
    call(&mut session,"create_page",json!({"url":"https://example.test/","html":"<button id=x>Move</button><iframe srcdoc='<p>child</p>'></iframe>"})).await;
    let snapshot = call(&mut session, "snapshot", json!({"view":"interactive"})).await;
    let reference = &snapshot["controls"][0]["ref"];
    let resolved = crate::snapshot_tools::resolve_args(&mut session, &json!({"ref":reference}))
        .await
        .unwrap();
    call(&mut session,"evaluate",json!({"script":"const child=document.querySelector('iframe').contentDocument;child.body.appendChild(child.adoptNode(document.querySelector('#x')));true"})).await;
    let error = crate::call_tool(&mut session, "get_box", &resolved)
        .await
        .unwrap_err();
    assert!(error.contains("another document"), "{error}");
    call(&mut session, "close_session", json!({})).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inspection_read_budget_includes_ready_work_and_rejects_late_native_result() {
    use crate::retained::{Address, LiveCommand};
    let mut session = Session::new();
    call(
        &mut session,
        "create_page",
        json!({"html":"<button id=x style='width:40px;padding:0;border:0'>Ready</button>"}),
    )
    .await;
    // A read progresses before running this seed; evaluate would drain its timer afterward.
    let seeded = session
        .live
        .as_ref()
        .unwrap()
        .command(Address::default(), LiveCommand::Read("window.readyRuns=0;setTimeout(()=>{window.readyRuns++;const until=Date.now()+45;while(Date.now()<until){}},15);return true;".into()), 1000)
        .await
        .unwrap();
    assert_eq!(seeded, json!(true));
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    // Use the real inspector after controlled native read work; no guest hook replacement.
    let inspect = source("get_box", &json!({"selector":"#x"})).unwrap();
    let read = format!("window.inspectionReadStarted=true;const until=Date.now()+55;while(Date.now()<until){{}};{inspect}");
    let result = session
        .live
        .as_ref()
        .unwrap()
        .command(Address::default(), LiveCommand::Read(read), 80)
        .await;
    assert!(
        result.is_err(),
        "late native inspection result was accepted: {result:?}"
    );
    assert_eq!(
        call(
            &mut session,
            "evaluate",
            json!({
                "script":"[window.readyRuns,window.inspectionReadStarted]"
            })
        )
        .await,
        json!([1, true])
    );
    assert_eq!(
        call(&mut session, "get_box", json!({"selector":"#x"})).await["width"],
        40
    );
    assert!(call(
        &mut session,
        "get_styles",
        json!({"selector":"#x","properties":["width"]})
    )
    .await["width"]
        .is_string());
    call(&mut session, "close_session", json!({})).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inspection_distinguishes_content_styles_from_border_boxes() {
    let mut session = Session::new();
    call(&mut session, "create_page", json!({"html":"<style>body{margin:0}button{position:absolute;left:10px;top:20px;box-sizing:content-box;width:24px;height:12px;padding:4px;border:4px solid black}</style><button id=box>Box</button>"})).await;
    let rect = call(&mut session, "get_box", json!({"selector":"#box"})).await;
    assert_eq!(
        rect,
        json!({"x":10,"y":20,"width":40,"height":28,"top":20,"right":50,"bottom":48,"left":10})
    );
    assert_eq!(
        call(
            &mut session,
            "get_styles",
            json!({"selector":"#box","properties":["width","height","box-sizing"]})
        )
        .await,
        json!({"width":"24px","height":"12px","box-sizing":"content-box"})
    );
    call(&mut session, "close_session", json!({})).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inspection_rejects_retired_frame_and_keeps_parent_usable() {
    let mut session = Session::new();
    let opened = call(&mut session, "create_page", json!({"url":"https://example.test/","html":r#"<button id=parent>Parent</button><iframe srcdoc="<button style='color:rgb(1,2,3)'>Child</button>"></iframe>"#})).await;
    let frame = opened["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["main"] == false)
        .unwrap()["id"]
        .clone();
    assert_eq!(
        call(
            &mut session,
            "get_styles",
            json!({"selector":"button","frame":frame,"properties":["color"]})
        )
        .await,
        json!({"color":"rgb(1, 2, 3)"})
    );
    call(
        &mut session,
        "evaluate",
        json!({"script":"document.querySelector('iframe').remove();true"}),
    )
    .await;
    for name in ["get_box", "get_styles"] {
        let result = crate::call_tool(
            &mut session,
            name,
            &json!({"selector":"button","frame":frame}),
        )
        .await;
        assert!(
            result.is_err(),
            "retired frame inspection succeeded: {name}: {result:?}"
        );
    }
    assert!(call(&mut session, "get_box", json!({"selector":"#parent"}))
        .await
        .is_object());
    call(&mut session, "close_session", json!({})).await;
}
