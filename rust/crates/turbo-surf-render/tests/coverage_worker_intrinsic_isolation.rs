//! Guest constructors must never intercept infrastructure-owned fetch buffers.
use serde_json::json;
use turbo_surf_render::PageSession;

#[tokio::test(flavor = "current_thread")]
async fn replacing_worker_byte_constructor_cannot_intercept_native_fetch_results() {
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    page.eval(
        r#"
      globalThis.intrinsicDone=new Promise(resolve=>{
        const source=`onmessage=async({data})=>{
          const Original=Uint8Array;let calls=0;
          globalThis.Uint8Array=function(...args){calls++;return Reflect.construct(Original,args)};
          const response=await fetch(data);
          const text=await response.text();
          postMessage({calls,text,dom:typeof document});
        };`;
        const worker=new Worker(URL.createObjectURL(new Blob([source],{type:'text/javascript'})));
        worker.onmessage=({data})=>resolve(data);
        worker.postMessage(URL.createObjectURL(new Blob(['native bytes'],{type:'text/plain'})));
      });
    "#,
    )
    .await
    .unwrap();
    let result: serde_json::Value =
        serde_json::from_str(&page.eval_json_expression("intrinsicDone").await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!({"calls":0,"text":"native bytes","dom":"undefined"})
    );
    page.close();
}
