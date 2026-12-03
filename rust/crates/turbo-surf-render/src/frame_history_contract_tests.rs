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
