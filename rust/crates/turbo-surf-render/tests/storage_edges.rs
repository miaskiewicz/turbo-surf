//! Public storage limits reject before mutation and preserve unsupported records.
use serde_json::{json, Value};
use turbo_surf_core::request_context::ClientHints;
use turbo_surf_render::{BrowserStorage, DocumentHandle, PageSession};

async fn page(storage: BrowserStorage, url: &str) -> (PageSession, DocumentHandle) {
    let mut page = PageSession::open_with_browsing_state(
        "<p>Storage</p>",
        url,
        "",
        "",
        5000,
        "",
        ClientHints::default(),
        &[],
        storage,
    )
    .await
    .unwrap();
    let id = page.auxiliary_root_id().unwrap();
    let handle = page
        .documents(id)
        .unwrap()
        .into_iter()
        .find(|d| d.is_main_frame())
        .unwrap();
    (page, handle)
}
async fn eval(page: &mut PageSession, handle: &DocumentHandle, source: &str) -> Value {
    serde_json::from_str(&page.eval_in_document(handle, source).await.unwrap()).unwrap()
}
async fn rejected(page: &mut PageSession, handle: &DocumentHandle, args: Value, expected: &str) {
    let error = page
        .storage_in_document(handle, &args.to_string())
        .await
        .unwrap_err();
    assert!(error.contains(expected), "{error}; expected {expected}");
}
#[tokio::test(flavor = "current_thread")]
async fn native_read_output_and_export_limits_do_not_change_backing() {
    let (mut p, h) = page(BrowserStorage::default(), "https://edges.test/").await;
    eval(
        &mut p,
        &h,
        "localStorage.setItem('large','x'.repeat(65537));true",
    )
    .await;
    rejected(&mut p,&h,json!({"op":"storage_get","area":"local","key":{"units":[108,97,114,103,101]},"max_bytes":1048576}),"65536").await;
    eval(
        &mut p,
        &h,
        "localStorage.clear();localStorage.setItem('small','x'.repeat(1000));true",
    )
    .await;
    rejected(&mut p,&h,json!({"op":"storage_get","area":"local","key":{"units":[115,109,97,108,108]},"max_bytes":512}),"max_bytes").await;
    let unchanged=p.storage_in_document(&h,&json!({"op":"storage_set","area":"local","key":{"units":[115,109,97,108,108]},"value":{"units":vec![120;1000]}}).to_string()).await.unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&unchanged).unwrap()["committed"],
        true
    );
    eval(
        &mut p,
        &h,
        "localStorage.clear();for(let i=0;i<257;i++)localStorage.setItem('key'+i,'v');true",
    )
    .await;
    rejected(
        &mut p,
        &h,
        json!({"op":"storage_export","area":"local"}),
        "256 entries",
    )
    .await;
    assert_eq!(eval(&mut p, &h, "localStorage.length").await, 257);
    eval(&mut p,&h,"localStorage.clear();for(let i=0;i<3;i++)localStorage.setItem('key'+i,'x'.repeat(50000));true").await;
    rejected(
        &mut p,
        &h,
        json!({"op":"storage_export","area":"local"}),
        "131072",
    )
    .await;
    assert_eq!(
        eval(&mut p, &h, "localStorage.getItem('key2').length").await,
        50000
    );
    p.close();
}
#[tokio::test(flavor = "current_thread")]
async fn native_quota_failure_and_existing_entry_cap_are_atomic() {
    let (mut p, h) = page(BrowserStorage::default(), "https://quota.test/").await;
    eval(
        &mut p,
        &h,
        "localStorage.setItem('a','x'.repeat(5*1024*1024-1));true",
    )
    .await;
    rejected(
        &mut p,
        &h,
        json!({"op":"storage_set","area":"local","key":{"units":[98]},"value":{"units":[120]}}),
        "quota",
    )
    .await;
    assert_eq!(
        eval(
            &mut p,
            &h,
            "[localStorage.length,localStorage.getItem('a').length,localStorage.getItem('b')]"
        )
        .await,
        json!([1, 5 * 1024 * 1024 - 1, null])
    );
    p.close();
    let storage = BrowserStorage::default();
    let entries: Vec<Value> = (0..8193)
        .map(|i| json!({"name":format!("key{i}").encode_utf16().collect::<Vec<_>>(),"value":[120]}))
        .collect();
    storage
        .import_local_storage_state(
            &json!([{"origin":"https://many.test","localStorage":entries}]).to_string(),
        )
        .unwrap();
    let (mut p, h) = page(storage, "https://many.test/").await;
    rejected(
        &mut p,
        &h,
        json!({"op":"storage_set","area":"local","key":{"units":[122]},"value":{"units":[120]}}),
        "8192 existing entries",
    )
    .await;
    assert_eq!(
        eval(
            &mut p,
            &h,
            "[localStorage.length,localStorage.getItem('z')]"
        )
        .await,
        json!([8193, null])
    );
    p.close();
}
#[tokio::test(flavor = "current_thread")]
async fn native_opaque_storage_and_non_json_indexeddb_records_reject_honestly() {
    let (mut p, h) = page(BrowserStorage::default(), "about:blank").await;
    rejected(
        &mut p,
        &h,
        json!({"op":"storage_export","area":"local"}),
        "opaque",
    )
    .await;
    p.close();
    let (mut p, h) = page(BrowserStorage::default(), "https://objects.test/").await;
    assert_eq!(eval(&mut p,&h,r#"new Promise((resolve,reject)=>{const r=indexedDB.open('values',1);r.onupgradeneeded=()=>r.result.createObjectStore('items');r.onerror=()=>reject(r.error);r.onsuccess=()=>{const db=r.result,tx=db.transaction('items','readwrite'),s=tx.objectStore('items');const values=[new Date(0),new Map([['a',1]]),new Set([1]),new ArrayBuffer(2),new Uint8Array([1]),new Error('stored'),/a/];for(let i=0;i<values.length;i++)s.put(values[i],i);tx.onabort=()=>reject(tx.error);tx.oncomplete=()=>{db.close();resolve(true)}}})"#).await,true);
    for key in 0..7 {
        let error = p
            .storage_in_document(
                &h,
                &json!({"op":"indexeddb_get","database":"values","store":"items","key":key})
                    .to_string(),
            )
            .await
            .unwrap_err();
        assert!(
            error.contains("JSON") || error.contains("unsupported"),
            "key{key}: {error}"
        );
    }
    assert_eq!(eval(&mut p,&h,r#"new Promise((resolve,reject)=>{const r=indexedDB.open('values');r.onerror=()=>reject(r.error);r.onsuccess=()=>{const db=r.result,tx=db.transaction('items'),q=tx.objectStore('items').count();q.onerror=()=>reject(q.error);q.onsuccess=()=>{db.close();resolve(q.result)}}})"#).await,7);
    p.close();
}
