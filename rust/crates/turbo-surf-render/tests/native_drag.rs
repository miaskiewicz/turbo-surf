//! Native HTML5 drag-and-drop lifecycle with an operation-owned DataTransfer (#536).
//!
//! A `drag` input step dispatches the trusted `dragstart` → `drag`/`dragenter`/`dragover`/
//! `dragleave` → `drop`/`dragend` sequence over one operation-owned `DataTransfer` bound to the
//! dispatching document, distinct from the held-pointer drag (down/move/up emit no drag
//! events). These tests drive a real application through `PageSession::input`, asserting
//! payload identity and the stage read/write policy, lifecycle order, accepted and rejected
//! drops, effect negotiation, honest cancellation/cleanup (canceled dragstart, no eligible
//! source, source/target removal, over-quota data) and that the operation handle never leaks
//! to guest JS. Deterministic, offline, no browser.
use serde_json::json;
use turbo_surf_render::PageSession;

async fn open(html: &str) -> PageSession {
    PageSession::open(html, "https://input.test/", "", "", 60000)
        .await
        .unwrap()
}

async fn text(page: &mut PageSession, expression: &str) -> String {
    page.eval(&format!("globalThis.__RESULT={expression}"))
        .await
        .unwrap()
}

/// A source `#s` (draggable), a drop target `#t` below it, and a full-viewport `#bg` so every
/// interpolated sample between them hits a real element. A document-level capture log records
/// every drag event's type, target, read payload, enumerated types and effects.
const PAGE: &str = "<style>body{margin:0}\
#bg{position:absolute;left:0;top:0;width:300px;height:320px}\
#s{position:absolute;left:0;top:0;width:100px;height:60px}\
#t{position:absolute;left:0;top:140px;width:100px;height:60px}</style>\
<div id=bg></div><div id=s draggable=true>s</div><div id=t>t</div>";

const LOG: &str = "globalThis.__log=[];\
globalThis.__rec=function(e){var dt=e.dataTransfer;__log.push({\
type:e.type,target:e.target.id,\
plain:dt?dt.getData('text/plain'):null,\
types:dt?Array.prototype.join.call(dt.types,','):null,\
allowed:dt?dt.effectAllowed:null,drop:dt?dt.dropEffect:null});};\
['dragstart','drag','dragenter','dragover','dragleave','drop','dragend']\
.forEach(function(t){document.addEventListener(t,__rec,true);});";

/// Run `script` (statements) for its side effects and discard the value.
async fn run(page: &mut PageSession, script: &str) {
    page.eval(&format!("{script};globalThis.__RESULT=0"))
        .await
        .unwrap();
}

async fn types(page: &mut PageSession) -> String {
    text(page, "JSON.stringify(__log.map(e=>e.type))").await
}

#[tokio::test(flavor = "current_thread")]
async fn full_lifecycle_moves_app_data_with_negotiated_effect() {
    let mut page = open(PAGE).await;
    run(&mut page, LOG).await;
    // The source writes its payload in the read/write dragstart stage; the target accepts the
    // drop (preventDefault on dragover) and reads the payload in the read-only drop stage.
    run(
        &mut page,
        "s.addEventListener('dragstart',e=>{e.dataTransfer.setData('text/plain','payload');\
e.dataTransfer.setData('text/html','<b>p</b>');e.dataTransfer.effectAllowed='copy';}),\
t.addEventListener('dragover',e=>{e.preventDefault();e.dataTransfer.dropEffect='copy';}),\
t.addEventListener('drop',e=>{e.preventDefault();t.textContent='got:'+e.dataTransfer.getData('text/plain');})",
    )
    .await;
    page.input(&json!([{"drag":{"source":"#s","target":"#t","steps":6}}]))
        .await
        .unwrap();
    // Lifecycle order: dragstart → … → dragover → drop → dragend, and dragleave fired as the
    // hit element changed on the way to the target.
    assert_eq!(
        text(
            &mut page,
            "JSON.stringify([__log[0].type,__log[__log.length-1].type,\
__log.some(e=>e.type==='dragleave'),\
__log.findIndex(e=>e.type==='dragstart')<__log.findIndex(e=>e.type==='dragover')&&\
__log.findIndex(e=>e.type==='dragover')<__log.findIndex(e=>e.type==='drop')&&\
__log.findIndex(e=>e.type==='drop')<__log.findIndex(e=>e.type==='dragend')])"
        )
        .await,
        r#"["dragstart","dragend",true,true]"#
    );
    // The app moved real data: the drop read the payload and the DOM shows it.
    assert_eq!(text(&mut page, "t.textContent").await, "got:payload");
    // The drop event carried the payload and the negotiated copy effect; dragend reports the
    // selected effect (copy), never a fabricated value.
    assert_eq!(
        text(
            &mut page,
            "(()=>{const d=__log.find(e=>e.type==='drop'),g=__log.find(e=>e.type==='dragend');\
return JSON.stringify([d.plain,d.drop,g.drop]);})()"
        )
        .await,
        r#"["payload","copy","copy"]"#
    );
}

