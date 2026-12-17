//! Real producer touch delivery through Surf's private host driver.
use serde_json::{json, Value};
use turbo_surf_render::PageSession;

async fn page() -> PageSession {
    PageSession::open("<!doctype html><body style='margin:0'><input id=q style='width:100px;height:40px'><button id=b disabled style='display:block;width:100px;height:40px'>disabled</button></body>", "https://example.test/", "", "", 60_000).await.unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn host_touch_is_trusted_focused_and_cancellation_suppresses_compatibility() {
    let mut page = page().await;
    page.eval(r#"globalThis.rows=[];globalThis.block=false;const q=document.querySelector('#q');for(const type of ['pointerdown','touchstart','pointerup','touchend','mousedown','mouseup','click'])q.addEventListener(type,e=>{rows.push([e.type,e.isTrusted]);if(block&&e.type==='touchstart')e.preventDefault()},{passive:false});"#).await.unwrap();
    page.input(&json!([{ "touch": {"x":20.25,"y":20.5} }]))
        .await
        .unwrap();
    let rows: Value =
        serde_json::from_str(&page.eval("__RESULT=JSON.stringify(rows)").await.unwrap()).unwrap();
    assert_eq!(
        rows,
        json!([
            ["pointerdown", true],
            ["touchstart", true],
            ["pointerup", true],
            ["touchend", true],
            ["mousedown", true],
            ["mouseup", true],
            ["click", true]
        ])
    );
    assert_eq!(
        page.eval("__RESULT=document.activeElement.id")
            .await
            .unwrap(),
        "q"
    );
    assert_eq!(
        page.eval("__RESULT=String(navigator.userActivation.hasBeenActive)")
            .await
            .unwrap(),
        "true"
    );
    page.eval("rows=[];block=true").await.unwrap();
    page.input(&json!([{ "touch": {"x":20,"y":20} }]))
        .await
        .unwrap();
    let rows: Value =
        serde_json::from_str(&page.eval("__RESULT=JSON.stringify(rows)").await.unwrap()).unwrap();
    assert_eq!(
        rows,
        json!([
            ["pointerdown", true],
            ["touchstart", true],
            ["pointerup", true],
            ["touchend", true]
        ])
    );
    assert_eq!(
        page.eval("const e=new TouchEvent('touchstart');__RESULT=String(e.isTrusted)")
            .await
            .unwrap(),
        "false"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn host_touch_delivers_disabled_contacts_and_rejects_shadow_and_missing_hits() {
    let mut page = page().await;
    page.eval("globalThis.disabledRows=[];const b=document.querySelector('#b');for(const t of ['pointerdown','touchstart','pointerup','touchend','mousedown','mouseup','click'])b.addEventListener(t,e=>disabledRows.push([t,e.isTrusted]))").await.unwrap();
    page.input(&json!([{ "touch": {"x":20,"y":60} }]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("__RESULT=JSON.stringify(disabledRows)")
            .await
            .unwrap(),
        r#"[["pointerdown",true],["touchstart",true],["pointerup",true],["touchend",true]]"#
    );
    page.eval("document.body.innerHTML='<div id=h style=\"width:100px;height:100px\"></div>';document.querySelector('#h').attachShadow({mode:'closed'}).innerHTML='<div style=\"width:100px;height:100px\">shadow</div>'").await.unwrap();
    assert!(page
        .input(&json!([{ "touch": {"x":20,"y":20} }]))
        .await
        .unwrap_err()
        .contains("shadow"));
    assert!(page
        .input(&json!([{ "touch": {"x":200000,"y":200000} }]))
        .await
        .unwrap_err()
        .contains("under the point"));
}

#[tokio::test(flavor = "current_thread")]
async fn host_touch_routes_to_child_local_coordinates_and_rejects_retired_document() {
    let mut page = PageSession::open(r#"<!doctype html><body style='margin:0'><iframe style='display:block;border:0;width:200px;height:100px' srcdoc="<body style='margin:0'><button id=q style='width:100px;height:50px'>child</button>"></iframe></body>"#, "https://example.test/", "", "", 60_000).await.unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let documents = page.documents(root).unwrap();
    let child = documents
        .iter()
        .find(|document| !document.is_main_frame())
        .unwrap();
    page.eval("const w=document.querySelector('iframe').contentWindow;w.rows=[];w.document.querySelector('#q').addEventListener('touchstart',e=>w.rows.push([e.isTrusted,e.changedTouches[0].clientX,e.changedTouches[0].clientY]))").await.unwrap();
    page.input(&json!([{ "touch": {"x":20.25,"y":20.5} }]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("__RESULT=JSON.stringify(document.querySelector('iframe').contentWindow.rows)")
            .await
            .unwrap(),
        "[[true,20.25,20.5]]"
    );
    page.eval("document.querySelector('iframe').remove()")
        .await
        .unwrap();
    assert!(page
        .input_in_document(child, &json!([{ "touch": {"x":20,"y":20} }]))
        .await
        .is_err());
}

#[tokio::test(flavor = "current_thread")]
async fn host_touch_keeps_captured_focus_and_native_hit_under_guest_replacement() {
    let mut page = page().await;
    page.eval("globalThis.trusted=[];document.querySelector('#q').addEventListener('touchstart',e=>trusted.push(e.isTrusted));HTMLElement.prototype.focus=()=>{throw new Error('guest focus')};document.elementFromPoint=()=>{throw new Error('guest hit')};globalThis.TouchEvent=function(){throw new Error('guest constructor')}").await.unwrap();
    page.input(&json!([{ "touch": {"x":20,"y":20} }]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("__RESULT=JSON.stringify([trusted,document.activeElement.id])")
            .await
            .unwrap(),
        "[[true],\"q\"]"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn host_touch_page_coordinates_use_current_native_scroll() {
    let mut page = PageSession::open("<!doctype html><body style='margin:0;height:2000px'><input id=q style='position:absolute;top:120px;left:0;width:100px;height:40px'></body>", "https://example.test/", "", "", 60_000).await.unwrap();
    page.eval("globalThis.rows=[];document.querySelector('#q').addEventListener('touchstart',e=>{const t=e.changedTouches[0];rows.push([t.clientX,t.clientY,t.pageX,t.pageY])});scrollTo(0,100)").await.unwrap();
    page.input(&json!([{ "touch": {"x":20.25,"y":30.5} }]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("__RESULT=JSON.stringify(rows)").await.unwrap(),
        "[[20.25,30.5,20.25,130.5]]"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn host_touch_rehits_after_touchend_and_skips_inert_overlay() {
    let mut page = PageSession::open("<!doctype html><body style='margin:0'><button id=a style='position:absolute;width:100px;height:50px;z-index:2'>a</button><button id=b style='position:absolute;width:100px;height:50px'>b</button><div inert style='position:absolute;width:100px;height:50px;z-index:3'></div></body>", "https://example.test/", "", "", 60_000).await.unwrap();
    page.eval("globalThis.clicked=[];a.addEventListener('touchend',()=>a.style.left='200px');for(const q of [a,b])q.addEventListener('click',e=>clicked.push([q.id,e.isTrusted]));").await.unwrap();
    page.input(&json!([{ "touch": {"x":20,"y":20} }]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("__RESULT=JSON.stringify(clicked)").await.unwrap(),
        r#"[["b",true]]"#
    );
}

#[tokio::test(flavor = "current_thread")]
async fn host_touch_suppresses_later_mouse_when_handler_disables_control() {
    let mut page = PageSession::open("<!doctype html><body style='margin:0'><button id=q style='width:100px;height:50px'>tap</button></body>", "https://example.test/", "", "", 60_000).await.unwrap();
    page.eval("globalThis.rows=[];const q=document.querySelector('#q');for(const t of ['mousedown','mouseup','click'])q.addEventListener(t,()=>{rows.push(t);if(t==='mousedown')q.disabled=true})").await.unwrap();
    page.input(&json!([{ "touch": {"x":20,"y":20} }]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("__RESULT=JSON.stringify(rows)").await.unwrap(),
        r#"["mousedown"]"#
    );
}

#[tokio::test(flavor = "current_thread")]
async fn host_touch_light_dismisses_popover_and_does_not_click_behind_closed_modal() {
    let mut page = PageSession::open("<!doctype html><body style='margin:0'><button id=outside style='position:absolute;left:150px;top:150px;width:100px;height:50px'>outside</button><div id=p popover style='position:fixed;left:0;top:0;right:auto;bottom:auto;margin:0;width:20px;height:20px'>p</div><dialog id=d closedby=any style='position:fixed;left:0;top:0;right:auto;bottom:auto;margin:0;width:100px;height:100px;border:0;padding:0'><button>inside</button></dialog></body>", "https://example.test/", "", "", 60_000).await.unwrap();
    page.eval("globalThis.outsideClicks=0;globalThis.pointer=[];document.querySelector('#outside').addEventListener('click',()=>outsideClicks++);for(const t of ['pointerdown','pointerup'])document.querySelector('#d').addEventListener(t,e=>pointer.push([t,e.target.id,e.isTrusted]));document.querySelector('#p').showPopover()").await.unwrap();
    page.input(&json!([{ "touch": {"x":170,"y":170} }]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("__RESULT=String(document.querySelector('#p').matches(':popover-open'))")
            .await
            .unwrap(),
        "false"
    );
    page.eval("outsideClicks=0;document.querySelector('#d').showModal()")
        .await
        .unwrap();
    page.input(&json!([{ "touch": {"x":170,"y":170} }]))
        .await
        .unwrap();
    assert_eq!(
        page.eval(
            "__RESULT=JSON.stringify([document.querySelector('#d').open,outsideClicks,pointer])"
        )
        .await
        .unwrap(),
        r#"[false,0,[["pointerdown","d",true],["pointerup","d",true]]]"#
    );
}

#[tokio::test(flavor = "current_thread")]
async fn host_touch_modal_escapes_inherited_inert_but_inert_modal_has_no_backdrop_hit() {
    let mut page = PageSession::open("<!doctype html><body style='margin:0'><div inert><dialog id=d style='position:fixed;left:0;top:0;right:auto;bottom:auto;margin:0;width:100px;height:100px;padding:0;border:0'><button id=q style='width:100px;height:50px'>tap</button></dialog></div></body>", "https://example.test/", "", "", 60_000).await.unwrap();
    page.eval("globalThis.rows=[];document.querySelector('#q').addEventListener('click',e=>rows.push([e.target.id,e.isTrusted]));document.querySelector('#d').showModal()").await.unwrap();
    page.input(&json!([{ "touch": {"x":20,"y":20} }]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("__RESULT=JSON.stringify(rows)").await.unwrap(),
        r#"[["q",true]]"#
    );
    page.eval("rows=[];document.querySelector('#d').setAttribute('inert','');document.addEventListener('touchstart',e=>rows.push(e.target.tagName))").await.unwrap();
    page.input(&json!([{ "touch": {"x":150,"y":150} }]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("__RESULT=JSON.stringify(rows)").await.unwrap(),
        r#"["HTML"]"#
    );
}

#[tokio::test(flavor = "current_thread")]
async fn touch_bootstrap_input_only() {
    let html =
        "<!doctype html><body style='margin:0'><input id=q style='width:100px;height:40px'></body>";
    let result = PageSession::open(html, "https://example.test/", "", "", 60_000).await;
    assert!(
        result.is_ok(),
        "bootstrap failed for {html:?}: {:?}",
        result.as_ref().err()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn touch_bootstrap_button_only() {
    let html = "<!doctype html><body style='margin:0'><button id=b style='display:block;width:100px;height:40px'>button</button></body>";
    let result = PageSession::open(html, "https://example.test/", "", "", 60_000).await;
    assert!(
        result.is_ok(),
        "bootstrap failed for {html:?}: {:?}",
        result.as_ref().err()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn touch_bootstrap_combined() {
    let html = "<!doctype html><body style='margin:0'><input id=q style='width:100px;height:40px'><button id=b style='display:block;width:100px;height:40px'>button</button></body>";
    let result = PageSession::open(html, "https://example.test/", "", "", 60_000).await;
    assert!(
        result.is_ok(),
        "bootstrap failed for {html:?}: {:?}",
        result.as_ref().err()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn touch_bootstrap_combined_disabled() {
    let html = "<!doctype html><body style='margin:0'><input id=q style='width:100px;height:40px'><button id=b disabled style='display:block;width:100px;height:40px'>disabled</button></body>";
    let result = PageSession::open(html, "https://example.test/", "", "", 60_000).await;
    assert!(
        result.is_ok(),
        "bootstrap failed for {html:?}: {:?}",
        result.as_ref().err()
    );
}

// Same markup and assertions as the original; only helper-future storage differs.
#[tokio::test(flavor = "current_thread")]
async fn host_touch_heapboxed_helper_is_trusted_focused_and_cancellation_suppresses_compatibility()
{
    let mut page = Box::pin(page()).await;
    page.eval(r#"globalThis.rows=[];globalThis.block=false;const q=document.querySelector('#q');for(const type of ['pointerdown','touchstart','pointerup','touchend','mousedown','mouseup','click'])q.addEventListener(type,e=>{rows.push([e.type,e.isTrusted]);if(block&&e.type==='touchstart')e.preventDefault()},{passive:false});"#).await.unwrap();
    page.input(&json!([{ "touch": {"x":20.25,"y":20.5} }]))
        .await
        .unwrap();
    let rows: Value =
        serde_json::from_str(&page.eval("__RESULT=JSON.stringify(rows)").await.unwrap()).unwrap();
    assert_eq!(
        rows,
        json!([
            ["pointerdown", true],
            ["touchstart", true],
            ["pointerup", true],
            ["touchend", true],
            ["mousedown", true],
            ["mouseup", true],
            ["click", true]
        ])
    );
    assert_eq!(
        page.eval("__RESULT=document.activeElement.id")
            .await
            .unwrap(),
        "q"
    );
    assert_eq!(
        page.eval("__RESULT=String(navigator.userActivation.hasBeenActive)")
            .await
            .unwrap(),
        "true"
    );
    page.eval("rows=[];block=true").await.unwrap();
    page.input(&json!([{ "touch": {"x":20,"y":20} }]))
        .await
        .unwrap();
    let rows: Value =
        serde_json::from_str(&page.eval("__RESULT=JSON.stringify(rows)").await.unwrap()).unwrap();
    assert_eq!(
        rows,
        json!([
            ["pointerdown", true],
            ["touchstart", true],
            ["pointerup", true],
            ["touchend", true]
        ])
    );
    assert_eq!(
        page.eval("const e=new TouchEvent('touchstart');__RESULT=String(e.isTrusted)")
            .await
            .unwrap(),
        "false"
    );
}
