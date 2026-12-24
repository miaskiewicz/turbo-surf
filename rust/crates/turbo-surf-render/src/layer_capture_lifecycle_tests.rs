use super::*;
use std::sync::{atomic::AtomicBool, Arc};

#[tokio::test(flavor = "current_thread")]
async fn layer_cancellation_deadline_and_teardown_leave_owner_usable() {
    let mut page = PageSession::open(
        "<div id=owner>ready</div>",
        "https://layers.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let document = page.documents(root).unwrap().remove(0);
    let canceled = Arc::new(AtomicBool::new(true));
    page.set_command_cancel_flag(canceled.clone());
    let error = page
        .capture_layer_stack(&document, &LayerCaptureOptions::default())
        .unwrap_err();
    assert!(
        error.contains("cancel") || error.contains("budget"),
        "{error}"
    );
    assert!(!Watchdog::any_active(page.rt.v8_isolate()));
    canceled.store(false, Ordering::Release);
    let active = page.rt.activation_key().enter();
    let error = collect(
        &mut page.rt,
        &document,
        &LayerCaptureOptions::default(),
        None,
        Instant::now() - Duration::from_millis(1),
    )
    .unwrap_err();
    assert!(error.contains("budget"), "{error}");
    drop(active);
    assert!(!Watchdog::any_active(page.rt.v8_isolate()));
    let capture = page
        .capture_layer_stack(&document, &LayerCaptureOptions::default())
        .unwrap();
    assert_eq!(capture["complete"], true);
    assert_eq!(
        page.eval_expression("document.getElementById('owner').textContent")
            .await
            .unwrap(),
        "ready"
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn layer_target_rejects_foreign_disposed_or_detached_retained_node() {
    let mut page = PageSession::open(
        "<button id=target>Go</button><iframe srcdoc='<button id=other>Other</button>'></iframe>",
        "https://layers.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    let target = page.auxiliary_root_id().unwrap();
    let documents = page.documents(target).unwrap();
    let root = documents
        .iter()
        .find(|d| d.is_main_frame())
        .unwrap()
        .clone();
    let child = documents
        .iter()
        .find(|d| !d.is_main_frame())
        .unwrap()
        .clone();
    let handle: u32 = serde_json::from_str(
        &page
            .read_in_document(
                &root,
                "return __tsNs.remoteHandleRetain(window,document.getElementById('target'));",
            )
            .unwrap(),
    )
    .unwrap();
    let capture = page
        .capture_layer_stack_for_handle(&root, &LayerCaptureOptions::default(), Some(handle))
        .unwrap();
    assert!(capture["target_source_id"].as_str().is_some());
    assert!(!capture["target_fragment_ids"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(page
        .capture_layer_stack_for_handle(&child, &LayerCaptureOptions::default(), Some(handle))
        .is_err());
    page.read_in_document(
        &root,
        "document.getElementById('target').remove();return true;",
    )
    .unwrap();
    assert!(page
        .capture_layer_stack_for_handle(&root, &LayerCaptureOptions::default(), Some(handle))
        .is_err());
    page.read_in_document(
        &root,
        &format!("__tsNs.remoteHandleDispose({handle});return true;"),
    )
    .unwrap();
    assert!(page
        .capture_layer_stack_for_handle(&root, &LayerCaptureOptions::default(), Some(handle))
        .is_err());
    page.close();
}
