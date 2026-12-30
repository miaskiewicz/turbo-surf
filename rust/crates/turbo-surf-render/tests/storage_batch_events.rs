//! Real storage imports publish ordered peer events and reject a whole oversized batch.
use serde_json::{json, Value};
use turbo_surf_core::request_context::ClientHints;
use turbo_surf_render::{BrowserStorage, DocumentHandle, PageSession};

async fn page(peers: usize) -> (PageSession, DocumentHandle) {
    let html = format!(
        "<p>Root</p>{}",
        "<iframe srcdoc='<p>Peer</p>'></iframe>".repeat(peers)
    );
    let mut page = PageSession::open_with_browsing_state(
        &html,
        "https://storage-batch.test/root",
        "",
        "",
        60000,
        "",
        ClientHints::default(),
        &[],
        BrowserStorage::default(),
    )
    .await
    .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let document = page
        .documents(root)
        .unwrap()
        .into_iter()
        .find(|doc| doc.is_main_frame())
        .unwrap();
    (page, document)
}
async fn eval(page: &mut PageSession, document: &DocumentHandle, source: &str) -> Value {
    serde_json::from_str(&page.eval_in_document(document, source).await.unwrap()).unwrap()
}
async fn command(page: &mut PageSession, document: &DocumentHandle, args: Value) -> Value {
    serde_json::from_str(
        &page
            .storage_in_document(document, &args.to_string())
            .await
            .unwrap(),
    )
    .unwrap()
}
fn entry(key: &str, value: &str) -> Value {
    json!({"key":{"units":key.encode_utf16().collect::<Vec<_>>()},"value":{"units":value.encode_utf16().collect::<Vec<_>>()}})
}
#[tokio::test(flavor = "current_thread")]
async fn native_batch_import_notifies_each_peer_in_order_and_excludes_writer() {
    let (mut page, document) = page(2).await;
    assert_eq!(eval(&mut page,&document,"(()=>{localStorage.setItem('baseline','old');window.batchEvents=[];for(const frame of document.querySelectorAll('iframe')){const w=frame.contentWindow;w.batchEvents=[];w.addEventListener('storage',e=>{if(e.key!=='baseline')w.batchEvents.push([e.key,e.oldValue,e.newValue,e.storageArea===w.localStorage,e.isTrusted,e.url])})}window.addEventListener('storage',e=>batchEvents.push(e.key));return document.querySelectorAll('iframe').length})()").await,2);
    let receipt = command(&mut page,&document,json!({"op":"storage_import","area":"local","mode":"replace","entries":[entry("one","1"),entry("two","2")],"max_bytes":32768})).await;
    assert_eq!(receipt["committed"], true);
    let receivers = page.documents(document.page_id()).unwrap();
    assert_eq!(receivers.len(), 3);
    let mut observed = Value::Null;
    for _ in 0..8 {
        // Synchronous eval completion does not advance unrelated native event tasks.
        for receiver in &receivers {
            page.poll_document_work(receiver).await.unwrap();
        }
        observed = eval(&mut page,&document,"[batchEvents,Array.from(document.querySelectorAll('iframe'),f=>f.contentWindow.batchEvents)]").await;
        if observed[1]
            .as_array()
            .unwrap()
            .iter()
            .all(|events| events.as_array().unwrap().len() == 3)
        {
            break;
        }
    }
    assert_eq!(observed[0], json!([]));
    let expected = json!([
        [
            null,
            null,
            null,
            true,
            true,
            "https://storage-batch.test/root"
        ],
        [
            "one",
            null,
            "1",
            true,
            true,
            "https://storage-batch.test/root"
        ],
        [
            "two",
            null,
            "2",
            true,
            true,
            "https://storage-batch.test/root"
        ]
    ]);
    assert_eq!(observed[1], json!([expected.clone(), expected]));
    assert_eq!(eval(&mut page,&document,"[localStorage.length,localStorage.getItem('baseline'),localStorage.getItem('one'),localStorage.getItem('two')]").await,json!([2,null,"1","2"]));
    page.close();
}
#[tokio::test(flavor = "current_thread")]
async fn native_batch_peer_task_overflow_rejects_all_backing_and_event_changes() {
    let (mut page, document) = page(33).await;
    assert_eq!(eval(&mut page,&document,"(()=>{localStorage.setItem('baseline','keep');window.batchEvents=[];for(const frame of document.querySelectorAll('iframe')){const w=frame.contentWindow;w.batchEvents=[];if(w.localStorage.getItem('baseline')!=='keep')throw Error('peer area mismatch');w.addEventListener('storage',e=>{if(e.key&&e.key.startsWith('new'))w.batchEvents.push(e.key)})}return document.querySelectorAll('iframe').length})()").await,33);
    let entries = (0..256)
        .map(|index| entry(&format!("new{index}"), "value"))
        .collect::<Vec<_>>();
    let error = page.storage_in_document(&document,&json!({"op":"storage_import","area":"local","mode":"merge","entries":entries,"max_bytes":32768}).to_string()).await.unwrap_err();
    assert!(
        error.contains("Pending storage event budget exceeded"),
        "{error}"
    );
    assert_eq!(eval(&mut page,&document,"[localStorage.length,localStorage.getItem('baseline'),localStorage.getItem('new0'),Array.from(document.querySelectorAll('iframe'),f=>[f.contentWindow.localStorage.length,f.contentWindow.batchEvents.length])]").await,json!([1,"keep",null,vec![json!([1,0]);33]]));
    let receipt = command(&mut page,&document,json!({"op":"storage_import","area":"local","mode":"merge","entries":[entry("new-recovered","ok")],"max_bytes":32768})).await;
    assert_eq!(receipt["committed"], true);
    assert_eq!(
        eval(
            &mut page,
            &document,
            "localStorage.getItem('new-recovered')"
        )
        .await,
        "ok"
    );
    page.close();
}
