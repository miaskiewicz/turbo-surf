//! Abort propagation and failed transferred chunks exercise public worker APIs.
use serde_json::{json, Value};
use turbo_surf_render::PageSession;

#[tokio::test(flavor = "current_thread")]
async fn aborting_worker_pipe_cancels_both_ends_with_the_original_reason() {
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
      globalThis.abortResult=null;
      const source=`
        (async()=>{
          let canceled,aborted,printed=0;
          console.log({toString(){printed++;return 'worker console check'}});
          const first=new AbortController(),second=new AbortController();
          const signal=AbortSignal.any([first.signal,second.signal]);
          const reason={stop:'requested'};
          const readable=new ReadableStream({cancel(value){canceled=value}});
          const writable=new WritableStream({abort(value){aborted=value}});
          const pipe=readable.pipeTo(writable,{signal});
          second.abort(reason);
          let rejected;
          try{await pipe}catch(error){rejected=error}
          postMessage({canceled:canceled===reason,aborted:aborted===reason,
            rejected:rejected===reason,signal:signal.reason===reason,
            first:first.signal.aborted,readLocked:readable.locked,
            writeLocked:writable.locked,printed});
        })().catch(error=>postMessage({unexpected:String(error)}));
      `;
      const worker=new Worker(URL.createObjectURL(new Blob([source],{type:'text/javascript'})));
      worker.onmessage=({data})=>abortResult=data;
      worker.onerror=event=>abortResult={unexpected:event.message};
    "#,
    )
    .await
    .unwrap();
    let result: Value =
        serde_json::from_str(&page.eval_json_expression("abortResult").await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!({"canceled":true,"aborted":true,"rejected":true,"signal":true,
      "first":false,"readLocked":false,"writeLocked":false,"printed":1})
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn unsupported_transferred_stream_chunk_rejects_with_own_clone_error() {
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
      globalThis.streamResult=null;
      const source=`
        onmessage=async({data})=>{
          try{await data.getReader().read();postMessage({unexpected:'read succeeded'})}
          catch(error){postMessage({name:error.name,own:error instanceof DOMException,
            realm:error.constructor.constructor('return typeof document')()})}
        };
      `;
      const worker=new Worker(URL.createObjectURL(new Blob([source],{type:'text/javascript'})));
      worker.onmessage=({data})=>streamResult=data;
      worker.onerror=event=>streamResult={unexpected:event.message};
      const stream=new ReadableStream({start(controller){controller.enqueue(new DOMRect(1,2,3,4));controller.close()}});
      worker.postMessage(stream,[stream]);
    "#).await.unwrap();
    let result: Value =
        serde_json::from_str(&page.eval_json_expression("streamResult").await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!({"name":"DataCloneError","own":true,"realm":"undefined"})
    );
    page.close();
}