#[tokio::test(flavor = "current_thread")]
async fn protected_stages_enumerate_types_but_expose_no_payload() {
    let mut page = open(PAGE).await;
    run(&mut page, LOG).await;
    run(
        &mut page,
        "s.addEventListener('dragstart',e=>{e.dataTransfer.setData('text/plain','secret');}),\
t.addEventListener('dragover',e=>e.preventDefault())",
    )
    .await;
    page.input(&json!([{"drag":{"source":"#s","target":"#t","steps":3}}]))
        .await
        .unwrap();
    // dragover is a protected stage: types enumerate, but getData returns "" (no payload).
    assert_eq!(
        text(
            &mut page,
            "(()=>{const o=__log.find(e=>e.type==='dragover');return JSON.stringify([o.types,o.plain]);})()"
        )
        .await,
        r#"["text/plain",""]"#
    );
}

#[tokio::test(flavor = "current_thread")]
async fn initial_command_data_seeds_the_store() {
    let mut page = open(PAGE).await;
    run(&mut page, LOG).await;
    // No dragstart handler: the data comes entirely from the admitted command.
    run(
        &mut page,
        "t.addEventListener('dragover',e=>e.preventDefault()),\
t.addEventListener('drop',e=>{e.preventDefault();t.textContent=e.dataTransfer.getData('text/plain');})",
    )
    .await;
    page.input(&json!([{"drag":{"source":"#s","target":"#t","steps":2,
        "data":[{"type":"text/plain","value":"seed"}]}}]))
        .await
        .unwrap();
    assert_eq!(text(&mut page, "t.textContent").await, "seed");
}

