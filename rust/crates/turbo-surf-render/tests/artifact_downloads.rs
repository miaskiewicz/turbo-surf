//! Native artifact byte and ownership boundaries under actual document actions.
use serde_json::{json, Value};
use turbo_surf_render::PageSession;

#[test]
fn bounded_blob_queue_reports_exhaustion_and_resets_after_drain() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(Box::pin(async {
    let mut page = Box::pin(PageSession::open("<body>", "https://files.test/", "", "", 60_000))
        .await
        .unwrap();
    page.eval("globalThis.url=URL.createObjectURL(new Blob([new Uint8Array([0,255,1])],{type:'application/x-bytes'}));globalThis.exportFile=(name)=>{const a=document.createElement('a');a.href=url;a.download=name;document.body.append(a);a.click()};").await.unwrap();
    assert_eq!(
        page.eval_engine_json_expression("__tsNs.readBlobUrl(url)")
            .await
            .unwrap(),
        "[0,255,1]"
    );
    page.eval_engine("__tsNs.downloadByteLimit=3;__tsNs.downloadByteBudget=3;")
        .await
        .unwrap();
    page.eval("exportFile('');exportFile('over-budget')")
        .await
        .unwrap();
    let rows: Value = serde_json::from_str(
        &page
            .eval_engine_json_expression("__tsNs.takeDownloads()")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(rows[0]["filename"], "download");
    assert_eq!(rows[0]["bodyBytes"], json!([0, 255, 1]));
    assert_eq!(rows[1]["bodyBytes"], json!([]));
    assert!(rows[1]["error"].as_str().unwrap().contains("0 bytes"));
    page.eval("exportFile('after-drain')").await.unwrap();
    let rows: Value = serde_json::from_str(
        &page
            .eval_engine_json_expression("__tsNs.takeDownloads()")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["bodyBytes"], json!([0, 255, 1]));
    page.eval("URL.revokeObjectURL(url)").await.unwrap();
    assert_eq!(
        page.eval_engine_json_expression("__tsNs.readBlobUrl(url)")
            .await
            .unwrap(),
        "null"
    );
    }));
}

#[tokio::test(flavor = "current_thread")]
async fn blob_download_admission_rejects_bad_urls_and_keeps_real_default_actions() {
    let mut page = PageSession::open("<body>", "https://files.test/", "", "", 60_000)
        .await
        .unwrap();
    let result=page.eval_json_expression(r#"(()=>{
      const errors=[];
      for(const action of [()=>URL.createObjectURL({}),()=>URL.revokeObjectURL(),()=>HTMLElement.prototype.click.call(document.createElementNS('http://www.w3.org/2000/svg','a'))]){try{action()}catch(e){errors.push(e.name)}}
      const empty=document.createElement('a');empty.download='empty';document.body.append(empty);empty.click();
      const ordinary=document.createElement('a');document.body.append(ordinary);ordinary.click();
      const bad=document.createElement('a');bad.download='bad';bad.href='blob:missing';bad.getAttribute=()=>{throw new Error('authored getter')};document.body.append(bad);bad.click();
      const fallback=document.createElement('a');fallback.download='fallback.bin';fallback.href=URL.createObjectURL(new Blob(['ok']));const attr=fallback.getAttribute;fallback.getAttribute=function(name){return name==='download'?null:attr.call(this,name)};document.body.append(fallback);fallback.click();
      return errors;
    })()"#).await.unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&result).unwrap(),
        json!(["TypeError", "TypeError", "TypeError"])
    );
    let rows: Value = serde_json::from_str(
        &page
            .eval_engine_json_expression("__tsNs.takeDownloads()")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["filename"], "fallback.bin");
    assert_eq!(rows[0]["bodyBytes"], json!([111, 107]));
}

#[tokio::test(flavor = "current_thread")]
async fn native_file_selection_preserves_empty_file_defaults_and_authored_timestamp() {
    let mut page = PageSession::open(
        "<input id=f type=file><input id=disabled type=file disabled><div id=div></div>",
        "https://files.test/",
        "",
        "",
        60_000,
    )
    .await
    .unwrap();
    page.eval("globalThis.fileEvents=[];for(const name of ['input','change'])document.querySelector('#f').addEventListener(name,e=>fileEvents.push([e.type,e.isTrusted]));")
        .await
        .unwrap();
    page.input(
        &json!([{"files":{"selector":"#f","files":[{"name":"empty.txt","lastModified":7}]}}]),
    )
    .await
    .unwrap();
    assert_eq!(page.eval_json_expression("(()=>{const f=document.querySelector('#f').files[0];return {name:f.name,size:f.size,type:f.type,lastModified:f.lastModified}})()").await.unwrap(),"{\"name\":\"empty.txt\",\"size\":0,\"type\":\"\",\"lastModified\":7}");
    assert_eq!(
        page.eval_json_expression("(async()=>({bytes:[...new Uint8Array(await document.querySelector('#f').files[0].arrayBuffer())],events:fileEvents}))()")
            .await
            .unwrap(),
        "{\"bytes\":[],\"events\":[[\"input\",true],[\"change\",true]]}"
    );
    for selector in ["#disabled", "#div"] {
        let error = page
            .input(&json!([{"files":{"selector":selector,"files":[]}}]))
            .await
            .unwrap_err();
        assert!(error.contains("connected, enabled file input"), "{error}");
    }
    let error = page
        .input(&json!([{"files":{"selector":"#f","files":null}}]))
        .await
        .unwrap_err();
    assert!(error.contains("array of files"), "{error}");
    assert_eq!(
        page.eval_json_expression("document.querySelector('#f').files[0].name")
            .await
            .unwrap(),
        "\"empty.txt\""
    );
}

