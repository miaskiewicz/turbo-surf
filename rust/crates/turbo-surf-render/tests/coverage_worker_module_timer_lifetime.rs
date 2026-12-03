//! Retiring a timer-backed worker module must not stall its sibling or creator.
use serde_json::{json, Value};
use turbo_surf_render::PageSession;

#[tokio::test(flavor = "current_thread")]
async fn terminating_pending_tla_preserves_peer_and_page_timer_progress() {
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        10000,
    )
    .await
    .unwrap();
    let result=page.eval_json_expression(r#"(async()=>{
      const blob=source=>URL.createObjectURL(new Blob([source],{type:'text/javascript'}));
      globalThis.timerLifecycle=[];
      const slow=new Worker(blob(`postMessage('started');await new Promise(resolve=>setTimeout(resolve,150));postMessage('late');`),{type:'module'});
      const stopped=new Promise((resolve,reject)=>{
        slow.onmessage=({data})=>{timerLifecycle.push(data);if(data==='started'){slow.terminate();resolve('stopped')}};
        slow.onerror=event=>reject(Error(event.message));
      });
      const peer=new Worker(blob(`await new Promise(resolve=>setTimeout(resolve,20));postMessage({answer:42,document:typeof document});`),{type:'module'});
      const survived=new Promise((resolve,reject)=>{
        peer.onmessage=({data})=>{peer.terminate();resolve(data)};
        peer.onerror=event=>reject(Error(event.message));
      });
      const parent=new Promise(resolve=>setTimeout(()=>resolve('parent timer'),10));
      const completed=await Promise.all([stopped,survived,parent]);
      await new Promise(resolve=>setTimeout(resolve,200));
      return {completed,events:timerLifecycle};
    })()"#).await.unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&result).unwrap(),
        json!({"completed":["stopped",{"answer":42,"document":"undefined"},"parent timer"],"events":["started"]})
    );
    assert_eq!(
        page.eval_json_expression("new Promise(resolve=>setTimeout(()=>resolve(42),1))")
            .await
            .unwrap(),
        "42"
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn canceled_native_timer_does_not_hide_a_genuinely_stalled_module() {
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        10000,
    )
    .await
    .unwrap();
    let error=page.eval_json_expression(r#"(async()=>{
      const canceled=setTimeout(()=>{throw Error('canceled timer ran')},3600000);
      clearTimeout(canceled);
      const stalled=URL.createObjectURL(new Blob(['await new Promise(()=>{});'],{type:'text/javascript'}));
      const source=URL.createObjectURL(new Blob(['onmessage=async({data})=>{await import(data);postMessage("unexpected")};'],{type:'text/javascript'}));
      globalThis.stalledWorker=new Worker(source,{type:'module'});
      return await new Promise(resolve=>{stalledWorker.onmessage=resolve;stalledWorker.postMessage(stalled)});
    })()"#).await.unwrap_err();
    assert!(
        error.contains("Top-level await promise never resolved"),
        "unexpected failure: {error}"
    );
    assert_eq!(
        page.eval_json_expression("(stalledWorker.terminate(),42)")
            .await
            .unwrap(),
        "42"
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn retired_frame_timers_cannot_keep_a_stalled_module_alive() {
    let mut page = PageSession::open(
        "<!doctype html><iframe srcdoc='<body>child'></iframe>",
        "https://workers.example.test/",
        "",
        "",
        10000,
    )
    .await
    .unwrap();
    let error=page.eval_json_expression(r#"(async()=>{
      const frame=document.querySelector('iframe'),child=frame.contentWindow;
      child.setInterval(()=>{globalThis.retiredTimerRan=true},3600000);
      const oldTimer=child.setTimeout;
      frame.remove();
      oldTimer(()=>{globalThis.retiredTimerRan=true},1);
      const stalled=URL.createObjectURL(new Blob(['await new Promise(()=>{});'],{type:'text/javascript'}));
      const source=URL.createObjectURL(new Blob(['onmessage=async({data})=>{await import(data);postMessage("unexpected")};'],{type:'text/javascript'}));
      globalThis.stalledWorker=new Worker(source,{type:'module'});
      return await new Promise(resolve=>{stalledWorker.onmessage=resolve;stalledWorker.postMessage(stalled)});
    })()"#).await.unwrap_err();
    assert!(
        error.contains("Top-level await promise never resolved"),
        "unexpected failure: {error}"
    );
    assert_eq!(page.eval_json_expression("(stalledWorker.terminate(),new Promise(resolve=>setTimeout(()=>resolve({answer:42,retired:typeof retiredTimerRan}),1)))").await.unwrap(),"{\"answer\":42,\"retired\":\"undefined\"}");
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn entry_module_without_progress_still_reports_stalled_top_level_await() {
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        10000,
    )
    .await
    .unwrap();
    let error=page.eval_json_expression(r#"(async()=>{
      const canceled=setTimeout(()=>{throw Error('canceled timer ran')},3600000);
      clearTimeout(canceled);
      const source=URL.createObjectURL(new Blob(['await new Promise(()=>{});'],{type:'text/javascript'}));
      globalThis.stalledWorker=new Worker(source,{type:'module'});
      return await new Promise(resolve=>{stalledWorker.onmessage=resolve});
    })()"#).await.unwrap_err();
    assert!(
        error.contains("Top-level await promise never resolved"),
        "unexpected failure: {error}"
    );
    assert_eq!(
        page.eval_json_expression("(stalledWorker.terminate(),42)")
            .await
            .unwrap(),
        "42"
    );
    page.close();
}
