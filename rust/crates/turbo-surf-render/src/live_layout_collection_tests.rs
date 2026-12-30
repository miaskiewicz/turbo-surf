use super::*;
use crate::{DocumentHandle, PageSession};
use serde_json::{json, Value};

async fn open(html: &str) -> (PageSession, DocumentHandle) {
    let mut page = PageSession::open(html, "https://collection.test/", "", "", 30000)
        .await
        .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let document = page.documents(root).unwrap().remove(0);
    (page, document)
}
fn read(page: &mut PageSession, document: &DocumentHandle, source: &str) -> Value {
    serde_json::from_str(&page.read_mcp_shape_for_test(document, source).unwrap()).unwrap()
}
fn counts() -> (usize, usize) {
    COUNTS.with(|counts| counts.replace((0, 0)))
}
const BOXES: &str = "return Array.from(document.querySelectorAll('button'),node=>{const box=node.getBoundingClientRect();return [box.x,box.y,box.width,box.height]});";

#[tokio::test(flavor = "current_thread")]
async fn collection_captures_once_preserves_geometry_and_rebuilds_after_next_command_mutation() {
    let (mut page, document) = open("<style>button{padding:0;border:0;width:40px;height:20px}</style><button>A</button><button>B</button><button>C</button>").await;
    counts();
    let ordinary: Value =
        serde_json::from_str(&page.read_in_document(&document, BOXES).unwrap()).unwrap();
    assert_eq!(counts().0, 3);
    let collected = read(&mut page, &document, BOXES);
    assert_eq!(collected, ordinary);
    assert_eq!(counts(), (1, 2));
    assert!(current().is_none());
    page.eval_in_document(
        &document,
        "document.querySelector('button').style.width='90px';true",
    )
    .await
    .unwrap();
    let changed = read(&mut page, &document, BOXES);
    assert_eq!(changed[0][2], 90);
    assert_eq!(counts(), (1, 2));
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn unexpected_in_collection_mutation_never_serves_old_boxes() {
    let (mut page, document) =
        open("<button style='width:40px;padding:0;border:0'>A</button>").await;
    counts();
    let result = read(&mut page, &document, "const node=document.querySelector('button');const first=node.getBoundingClientRect().width;node.style.width='90px';return [first,node.getBoundingClientRect().width];");
    assert_eq!(result, json!([40, 90]));
    assert_eq!(counts().0, 2);
    assert!(current().is_none());
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn partial_query_certificate_cannot_admit_another_animated_source() {
    // Same native independence fixture as tests/layout_query_cache.rs.
    let html = "<style>@keyframes spin{to{transform:rotate(360deg)}}#clip{position:absolute;left:500px;top:500px;width:40px;height:40px;overflow:hidden}#spin{width:20px;height:20px;animation:spin 1s linear infinite}#target{width:60px;height:20px}</style><div id=clip><div id=spin></div></div><div id=target></div>";
    let (mut page, document) = open(html).await;
    counts();
    let result = read(&mut page, &document, "const target=document.querySelector('#target');const a=target.getBoundingClientRect().width;const b=target.getBoundingClientRect().width;let rejected=false;try{document.querySelector('#spin').getBoundingClientRect()}catch(error){rejected=error.message.includes('animation resource')}return [a,b,rejected];");
    assert_eq!(result, json!([60, 60, true]));
    // Both target reads and the rejected animated-source attempt capture.
    assert_eq!(counts(), (3, 0));
    assert!(current().is_none());
    page.close();
}

#[test]
fn nested_guards_restore_prior_scope_on_normal_error_and_unwind_paths() {
    assert!(current().is_none());
    let outer = Guard::enter(1);
    let outer_slot = current().unwrap();
    {
        let _inner = Guard::enter(2);
        assert_eq!(current().unwrap().document, 2);
    }
    assert!(Rc::ptr_eq(&current().unwrap(), &outer_slot));
    fn failing_scope() -> Result<(), &'static str> {
        let _inner = Guard::enter(3);
        Err("failed")
    }
    let result = failing_scope();
    assert_eq!(result, Err("failed"));
    assert!(Rc::ptr_eq(&current().unwrap(), &outer_slot));
    assert!(std::panic::catch_unwind(|| {
        let _inner = Guard::enter(4);
        panic!("interrupted")
    })
    .is_err());
    assert!(Rc::ptr_eq(&current().unwrap(), &outer_slot));
    drop(outer);
    assert!(current().is_none());
}

#[tokio::test(flavor = "current_thread")]
async fn budget_stop_and_guest_serialization_leave_no_collection_scope() {
    let (mut page, document) = open("<button>A</button>").await;
    page.set_command_budget_ms(20).unwrap();
    assert!(page
        .read_mcp_shape_for_test(&document, "while(true){}")
        .is_err());
    assert!(current().is_none());
    page.set_command_budget_ms(1000).unwrap();
    counts();
    let result = read(
        &mut page,
        &document,
        "const node=document.querySelector('button');const first=node.getBoundingClientRect().width;return {toJSON(){return [first,node.getBoundingClientRect().width]}};",
    );
    assert_eq!(result.as_array().unwrap().len(), 2);
    assert_eq!(
        counts(),
        (2, 0),
        "guest serialization must run after collection scope ends"
    );
    assert!(current().is_none());
    page.eval_in_document(
        &document,
        "document.querySelector('button').style.width='90px';true",
    )
    .await
    .unwrap();
    assert_eq!(read(&mut page, &document, BOXES)[0][2], 90);
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn cssom_and_live_selector_state_invalidate_same_read_geometry() {
    const HTML: &str = "<style>#a{width:40px;padding:0;border:0}#a:checked{width:90px}</style><input type=checkbox id=a>";
    const SOURCE: &str = "const a=document.querySelector('#a');const first=a.getBoundingClientRect().width;document.styleSheets[0].cssRules[0].style.width='80px';const second=a.getBoundingClientRect().width;a.checked=true;return {widths:[first,second,a.getBoundingClientRect().width],checked:a.checked,matchesChecked:a.matches(':checked'),computedWidth:getComputedStyle(a).width};";
    let (mut ordinary_page, ordinary_document) = open(HTML).await;
    let ordinary: Value = serde_json::from_str(
        &ordinary_page
            .read_in_document(&ordinary_document, SOURCE)
            .unwrap(),
    )
    .unwrap();
    ordinary_page.close();
    let (mut page, document) = open(HTML).await;
    counts();
    let collected = read(&mut page, &document, SOURCE);
    let recorded = counts();
    assert_eq!(
        ordinary["widths"],
        json!([40, 80, 90]),
        "ordinary baseline: {ordinary}; collected: {collected}; counters: {recorded:?}"
    );
    assert_eq!(
        collected, ordinary,
        "collection must match uncached checked and CSSOM state"
    );
    assert_eq!(recorded, (3, 0));
    assert!(current().is_none());
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn foreign_frame_geometry_never_uses_the_outer_document_memo() {
    let (mut page, document) = open("<button style='width:40px;padding:0;border:0'>Root</button><iframe srcdoc=\"<button style='width:90px;padding:0;border:0'>Child</button>\"></iframe>").await;
    counts();
    let widths = read(&mut page, &document, "const root=document.querySelector('button');const child=document.querySelector('iframe').contentDocument.querySelector('button');return [root.getBoundingClientRect().width,child.getBoundingClientRect().width,root.getBoundingClientRect().width];");
    assert_eq!(widths, json!([40, 90, 40]));
    assert!(
        counts().0 >= 2,
        "the foreign document requires its own capture"
    );
    assert!(current().is_none());
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn native_collection_1024_and_8192_boxes_use_one_capture_with_original_budget() {
    for count in [1024, 8192] {
        let html = format!(
            "<style>button{{width:40px;height:20px;padding:0;border:0}}</style>{}",
            "<button>A</button>".repeat(count)
        );
        let (mut page, document) = open(&html).await;
        counts();
        let started = std::time::Instant::now();
        let boxes = read(&mut page, &document, BOXES);
        assert_eq!(boxes.as_array().unwrap().len(), count);
        assert_eq!(boxes[0][2], 40);
        assert_eq!(boxes[count - 1][3], 20);
        assert_eq!(counts(), (1, count - 1));
        eprintln!(
            "native collection count={count} elapsed={:?} original_budget_ms=5000",
            started.elapsed()
        );
        assert!(current().is_none());
        page.close();
    }
}

#[tokio::test(flavor = "current_thread")]
async fn child_resize_refreshes_viewport_before_testing_collection_memo() {
    let (mut page, _) = open("<iframe style='width:100px;height:80px;border:0' srcdoc=\"<style>html,body{margin:0}button{display:block;width:100%;padding:0;border:0}</style><button>A</button>\"></iframe>").await;
    let root = page.auxiliary_root_id().unwrap();
    let child = page
        .documents(root)
        .unwrap()
        .into_iter()
        .find(|document| !document.is_main_frame())
        .unwrap();
    let widths = read(&mut page, &child, "const button=document.querySelector('button');const first=button.getBoundingClientRect().width;frameElement.style.width='200px';return [first,button.getBoundingClientRect().width];");
    assert_eq!(widths, json!([100, 200]));
    assert!(current().is_none());
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn programmatic_focus_preserves_the_existing_unfocused_window_baseline() {
    const HTML: &str = "<style>#a{width:40px;padding:0;border:0}#a:focus{width:90px}</style><button id=a>A</button>";
    const SOURCE: &str = "const a=document.querySelector('#a');const first=a.getBoundingClientRect().width;document.styleSheets[0].cssRules[0].style.width='80px';const second=a.getBoundingClientRect().width;a.focus();return {widths:[first,second,a.getBoundingClientRect().width],active:document.activeElement?.id,matchesFocus:a.matches(':focus'),computedWidth:getComputedStyle(a).width};";
    let (mut ordinary_page, ordinary_document) = open(HTML).await;
    let ordinary: Value = serde_json::from_str(
        &ordinary_page
            .read_in_document(&ordinary_document, SOURCE)
            .unwrap(),
    )
    .unwrap();
    ordinary_page.close();
    let (mut page, document) = open(HTML).await;
    let collected = read(&mut page, &document, SOURCE);
    // This PageSession fixture has no focused window; programmatic focus sets the
    // active element but does not make :focus match. The cache must preserve it.
    assert_eq!(
        ordinary,
        json!({"widths":[40,80,80],"active":"a","matchesFocus":false,"computedWidth":"80px"})
    );
    assert_eq!(collected, ordinary);
    assert!(current().is_none());
    page.close();
}
