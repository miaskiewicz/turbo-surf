//! Interrupted frames are excluded from input before deferred cleanup prunes them.
use super::*;

#[test]
fn deferred_retirement_hides_actual_child_from_input_before_registry_cleanup() {
    const CASE: &str = "runtime::auxiliary_navigation::navigation_deadline::input_tests::deferred_retirement_hides_actual_child_from_input_before_registry_cleanup";
    if std::env::args().any(|argument| argument == CASE) {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(interrupted_child());
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", CASE, "--test-threads=1"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains(&format!("test {CASE} ... ok")), "{stdout}");
    assert!(
        stdout.contains("test result: ok. 1 passed; 0 failed;"),
        "{stdout}"
    );
    assert!(
        output.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn pointer_driver_exists(
    page: &mut PageSession,
    target: u64,
    host: &v8::Global<v8::Value>,
) -> bool {
    deno_core::scope!(scope, page.rt);
    let parent = auxiliary_pages::context(scope, AuxiliaryContextId(target)).unwrap();
    let scope = &mut v8::ContextScope::new(scope, parent);
    let document = parent
        .get_slot::<ActiveDocument>()
        .unwrap()
        .0
        .to_local(scope)
        .unwrap();
    let core = parent.get_slot::<RuntimeCore>().unwrap();
    let core = crate::context_ownership::local(scope, &core.0);
    let ops = private_boundary::frame_probe::own_value(scope, core, "ops").unwrap();
    let ops = v8::Local::<v8::Object>::try_from(ops).unwrap();
    let op = private_boundary::frame_probe::own_value(scope, ops, "op_host_child_pointer").unwrap();
    let op = v8::Local::<v8::Function>::try_from(op).unwrap();
    let host = v8::Local::new(scope, host);
    let receiver = v8::undefined(scope);
    let result = op
        .call(scope, receiver.into(), &[document.into(), host])
        .unwrap();
    assert!(result.is_null() || result.is_function());
    result.is_function()
}

fn assert_original_document_context(
    page: &mut PageSession,
    document: &v8::Global<v8::Object>,
    owner: &v8::Global<v8::Context>,
) {
    deno_core::scope!(scope, page.rt);
    let document = v8::Local::new(scope, document);
    let owner = v8::Local::new(scope, owner);
    assert!(!document.is_proxy());
    assert_ne!(document, owner.global(scope));
    assert_eq!(document.get_creation_context(scope), Some(owner));
}

async fn interrupted_child() {
    let mut page = PageSession::open(
        "<iframe id=first srcdoc='<button id=q>first</button>'></iframe><iframe id=second srcdoc='<button id=q>second</button>'></iframe>",
        "https://deadline.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    let target = page.auxiliary_root_id().unwrap();
    page.eval("globalThis.peerClicks=0;document.getElementById('second').contentDocument.querySelector('#q').addEventListener('click',e=>{if(e.isTrusted)peerClicks++})").await.unwrap();
    let handles = page.documents(target).unwrap();
    assert_eq!(handles.len(), 3);
    assert_eq!(
        page.read_in_document(&handles[1], "return document.body.textContent;")
            .unwrap(),
        "\"first\""
    );
    page.eval_in_document(
        &handles[2],
        "history.pushState({step:1},'');history.pushState({step:2},'');true",
    )
    .await
    .unwrap();
    let peer_receipt = page.begin_document_history(&handles[2], -1).unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(document) = page.document_navigation_result(&peer_receipt).unwrap() {
            assert_eq!(document.token(), handles[2].token());
            break;
        }
        assert!(
            Instant::now() < end,
            "real peer history receipt did not settle"
        );
        page.poll_document_work(&handles[0]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let _activation = page.rt.activation_key().enter();
    let child = input_documents::resolve(&mut page.rt, &handles[1]).unwrap();
    let original_document = {
        deno_core::scope!(scope, page.rt);
        let owner = v8::Local::new(scope, &child);
        let document = owner
            .get_slot::<ActiveDocument>()
            .unwrap()
            .0
            .to_local(scope)
            .unwrap();
        v8::Global::new(scope, document)
    };
    assert_original_document_context(&mut page, &original_document, &child);
    let first = auxiliary_pages::execute_target(
        &mut page.rt,
        AuxiliaryContextId(target),
        "document.getElementById('first')",
        false,
    )
    .unwrap();
    let second = auxiliary_pages::execute_target(
        &mut page.rt,
        AuxiliaryContextId(target),
        "document.getElementById('second')",
        false,
    )
    .unwrap();
    assert!(pointer_driver_exists(&mut page, target, &first));
    assert!(pointer_driver_exists(&mut page, target, &second));
    let deadline = DriverDeadline::start(&mut page.rt, 1000, 115, target, ExecutionGoal::Complete);
    let setup = TrustedSetup::enter(&mut page.rt, target, 115).unwrap();
    let _attempt = {
        deno_core::scope!(scope, page.rt);
        let parent = auxiliary_pages::context(scope, AuxiliaryContextId(target)).unwrap();
        let scope = &mut v8::ContextScope::new(scope, parent);
        let host = v8::Local::new(scope, &first).to_object(scope).unwrap();
        let child = v8::Local::new(scope, &child);
        let attempt = new_frame_attempt(scope, parent, host).unwrap();
        bind_frame_execution(scope, child, parent, host, attempt).unwrap();
        v8::Global::new(scope, attempt)
    };
    setup.finish().unwrap();
    drop(deadline);
    let source = "globalThis.started=true;for(;;){}"
        .encode_utf16()
        .collect::<Vec<_>>();
    let failure = execute_frame_script(
        &mut page.rt,
        child.clone(),
        "https://deadline.test/endless.js",
        &source,
        None,
    )
    .expect_err("real child script must be interrupted");
    assert!(failure.deferred_interruption);
    // Materialize a fresh host signal inside a real V8 call; the wrapper contained
    // its original watchdog interrupt before returning this diagnostic result.
    page.rt.v8_isolate().terminate_execution();
    {
        deno_core::scope!(scope, page.rt);
        let owner = v8::Local::new(scope, &child);
        let scope = &mut v8::ContextScope::new(scope, owner);
        v8::tc_scope!(let scope, scope);
        let source = v8::String::new(scope, "0").unwrap();
        let result = v8::Script::compile(scope, source, None).and_then(|code| code.run(scope));
        assert!(result.is_none());
        assert!(scope.has_terminated());
        let document = v8::Local::new(scope, &original_document);
        assert_eq!(document.get_creation_context(scope), Some(owner));
        scope.cancel_terminate_execution();
    }
    page.rt.v8_isolate().cancel_terminate_execution();
    let diagnostics = page.frame_lifecycle_diagnostics_for_testing();
    assert_eq!(diagnostics["hostContexts"], 2);
    assert_eq!(diagnostics["retiredHostContexts"], 1);
    // The genuine interrupted child still occupies the registry in this interval.
    let live = page.documents(target).unwrap();
    assert_eq!(live.len(), 2);
    assert!(!live
        .iter()
        .any(|handle| handle.token() == handles[1].token()));
    assert!(live
        .iter()
        .any(|handle| handle.token() == handles[2].token()));
    assert!(!pointer_driver_exists(&mut page, target, &first));
    assert!(pointer_driver_exists(&mut page, target, &second));
    let resolved = page
        .document_navigation_result(&peer_receipt)
        .unwrap()
        .unwrap();
    assert_eq!(resolved.token(), handles[2].token());
    assert_eq!(resolved.generation(), handles[2].generation());
    retire_interrupted_frames(&mut page.rt);
    let diagnostics = page.frame_lifecycle_diagnostics_for_testing();
    assert_eq!(diagnostics["hostContexts"], 1);
    assert_eq!(diagnostics["retiredHostContexts"], 0);
    assert_original_document_context(&mut page, &original_document, &child);
    {
        deno_core::scope!(scope, page.rt);
        let owner = v8::Local::new(scope, &child);
        owner.detach_global();
        // A detached global proxy loses its context; the actual Document does not.
        assert!(owner.global(scope).get_creation_context(scope).is_none());
    }
    page.rt.v8_isolate().low_memory_notification();
    assert_original_document_context(&mut page, &original_document, &child);
    assert!(page
        .input_in_document(&handles[1], &serde_json::json!([]))
        .await
        .is_err());
    page.input_in_document(&handles[2], &serde_json::json!([{"click":"#q"}]))
        .await
        .unwrap();
    assert_eq!(page.eval_json_expression("peerClicks").await.unwrap(), "1");
}
