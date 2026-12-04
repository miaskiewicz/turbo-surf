//! Retained frame actions remain bound to their source document and receipt.
use super::*;

async fn page() -> PageSession {
    PageSession::open(
        "<iframe srcdoc='<p>child</p>'></iframe><iframe srcdoc='<p>peer</p>'></iframe>",
        "https://frame-history.test/root",
        "",
        "",
        5000,
    )
    .await
    .unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn history_action_limit_releases_capacity_when_receipts_drop() {
    let mut page = page().await;
    let root = page.auxiliary_root_id().unwrap();
    let documents = page.documents(root).unwrap();
    let child = documents.iter().find(|doc| !doc.is_main_frame()).unwrap();
    let _activation = page.rt.activation_key().enter();
    let selected = input_documents::resolve(&mut page.rt, child).unwrap();
    deno_core::scope!(scope, page.rt);
    let context = v8::Local::new(scope, selected);
    let initial_cursor = context.get_slot::<HistorySlot>().unwrap().0.borrow().cursor;
    let mut pending = Vec::new();
    for _ in 0..32 {
        pending.push(navigate(scope, context, 0).unwrap());
    }
    let error = navigate(scope, context, 0).err().unwrap();
    assert_eq!(error, "At most 32 frame history actions may be pending");
    assert_eq!(
        context.get_slot::<HistorySlot>().unwrap().0.borrow().cursor,
        initial_cursor
    );
    drop(pending.pop());
    let accepted = navigate(scope, context, 0).unwrap();
    assert!(restore(scope, context, accepted.receipt.key).is_ok());
    drop(accepted);
    drop(pending);
    let state = JsRuntime::op_state_from(scope);
    assert!(state.borrow().borrow::<Actions>().0.borrow().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn history_actions_reject_another_live_document_without_advancing_either_cursor() {
    let mut page = page().await;
    let root = page.auxiliary_root_id().unwrap();
    let documents = page.documents(root).unwrap();
    let children: Vec<_> = documents
        .iter()
        .filter(|doc| !doc.is_main_frame())
        .collect();
    assert_eq!(children.len(), 2);
    let _activation = page.rt.activation_key().enter();
    let first = input_documents::resolve(&mut page.rt, children[0]).unwrap();
    let peer = input_documents::resolve(&mut page.rt, children[1]).unwrap();
    deno_core::scope!(scope, page.rt);
    let first = v8::Local::new(scope, first);
    let peer = v8::Local::new(scope, peer);
    let initial: Vec<_> = [first, peer]
        .iter()
        .map(|context| {
            let history = context.get_slot::<HistorySlot>().unwrap();
            let history = history.0.borrow();
            (history.entries.len(), history.cursor)
        })
        .collect();
    let pending = navigate(scope, first, 0).unwrap();
    let key = pending.receipt.key;
    assert!(restore(scope, peer, key)
        .err()
        .unwrap()
        .to_string()
        .contains("Frame history source document changed"));
    assert!(restore(scope, first, key).is_ok());
    assert!(prepare_commit(scope, peer, Some(key))
        .err()
        .unwrap()
        .to_string()
        .contains("Frame history source document changed"));
    assert!(restore(scope, first, key)
        .err()
        .unwrap()
        .to_string()
        .contains("Frame history action expired"));
    for (context, expected) in [first, peer].into_iter().zip(initial) {
        let history = context.get_slot::<HistorySlot>().unwrap();
        let history = history.0.borrow();
        assert_eq!((history.entries.len(), history.cursor), expected);
    }
    drop(pending);
}

#[tokio::test(flavor = "current_thread")]
async fn local_history_import_rejects_a_live_root_and_keeps_both_documents_usable() {
    let mut page = page().await;
    let root = page.auxiliary_root_id().unwrap();
    let documents = page.documents(root).unwrap();
    let main = documents.iter().find(|doc| doc.is_main_frame()).unwrap();
    let child = documents.iter().find(|doc| !doc.is_main_frame()).unwrap();
    page.eval_in_document(main, "history.replaceState({owner:'root'},'');true")
        .await
        .unwrap();
    page.eval_in_document(child, "history.pushState({owner:'child'},'');true")
        .await
        .unwrap();
    {
        let _activation = page.rt.activation_key().enter();
        let main_context = input_documents::resolve(&mut page.rt, main).unwrap();
        let child_context = input_documents::resolve(&mut page.rt, child).unwrap();
        deno_core::scope!(scope, page.rt);
        let main_context = v8::Local::new(scope, main_context);
        let child_context = v8::Local::new(scope, child_context);
        capture_local(scope, child_context, false).unwrap();
        let snapshot = {
            let history = child_context.get_slot::<HistorySlot>().unwrap();
            let history = history.0.borrow();
            history.entries[history.cursor]
                .history_state
                .clone()
                .unwrap()
        };
        {
            // Only the private helper can receive a root here; public frame navigation cannot.
            v8::tc_scope!(let scope, scope);
            let error = import_local(scope, main_context, Some(&snapshot), 0).unwrap_err();
            assert_eq!(error.to_string(), "Native frame history import failed");
            assert!(!scope.has_terminated());
            let exception = scope.exception().expect("real history callback rejection");
            assert!(exception
                .to_rust_string_lossy(scope)
                .contains("Local frame history requires a child document"));
        }
        import_local(scope, child_context, Some(&snapshot), 0).unwrap();
    }
    for (document, owner) in [(main, "root"), (child, "child")] {
        assert_eq!(
            page.read_in_document(document, "return history.state.owner;")
                .unwrap(),
            format!("\"{owner}\"")
        );
        page.eval_in_document(document, "document.body.dataset.usable='yes';true")
            .await
            .unwrap();
        assert_eq!(
            page.read_in_document(document, "return document.body.dataset.usable;")
                .unwrap(),
            "\"yes\""
        );
    }
}

#[test]
fn replay_headers_only_keep_the_entity_type_when_a_body_exists() {
    let mut response = turbo_surf_core::net::ResponseObservation {
        url: "https://frame-history.test/submit".into(),
        method: "POST".into(),
        request_headers: [
            (
                "Content-Type".into(),
                "application/x-www-form-urlencoded".into(),
            ),
            ("cookie".into(), "secret=value".into()),
            ("authorization".into(), "Bearer secret".into()),
        ]
        .into(),
        request_body: Some(b"name=value".to_vec()),
        status: 200,
        status_text: "OK".into(),
        headers: Vec::new(),
    };
    let request = Request::from_response(&response);
    assert_eq!(request.headers.len(), 1);
    assert_eq!(
        request.headers["Content-Type"],
        "application/x-www-form-urlencoded"
    );
    assert_eq!(request.body.as_deref(), Some(b"name=value".as_slice()));
    response.request_body = None;
    let request = Request::from_response(&response);
    assert!(request.headers.is_empty());
    assert!(request.body.is_none());
    response.request_body = Some(Vec::new());
    assert_eq!(Request::from_response(&response).headers.len(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn oversized_real_srcdoc_drops_retained_history_without_breaking_the_document() {
    let mut page = PageSession::open(
        "<iframe id=child></iframe>",
        "https://frame-history.test/root",
        "",
        "",
        // Parsing a 16 MiB srcdoc is slow under coverage instrumentation.
        480_000,
    )
    .await
    .unwrap();
    page.eval("document.getElementById('child').srcdoc='<p>large</p><!--'+'x'.repeat(16*1024*1024+64)+'-->';true")
        .await
        .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let documents = page.documents(root).unwrap();
    let child = documents.iter().find(|doc| !doc.is_main_frame()).unwrap();
    assert_eq!(
        page.read_in_document(child, "return document.querySelector('p').textContent;")
            .unwrap(),
        "\"large\""
    );
    {
        let _activation = page.rt.activation_key().enter();
        let selected = input_documents::resolve(&mut page.rt, child).unwrap();
        deno_core::scope!(scope, page.rt);
        let context = v8::Local::new(scope, selected);
        let history = context.get_slot::<HistorySlot>().unwrap();
        assert!(history.0.borrow().entries.is_empty());
        assert_eq!(
            (history.0.borrow().cursor, history.0.borrow().bytes),
            (0, 0)
        );
        assert!(capture_local(scope, context, false).is_ok());
        assert!(reload_fallback(scope, context).unwrap().is_none());
        assert!(navigate(scope, context, 0)
            .err()
            .unwrap()
            .contains("no entry in that direction"));
    }
    page.eval("document.getElementById('child').srcdoc='<p>recovered</p>';true")
        .await
        .unwrap();
    let documents = page.documents(root).unwrap();
    let recovered = documents.iter().find(|doc| !doc.is_main_frame()).unwrap();
    assert_ne!(recovered.generation(), child.generation());
    assert_eq!(
        page.read_in_document(recovered, "return document.querySelector('p').textContent;")
            .unwrap(),
        "\"recovered\""
    );
}

#[tokio::test(flavor = "current_thread")]
async fn real_history_state_cannot_grow_a_large_retained_srcdoc_past_the_byte_limit() {
    let mut page = PageSession::open(
        "<iframe id=child></iframe>",
        "https://frame-history.test/root",
        "",
        "",
        // Parsing a 15 MiB srcdoc is slow under coverage instrumentation.
        480_000,
    )
    .await
    .unwrap();
    page.eval("document.getElementById('child').srcdoc='<p>large</p><!--'+'x'.repeat(15*1024*1024)+'-->';true")
        .await
        .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let documents = page.documents(root).unwrap();
    let child = documents.iter().find(|doc| !doc.is_main_frame()).unwrap();
    page.eval_in_document(
        child,
        "history.replaceState('s'.repeat(3*1024*1024),'');true",
    )
    .await
    .unwrap();
    let (before, entries);
    {
        let _activation = page.rt.activation_key().enter();
        let selected = input_documents::resolve(&mut page.rt, child).unwrap();
        deno_core::scope!(scope, page.rt);
        let context = v8::Local::new(scope, selected);
        let history = context.get_slot::<HistorySlot>().unwrap();
        before = history.0.borrow().bytes;
        entries = history.0.borrow().entries.len();
        assert!(before < MAX_BYTES);
        assert!(capture_local(scope, context, false)
            .unwrap_err()
            .to_string()
            .contains("Frame history state exceeds retention bound"));
        assert_eq!(history.0.borrow().bytes, before);
        assert_eq!(history.0.borrow().entries.len(), entries);
    }
    assert_eq!(
        page.read_in_document(child, "return history.state.length;")
            .unwrap(),
        (3 * 1024 * 1024).to_string()
    );
    page.eval_in_document(child, "history.replaceState({recovered:true},'');true")
        .await
        .unwrap();
    {
        let _activation = page.rt.activation_key().enter();
        let selected = input_documents::resolve(&mut page.rt, child).unwrap();
        deno_core::scope!(scope, page.rt);
        let context = v8::Local::new(scope, selected);
        capture_local(scope, context, false).unwrap();
        let history = context.get_slot::<HistorySlot>().unwrap();
        assert!(history.0.borrow().bytes < MAX_BYTES);
        assert_eq!(history.0.borrow().entries.len(), entries);
    }
}
