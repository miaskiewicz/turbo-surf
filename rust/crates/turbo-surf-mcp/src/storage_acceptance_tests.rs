//! Actual public MCP storage routes; no mocked transaction or storage backing.
use crate::{call_tool, Session};
use serde_json::{json, Value};
use std::time::Duration;

async fn result(session: &mut Session, name: &str, args: Value) -> Result<Value, String> {
    tokio::time::timeout(Duration::from_secs(8), call_tool(session, name, &args))
        .await
        .unwrap_or_else(|_| panic!("bounded public {name} call did not complete"))
}
async fn tool(session: &mut Session, name: &str, args: Value) -> Value {
    result(session, name, args)
        .await
        .unwrap_or_else(|error| panic!("{name}: {error}"))
}
async fn rejected(session: &mut Session, name: &str, args: Value) -> String {
    result(session, name, args).await.unwrap_err()
}
async fn open(url: &str, html: &str) -> Session {
    let mut session = Session::new();
    tool(&mut session, "create_page", json!({"url":url,"html":html})).await;
    session
}
fn named(mut args: Value, name: &str) -> Value {
    args["session_name"] = json!(name);
    args
}

#[tokio::test]
async fn mcp_web_storage_unicode_utf16_merge_replace_export_import_and_clear_are_real() {
    let mut session = open("http://storage.test/", "<p>storage</p>").await;
    for area in ["local", "session"] {
        let missing = tool(
            &mut session,
            "storage_get",
            json!({"area":area,"key":"missing"}),
        )
        .await;
        assert_eq!(missing["found"], false);
        assert!(missing.get("value").is_none());
        assert_eq!(
            tool(
                &mut session,
                "storage_set",
                json!({"area":area,"key":"🔑","value":"café😀"})
            )
            .await["committed"],
            true
        );
        assert_eq!(
            tool(&mut session, "storage_get", json!({"area":area,"key":"🔑"})).await["value"],
            "café😀"
        );
        let lone = json!({"utf16":[55296]});
        let value = json!({"utf16":[56320,0]});
        tool(
            &mut session,
            "storage_set",
            json!({"area":area,"key":lone,"value":value}),
        )
        .await;
        assert_eq!(
            tool(&mut session, "storage_get", json!({"area":area,"key":lone})).await["value"],
            value
        );
        let exported = tool(&mut session, "storage_export", json!({"area":area})).await;
        assert_eq!(exported["origin"], "http://storage.test");
        assert_eq!(exported["entries"].as_array().unwrap().len(), 2);
        assert!(exported["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["key"] == lone && entry["value"] == value));
        tool(&mut session, "storage_clear", json!({"area":area})).await;
        assert_eq!(
            tool(&mut session, "storage_export", json!({"area":area})).await["entries"],
            json!([])
        );
        tool(
            &mut session,
            "storage_import",
            json!({"area":area,"entries":exported["entries"],"mode":"replace"}),
        )
        .await;
        assert_eq!(
            tool(&mut session, "storage_export", json!({"area":area})).await["entries"],
            exported["entries"]
        );
        tool(
            &mut session,
            "storage_import",
            json!({"area":area,"entries":[{"key":"new","value":"null"}]}),
        )
        .await;
        assert_eq!(
            tool(
                &mut session,
                "storage_get",
                json!({"area":area,"key":"new"})
            )
            .await["value"],
            "null"
        );
        assert_eq!(
            tool(&mut session, "storage_get", json!({"area":area,"key":"🔑"})).await["value"],
            "café😀"
        );
        tool(
            &mut session,
            "storage_import",
            json!({"area":area,"entries":[{"key":"fresh","value":"2"}],"mode":"replace"}),
        )
        .await;
        assert_eq!(
            tool(&mut session, "storage_get", json!({"area":area,"key":"🔑"})).await["found"],
            false
        );
        assert_eq!(
            tool(&mut session, "storage_export", json!({"area":area})).await["entries"],
            json!([{"key":"fresh","value":"2"}])
        );
        tool(&mut session, "storage_clear", json!({"area":area})).await;
    }
    tool(&mut session, "close_session", json!({})).await;
}

#[tokio::test]
async fn mcp_invalid_duplicate_and_oversize_imports_never_change_native_area() {
    let mut session = open("http://storage.test/", "<p>atomic</p>").await;
    for area in ["local", "session"] {
        tool(
            &mut session,
            "storage_set",
            json!({"area":area,"key":"a","value":"stable"}),
        )
        .await;
        let before = tool(&mut session, "storage_export", json!({"area":area})).await;
        for entries in [
            json!([{"key":"a","value":"new"},{"key":{"utf16":[97]},"value":"duplicate"}]),
            json!([{"key":"a","value":"new"},{"key":"bad","value":null}]),
            json!([{"key":"a","value":"new"},{"key":"big","value":"x".repeat(65537)}]),
            json!([{"key":"a","value":"x".repeat(65535)},{"key":"b","value":"x".repeat(65535)},{"key":"c","value":"x"}]),
        ] {
            assert!(!rejected(
                &mut session,
                "storage_import",
                json!({"area":area,"mode":"replace","entries":entries})
            )
            .await
            .is_empty());
            assert_eq!(
                tool(&mut session, "storage_export", json!({"area":area})).await["entries"],
                before["entries"]
            );
        }
    }
    tool(&mut session, "close_session", json!({})).await;
    assert!(result(
        &mut session,
        "storage_get",
        json!({"area":"local","key":"a"})
    )
    .await
    .is_err());
}

struct Site {
    origin: String,
    task: Option<tokio::task::JoinHandle<()>>,
}
impl Drop for Site {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}
impl Site {
    async fn close(mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
            let _ = task.await;
        }
    }
}
async fn child_site() -> Site {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let mut clients = tokio::task::JoinSet::new();
        while let Ok((mut socket, _)) = listener.accept().await {
            clients.spawn(async move {
                let mut input=[0;8192];let mut used=0;
                loop {
                    let count=socket.read(&mut input[used..]).await.unwrap();if count==0{return;}used+=count;
                    if input[..used].windows(4).any(|value|value==b"\r\n\r\n") {break;}
                    assert!(used<input.len());
                }
                let body="<!doctype html><p>Child storage</p>";
                let response=format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
                socket.write_all(response.as_bytes()).await.unwrap();
            });
        }
    });
    Site {
        origin,
        task: Some(task),
    }
}

