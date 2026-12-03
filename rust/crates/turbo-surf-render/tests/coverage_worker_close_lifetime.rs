//! Closing a worker twice must preserve the current task and cancel timers.
use serde_json::{json, Value};
use turbo_surf_render::PageSession;

#[tokio::test(flavor = "current_thread")]
async fn double_close_delivers_current_message_and_cancels_pending_timers() {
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
      globalThis.closeMessages=[];
      globalThis.closeErrors=[];
      const source=`
        setTimeout(()=>postMessage('pending timeout'),0);
        setInterval(()=>postMessage('pending interval'),1);
        close();
        close();
        postMessage(42);
        setTimeout(()=>postMessage('new timeout'),0);
        setInterval(()=>postMessage('new interval'),1);
      `;
      globalThis.closingWorker=new Worker(URL.createObjectURL(new Blob([source],{type:'text/javascript'})));
      closingWorker.onmessage=({data})=>closeMessages.push(data);
      closingWorker.onerror=event=>closeErrors.push(event.message);
    "#).await.unwrap();
    // Let due timers run before checking that only the current task posted.
    page.eval("new Promise(resolve=>setTimeout(resolve,30))")
        .await
        .unwrap();
    let result: Value = serde_json::from_str(
        &page
            .eval_json_expression("({messages:closeMessages,errors:closeErrors})")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(result, json!({"messages":[42],"errors":[]}));
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn close_in_first_message_discards_the_next_queued_message() {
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
      globalThis.closeMessages=[];
      globalThis.closeErrors=[];
      const source=`
        onmessage=({data})=>{
          close();
          postMessage({answer:data});
        };
      `;
      globalThis.closingWorker=new Worker(URL.createObjectURL(new Blob([source],{type:'text/javascript'})));
      closingWorker.onmessage=({data})=>closeMessages.push(data);
      closingWorker.onerror=event=>closeErrors.push(event.message);
      closingWorker.postMessage('first');
      closingWorker.postMessage('second');
    "#).await.unwrap();
    page.eval("new Promise(resolve=>setTimeout(resolve,30))")
        .await
        .unwrap();
    let result: Value = serde_json::from_str(
        &page
            .eval_json_expression("({messages:closeMessages,errors:closeErrors})")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(result, json!({"messages":[{"answer":"first"}],"errors":[]}));
    page.close();
}
