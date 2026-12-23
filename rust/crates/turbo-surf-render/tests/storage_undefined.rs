//! An existing undefined record is unsupported data, never a missing key.
use serde_json::{json, Value};
use turbo_surf_core::request_context::ClientHints;
use turbo_surf_render::{BrowserStorage, DocumentHandle, PageSession};

async fn get(page: &mut PageSession, handle: &DocumentHandle, key: &str) -> Result<Value, String> {
    let command = json!({"op":"indexeddb_get","database":"records","store":"items","key":key,"max_bytes":32768});
    let response = page
        .storage_in_document(handle, &command.to_string())
        .await?;
    serde_json::from_str(&response).map_err(|error| error.to_string())
}
#[tokio::test(flavor = "current_thread")]
async fn stored_undefined_rejects_without_becoming_missing_or_changing_the_store() {
    let mut page = PageSession::open_with_browsing_state(
        "<p>Undefined control</p>",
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
    let document = page
        .documents(root)
        .unwrap()
        .into_iter()
        .find(|document| document.is_main_frame())
        .unwrap();
    let seeded=page.eval_in_document(&document,r#"new Promise((resolve,reject)=>{
      const request=indexedDB.open('records',1);
      request.onupgradeneeded=()=>request.result.createObjectStore('items');
      request.onerror=()=>reject(request.error);
      request.onsuccess=()=>{
        const db=request.result,tx=db.transaction('items','readwrite'),store=tx.objectStore('items');
        store.put(undefined,'undefined');store.put(null,'null');store.put('value','ordinary');
        tx.onabort=()=>reject(tx.error);tx.oncomplete=()=>{db.close();resolve(true)};
      };
    })"#).await.unwrap();
    assert_eq!(seeded, "true");
    page.eval_in_document(
        &document,
        r#"(()=>{
      window.getKeyReads=0;const original=IDBObjectStore.prototype.getKey;
      window.restoreGetKey=()=>{IDBObjectStore.prototype.getKey=original;return getKeyReads};
      IDBObjectStore.prototype.getKey=()=>{getKeyReads++;throw Error('guest getKey called')};
      return true;
    })()"#,
    )
    .await
    .unwrap();
    let missing = get(&mut page, &document, "absent").await.unwrap();
    assert_eq!(missing["found"], false);
    assert!(missing.get("value").is_none());
    let null = get(&mut page, &document, "null").await.unwrap();
    assert_eq!(null["found"], true);
    assert!(null.get("value").unwrap().is_null());
    let unsupported = get(&mut page, &document, "undefined").await.unwrap_err();
    assert!(
        unsupported.contains("supported JSON subset"),
        "{unsupported}"
    );
    let next = get(&mut page, &document, "ordinary").await.unwrap();
    assert_eq!(next["found"], true);
    assert_eq!(next["value"], "value");
    assert_eq!(
        page.eval_in_document(&document, "restoreGetKey()")
            .await
            .unwrap(),
        "0"
    );
    let unchanged=page.eval_in_document(&document,r#"new Promise((resolve,reject)=>{
      const open=indexedDB.open('records');open.onerror=()=>reject(open.error);
      open.onsuccess=()=>{const db=open.result,tx=db.transaction('items'),store=tx.objectStore('items'),request=store.getKey('undefined');
        request.onerror=()=>reject(request.error);request.onsuccess=()=>{const key=request.result;tx.oncomplete=()=>{db.close();resolve(key)}};
      };
    })"#).await.unwrap();
    assert_eq!(unchanged, "\"undefined\"");
    page.close();
}