#[tokio::test(flavor = "current_thread")]
async fn canceled_dragstart_ends_without_drop_or_dragend() {
    let mut page = open(PAGE).await;
    run(&mut page, LOG).await;
    run(
        &mut page,
        "s.addEventListener('dragstart',e=>e.preventDefault()),\
t.addEventListener('dragover',e=>e.preventDefault())",
    )
    .await;
    page.input(&json!([{"drag":{"source":"#s","target":"#t","steps":4}}]))
        .await
        .unwrap();
    // A canceled dragstart begins no drag: only dragstart, no drag/enter/over/drop/dragend.
    assert_eq!(types(&mut page).await, r#"["dragstart"]"#);
}

#[tokio::test(flavor = "current_thread")]
async fn rejected_dragover_makes_no_drop_and_dragend_none() {
    let mut page = open(PAGE).await;
    run(&mut page, LOG).await;
    // The target never accepts (no preventDefault on dragover).
    run(
        &mut page,
        "s.addEventListener('dragstart',e=>e.dataTransfer.setData('text/plain','x'))",
    )
    .await;
    page.input(&json!([{"drag":{"source":"#s","target":"#t","steps":4}}]))
        .await
        .unwrap();
    assert_eq!(
        text(
            &mut page,
            "(()=>{const g=__log.find(e=>e.type==='dragend');\
return JSON.stringify([__log.some(e=>e.type==='drop'),g.type,g.drop]);})()"
        )
        .await,
        r#"[false,"dragend","none"]"#
    );
}

#[tokio::test(flavor = "current_thread")]
async fn accepted_drop_whose_target_detaches_skips_the_drop_but_still_ends() {
    let mut page = open(PAGE).await;
    run(&mut page, LOG).await;
    // steps=1: one dragover accepts and removes the target before the drop would dispatch.
    run(
        &mut page,
        "s.addEventListener('dragstart',e=>e.dataTransfer.setData('text/plain','x')),\
t.addEventListener('dragover',e=>{e.preventDefault();t.remove();})",
    )
    .await;
    page.input(&json!([{"drag":{"source":"#s","target":"#t","steps":1}}]))
        .await
        .unwrap();
    // No drop on a detached target, but dragend still fires honestly on the live source.
    assert_eq!(
        text(
            &mut page,
            "JSON.stringify([__log.some(e=>e.type==='drop'),__log.some(e=>e.type==='dragend')])"
        )
        .await,
        r#"[false,true]"#
    );
}

#[tokio::test(flavor = "current_thread")]
async fn source_detached_during_dragstart_stops() {
    let mut page = open(PAGE).await;
    run(&mut page, LOG).await;
    run(&mut page, "s.addEventListener('dragstart',e=>s.remove())").await;
    page.input(&json!([{"drag":{"source":"#s","target":"#t","steps":4}}]))
        .await
        .unwrap();
    // A start handler that detaches the source ends the drag: dragstart only, no drag/dragend.
    assert_eq!(types(&mut page).await, r#"["dragstart"]"#);
}

#[tokio::test(flavor = "current_thread")]
async fn source_detached_during_move_stops_the_move() {
    let mut page = open(PAGE).await;
    run(&mut page, LOG).await;
    // The first `drag` (on the source) detaches the source; the move stops, no dragend.
    run(&mut page, "s.addEventListener('drag',e=>s.remove())").await;
    page.input(&json!([{"drag":{"source":"#s","target":"#t","steps":4}}]))
        .await
        .unwrap();
    assert_eq!(
        text(
            &mut page,
            "JSON.stringify([__log.map(e=>e.type),__log.some(e=>e.type==='dragend')])"
        )
        .await,
        r#"[["dragstart","drag"],false]"#
    );
}

#[tokio::test(flavor = "current_thread")]
async fn in_place_drag_without_a_target_uses_the_source() {
    let mut page = open(PAGE).await;
    run(&mut page, LOG).await;
    // No target: the source is its own drop target. It accepts and reads its own payload.
    run(
        &mut page,
        "s.addEventListener('dragstart',e=>e.dataTransfer.setData('text/plain','self')),\
s.addEventListener('dragover',e=>e.preventDefault()),\
s.addEventListener('drop',e=>{e.preventDefault();s.textContent='drop:'+e.dataTransfer.getData('text/plain');})",
    )
    .await;
    page.input(&json!([{"drag":{"source":"#s","steps":2}}]))
        .await
        .unwrap();
    assert_eq!(text(&mut page, "s.textContent").await, "drop:self");
}

#[tokio::test(flavor = "current_thread")]
async fn a_saved_wrapper_cannot_read_in_a_later_event() {
    let mut page = open(PAGE).await;
    run(&mut page, LOG).await;
    // dragstart saves its wrapper; by the drop the saved wrapper is disassociated and inert,
    // while the drop's own wrapper reads the payload.
    run(
        &mut page,
        "s.addEventListener('dragstart',e=>{e.dataTransfer.setData('text/plain','p');globalThis.saved=e.dataTransfer;}),\
t.addEventListener('dragover',e=>e.preventDefault()),\
t.addEventListener('drop',e=>{e.preventDefault();globalThis.readback=JSON.stringify([saved.getData('text/plain'),e.dataTransfer.getData('text/plain'),saved===e.dataTransfer]);})",
    )
    .await;
    page.input(&json!([{"drag":{"source":"#s","target":"#t","steps":3}}]))
        .await
        .unwrap();
    // The saved dragstart wrapper reads "", the live drop wrapper reads the payload, and the
    // two are distinct per-event wrappers over one shared operation store.
    assert_eq!(
        text(&mut page, "globalThis.readback").await,
        r#"["","p",false]"#
    );
}

#[tokio::test(flavor = "current_thread")]
async fn held_pointer_drag_emits_no_html5_drag_events() {
    let mut page = open(PAGE).await;
    run(&mut page, LOG).await;
    // An ordinary held-pointer drag over the draggable source fabricates no HTML5 lifecycle.
    page.input(&json!([
        {"mouse":{"kind":"move","x":50.,"y":30.}},
        {"mouse":{"kind":"down"}},
        {"mouse":{"kind":"move","x":50.,"y":170.}},
        {"mouse":{"kind":"up"}}
    ]))
    .await
    .unwrap();
    assert_eq!(text(&mut page, "String(__log.length)").await, "0");
}

#[tokio::test(flavor = "current_thread")]
async fn a_non_draggable_source_is_refused() {
    let mut page = open(PAGE).await;
    // #t is a plain div (draggable defaults to false).
    let error = page
        .input(&json!([{"drag":{"source":"#t","target":"#s"}}]))
        .await
        .unwrap_err();
    assert!(error.contains("not draggable"), "{error}");
}

#[tokio::test(flavor = "current_thread")]
async fn a_pre_held_button_refuses_the_drag() {
    let mut page = open(PAGE).await;
    let error = page
        .input(&json!([
            {"mouse":{"kind":"move","x":50.,"y":30.}},
            {"mouse":{"kind":"down"}},
            {"drag":{"source":"#s","target":"#t"}}
        ]))
        .await
        .unwrap_err();
    assert!(error.contains("released pointer button"), "{error}");
}

#[tokio::test(flavor = "current_thread")]
async fn data_over_the_item_quota_is_refused_and_cleans_up() {
    let mut page = open(PAGE).await;
    // 33 string items exceed the 32-item store limit: begin fails and nothing is retained.
    let data: Vec<serde_json::Value> = (0..33)
        .map(|i| json!({"type": format!("text/x-{i}"), "value": "v"}))
        .collect();
    let error = page
        .input(&json!([{"drag":{"source":"#s","target":"#t","data":data.clone()}}]))
        .await
        .unwrap_err();
    assert!(error.contains("drag operation refused"), "{error}");
    // The operation was disposed in the lifecycle's finally, so a later valid drag still works.
    run(&mut page, LOG).await;
    run(
        &mut page,
        "s.addEventListener('dragstart',e=>e.dataTransfer.setData('text/plain','ok')),\
t.addEventListener('dragover',e=>e.preventDefault()),\
t.addEventListener('drop',e=>{e.preventDefault();t.textContent=e.dataTransfer.getData('text/plain');})",
    )
    .await;
    page.input(&json!([{"drag":{"source":"#s","target":"#t","steps":2}}]))
        .await
        .unwrap();
    assert_eq!(text(&mut page, "t.textContent").await, "ok");
    // A second over-quota drag after a successful one still cleans up honestly: begin fails and
    // dispose finds the already-emptied operation slot, leaving the page usable.
    let again = page
        .input(&json!([{"drag":{"source":"#s","target":"#t","data":data}}]))
        .await
        .unwrap_err();
    assert!(again.contains("drag operation refused"), "{again}");
}

#[tokio::test(flavor = "current_thread")]
async fn invalid_drag_step_is_rejected_before_dispatch() {
    let mut page = open(PAGE).await;
    run(&mut page, LOG).await;
    // steps out of range is rejected at admission; no event is dispatched.
    let error = page
        .input(&json!([{"drag":{"source":"#s","target":"#t","steps":0}}]))
        .await
        .unwrap_err();
    assert!(error.contains("steps must be an integer"), "{error}");
    // A malformed drag command (wrong field type) is a typed admission error.
    let malformed = page
        .input(&json!([{"drag":{"source":5}}]))
        .await
        .unwrap_err();
    assert!(malformed.contains("Invalid drag command"), "{malformed}");
    assert_eq!(text(&mut page, "String(__log.length)").await, "0");
}

#[tokio::test(flavor = "current_thread")]
async fn a_drag_op_call_without_an_active_operation_is_refused() {
    let mut page = open(PAGE).await;
    let root = page.auxiliary_root_id().unwrap();
    let document = page.documents(root).unwrap().remove(0);
    // The shared "no active operation" guard rejects a drag op reached with no begin.
    let error = page.drag_without_begin_for_testing(&document).unwrap_err();
    assert!(error.contains("No active HTML5 drag operation"), "{error}");
}
