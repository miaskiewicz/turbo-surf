use serde_json::json;
use turbo_surf_render::PageSession;

#[tokio::test(flavor = "current_thread")]
async fn coordinate_mouse_hits_overlay_and_keeps_fractional_position() {
    let mut page=PageSession::open("<style>body{margin:0}button{position:absolute;left:0;top:0;width:100px;height:100px}#cover{z-index:2}</style><button id=under>under</button><button id=cover>cover</button>","https://input.test/","","",60000).await.unwrap();
    page.eval("globalThis.seen=[];document.addEventListener('pointermove',e=>seen.push([e.target.id,e.clientX,e.clientY,e.isTrusted]));document.elementFromPoint=()=>document.querySelector('#under')").await.unwrap();
    page.input(&json!([{"mouse":{"kind":"move","x":10.25,"y":20.75,"steps":1}}]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(seen)")
            .await
            .unwrap(),
        r#"[["cover",10.25,20.75,true]]"#
    );
}

#[tokio::test(flavor = "current_thread")]
async fn invalid_mouse_batch_has_no_partial_dispatch() {
    let mut page = PageSession::open("<body>point</body>", "https://input.test/", "", "", 60000)
        .await
        .unwrap();
    page.eval("globalThis.count=0;document.addEventListener('pointermove',()=>count++)")
        .await
        .unwrap();
    let error=page.input(&json!([{"mouse":{"kind":"move","x":10.0,"y":20.0,"steps":1}},{"mouse":{"kind":"move","x":20.0,"y":30.0,"steps":0}}])).await.unwrap_err();
    assert!(error.contains("steps"), "{error}");
    assert_eq!(
        page.eval("globalThis.__RESULT=String(count)")
            .await
            .unwrap(),
        "0"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn frame_mouse_converts_top_level_points_to_local_coordinates() {
    let mut page=PageSession::open("<style>body{margin:0}iframe{position:absolute;left:40px;top:60px;border:0;width:100px;height:100px}</style><iframe srcdoc='<style>body{margin:0}button{position:absolute;left:0;top:0;width:50px;height:50px}</style><button id=q>child</button>'></iframe>","https://input.test/","","",60000).await.unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let frame = page.documents(root).unwrap().remove(1);
    page.eval("const child=document.querySelector('iframe').contentWindow;child.seen=[];child.document.addEventListener('pointermove',e=>child.seen.push([e.target.id,e.clientX,e.clientY,e.isTrusted]))").await.unwrap();
    page.input_in_document(
        &frame,
        &json!([{"mouse":{"kind":"move","x":45.25,"y":65.75,"steps":1}}]),
    )
    .await
    .unwrap();
    assert_eq!(page.eval("globalThis.__RESULT=JSON.stringify(document.querySelector('iframe').contentWindow.seen)").await.unwrap(),r#"[["q",5.25,5.75,true]]"#);
}

#[tokio::test(flavor = "current_thread")]
async fn native_button_masks_chord_and_auxiliary_events_match_the_mouse_contract() {
    let page = PageSession::open(
        "<style>body{margin:0}button{width:100px;height:100px}</style><button id=q>button</button>",
        "https://input.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    check_native_button_masks_chord_and_auxiliary_events_match_the_mouse_contract(page).await;
}

fn check_native_button_masks_chord_and_auxiliary_events_match_the_mouse_contract(
    mut page: PageSession,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()>>> {
    Box::pin(async move {
        page.eval("globalThis.seen=[];for(const type of ['pointerdown','pointermove','pointerup','mousedown','mouseup','click','contextmenu','auxclick'])document.addEventListener(type,e=>seen.push([type,e.button,e.buttons,e.isTrusted]))").await.unwrap();
        page.input(&json!([{"mouse":{"kind":"move","x":10.25,"y":20.75}},{"mouse":{"kind":"down","button":"right"}},{"mouse":{"kind":"up","button":"right"}}])).await.unwrap();
        assert_eq!(
            page.eval("globalThis.__RESULT=JSON.stringify(seen.filter(e=>e[0]!=='pointermove'))")
                .await
                .unwrap(),
            r#"[["pointerdown",2,2,true],["mousedown",2,2,true],["contextmenu",2,2,true],["pointerup",2,0,true],["mouseup",2,0,true],["auxclick",2,0,true]]"#
        );
        page.eval("seen=[]").await.unwrap();
        page.input(&json!([{"mouse":{"kind":"down","button":"left"}},{"mouse":{"kind":"down","button":"right"}},{"mouse":{"kind":"up","button":"right"}},{"mouse":{"kind":"up","button":"left"}}])).await.unwrap();
        assert_eq!(page.eval("globalThis.__RESULT=JSON.stringify([seen.filter(e=>e[0]==='mousedown').map(e=>e[2]),seen.filter(e=>e[0]==='mouseup').map(e=>e[2]),seen.filter(e=>e[0]==='pointerdown').length,seen.filter(e=>e[0]==='pointerup').length])").await.unwrap(),"[[1,3],[1,0],1,1]");
        page.eval("seen=[]").await.unwrap();
        page.input(&json!([{"mouse":{"kind":"up","button":"left"}}]))
            .await
            .unwrap();
        assert_eq!(
            page.eval("globalThis.__RESULT=String(seen.some(e=>e[0]==='click'))")
                .await
                .unwrap(),
            "false"
        );
    })
}

#[tokio::test(flavor = "current_thread")]
async fn frame_boundary_handoff_matches_pinned_chrome156() {
    let mut page=PageSession::open("<style>body{margin:0}#parent{position:absolute;left:0;top:0;width:50px;height:50px}iframe{position:absolute;left:100px;top:100px;width:100px;height:100px;border:0}</style><button id=parent>parent</button><iframe id=frame srcdoc='<style>body{margin:0}button{width:100px;height:100px}</style><button id=child>child</button>'></iframe>","https://input.test/","","",60000).await.unwrap();
    page.eval("const frame=document.querySelector('iframe');globalThis.seen=[];for(const [realm,node] of [['parent',document.querySelector('#parent')],['parent',frame],['child',frame.contentDocument.querySelector('#child')]])for(const type of ['pointerover','pointerout','pointerenter','pointerleave','pointermove','mouseover','mouseout','mouseenter','mouseleave','mousemove','pointerdown','pointerup','mousedown','mouseup','click'])node.addEventListener(type,e=>seen.push([realm,e.type,e.target.id,e.relatedTarget?.id??null,e.clientX,e.clientY,e.buttons,e.isTrusted]));").await.unwrap();
    for (x, y) in [(20., 20.), (120., 120.), (30., 30.)] {
        page.input(&json!([{"mouse":{"kind":"move","x":x,"y":y}}]))
            .await
            .unwrap();
    }
    let observed: serde_json::Value = serde_json::from_str(
        &page
            .eval("globalThis.__RESULT=JSON.stringify(seen)")
            .await
            .unwrap(),
    )
    .unwrap();
    let control: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/input-frame-chrome156.json")).unwrap();
    assert_eq!(observed, control["trace"]);
}

#[tokio::test(flavor = "current_thread")]
async fn frame_capture_handoff_matches_pinned_chrome156() {
    let mut page=PageSession::open("<style>body{margin:0}#parent{position:absolute;left:0;top:0;width:50px;height:50px}iframe{position:absolute;left:100px;top:100px;width:100px;height:100px;border:0}</style><button id=parent>parent</button><iframe id=frame srcdoc='<style>body{margin:0}button{width:100px;height:100px}</style><button id=child>child</button>'></iframe>","https://input.test/","","",60000).await.unwrap();
    page.eval("const frame=document.querySelector('iframe');globalThis.seen=[];for(const [realm,node] of [['parent',document.querySelector('#parent')],['parent',frame],['child',frame.contentDocument.querySelector('#child')]])for(const type of ['pointerover','pointerout','pointerenter','pointerleave','pointermove','mouseover','mouseout','mouseenter','mouseleave','mousemove','pointerdown','pointerup','mousedown','mouseup','click','gotpointercapture','lostpointercapture'])node.addEventListener(type,e=>seen.push([realm,e.type,e.target.id,e.relatedTarget?.id??null,e.clientX,e.clientY,e.buttons,e.isTrusted]));frame.contentDocument.querySelector('#child').addEventListener('pointerdown',e=>e.target.setPointerCapture(e.pointerId));").await.unwrap();
    for command in [
        json!({"kind":"move","x":120.,"y":120.}),
        json!({"kind":"down","button":"left"}),
        json!({"kind":"move","x":121.,"y":121.}),
        json!({"kind":"move","x":30.,"y":30.}),
        json!({"kind":"up","button":"left"}),
        json!({"kind":"move","x":31.,"y":31.}),
    ] {
        page.input(&json!([{"mouse":command}])).await.unwrap();
    }
    let observed: serde_json::Value = serde_json::from_str(
        &page
            .eval("globalThis.__RESULT=JSON.stringify(seen)")
            .await
            .unwrap(),
    )
    .unwrap();
    let control: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/input-frame-capture-chrome156.json")).unwrap();
    assert_eq!(observed, control["trace"]);
}

#[tokio::test(flavor = "current_thread")]
async fn bounded_click_and_interpolation_preserve_counts_modifiers_and_endpoint() {
    let mut page = PageSession::open(
        "<style>body{margin:0}button{width:100px;height:100px}</style><button id=q>button</button>",
        "https://input.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    page.initialize_cursor(root, 0., 0.).unwrap();
    page.eval("globalThis.moves=[];globalThis.clicks=[];document.addEventListener('pointermove',e=>moves.push([e.clientX,e.clientY,e.shiftKey]));for(const type of ['click','dblclick'])document.addEventListener(type,e=>clicks.push([type,e.detail,e.ctrlKey,e.altKey,e.metaKey,e.shiftKey]))").await.unwrap();
    page.input(&json!([{"mouse":{"kind":"click","x":12.25,"y":24.75,"steps":2,"click_count":3,"delay_ms":0,"modifiers":["Control","Alt","Meta","Shift"]}}])).await.unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(moves)")
            .await
            .unwrap(),
        "[[6.125,12.375,true],[12.25,24.75,true]]"
    );
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(clicks)")
            .await
            .unwrap(),
        r#"[["click",1,true,true,true,true],["click",2,true,true,true,true],["dblclick",2,true,true,true,true],["click",3,true,true,true,true]]"#
    );
    page.input(&json!([{"mouse":{"kind":"move","x":13.25,"y":25.75}}]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(moves.at(-1))")
            .await
            .unwrap(),
        "[13.25,25.75,false]"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn failed_action_releases_child_capture_and_held_buttons_without_fake_up() {
    let mut page=PageSession::open("<style>body{margin:0}iframe{position:absolute;left:100px;top:100px;width:100px;height:100px;border:0}</style><iframe srcdoc='<style>body{margin:0}button{width:100px;height:100px}</style><button id=q>child</button>'></iframe>","https://input.test/","","",60000).await.unwrap();
    page.eval("const child=document.querySelector('iframe').contentWindow;child.ups=0;child.moves=[];const q=child.document.querySelector('#q');q.addEventListener('pointerdown',e=>q.setPointerCapture(e.pointerId));q.addEventListener('pointerup',()=>child.ups++);q.addEventListener('pointermove',e=>child.moves.push(e.buttons));").await.unwrap();
    let error=page.input(&json!([{"mouse":{"kind":"move","x":120.,"y":120.}},{"mouse":{"kind":"down"}},{"focus":"#absent"}])).await.unwrap_err();
    assert!(error.contains("Missing input selector"), "{error}");
    assert_eq!(page.eval("globalThis.__RESULT=JSON.stringify([document.querySelector('iframe').contentWindow.ups,document.querySelector('iframe').contentDocument.querySelector('#q').hasPointerCapture(1)])").await.unwrap(),"[0,false]");
    page.input(&json!([{"mouse":{"kind":"move","x":121.,"y":121.}}]))
        .await
        .unwrap();
    assert_eq!(page.eval("globalThis.__RESULT=JSON.stringify(document.querySelector('iframe').contentWindow.moves)").await.unwrap(),"[0,0]");
}

#[tokio::test(flavor = "current_thread")]
async fn cross_origin_input_uses_native_owner_without_parent_dom_access() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(10)))
            .unwrap();
        let mut bytes = [0; 4096];
        let count = stream.read(&mut bytes).unwrap();
        assert!(std::str::from_utf8(&bytes[..count])
            .unwrap()
            .starts_with("GET /child HTTP/1.1"));
        let body="<!doctype html><style>body{margin:0}button{width:100px;height:100px}</style><button id=q>cross</button><script>globalThis.seen=[];document.addEventListener('pointermove',e=>seen.push([e.target.id,e.clientX,e.clientY,e.isTrusted]));</script>";
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
    });
    let html=format!("<style>body{{margin:0}}iframe{{position:absolute;left:40px;top:60px;border:0;width:100px;height:100px}}</style><iframe src='http://127.0.0.1:{port}/child'></iframe>");
    let mut page = PageSession::open(
        &html,
        &format!("http://localhost:{port}/root"),
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    server.join().unwrap();
    assert_eq!(
        page.eval(
            "globalThis.__RESULT=String(document.querySelector('iframe').contentDocument===null)"
        )
        .await
        .unwrap(),
        "true"
    );
    let root = page.auxiliary_root_id().unwrap();
    let frame = page.documents(root).unwrap().remove(1);
    page.input_in_document(
        &frame,
        &json!([{"mouse":{"kind":"move","x":45.25,"y":65.75}}]),
    )
    .await
    .unwrap();
    assert_eq!(
        page.read_in_document(&frame, "return globalThis.seen;")
            .unwrap(),
        r#"[["q",5.25,5.75,true]]"#
    );
}

fn attribute(html: &str) -> String {
    html.replace('&', "&amp;").replace('"', "&quot;")
}

#[tokio::test(flavor = "current_thread")]
async fn nested_frame_coordinates_include_scroll_and_admitted_affine_transforms() {
    let inner="<style>body{margin:0}button{width:30px;height:30px}</style><button id=q>nested</button><script>globalThis.seen=[];document.addEventListener('pointermove',e=>seen.push([e.clientX,e.clientY,e.isTrusted]));</script>";
    let outer=format!("<style>body{{margin:0}}iframe{{position:absolute;left:10px;top:20px;border:0;width:40px;height:40px;transform:scale(2);transform-origin:0 0}}</style><iframe srcdoc=\"{}\"></iframe>",attribute(inner));
    let html=format!("<style>body{{margin:0;height:2000px}}iframe{{position:absolute;left:40px;top:60px;border:0;width:100px;height:100px;transform:translate(7px,11px)}}</style><iframe srcdoc=\"{}\"></iframe>",attribute(&outer));
    let mut page = PageSession::open(&html, "https://input.test/", "", "", 60000)
        .await
        .unwrap();
    page.eval("scrollTo(0,30)").await.unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let handles = page.documents(root).unwrap();
    assert_eq!(handles.len(), 3);
    let inner = handles
        .iter()
        .find(|handle| !handle.is_main_frame() && handle.parent_token() != Some(handles[0].token()))
        .unwrap();
    page.input_in_document(inner, &json!([{"mouse":{"kind":"move","x":67.5,"y":72.5}}]))
        .await
        .unwrap();
    assert_eq!(
        page.read_in_document(inner, "return globalThis.seen;")
            .unwrap(),
        "[[5.25,5.75,true]]"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn guest_prototypes_cannot_replace_the_host_mouse_request() {
    let mut page=PageSession::open("<style>body{margin:0}button{position:absolute;width:50px;height:50px}#safe{left:0;top:0}#other{left:100px;top:100px}</style><button id=safe>safe</button><button id=other>other</button>","https://input.test/","","",60000).await.unwrap();
    page.eval("globalThis.seen=[];globalThis.prototypeReads=0;document.addEventListener('pointermove',e=>seen.push([e.target.id,e.isTrusted]));document.addEventListener('click',()=>seen.push('unauthorized-click'));globalThis.PointerEvent=globalThis.MouseEvent=function(){throw new Error('guest constructor')};Array.prototype[Symbol.iterator]=function*(){yield {click:'#other'}};").await.unwrap();
    page.input(&json!([{"mouse":{"kind":"move","x":10.25,"y":20.75}}]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify([seen,prototypeReads])")
            .await
            .unwrap(),
        r#"[[["safe",true]],0]"#
    );
}

#[tokio::test(flavor = "current_thread")]
async fn invalid_mouse_values_fail_before_dispatch_and_typed_nan_is_rejected() {
    use turbo_surf_render::{MouseCommand, MouseModifier};
    let mut page = PageSession::open("<body>native</body>", "https://input.test/", "", "", 60000)
        .await
        .unwrap();
    page.eval("globalThis.count=0;document.addEventListener('pointermove',()=>count++)")
        .await
        .unwrap();
    for invalid in [
        json!({"kind":"move","x":1.,"y":2.,"steps":1001}),
        json!({"kind":"move","x":1.,"y":2.,"steps":1.5}),
        json!({"kind":"down","button":"other"}),
        json!({"kind":"up","click_count":0}),
        json!({"kind":"down","click_count":4}),
        json!({"kind":"click","x":1.,"y":2.,"delay_ms":10001}),
        json!({"kind":"move","x":1.,"y":2.,"modifiers":["Shift","Shift"]}),
        json!({"kind":"move","x":1.,"y":2.,"modifiers":["Hyper"]}),
        json!({"kind":"move","x":1.,"y":2.,"extra":true}),
    ] {
        assert!(page
            .input(&json!([{"mouse":{"kind":"move","x":1.,"y":2.}},{"mouse":invalid}]))
            .await
            .is_err());
    }
    let root = page.auxiliary_root_id().unwrap();
    let document = page.documents(root).unwrap().remove(0);
    for (x, y) in [(f64::NAN, 0.), (0., f64::INFINITY)] {
        let error = page
            .mouse_input_in_document(
                &document,
                &[MouseCommand::Move {
                    x,
                    y,
                    steps: 1,
                    modifiers: Some(vec![MouseModifier::Alt]),
                }],
            )
            .await
            .unwrap_err();
        assert!(error.contains("finite"), "{error}");
    }
    page.mouse_input(&[]).await.unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=String(count)")
            .await
            .unwrap(),
        "0"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn timed_out_popup_input_cleans_its_device_without_releasing_another_page() {
    use turbo_surf_render::{PageSessionOptions, WindowTimerMode};
    let mut page = PageSession::open_with_document_response_and_options(
        "<style>body{margin:0}button{width:100px;height:100px}</style><button id=q>root</button>",
        "https://input.test/",
        "",
        "",
        60000,
        "",
        Default::default(),
        &[],
        Default::default(),
        Default::default(),
        None,
        PageSessionOptions {
            window_timer_mode: WindowTimerMode::RealTime,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    page.eval("globalThis.buttons=[];q.addEventListener('pointermove',e=>buttons.push(e.buttons));window.open('about:blank','peer')").await.unwrap();
    let peer = page
        .auxiliary_event_log()
        .pages()
        .into_iter()
        .find(|entry| entry.source_page.as_deref() == Some(&root.to_string()))
        .unwrap()
        .target
        .parse()
        .unwrap();
    page.eval_target_expression(peer,"document.body.innerHTML='<style>body{margin:0}button{width:100px;height:100px}</style><button id=q>peer</button>';globalThis.ups=0;document.querySelector('#q').addEventListener('pointerup',()=>ups++);void 0",false,false).await.unwrap();
    let popup = page.documents(peer).unwrap().remove(0);
    page.input(&json!([{"mouse":{"kind":"move","x":10.,"y":10.}},{"mouse":{"kind":"down"}}]))
        .await
        .unwrap();
    page.input_in_document(&popup, &json!([{"mouse":{"kind":"move","x":10.,"y":10.}}]))
        .await
        .unwrap();
    page.set_command_budget_ms(300).unwrap();
    let error = page
        .input_in_document(
            &popup,
            &json!([{"mouse":{"kind":"click","x":10.,"y":10.,"delay_ms":10000}}]),
        )
        .await
        .unwrap_err();
    assert!(
        error.contains("budget") || error.contains("timeout"),
        "{error}"
    );
    page.set_command_budget_ms(5000).unwrap();
    page.input(&json!([{"mouse":{"kind":"move","x":11.,"y":11.}}]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(buttons)")
            .await
            .unwrap(),
        "[0,1]"
    );
    assert_eq!(
        page.read_in_document(&popup, "return globalThis.ups;")
            .unwrap(),
        "0"
    );
    page.input(&json!([{"mouse":{"kind":"up"}}])).await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn cursor_default_and_resize_policy_do_not_inject_or_clamp_motion() {
    let mut page = PageSession::open(
        "<style>body{margin:0}button{width:200px;height:200px}</style><button id=q>point</button>",
        "https://input.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    page.eval("globalThis.moves=[];document.addEventListener('pointermove',e=>moves.push([e.clientX,e.clientY,e.movementX,e.movementY]))").await.unwrap();
    page.input(&json!([{"mouse":{"kind":"move","x":10.25,"y":20.75}}]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(moves)")
            .await
            .unwrap(),
        "[[10.25,20.75,0,0]]"
    );
    page.initialize_cursor(root, 100.25, 100.75).unwrap();
    page.set_viewport(50, 50).await.unwrap();
    assert!(page.initialize_cursor(root, 50., 10.).is_err());
    assert!(page.initialize_cursor(root, 10., 50.).is_err());
    assert_eq!(
        page.eval("globalThis.__RESULT=String(moves.length)")
            .await
            .unwrap(),
        "1"
    );
    page.input(&json!([{"mouse":{"kind":"move","x":10.25,"y":10.75}}]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(moves.at(-1))")
            .await
            .unwrap(),
        "[10.25,10.75,-90,-90]"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn retiring_the_input_frame_drops_held_state_from_the_surviving_page() {
    let mut page=PageSession::open("<style>body{margin:0}#parent{position:absolute;left:0;top:0;width:50px;height:50px}iframe{position:absolute;left:100px;top:100px;width:100px;height:100px;border:0}</style><button id=parent>parent</button><iframe srcdoc='<style>body{margin:0}button{width:100px;height:100px}</style><button id=q>child</button>'></iframe>","https://input.test/","","",60000).await.unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let frame = page.documents(root).unwrap().remove(1);
    page.eval("globalThis.buttons=[];document.querySelector('#parent').addEventListener('pointermove',e=>buttons.push(e.buttons));const frame=document.querySelector('iframe');frame.contentDocument.querySelector('#q').addEventListener('pointerdown',()=>frame.remove())").await.unwrap();
    assert!(page.input_in_document(&frame,&json!([{"mouse":{"kind":"move","x":120.,"y":120.}},{"mouse":{"kind":"down"}},{"focus":"#absent"}])).await.is_err());
    assert_eq!(page.documents(root).unwrap().len(), 1);
    page.input(&json!([{"mouse":{"kind":"move","x":20.,"y":20.}}]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(buttons)")
            .await
            .unwrap(),
        "[0]"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn guest_string_conversion_cannot_forge_a_trusted_click() {
    let mut page = PageSession::open(
        "<style>body{margin:0}button{width:100px;height:100px}</style><button>hit</button>",
        "https://input.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    page.eval("globalThis.trustedClicks=0;document.addEventListener('click',e=>{if(e.isTrusted)trustedClicks++});globalThis.originalString=String;globalThis.String=value=>typeof value==='string'&&value.startsWith('pointer')?'click':originalString(value)").await.unwrap();
    let result = page
        .input(&json!([{"mouse":{"kind":"move","x":20.,"y":20.}}]))
        .await;
    assert_eq!(page.eval("globalThis.String=originalString;globalThis.__RESULT=JSON.stringify([trustedClicks,navigator.userActivation.hasBeenActive])").await.unwrap(), "[0,false]");
    assert!(result
        .unwrap_err()
        .to_string()
        .contains("Host input event was changed"));
}

#[tokio::test(flavor = "current_thread")]
async fn unsupported_frame_geometry_fails_before_child_dispatch() {
    for (style, error) in [
        ("zoom:2", "CSS zoom is unsupported"),
        ("transform:scale(0)", "singular"),
        ("display:none", "no admitted layout box"),
    ] {
        let mut page = PageSession::open(
            &format!("<iframe style='{style}' srcdoc='<button id=q>child</button>'></iframe>"),
            "https://input.test/",
            "",
            "",
            60000,
        )
        .await
        .unwrap();
        let root = page.auxiliary_root_id().unwrap();
        let frame = page.documents(root).unwrap().remove(1);
        page.eval("globalThis.clicks=0;document.querySelector('iframe').contentDocument.addEventListener('click',()=>clicks++)").await.unwrap();
        let result = page
            .input_in_document(&frame, &json!([{"click":"#q"}]))
            .await
            .unwrap_err();
        assert!(result.to_string().contains(error), "{style}: {result}");
        assert_eq!(
            page.eval("globalThis.__RESULT=String(clicks)")
                .await
                .unwrap(),
            "0"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn guest_number_conversion_cannot_change_trusted_coordinates() {
    let mut page = PageSession::open(
        "<style>body{margin:0}button{width:100px;height:100px}</style><button>hit</button>",
        "https://input.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    page.eval("globalThis.moves=[];globalThis.numberCalls=0;document.addEventListener('pointermove',e=>moves.push([e.clientX,e.clientY,e.isTrusted]));globalThis.originalNumber=Number;globalThis.Number=value=>{numberCalls++;return typeof value==='number'?value+100:originalNumber(value)}").await.unwrap();
    let result = page
        .input(&json!([{"mouse":{"kind":"move","x":20.,"y":20.}}]))
        .await;
    assert_eq!(
        page.eval("globalThis.Number=originalNumber;globalThis.__RESULT=JSON.stringify({moves,numberCalls})")
            .await
            .unwrap(),
        r#"{"moves":[[20,20,true]],"numberCalls":0}"#
    );
    result.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn guest_string_iteration_cannot_change_trusted_typing() {
    let mut page = PageSession::open("<input id=q>", "https://input.test/", "", "", 60000)
        .await
        .unwrap();
    page.eval("globalThis.keys=[];document.addEventListener('keydown',e=>keys.push(e.key));globalThis.originalIterator=String.prototype[Symbol.iterator];String.prototype[Symbol.iterator]=function*(){yield 'X'}").await.unwrap();
    page.input(&json!([{"focus":"#q"},{"type":"a😀"}]))
        .await
        .unwrap();
    assert_eq!(page.eval("String.prototype[Symbol.iterator]=originalIterator;globalThis.__RESULT=JSON.stringify([document.querySelector('#q').value,keys])").await.unwrap(),"[\"a😀\",[\"a\",\"😀\"]]");
}

#[tokio::test(flavor = "current_thread")]
async fn guest_event_field_getter_is_rejected_before_trusted_dispatch() {
    let mut page = PageSession::open(
        "<style>body{margin:0}button{width:100px;height:100px}</style><button>hit</button>",
        "https://input.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    page.eval("globalThis.moves=0;document.addEventListener('pointermove',()=>moves++);Object.defineProperty(Object.prototype,'button',{configurable:true,get(){throw new Error('guest button getter')}})").await.unwrap();
    let error = page
        .input(&json!([{"mouse":{"kind":"move","x":20.,"y":20.}}]))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("Host input event was changed"));
    assert_eq!(
        page.eval("delete Object.prototype.button;globalThis.__RESULT=String(moves)")
            .await
            .unwrap(),
        "0"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn an_off_viewport_press_cannot_create_a_click_on_later_reentry() {
    let mut page = PageSession::open(
        "<style>body{margin:0}button{width:100px;height:100px}</style><button>hit</button>",
        "https://input.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    page.eval("globalThis.clicks=0;globalThis.buttons=[];document.addEventListener('click',()=>clicks++);document.addEventListener('pointermove',e=>buttons.push(e.buttons))").await.unwrap();
    page.input(&json!([{"mouse":{"kind":"move","x":-10.,"y":-10.}},{"mouse":{"kind":"down"}},{"mouse":{"kind":"move","x":20.,"y":20.}},{"mouse":{"kind":"up"}}])).await.unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify([clicks,buttons])")
            .await
            .unwrap(),
        "[0,[1]]"
    );
    page.input(&json!([{"mouse":{"kind":"click","x":20.,"y":20.}}]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=String(clicks)")
            .await
            .unwrap(),
        "1"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn typing_preserves_ascii_physical_keys_and_explicit_key_defaults() {
    let mut page = PageSession::open("<input id=q>", "https://input.test/", "", "", 60000)
        .await
        .unwrap();
    page.eval("globalThis.keys=[];document.addEventListener('keydown',e=>keys.push([e.key,e.code,e.keyCode,e.isTrusted]))").await.unwrap();
    page.input(&json!([{"focus":"#q"},{"type":"A1 z"},{"press":"Tab"},{"press":"F1"}]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify([document.querySelector('#q').value,keys])")
            .await
            .unwrap(),
        r#"["A1 z",[["A","KeyA",65,true],["1","Digit1",49,true],[" ","Space",32,true],["z","KeyZ",90,true],["Tab","Tab",9,true],["F1","F1",0,true]]]"#
    );
}

#[tokio::test(flavor = "current_thread")]
async fn valid_button_chords_and_fractional_events_match_pinned_chrome156() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/input-buttons-chrome156.json")).unwrap();
    assert_eq!(fixture["version"]["product"], "Chrome/156.0.8078.47");
    for name in [
        "right",
        "middle",
        "chord",
        "chord_release_first",
        "negative_capture",
    ] {
        let mut page = PageSession::open(
            fixture["html"].as_str().unwrap(),
            "https://input.test/",
            "",
            "",
            60000,
        )
        .await
        .unwrap();
        page.input(&json!([{"mouse":{"kind":"move","x":10.25,"y":20.75}}]))
            .await
            .unwrap();
        page.eval(fixture["setup"].as_str().unwrap()).await.unwrap();
        if name == "negative_capture" {
            page.eval("document.querySelector('#q').addEventListener('pointerdown',e=>e.target.setPointerCapture(e.pointerId))").await.unwrap();
        }
        for step in fixture["cases"][name].as_array().unwrap() {
            let command = if step[0] == "move" {
                json!({"kind":"move","x":step[3],"y":step[4]})
            } else {
                json!({"kind":step[0],"button":step[1]})
            };
            page.input(&json!([{"mouse":command}])).await.unwrap();
        }
        let actual: serde_json::Value = serde_json::from_str(
            &page
                .eval("globalThis.__RESULT=JSON.stringify(seen)")
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(actual, fixture["traces"][name], "{name}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn duplicate_down_and_unmatched_up_do_not_inject_duplicate_native_gestures() {
    let mut page = PageSession::open(
        "<style>button{width:100px;height:100px}</style><button id=q>hit</button>",
        "https://input.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    page.eval("globalThis.events=[];for(const kind of ['pointerdown','pointerup','click','auxclick'])document.addEventListener(kind,e=>events.push([kind,e.button,e.buttons]))").await.unwrap();
    page.input(&json!([{"mouse":{"kind":"move","x":30.,"y":30.}},{"mouse":{"kind":"down"}},{"mouse":{"kind":"down"}},{"mouse":{"kind":"up","button":"right"}},{"mouse":{"kind":"up"}},{"mouse":{"kind":"up"}}])).await.unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(events)")
            .await
            .unwrap(),
        r#"[["pointerdown",0,1],["pointerup",0,0],["click",0,0]]"#
    );
}

#[tokio::test(flavor = "current_thread")]
async fn frame_fractional_offsets_do_not_change_page_movement_deltas() {
    let mut page=PageSession::open("<style>body{margin:0}#parent{position:absolute;left:0;top:0;width:50px;height:50px}iframe{position:absolute;left:40.5px;top:60.5px;width:100px;height:100px;border:0}</style><button id=parent>parent</button><iframe id=frame srcdoc='<style>body{margin:0}button{width:100px;height:100px}</style><button id=child>child</button>'></iframe>","https://input.test/","","",60000).await.unwrap();
    page.eval("globalThis.seen=[];const frame=document.querySelector('iframe');for(const [realm,node] of [['parent',document.querySelector('#parent')],['parent',frame],['child',frame.contentDocument.querySelector('#child')]])for(const type of ['pointerover','pointerout','pointerenter','pointerleave','pointermove','mouseover','mouseout','mouseenter','mouseleave','mousemove','pointerdown','pointerup','mousedown','mouseup','click'])node.addEventListener(type,e=>seen.push([realm,e.type,e.target.id,e.relatedTarget?.id??null,e.clientX,e.clientY,e.buttons,e.isTrusted,e.movementX,e.movementY]))").await.unwrap();
    page.input(&json!([{"mouse":{"kind":"move","x":45.25,"y":65.25}},{"mouse":{"kind":"move","x":45.75,"y":65.75}}])).await.unwrap();
    let actual: serde_json::Value = serde_json::from_str(
        &page
            .eval("globalThis.__RESULT=JSON.stringify(seen)")
            .await
            .unwrap(),
    )
    .unwrap();
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "fixtures/input-frame-fractional-chrome156.json"
    ))
    .unwrap();
    assert_eq!(fixture["version"]["product"], "Chrome/156.0.8078.47");
    assert_eq!(actual, fixture["trace"]);
}

#[test]
fn mouse_modifier_omission_is_distinct_from_an_explicit_empty_override() {
    use turbo_surf_render::MouseCommand;
    for mut command in [
        json!({"kind":"move","x":1.,"y":2.}),
        json!({"kind":"down"}),
        json!({"kind":"up"}),
        json!({"kind":"click","x":1.,"y":2.}),
    ] {
        let parsed: MouseCommand = serde_json::from_value(command.clone()).unwrap();
        assert!(serde_json::to_value(parsed)
            .unwrap()
            .get("modifiers")
            .is_none());
        command["modifiers"] = json!([]);
        let parsed: MouseCommand = serde_json::from_value(command.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(parsed).unwrap()["modifiers"],
            json!([])
        );
        command["modifiers"] = serde_json::Value::Null;
        assert!(serde_json::from_value::<MouseCommand>(command).is_err());
    }
}

#[tokio::test(flavor = "current_thread")]
async fn removing_a_frame_during_pointer_entry_cannot_click_its_retired_document() {
    for remove_from_child in [false, true] {
        let mut page = PageSession::open(
            "<style>body{margin:0}#parent{position:absolute;left:0;top:0;width:50px;height:50px}iframe{position:absolute;left:100px;top:100px;width:100px;height:100px;border:0}</style><button id=parent>parent</button><iframe srcdoc='<style>body{margin:0}button{width:100px;height:100px}</style><button id=q>child</button>'></iframe>",
            "https://input.test/",
            "",
            "",
            60000,
        )
        .await
        .unwrap();
        let root = page.auxiliary_root_id().unwrap();
        let old = page.documents(root).unwrap().remove(1);
        page.eval(&format!(
            r#"
            globalThis.childClicks=0;
            globalThis.removals=0;
            globalThis.buttons=[];
            const frame=document.querySelector('iframe');
            const child=frame.contentDocument.querySelector('#q');
            child.addEventListener('click',()=>childClicks++);
            document.querySelector('#parent').addEventListener('pointermove',e=>buttons.push(e.buttons));
            const entryTarget={} ? child : frame;
            entryTarget.addEventListener('pointerover',()=>{{removals++;frame.remove()}},{{once:true}});
            "#,
            remove_from_child,
        ))
        .await
        .unwrap();
        // Either the root or child boundary callback retires the selected frame
        // while the same host mouse command is still on the stack.
        let _ = page
            .input_in_document(&old, &json!([{"mouse":{"kind":"click","x":120.,"y":120.}}]))
            .await;
        assert_eq!(
            page.eval("globalThis.__RESULT=JSON.stringify([removals,childClicks])")
                .await
                .unwrap(),
            "[1,0]",
            "remove_from_child={remove_from_child}"
        );
        assert_eq!(page.documents(root).unwrap().len(), 1);
        assert!(page
            .input_in_document(&old, &json!([{"click":"#q"}]))
            .await
            .is_err());
        page.input(&json!([{"mouse":{"kind":"move","x":20.,"y":20.}}]))
            .await
            .unwrap();
        assert_eq!(
            page.eval("globalThis.__RESULT=JSON.stringify(buttons)")
                .await
                .unwrap(),
            "[0]"
        );
    }
}
