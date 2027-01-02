//! One shared native CSS `:hover` boundary state (#544). `mouse.move`, the stationary
//! maintenance pass and the shared commit op drive a single hit/boundary/commit path:
//! real native `:hover` (computed style + `matches(':hover')`) off host geometry, not
//! the retired shim `data-tc-hover` rewrite.
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use turbo_surf_render::{HoverReconcile, MouseCommand, PageSession};

const HOVER_MENU: &str = "<style>body{margin:0}#trigger{position:absolute;left:0;top:0;width:100px;height:100px}#trigger .menu{display:none}#trigger:hover .menu{display:block}#other{position:absolute;left:200px;top:0;width:100px;height:100px}</style><div id=trigger><div class=menu>menu</div></div><div id=other></div>";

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

#[tokio::test(flavor = "current_thread")]
async fn a_move_commits_real_native_hover_style_and_selector_state() {
    // The body is boxed so the enclosing future stays small while the first isolate
    // bootstraps (a deep bootstrap otherwise exhausts the thread stack).
    let page = open(HOVER_MENU).await;
    check_move_commits_native_hover(page).await;
}

fn check_move_commits_native_hover(
    mut page: PageSession,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()>>> {
    Box::pin(async move {
        // Before input the seeded cursor fabricates no hover.
        assert_eq!(
            text(&mut page, "String(trigger.matches(':hover'))").await,
            "false"
        );
        page.input(&json!([{"mouse":{"kind":"move","x":50.,"y":50.}}]))
            .await
            .unwrap();
        // Real native :hover: the cascade reveals the hover-only menu and the selector engine agrees.
        assert_eq!(
            text(
                &mut page,
                "JSON.stringify([getComputedStyle(document.querySelector('.menu')).display,trigger.matches(':hover')])"
            )
            .await,
            r#"["block",true]"#
        );
        // Moving away clears the whole committed chain and commits the new target's chain.
        page.input(&json!([{"mouse":{"kind":"move","x":250.,"y":50.}}]))
            .await
            .unwrap();
        assert_eq!(
            text(
                &mut page,
                "JSON.stringify([getComputedStyle(document.querySelector('.menu')).display,trigger.matches(':hover'),document.querySelector('#other').matches(':hover')])"
            )
            .await,
            r#"["none",false,true]"#
        );
    })
}

#[tokio::test(flavor = "current_thread")]
async fn hover_commits_the_full_inclusive_ancestor_chain() {
    let mut page = open("<style>body{margin:0}#outer{position:absolute;left:0;top:0;width:100px;height:100px}#inner{width:40px;height:40px}</style><div id=outer><div id=inner></div></div>").await;
    page.input(&json!([{"mouse":{"kind":"move","x":10.,"y":10.}}]))
        .await
        .unwrap();
    // The hovered leaf and each inclusive ancestor match :hover; the sibling body stays outside only at the root.
    assert_eq!(
        text(&mut page, "JSON.stringify([inner.matches(':hover'),outer.matches(':hover'),document.body.matches(':hover')])").await,
        "[true,true,true]"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_same_target_move_emits_no_false_boundary_events() {
    let mut page = open(HOVER_MENU).await;
    page.eval("globalThis.seen=[];for(const t of ['pointerover','pointerenter','pointerout','pointerleave'])trigger.addEventListener(t,e=>seen.push(t))").await.unwrap();
    page.input(&json!([{"mouse":{"kind":"move","x":30.,"y":30.}}]))
        .await
        .unwrap();
    page.input(&json!([{"mouse":{"kind":"move","x":60.,"y":60.}}]))
        .await
        .unwrap();
    // One entry on first contact; the stationary-within-target move re-fires nothing.
    assert_eq!(
        text(&mut page, "JSON.stringify(seen)").await,
        r#"["pointerover","pointerenter"]"#
    );
}

#[tokio::test(flavor = "current_thread")]
async fn reconcile_commits_hover_after_a_stationary_layout_mutation() {
    let mut page = open("<style>body{margin:0}#spot{position:absolute;left:0;top:0;width:100px;height:100px;display:none}</style><div id=root></div><div id=spot></div>").await;
    let root = page.auxiliary_root_id().unwrap();
    let document = page.documents(root).unwrap().remove(0);
    page.input(&json!([{"mouse":{"kind":"move","x":40.,"y":40.}}]))
        .await
        .unwrap();
    assert_eq!(
        text(&mut page, "String(spot.matches(':hover'))").await,
        "false"
    );
    // A layout change puts #spot under the stationary cursor and listens for the trusted boundary.
    page.eval("globalThis.seen=[];spot.addEventListener('pointerover',e=>seen.push(['over',e.isTrusted,spot.matches(':hover')]));spot.style.display='block'").await.unwrap();
    let receipt = page.reconcile_hover(&document).unwrap();
    assert!(receipt.changed, "stationary hover change should reconcile");
    assert_eq!(
        text(&mut page, "JSON.stringify(seen)").await,
        "[[\"over\",true,true]]"
    );
    assert_eq!(
        text(&mut page, "String(spot.matches(':hover'))").await,
        "true"
    );
    // A second pass with no further mutation is a clean no-op.
    let again = page.reconcile_hover(&document).unwrap();
    assert!(!again.changed);
    assert_eq!(text(&mut page, "String(seen.length)").await, "1");
    assert!(again.revision >= receipt.revision);
}

#[tokio::test(flavor = "current_thread")]
async fn reconcile_routes_into_the_child_frame_under_the_cursor() {
    let mut page = open("<style>body{margin:0}iframe{position:absolute;left:0;top:0;width:150px;height:150px;border:0}</style><iframe srcdoc='<style>body{margin:0}#c{position:absolute;left:0;top:0;width:100px;height:100px;display:none}</style><div id=c></div>'></iframe>").await;
    let root = page.auxiliary_root_id().unwrap();
    let document = page.documents(root).unwrap().remove(0);
    page.input(&json!([{"mouse":{"kind":"move","x":20.,"y":20.}}]))
        .await
        .unwrap();
    page.eval("const d=document.querySelector('iframe').contentDocument;d.querySelector('#c').style.display='block'").await.unwrap();
    // The Page-level target stays the iframe, so the receipt reports no top-level
    // change; the pass still routes into and recommits the child frame's own hover.
    page.reconcile_hover(&document).unwrap();
    assert_eq!(
        text(&mut page, "String(document.querySelector('iframe').contentDocument.querySelector('#c').matches(':hover'))").await,
        "true"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn reconcile_switches_hover_between_child_frames_without_a_move() {
    // Two stacked child frames; a stationary reconcile whose hit moves from one child
    // to a different one exercises reconcileAt's activeChild != child leave-and-enter arm.
    let page = open(
        "<style>body{margin:0}iframe{position:absolute;left:0;top:0;width:100px;height:100px;border:0}</style><iframe id=b srcdoc='<style>body{margin:0}#c{position:absolute;left:0;top:0;width:100px;height:100px}</style><div id=c></div><script>globalThis.log=[];const e=document.querySelector(\"#c\");for(const t of [\"pointerover\",\"pointerenter\",\"pointerout\",\"pointerleave\",\"pointermove\"])e.addEventListener(t,ev=>log.push(t));</script>'></iframe><iframe id=a srcdoc='<style>body{margin:0}#c{position:absolute;left:0;top:0;width:100px;height:100px}</style><div id=c></div><script>globalThis.log=[];const e=document.querySelector(\"#c\");for(const t of [\"pointerover\",\"pointerenter\",\"pointerout\",\"pointerleave\",\"pointermove\"])e.addEventListener(t,ev=>log.push(t));</script>'></iframe>",
    )
    .await;
    check_reconcile_switches_child_frames(page).await;
}

fn check_reconcile_switches_child_frames(
    mut page: PageSession,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()>>> {
    Box::pin(async move {
        let root = page.auxiliary_root_id().unwrap();
        let document = page.documents(root).unwrap().remove(0);
        // #a is declared last, so it paints on top and the first move routes into it.
        page.input(&json!([{"mouse":{"kind":"move","x":20.,"y":20.}}]))
            .await
            .unwrap();
        // Raise #b above #a; the stationary cursor now hits the other child.
        page.eval("document.querySelector('#b').style.zIndex='5'")
            .await
            .unwrap();
        page.reconcile_hover(&document).unwrap();
        // Old child #a: hover-leave fired, no reconcile-time pointermove. New child #b:
        // hover-enter fired, no pointermove. Both boundary-only, driven off host geometry.
        assert_eq!(
            text(
                &mut page,
                "JSON.stringify(document.querySelector('#a').contentWindow.log)"
            )
            .await,
            r#"["pointerover","pointerenter","pointermove","pointerout","pointerleave"]"#
        );
        assert_eq!(
            text(
                &mut page,
                "JSON.stringify(document.querySelector('#b').contentWindow.log)"
            )
            .await,
            r#"["pointerover","pointerenter"]"#
        );
        assert_eq!(
            text(
                &mut page,
                "JSON.stringify([document.querySelector('#a').contentDocument.querySelector('#c').matches(':hover'),document.querySelector('#b').contentDocument.querySelector('#c').matches(':hover')])"
            )
            .await,
            "[false,true]"
        );
    })
}

#[tokio::test(flavor = "current_thread")]
async fn reconcile_is_a_no_op_before_any_real_pointer_input() {
    let mut page = open(HOVER_MENU).await;
    let root = page.auxiliary_root_id().unwrap();
    let document = page.documents(root).unwrap().remove(0);
    let receipt = page.reconcile_hover(&document).unwrap();
    assert!(
        !receipt.changed,
        "the seeded cursor must not fabricate hover"
    );
    assert_eq!(
        text(&mut page, "String(trigger.matches(':hover'))").await,
        "false"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn reconcile_is_pinned_while_a_button_is_held() {
    let mut page = open("<style>body{margin:0}#spot{position:absolute;left:0;top:0;width:100px;height:100px;display:none}</style><div id=root></div><div id=spot></div>").await;
    let root = page.auxiliary_root_id().unwrap();
    let document = page.documents(root).unwrap().remove(0);
    page.input(&json!([{"mouse":{"kind":"move","x":40.,"y":40.}},{"mouse":{"kind":"down"}}]))
        .await
        .unwrap();
    page.eval("spot.style.display='block'").await.unwrap();
    let receipt = page.reconcile_hover(&document).unwrap();
    assert!(!receipt.changed, "a held button pins the hover target");
    assert_eq!(
        text(&mut page, "String(spot.matches(':hover'))").await,
        "false"
    );
    page.input(&json!([{"mouse":{"kind":"up"}}])).await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn reconcile_is_pinned_while_the_pointer_is_locked() {
    let mut page = open("<style>body{margin:0}#a{position:absolute;left:0;top:0;width:100px;height:100px}#spot{position:absolute;left:0;top:0;width:100px;height:100px;display:none}</style><div id=a></div><div id=spot></div>").await;
    let root = page.auxiliary_root_id().unwrap();
    let document = page.documents(root).unwrap().remove(0);
    // The click (trusted activation) requests lock; the native lock holder is set
    // synchronously at request time, so it pins hover even before the grant task runs.
    page.eval("document.querySelector('#a').addEventListener('click',()=>document.querySelector('#a').requestPointerLock())").await.unwrap();
    page.input(&json!([{"mouse":{"kind":"click","x":20.,"y":20.}}]))
        .await
        .unwrap();
    page.eval("spot.style.display='block'").await.unwrap();
    let receipt = page.reconcile_hover(&document).unwrap();
    assert!(!receipt.changed, "pointer lock pins the hover target");
    assert_eq!(
        text(&mut page, "String(spot.matches(':hover'))").await,
        "false"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn reconcile_rejects_a_stale_document_handle() {
    let mut page = open("<style>body{margin:0}iframe{position:absolute;left:0;top:0;width:100px;height:100px;border:0}</style><iframe srcdoc='<div>child</div>'></iframe>").await;
    let root = page.auxiliary_root_id().unwrap();
    let frame = page.documents(root).unwrap().remove(1);
    page.eval("document.querySelector('iframe').remove()")
        .await
        .unwrap();
    let error = page.reconcile_hover(&frame).unwrap_err();
    assert!(
        error.contains("stale") || error.contains("detached"),
        "{error}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn reconcile_cancelled_mid_pass_reports_dispatch_failure() {
    let mut page = open("<style>body{margin:0}#spot{position:absolute;left:0;top:0;width:100px;height:100px;display:none}</style><div id=root></div><div id=spot></div>").await;
    let root = page.auxiliary_root_id().unwrap();
    let document = page.documents(root).unwrap().remove(0);
    page.input(&json!([{"mouse":{"kind":"move","x":40.,"y":40.}}]))
        .await
        .unwrap();
    page.eval("spot.style.display='block'").await.unwrap();
    // A pre-set command-cancel flag makes the maintenance authority's first boundary
    // dispatch fail (op_host_input_check rejects), so the pass reports failure cleanly.
    let flag = Arc::new(AtomicBool::new(true));
    page.set_command_cancel_flag(flag.clone());
    let error = page.reconcile_hover(&document).unwrap_err();
    // Under coverage instrumentation the per-pass watchdog can trip before the
    // cancel flag reaches a boundary dispatch; the pass still reports failure.
    assert!(
        error.contains("canceled") || error.contains("dispatch") || error.contains("budget"),
        "{error}"
    );
    flag.store(false, Ordering::Release);
}

#[tokio::test(flavor = "current_thread")]
async fn reconcile_bounds_a_runaway_boundary_listener() {
    let mut page = open("<style>body{margin:0}#spot{position:absolute;left:0;top:0;width:100px;height:100px;display:none}</style><div id=root></div><div id=spot></div>").await;
    let root = page.auxiliary_root_id().unwrap();
    let document = page.documents(root).unwrap().remove(0);
    page.input(&json!([{"mouse":{"kind":"move","x":40.,"y":40.}}]))
        .await
        .unwrap();
    page.eval(
        "spot.addEventListener('pointerover',()=>{while(true){}});spot.style.display='block'",
    )
    .await
    .unwrap();
    page.set_command_budget_ms(200).unwrap();
    let error = page.reconcile_hover(&document).unwrap_err();
    assert!(error.contains("budget"), "{error}");
}

#[tokio::test(flavor = "current_thread")]
async fn commit_op_admits_live_chains_and_rejects_foreign_or_non_element_nodes() {
    let mut page = open("<style>body{margin:0}iframe{position:absolute;left:0;top:0;width:100px;height:100px;border:0}#trigger{position:absolute;left:0;top:0;width:50px;height:50px}</style><div id=trigger></div><iframe srcdoc='<div id=q>child</div>'></iframe>").await;
    let root = page.auxiliary_root_id().unwrap();
    let handles = page.documents(root).unwrap();
    let main = handles[0].clone();
    let frame = handles[1].clone();
    // A fresh document has an empty chain: committing empty is an unchanged no-op (0).
    assert_eq!(
        page.commit_hover_for_testing(&main, &[], None, false)
            .unwrap(),
        0
    );
    // A real element chain changes the committed state (1); recommitting it is unchanged (0).
    assert_eq!(
        page.commit_hover_for_testing(&main, &["#trigger"], None, false)
            .unwrap(),
        1
    );
    assert_eq!(
        page.commit_hover_for_testing(&main, &["#trigger"], None, false)
            .unwrap(),
        0
    );
    // A node from another physical document is rejected atomically.
    let foreign = page
        .commit_hover_for_testing(&main, &["#trigger"], Some((&frame, "#q")), false)
        .unwrap_err();
    assert!(foreign.contains("rejected"), "{foreign}");
    // A non-element chain entry is rejected before any commit.
    let bad = page
        .commit_hover_for_testing(&main, &[], None, true)
        .unwrap_err();
    assert!(bad.contains("not an element"), "{bad}");
    // An unmatched selector surfaces honestly rather than committing a null node.
    let missing = page
        .commit_hover_for_testing(&main, &["#absent"], None, false)
        .unwrap_err();
    assert!(missing.contains("No element matched"), "{missing}");
}

#[tokio::test(flavor = "current_thread")]
async fn typed_mouse_commands_drive_the_same_hover_boundary() {
    let mut page = open(HOVER_MENU).await;
    let root = page.auxiliary_root_id().unwrap();
    let document = page.documents(root).unwrap().remove(0);
    // The typed Rust mouse API commits native :hover through the one shared path.
    page.mouse_input(&[MouseCommand::Move {
        x: 50.,
        y: 50.,
        steps: 1,
        modifiers: None,
    }])
    .await
    .unwrap();
    assert_eq!(
        text(&mut page, "String(trigger.matches(':hover'))").await,
        "true"
    );
    page.mouse_input_in_document(
        &document,
        &[MouseCommand::Move {
            x: 250.,
            y: 50.,
            steps: 1,
            modifiers: None,
        }],
    )
    .await
    .unwrap();
    assert_eq!(
        text(&mut page, "String(trigger.matches(':hover'))").await,
        "false"
    );
}

#[test]
fn hover_reconcile_receipt_is_serializable() {
    let receipt = HoverReconcile {
        changed: true,
        revision: 7,
    };
    let value = serde_json::to_value(receipt).unwrap();
    assert_eq!(value, json!({"changed": true, "revision": 7}));
    assert_eq!(
        serde_json::from_value::<HoverReconcile>(value).unwrap(),
        receipt
    );
}