#[tokio::test]
async fn mcp_named_label_child_default_and_stale_storage_addresses_stay_isolated() {
    let site = child_site().await;
    let port = site.origin.rsplit(':').next().unwrap();
    let parent_url = format!("http://localhost:{port}/parent");
    let html = format!(
        "<p>Parent</p><iframe id=child src='{}/child'></iframe>",
        site.origin
    );
    let mut session = Session::new();
    for name in ["one", "two"] {
        tool(&mut session, "session_create", json!({"name":name})).await;
        tool(
            &mut session,
            "create_page",
            named(json!({"url":parent_url,"html":html,"label":"store"}), name),
        )
        .await;
        tool(
            &mut session,
            "storage_set",
            named(
                json!({"target":"store","area":"local","key":"root","value":name}),
                name,
            ),
        )
        .await;
    }
    let denied=tool(&mut session,"evaluate",named(json!({"target":"store","script":"(()=>{try{return document.querySelector('#child').contentWindow.document.body.textContent}catch(e){return e.name}})()"}),"one")).await;
    assert_eq!(denied, "SecurityError");
    let selected = tool(
        &mut session,
        "frame_select",
        named(json!({"target":"store","selector":"#child"}), "one"),
    )
    .await;
    let frame = selected["frame"].clone();
    let generation = selected["document_generation"].as_u64().unwrap();
    let write = tool(
        &mut session,
        "storage_set",
        named(
            json!({"target":"store","area":"session","key":"child","value":"owned"}),
            "one",
        ),
    )
    .await;
    assert_eq!(write["origin"], site.origin);
    assert_eq!(
        tool(
            &mut session,
            "storage_get",
            named(json!({"area":"session","key":"child"}), "one")
        )
        .await["value"],
        "owned"
    );
    let stale=rejected(&mut session,"storage_get",named(json!({"area":"session","key":"child","frame":frame,"document_generation":generation+1}),"one")).await;
    assert!(stale.contains("generation"), "{stale}");
    assert!(result(
        &mut session,
        "storage_get",
        named(json!({"area":"session","key":"child","frame":frame}), "two")
    )
    .await
    .is_err());
    tool(
        &mut session,
        "frame_main",
        named(json!({"target":"store"}), "one"),
    )
    .await;
    assert_eq!(
        tool(
            &mut session,
            "storage_get",
            named(
                json!({"target":"store","area":"session","key":"child"}),
                "one"
            )
        )
        .await["found"],
        false
    );
    assert_eq!(
        tool(
            &mut session,
            "storage_get",
            named(json!({"target":"store","area":"local","key":"root"}), "one")
        )
        .await["value"],
        "one"
    );
    assert_eq!(
        tool(
            &mut session,
            "storage_get",
            named(json!({"target":"store","area":"local","key":"root"}), "two")
        )
        .await["value"],
        "two"
    );
    assert_eq!(tool(&mut session,"storage_get",named(json!({"target":"store","frame":frame,"document_generation":generation,"area":"session","key":"child"}),"one")).await["value"],"owned");
    tool(&mut session, "close_session", named(json!({}), "one")).await;
    assert!(result(
        &mut session,
        "storage_get",
        named(json!({"target":"store","area":"local","key":"root"}), "one")
    )
    .await
    .is_err());
    assert_eq!(
        tool(
            &mut session,
            "storage_get",
            named(json!({"target":"store","area":"local","key":"root"}), "two")
        )
        .await["value"],
        "two"
    );
    tool(&mut session, "close_session", named(json!({}), "two")).await;
    site.close().await;
}

