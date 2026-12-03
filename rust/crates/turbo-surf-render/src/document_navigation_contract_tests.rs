//! Driver liveness checks accept only the actual document of the retained request.
use super::*;
use turbo_dom_browser_env::host_internals::AuxiliaryContextId;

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
