//! Fixed storage commands use real transactions and clean up canceled opens.
use serde_json::{json, Value};
use std::time::Duration;
use turbo_surf_core::request_context::ClientHints;
use turbo_surf_render::{BrowserStorage, DocumentHandle, PageSession};

async fn page() -> (PageSession, DocumentHandle) {
    let mut page = PageSession::open_with_browsing_state(
        "<p>Storage control</p>",
        "https://storage.test/",
        "",
        "",
        5000,
        "",
        ClientHints::default(),
        &[],
        BrowserStorage::default(),
    )
    .await
    .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let handle = page
        .documents(root)
        .unwrap()
        .into_iter()
        .find(|document| document.is_main_frame())
        .unwrap();
    (page, handle)
}
async fn eval(page: &mut PageSession, handle: &DocumentHandle, source: &str) -> Value {
    serde_json::from_str(&page.eval_in_document(handle, source).await.unwrap()).unwrap()
}
async fn command(page: &mut PageSession, handle: &DocumentHandle, value: Value) -> Value {
    serde_json::from_str(
        &page
            .storage_in_document(handle, &value.to_string())
            .await
            .unwrap(),
    )
    .unwrap()
}
const SEED: &str = r#"new Promise((resolve,reject)=>{
 const request=indexedDB.open('records',1);
 request.onupgradeneeded=()=>request.result.createObjectStore('items');
 request.onerror=()=>reject(request.error);
 request.onsuccess=()=>{window.blockingConnection=request.result;const tx=request.result.transaction('items','readwrite');tx.objectStore('items').put('seed','key');tx.oncomplete=()=>resolve(true);tx.onabort=()=>reject(tx.error)};
})"#;
#[tokio::test(flavor = "current_thread")]
async fn native_host_storage_keeps_commit_and_results_under_guest_prototype_replacement() {
    let (mut page, handle) = page().await;
    assert_eq!(eval(&mut page, &handle, SEED).await, true);
    eval(&mut page,&handle,r#"(()=>{
      window.guestReads=0;const define=Object.defineProperty, descriptors=[];
      const poison=()=>{guestReads++;throw Error('guest prototype called')};
      for(const key of ['filter','slice','map','some','indexOf']){
        descriptors.push([Array.prototype,key,Object.getOwnPropertyDescriptor(Array.prototype,key)]);
        define(Array.prototype,key,{value:poison,writable:true,configurable:true});
      }
      for(const key of ['onFinish','onIdle']){
        descriptors.push([Object.prototype,key,Object.getOwnPropertyDescriptor(Object.prototype,key)]);
        define(Object.prototype,key,{get:poison,configurable:true});
      }
      window.restoreStoragePrimordials=()=>{for(let i=0;i<descriptors.length;i++){const row=descriptors[i];if(row[2])define(row[0],row[1],row[2]);else delete row[0][row[1]]}return guestReads};return true;
    })()"#).await;
    let result=command(&mut page,&handle,json!({"op":"indexeddb_set","database":"records","store":"items","key":"key","value":{"answer":42},"max_bytes":32768})).await;
    assert_eq!(result["committed"], true);
    let value=command(&mut page,&handle,json!({"op":"indexeddb_get","database":"records","store":"items","key":"key","max_bytes":32768})).await;
    assert_eq!(value["value"], json!({"answer":42}));
    command(
        &mut page,
        &handle,
        json!({"op":"indexeddb_clear","database":"records","store":"items","max_bytes":32768}),
    )
    .await;
    let absent=command(&mut page,&handle,json!({"op":"indexeddb_get","database":"records","store":"items","key":"key","max_bytes":32768})).await;
    assert_eq!(absent["found"], false);
    assert_eq!(
        eval(&mut page, &handle, "restoreStoragePrimordials()").await,
        0
    );
    page.close();
}
#[tokio::test(flavor = "current_thread")]
async fn canceled_blocked_open_cannot_create_a_database_later_or_poison_a_new_command() {
    let (mut page, handle) = page().await;
    eval(&mut page, &handle, SEED).await;
    eval(
        &mut page,
        &handle,
        "window.firstConnection=blockingConnection;true",
    )
    .await;
    eval(&mut page, &handle, &SEED.replace("records", "other")).await;

    eval(&mut page,&handle,"(()=>{window.deleteBlocked=false;const request=indexedDB.deleteDatabase('records');request.onblocked=()=>{deleteBlocked=true};return true})()").await;
    let canceled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    page.set_command_cancel_flag(canceled.clone());
    let request=json!({"op":"indexeddb_get","database":"records","store":"items","key":"key","max_bytes":32768}).to_string();
    assert!(tokio::time::timeout(
        Duration::from_millis(30),
        page.storage_in_document(&handle, &request)
    )
    .await
    .is_err());
    canceled.store(true, std::sync::atomic::Ordering::Release);
    page.cancel_storage_in_document(&handle).unwrap();
    assert!(canceled.load(std::sync::atomic::Ordering::Acquire));
    page.set_command_cancel_flag(Default::default());
    assert_eq!(eval(&mut page, &handle, "deleteBlocked").await, true);
    let later = command(&mut page, &handle, json!({"op":"indexeddb_set","database":"other","store":"items","key":"after-cancel","value":true,"max_bytes":32768})).await;
    assert_eq!(later["committed"], true);
    eval(&mut page, &handle, "firstConnection.close();true").await;
    let databases = eval(
        &mut page,
        &handle,
        "indexedDB.databases().then(rows=>rows.map(row=>row.name))",
    )
    .await;
    assert_eq!(
        databases,
        json!(["other"]),
        "canceled old open must abort late upgrade"
    );
    let web=command(&mut page,&handle,json!({"op":"storage_set","area":"local","key":{"units":[107]},"value":{"units":[118]},"max_bytes":32768})).await;
    assert_eq!(web["committed"], true);
    let web = command(
        &mut page,
        &handle,
        json!({"op":"storage_get","area":"local","key":{"units":[107]},"max_bytes":32768}),
    )
    .await;
    assert_eq!(web["value"], json!({"units":[118]}));
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn fixed_storage_cleanup_preserves_cancel_signal_and_does_not_run_queued_authored_work() {
    let (mut page, handle) = page().await;
    command(
        &mut page,
        &handle,
        json!({"op":"storage_get","area":"local","key":{"units":[107]},"max_bytes":32768}),
    )
    .await;
    page.read_in_document(
        &handle,
        "window.cleanupAuthoredRan=false;setTimeout(()=>{cleanupAuthoredRan=true},0);return null;",
    )
    .unwrap();
    let canceled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    page.set_command_cancel_flag(canceled.clone());
    page.cancel_storage_in_document(&handle).unwrap();
    assert!(canceled.load(std::sync::atomic::Ordering::Acquire));
    assert!(page
        .eval_in_document(&handle, "window.mustNotRun=true")
        .await
        .is_err());
    page.set_command_cancel_flag(Default::default());
    assert_eq!(
        page.read_in_document(&handle, "return cleanupAuthoredRan;")
            .unwrap(),
        "false"
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn expired_host_storage_budget_cleans_pending_open_and_allows_later_command() {
    let (mut page, handle) = page().await;
    eval(&mut page, &handle, SEED).await;
    eval(
        &mut page,
        &handle,
        "window.firstConnection=blockingConnection;true",
    )
    .await;
    eval(&mut page, &handle, &SEED.replace("records", "other")).await;
    eval(
        &mut page,
        &handle,
        "(()=>{const r=indexedDB.deleteDatabase('records');r.onblocked=()=>{};return true})()",
    )
    .await;
    page.set_command_budget_ms(20).unwrap();
    let error = page
        .storage_in_document(
            &handle,
            &json!({"op":"indexeddb_get","database":"records","store":"items","key":"key"})
                .to_string(),
        )
        .await
        .unwrap_err();
    assert!(
        error.contains("budget") || error.contains("timed out") || error.contains("deadline"),
        "{error}"
    );
    page.set_command_budget_ms(5000).unwrap();
    let next=command(&mut page,&handle,json!({"op":"indexeddb_set","database":"other","store":"items","key":"after-expiry","value":true})).await;
    assert_eq!(next["committed"], true);
    eval(&mut page, &handle, "firstConnection.close();true").await;
    assert_eq!(
        eval(
            &mut page,
            &handle,
            "indexedDB.databases().then(rows=>rows.map(row=>row.name))"
        )
        .await,
        json!(["other"])
    );
    page.close();
}
