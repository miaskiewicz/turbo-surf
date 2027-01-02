//! Driver liveness checks accept only the actual document of the retained request.
use super::*;
use turbo_dom_browser_env::host_internals::AuxiliaryContextId;

#[tokio::test(flavor = "current_thread")]
async fn unsupported_srcdoc_fragment_preserves_the_document_and_skips_unload() {
    let mut page = PageSession::open(
        "<iframe srcdoc='<button>child</button>'></iframe>",
        "https://fragment-owner.test/root",
        "",
        "",
        3000,
    )
    .await
    .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let child = page
        .documents(root)
        .unwrap()
        .into_iter()
        .find(|doc| !doc.is_main_frame())
        .unwrap();
    page.eval_in_document(
        &child,
        "(()=>{window.leaves=0;onbeforeunload=()=>{leaves++};return true})()",
    )
    .await
    .unwrap();
    let url = child.url().unwrap();
    assert_eq!(url, "about:srcdoc");
    let error = page
        .begin_document_navigation(&child, &format!("{url}#marker"))
        .err()
        .expect("srcdoc fragment is outside driver frame URL support");
    assert_eq!(error, "Frame navigation supports HTTP(S) or about:blank");
    let current = page
        .documents(root)
        .unwrap()
        .into_iter()
        .find(|document| document.token() == child.token())
        .unwrap();
    assert_eq!(current.generation(), child.generation());
    assert_eq!(
        page.read_in_document(&current, "return [location.href,window.leaves];")
            .unwrap(),
        r#"["about:srcdoc",0]"#
    );
    let request = page
        .begin_document_request(&current, "about:blank", Some(r#"{"method":"GET"}"#), None)
        .unwrap();
    assert!(registry(&page.rt).unwrap().borrow()[&request.key]
        .completion
        .is_some());
    drop(request);
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn child_leave_blocks_reentrant_location_and_form_work_without_replacing_owner() {
    let mut page=PageSession::open("<iframe srcdoc='<form action=about:blank method=post><input name=x value=one></form>'></iframe>","https://reentrant-child.test/root","","",3000).await.unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let child = page
        .documents(root)
        .unwrap()
        .into_iter()
        .find(|doc| !doc.is_main_frame())
        .unwrap();
    page.eval_expression("window.originalChild=frames[0].document;window.childLeaves=0;frames[0].onbeforeunload=()=>{childLeaves++;frames[0].location.href='about:blank#must-not-load';frames[0].document.forms[0].submit()};void 0").await.unwrap();
    assert!(before_unload::check(&mut page.rt, root, 1000).unwrap());
    assert_eq!(
        page.eval_json_expression(
            "[childLeaves,frames[0].document===originalChild,frames[0].location.href]"
        )
        .await
        .unwrap(),
        r#"[1,true,"about:srcdoc"]"#
    );
    let current = page
        .documents(root)
        .unwrap()
        .into_iter()
        .find(|doc| !doc.is_main_frame())
        .unwrap();
    assert_eq!(current.generation(), child.generation());
    assert!(page
        .rt
        .op_state()
        .borrow()
        .try_borrow::<form_submission::Queue>()
        .is_none_or(|queue| queue.0.is_empty()));
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn nested_frame_navigation_watchdog_preserves_active_owner_and_session_reuse() {
    let mut page = PageSession::open(
        "<iframe srcdoc='<p>child</p>'></iframe>",
        "https://nested-deadline.test/root",
        "",
        "",
        3000,
    )
    .await
    .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let child = page
        .documents(root)
        .unwrap()
        .into_iter()
        .find(|doc| !doc.is_main_frame())
        .unwrap();
    page.eval_in_document(
        &child,
        "(()=>{onbeforeunload=()=>{while(true){}};return true})()",
    )
    .await
    .unwrap();
    page.set_execution_budget_for_testing(30);
    let owner = Watchdog::start(page.rt.v8_isolate(), 2000);
    let error = match page.begin_document_navigation(&child, "about:blank") {
        Ok(_) => panic!("infinite child leave unexpectedly admitted navigation"),
        Err(error) => error,
    };
    assert!(error.contains("deadline"), "{error}");
    assert!(Watchdog::any_active(page.rt.v8_isolate()));
    assert!(
        !owner.exceeded.load(Ordering::Acquire),
        "inner 30ms deadline consumed the outer two-second budget"
    );
    assert!(!owner.done.load(Ordering::Acquire));
    drop(owner);
    page.rt.v8_isolate().cancel_terminate_execution();
    page.set_execution_budget_for_testing(3000);
    assert_eq!(
        page.eval_json_expression(
            "document.querySelector('iframe').contentDocument.body.textContent"
        )
        .await
        .unwrap(),
        r#""child""#
    );
    page.close();
}

fn document(page: &mut PageSession, expression: &str) -> v8::Global<v8::Value> {
    let root = page.auxiliary_root_id().unwrap();
    let _activation = page.rt.activation_key().enter();
    auxiliary_pages::execute_target(&mut page.rt, AuxiliaryContextId(root), expression, false)
        .unwrap()
}

fn active(page: &mut PageSession, document: &v8::Global<v8::Value>, key: u64) -> bool {
    let _activation = page.rt.activation_key().enter();
    let context = private_infrastructure::context(&mut page.rt).unwrap();
    deno_core::scope!(scope, page.rt);
    let context = v8::Local::new(scope, context);
    let scope = &mut v8::ContextScope::new(scope, context);
    let core = context.get_slot::<RuntimeCore>().unwrap();
    let core = crate::context_ownership::local(scope, &core.0);
    let ops = private_boundary::frame_probe::own_value(scope, core, "ops")
        .unwrap()
        .to_object(scope)
        .unwrap();
    let function =
        private_boundary::frame_probe::own_value(scope, ops, "op_driver_navigation_active")
            .unwrap();
    let function = v8::Local::<v8::Function>::try_from(function).unwrap();
    let document = v8::Local::new(scope, document);
    let key = v8::BigInt::new_from_u64(scope, key);
    let receiver = v8::undefined(scope);
    function
        .call(scope, receiver.into(), &[document, key.into()])
        .unwrap()
        .is_true()
}

#[tokio::test(flavor = "current_thread")]
async fn registered_driver_liveness_rejects_unregistered_foreign_and_canceled_real_documents() {
    let mut page = PageSession::open(
        "<iframe id=child srcdoc='<p>child</p>'></iframe><iframe id=peer srcdoc='<p>peer</p>'></iframe>",
        "https://driver-active.test/root",
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    let root = document(&mut page, "document");
    let child = document(
        &mut page,
        "document.getElementById('child').contentDocument",
    );
    let peer = document(&mut page, "document.getElementById('peer').contentDocument");
    let alternate = document(
        &mut page,
        "document.implementation.createHTMLDocument('detached')",
    );
    assert!(!active(&mut page, &root, 1));
    assert!(!active(&mut page, &alternate, 1));
    let page_id = page.auxiliary_root_id().unwrap();
    let documents = page.documents(page_id).unwrap();
    let handle = documents.iter().find(|doc| !doc.is_main_frame()).unwrap();
    let navigation = page
        .begin_document_navigation(handle, "about:blank")
        .unwrap();
    assert!(active(&mut page, &child, navigation.key));
    assert!(!active(&mut page, &peer, navigation.key));
    assert!(!active(&mut page, &root, navigation.key));
    let canceled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    drop(navigation);
    page.set_command_cancel_flag(canceled.clone());
    let navigation = page
        .begin_document_navigation(handle, "about:blank")
        .unwrap();
    assert!(active(&mut page, &child, navigation.key));
    canceled.store(true, Ordering::Release);
    assert!(!active(&mut page, &child, navigation.key));
    canceled.store(false, Ordering::Release);
    assert!(active(&mut page, &child, navigation.key));
    let key = navigation.key;
    drop(navigation);
    assert!(!active(&mut page, &child, key));
}
