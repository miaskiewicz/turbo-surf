//! Chrome156 converts transfer options even when conversion terminates the worker.
use serde_json::json;
use turbo_surf_render::PageSession;

#[tokio::test(flavor = "current_thread")]
async fn terminating_in_transfer_getter_still_detaches_once_and_stops_delivery() {
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    page.eval(r#"
      globalThis.reentrantDone=new Promise(resolve=>{
        const worker=new Worker(URL.createObjectURL(new Blob(['postMessage(1);postMessage(2)'],{type:'text/javascript'})));
        let events=0;
        worker.onmessage=()=>{
          events++;if(events!==1)return;
          const bytes=new ArrayBuffer(4);let getter=0,error=null;
          try { worker.postMessage({bytes},{get transfer(){getter++;worker.terminate();return [bytes]}}); }
          catch(caught){error=caught.name;}
          setTimeout(()=>resolve({bytes:bytes.byteLength,getter,error,events}),10);
        };
      });
    "#).await.unwrap();
    let result: serde_json::Value =
        serde_json::from_str(&page.eval_json_expression("reentrantDone").await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!({"bytes":0,"getter":1,"error":null,"events":1})
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn retired_creator_frame_does_not_run_post_message_or_detach_bytes() {
    let mut page = PageSession::open(
        "<!doctype html><body>",
        "https://workers.example.test/",
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    page.eval(r#"
      globalThis.survivorDone=new Promise(resolve=>{globalThis.markSurvivor=resolve});
      globalThis.survivor=new Worker(URL.createObjectURL(new Blob(['onmessage=({data})=>postMessage(data*2)'],{type:'text/javascript'})));
      survivor.onmessage=({data})=>markSurvivor(data);
      globalThis.retiredReady=new Promise(resolve=>{globalThis.markRetiredReady=resolve});
      const frame=document.createElement('iframe');frame.id='creator';
      frame.srcdoc='<script>const worker=new Worker(URL.createObjectURL(new Blob(["postMessage(42);onmessage=()=>{}"],{type:"text/javascript"})));parent.retiredWorker=worker;worker.onmessage=()=>parent.markRetiredReady(42);<\/script>';
      document.body.append(frame);
    "#).await.unwrap();
    page.eval_json_expression("retiredReady").await.unwrap();
    page.eval("document.getElementById('creator').remove()")
        .await
        .unwrap();
    let result: serde_json::Value = serde_json::from_str(
        &page
            .eval_json_expression(
                r#"(()=>{
      const bytes=new ArrayBuffer(4);let error=null;
      try{retiredWorker.postMessage({bytes},[bytes])}catch(caught){error=caught.name}
      return {bytes:bytes.byteLength,error};
    })()"#,
            )
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(result, json!({"bytes":4,"error":null}));
    page.eval("survivor.postMessage(21)").await.unwrap();
    assert_eq!(
        page.eval_json_expression("survivorDone").await.unwrap(),
        "42"
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_transfer_getter_closes_once_and_current_task_can_finish_posting() {
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    page.eval(r#"
      globalThis.workerGetterDone=new Promise(resolve=>{
        const source=`let calls=0;const bytes=new ArrayBuffer(4);
          postMessage(bytes,{get transfer(){calls++;close();return [bytes]}});
          postMessage({calls,detached:bytes.byteLength});`;
        const worker=new Worker(URL.createObjectURL(new Blob([source],{type:'text/javascript'})));
        const messages=[];worker.onmessage=({data})=>{messages.push(data instanceof ArrayBuffer?data.byteLength:data);if(messages.length===2)resolve(messages)};
      });
    "#).await.unwrap();
    let result: serde_json::Value =
        serde_json::from_str(&page.eval_json_expression("workerGetterDone").await.unwrap())
            .unwrap();
    assert_eq!(result, json!([4,{"calls":1,"detached":0}]));
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn watchdog_stops_worker_message_getter_and_preserves_later_delivery() {
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        1000,
    )
    .await
    .unwrap();
    page.eval(r#"globalThis.guardedWorker=new Worker(URL.createObjectURL(new Blob(["onmessage=({data})=>postMessage(data)"],{type:'text/javascript'})));"#).await.unwrap();
    let error = page
        .eval("guardedWorker.postMessage({get value(){while(true){}}})")
        .await
        .unwrap_err();
    assert!(
        error.contains("budget") || error.contains("terminated"),
        "{error}"
    );
    page.eval("globalThis.guardedDone=new Promise(resolve=>{guardedWorker.onmessage=({data})=>resolve(data);guardedWorker.postMessage(42)})").await.unwrap();
    assert_eq!(
        page.eval_json_expression("guardedDone").await.unwrap(),
        "42"
    );
    page.close();
}