#[tokio::test(flavor = "current_thread")]
async fn blob_parts_keep_exact_bytes_and_type_conversion_after_global_replacement() {
    let mut page = PageSession::open("<body>", "https://files.test/", "", "", 60_000)
        .await
        .unwrap();
    let result=page.eval_json_expression(r#"(async()=>{
      const errors=[];for(const parts of [null,{}]){try{new Blob(parts)}catch(e){errors.push(e.name)}}
      const bytes=new Uint8Array([0,255,1,128]), view=new DataView(bytes.buffer,1,2), prior=new Blob([new Uint8Array([9])]);
      const arrayFrom=Array.from;
      globalThis.String=()=>{throw new Error('guest String')};
      globalThis.Uint8Array=class{constructor(){throw new Error('guest Uint8Array')}};
      const blob=new Blob([prior,bytes.buffer,view,'é'],{type:'APPLICATION/TEST'});
      const output=new DataView(await blob.arrayBuffer());
      return {errors,type:blob.type,invalidType:new Blob([],{type:'bad\ntype'}).type,bytes:arrayFrom({length:output.byteLength},(_,i)=>output.getUint8(i)),decoded:atob('AP8=')==='\u0000ÿ'};
    })()"#).await.unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&result).unwrap(),
        json!({"errors":["TypeError","TypeError"],"type":"application/test","invalidType":"","bytes":[9,0,255,1,128,255,1,195,169],"decoded":true})
    );
}

#[tokio::test(flavor = "current_thread")]
async fn canceled_blob_download_cannot_be_forged_by_guest_event_getters() {
    let mut page = PageSession::open("<body>", "https://files.test/", "", "", 60_000)
        .await
        .unwrap();
    page.eval("const a=document.createElement('a');a.href=URL.createObjectURL(new Blob(['not-downloaded']));a.download='canceled.bin';document.body.append(a);a.onclick=e=>e.preventDefault();Object.defineProperty(Event.prototype,'defaultPrevented',{get(){return false}});a.click()").await.unwrap();
    assert_eq!(
        page.eval_engine_json_expression("__tsNs.takeDownloads()")
            .await
            .unwrap(),
        "[]"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn blob_capture_uses_actual_target_and_captured_queue_and_deduplication() {
    let mut page = PageSession::open("<body>", "https://files.test/", "", "", 60_000)
        .await
        .unwrap();
    page.eval(
        r#"const link=document.createElement('a'),decoy=document.createElement('a');
      link.href=URL.createObjectURL(new Blob(['real']));link.download='real.bin';
      decoy.href=URL.createObjectURL(new Blob(['fake']));decoy.download='fake.bin';
      document.body.append(link,decoy);
      Object.defineProperty(Event.prototype,'target',{get(){return decoy}});
      WeakSet.prototype.has=()=>false;WeakSet.prototype.add=function(){return this};
      globalThis.queueMicrotask=()=>{};
      link.dispatchEvent(new MouseEvent('click',{bubbles:true}));link.click();"#,
    )
    .await
    .unwrap();
    let rows: Value = serde_json::from_str(
        &page
            .eval_engine_json_expression("__tsNs.takeDownloads()")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 2);
    for row in rows.as_array().unwrap() {
        assert_eq!(row["filename"], "real.bin");
        assert_eq!(row["bodyBytes"], json!([114, 101, 97, 108]));
    }
}

#[tokio::test(flavor = "current_thread")]
async fn detached_blob_anchor_keeps_exact_export_bytes() {
    let mut page = PageSession::open("<title>Kept</title>", "https://files.test/", "", "", 60_000)
        .await
        .unwrap();
    page.eval("const a=document.createElement('a');a.href=URL.createObjectURL(new Blob([new Uint8Array([3,0,255])]));a.download='detached.bin';a.click();").await.unwrap();
    let rows: Value = serde_json::from_str(
        &page
            .eval_engine_json_expression("__tsNs.takeDownloads()")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["filename"], "detached.bin");
    assert_eq!(rows[0]["bodyBytes"], json!([3, 0, 255]));
    assert_eq!(
        page.eval_json_expression("document.title").await.unwrap(),
        "\"Kept\""
    );
}

#[tokio::test(flavor = "current_thread")]
async fn detached_auxiliary_anchor_does_not_navigate_its_page() {
    let mut page = PageSession::open("<title>Root</title>", "https://files.test/", "", "", 60_000)
        .await
        .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    page.eval("window.open('about:blank', '_blank')")
        .await
        .unwrap();
    let child = page
        .auxiliary_event_log()
        .pages()
        .into_iter()
        .find(|info| info.target != root.to_string())
        .unwrap();
    let child_id = child.target.parse().unwrap();
    let result = page.eval_target_expression(child_id, r#"document.title='Child';const a=document.createElement('a');a.href='https://files.test/other';a.click();document.title"#, false, false).await.unwrap();
    assert_eq!(result, "Child");
    assert_eq!(
        page.eval_target_expression(child_id, "location.href", false, false)
            .await
            .unwrap(),
        "about:blank"
    );
    let result = page.eval_target_expression(child_id, r#"(()=>{let calls=0;for(const remove of [true,false]){const link=document.createElement('a');link.href='https://files.test/other';link.target='_blank';document.body.append(link);link.addEventListener('click',()=>{calls++;if(remove)link.remove();else link.removeAttribute('href')},{once:true});link.click()}return calls})()"#, false, false).await.unwrap();
    assert_eq!(result, "2");
    assert_eq!(page.auxiliary_event_log().pages().len(), 2);
    assert_eq!(
        page.eval_target_expression(child_id, "location.href", false, false)
            .await
            .unwrap(),
        "about:blank"
    );
    assert!(
        !page
            .auxiliary_event_log()
            .info(&child.target)
            .unwrap()
            .closed
    );
}