const SEED: &str = r#"new Promise((resolve,reject)=>{const request=indexedDB.open('mcp-storage',1);request.onupgradeneeded=()=>{const db=request.result;db.createObjectStore('plain');db.createObjectStore('auto',{autoIncrement:true});db.createObjectStore('inline',{keyPath:'id'});const unique=db.createObjectStore('unique',{keyPath:'id'});unique.createIndex('email','email',{unique:true})};request.onerror=()=>reject(request.error);request.onsuccess=()=>{request.result.close();resolve(true)}})"#;
fn idb(mut args: Value, store: &str) -> Value {
    args["database"] = json!("mcp-storage");
    args["store"] = json!(store);
    args
}
async fn seeded() -> Session {
    let mut session = open("http://idb-storage.test/", "<p>IndexedDB</p>").await;
    assert_eq!(
        tool(&mut session, "evaluate", json!({"script":SEED})).await,
        true
    );
    session
}

#[tokio::test]
async fn mcp_existing_indexeddb_put_get_clear_and_generated_keys_commit_real_transactions() {
    let mut session = seeded().await;
    let missing = tool(
        &mut session,
        "indexeddb_get",
        idb(json!({"key":"missing"}), "plain"),
    )
    .await;
    assert_eq!(missing["found"], false);
    assert!(missing.get("value").is_none());
    assert_eq!(
        tool(
            &mut session,
            "indexeddb_set",
            idb(json!({"key":"null","value":null}), "plain")
        )
        .await["committed"],
        true
    );
    let stored = tool(
        &mut session,
        "indexeddb_get",
        idb(json!({"key":"null"}), "plain"),
    )
    .await;
    assert_eq!(stored["found"], true);
    assert!(stored["value"].is_null());
    let generated = tool(
        &mut session,
        "indexeddb_set",
        idb(json!({"value":{"text":"auto"}}), "auto"),
    )
    .await;
    assert_eq!(generated["committed"], true);
    assert_eq!(generated["key"], 1);
    assert_eq!(
        tool(
            &mut session,
            "indexeddb_get",
            idb(json!({"key":generated["key"]}), "auto")
        )
        .await["value"],
        json!({"text":"auto"})
    );
    let inline = tool(
        &mut session,
        "indexeddb_set",
        idb(json!({"value":{"id":"row","v":[true,2]}}), "inline"),
    )
    .await;
    assert_eq!(inline["key"], "row");
    assert_eq!(
        tool(
            &mut session,
            "indexeddb_get",
            idb(json!({"key":"row"}), "inline")
        )
        .await["value"],
        json!({"id":"row","v":[true,2]})
    );
    tool(&mut session, "indexeddb_clear", idb(json!({}), "plain")).await;
    assert_eq!(
        tool(
            &mut session,
            "indexeddb_get",
            idb(json!({"key":"null"}), "plain")
        )
        .await["found"],
        false
    );
    assert!(result(
        &mut session,
        "indexeddb_get",
        json!({"database":"never-created","store":"absent","key":1})
    )
    .await
    .is_err());
    assert_eq!(
        tool(
            &mut session,
            "evaluate",
            json!({"script":"indexedDB.databases().then(rows=>rows.map(row=>row.name).sort())"})
        )
        .await,
        json!(["mcp-storage"])
    );
    assert!(result(
        &mut session,
        "indexeddb_get",
        idb(json!({"key":1}), "missing-store")
    )
    .await
    .is_err());
    assert_eq!(
        tool(&mut session, "indexeddb_get", idb(json!({"key":1}), "auto")).await["value"],
        json!({"text":"auto"})
    );
    tool(&mut session, "close_session", json!({})).await;
}

