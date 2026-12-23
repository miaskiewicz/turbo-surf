//! Fixed commands use the actual selected native document storage.
use serde_json::{json, Value};
use turbo_surf_core::request_context::ClientHints;
use turbo_surf_render::{BrowserStorage, DocumentHandle, PageSession};
async fn open(storage: BrowserStorage, html: &str) -> PageSession {
    PageSession::open_with_browsing_state(
        html,
        "https://storage-host.test/",
        "",
        "",
        60000,
        "",
        ClientHints::default(),
        &[],
        storage,
    )
    .await
    .unwrap()
}
fn root(page: &mut PageSession) -> DocumentHandle {
    let target = page.auxiliary_root_id().unwrap();
    page.documents(target).unwrap().remove(0)
}
async fn command(
    page: &mut PageSession,
    doc: &DocumentHandle,
    value: Value,
) -> Result<Value, String> {
    let result = page.storage_in_document(doc, &value.to_string()).await?;
    serde_json::from_str(&result).map_err(|error| error.to_string())
}
fn units(value: &str) -> Value {
    json!({"units":value.encode_utf16().collect::<Vec<_>>()})
}
fn entry(key: &str, value: &str) -> Value {
    json!({"key":units(key),"value":units(value)})
}
async fn schema(page: &mut PageSession) {
    page.eval_expression("new Promise((resolve,reject)=>{const r=indexedDB.open('fixture',1);r.onupgradeneeded=()=>{r.result.createObjectStore('plain');r.result.createObjectStore('auto',{keyPath:'id',autoIncrement:true})};r.onerror=()=>reject(r.error);r.onsuccess=()=>{r.result.close();resolve('ready')}})").await.unwrap();
}
#[tokio::test(flavor = "current_thread")]
async fn host_web_storage_roundtrips_utf16_and_atomic_imports() {
    let mut page = open(BrowserStorage::default(), "<body>").await;
    let doc = root(&mut page);
    for area in ["local", "session"] {
        let lone = json!({"units":[55296,10,97,57343]});
        assert_eq!(
            command(
                &mut page,
                &doc,
                json!({"op":"storage_set","area":area,"key":units("key"),"value":lone})
            )
            .await
            .unwrap()["committed"],
            true
        );
        assert_eq!(
            command(
                &mut page,
                &doc,
                json!({"op":"storage_get","area":area,"key":units("key")})
            )
            .await
            .unwrap()["value"],
            lone
        );
        assert_eq!(
            command(&mut page, &doc, json!({"op":"storage_export","area":area}))
                .await
                .unwrap()["entries"],
            json!([{"key":units("key"),"value":lone}])
        );
        command(&mut page,&doc,json!({"op":"storage_import","area":area,"entries":[entry("unicode","🦀\n café"),entry("empty","")]})).await.unwrap();
        assert_eq!(
            command(&mut page, &doc, json!({"op":"storage_export","area":area}))
                .await
                .unwrap()["entries"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        command(&mut page,&doc,json!({"op":"storage_import","area":area,"mode":"replace","entries":[entry("only","1")]})).await.unwrap();
        assert_eq!(
            command(&mut page, &doc, json!({"op":"storage_export","area":area}))
                .await
                .unwrap()["entries"],
            json!([entry("only", "1")])
        );
        command(&mut page, &doc, json!({"op":"storage_clear","area":area}))
            .await
            .unwrap();
        let missing = command(
            &mut page,
            &doc,
            json!({"op":"storage_get","area":area,"key":units("only")}),
        )
        .await
        .unwrap();
        assert_eq!(missing["found"], false);
        assert!(missing.get("value").is_none());
    }
    page.close();
}
#[tokio::test(flavor = "current_thread")]
async fn host_indexeddb_real_commit_missing_null_generated_key_and_clear() {
    let mut page = open(BrowserStorage::default(), "<body>").await;
    schema(&mut page).await;
    let doc = root(&mut page);
    let get = json!({"op":"indexeddb_get","database":"fixture","store":"plain","key":"key"});
    let missing = command(&mut page, &doc, get.clone()).await.unwrap();
    assert_eq!(missing["found"], false);
    assert!(missing.get("value").is_none());
    command(
        &mut page,
        &doc,
        json!({"op":"indexeddb_set","database":"fixture","store":"plain","key":"key","value":null}),
    )
    .await
    .unwrap();
    let stored = command(&mut page, &doc, get.clone()).await.unwrap();
    assert_eq!(stored["found"], true);
    assert_eq!(stored["value"], Value::Null);
    let generated = command(
        &mut page,
        &doc,
        json!({"op":"indexeddb_set","database":"fixture","store":"auto","value":{"word":"🦀\n"}}),
    )
    .await
    .unwrap();
    assert_eq!(generated["key"], 1);
    assert_eq!(generated["committed"], true);
    assert_eq!(
        command(
            &mut page,
            &doc,
            json!({"op":"indexeddb_get","database":"fixture","store":"auto","key":1})
        )
        .await
        .unwrap()["value"],
        json!({"id":1,"word":"🦀\n"})
    );
    command(
        &mut page,
        &doc,
        json!({"op":"indexeddb_clear","database":"fixture","store":"plain"}),
    )
    .await
    .unwrap();
    assert_eq!(command(&mut page, &doc, get).await.unwrap()["found"], false);
    page.close();
}