#[tokio::test]
async fn mcp_indexeddb_constraint_abort_rolls_back_and_next_owned_transaction_succeeds() {
    let mut session = seeded().await;
    tool(
        &mut session,
        "indexeddb_set",
        idb(json!({"value":{"id":1,"email":"a@example.test"}}), "unique"),
    )
    .await;
    let error = rejected(
        &mut session,
        "indexeddb_set",
        idb(json!({"value":{"id":2,"email":"a@example.test"}}), "unique"),
    )
    .await;
    assert!(
        error.contains("Constraint") || error.contains("Abort"),
        "{error}"
    );
    assert_eq!(
        tool(
            &mut session,
            "indexeddb_get",
            idb(json!({"key":2}), "unique")
        )
        .await["found"],
        false
    );
    assert_eq!(
        tool(
            &mut session,
            "indexeddb_get",
            idb(json!({"key":1}), "unique")
        )
        .await["value"],
        json!({"id":1,"email":"a@example.test"})
    );
    assert_eq!(
        tool(
            &mut session,
            "indexeddb_set",
            idb(json!({"value":{"id":3,"email":"b@example.test"}}), "unique")
        )
        .await["committed"],
        true
    );
    assert_eq!(
        tool(
            &mut session,
            "indexeddb_get",
            idb(json!({"key":3}), "unique")
        )
        .await["value"],
        json!({"id":3,"email":"b@example.test"})
    );
    tool(&mut session, "indexeddb_clear", idb(json!({}), "unique")).await;
    assert_eq!(
        tool(
            &mut session,
            "indexeddb_get",
            idb(json!({"key":1}), "unique")
        )
        .await["found"],
        false
    );
    tool(&mut session, "close_session", json!({})).await;
}

#[tokio::test(flavor = "current_thread")]
async fn mcp_dropped_storage_reply_aborts_owned_work_and_keeps_actor_reusable() {
    let mut session = open("https://cancel.test/", "<p>Cancellation</p>").await;
    let seed = r#"new Promise((resolve,reject)=>{const r=indexedDB.open('records',1);r.onupgradeneeded=()=>r.result.createObjectStore('items');r.onerror=()=>reject(r.error);r.onsuccess=()=>{window.recordsConnection=r.result;resolve(true)}})"#;
    tool(&mut session, "eval_js", json!({"script":seed})).await;
    tool(
        &mut session,
        "eval_js",
        json!({"script":seed.replace("records","other")}),
    )
    .await;
    tool(&mut session,"eval_js",json!({"script":"(()=>{window.deleteBlocked=false;const r=indexedDB.deleteDatabase('records');r.onblocked=()=>{deleteBlocked=true};return true})()"})).await;
    let args = json!({"database":"records","store":"items","key":"pending","timeout_ms":5000});
    assert!(tokio::time::timeout(
        Duration::from_millis(100),
        call_tool(&mut session, "indexeddb_get", &args)
    )
    .await
    .is_err());
    let later = tool(
        &mut session,
        "indexeddb_set",
        json!({"database":"other","store":"items","key":"after","value":true}),
    )
    .await;
    assert_eq!(later["committed"], true);
    assert_eq!(
        tool(&mut session, "eval_js", json!({"script":"deleteBlocked"})).await,
        true
    );
    tool(
        &mut session,
        "eval_js",
        json!({"script":"recordsConnection.close();true"}),
    )
    .await;
    assert_eq!(
        tool(
            &mut session,
            "eval_js",
            json!({"script":"indexedDB.databases().then(rows=>rows.map(row=>row.name))"})
        )
        .await,
        json!(["other"])
    );
    assert_eq!(
        tool(
            &mut session,
            "indexeddb_get",
            json!({"database":"other","store":"items","key":"after"})
        )
        .await["value"],
        true
    );
}
