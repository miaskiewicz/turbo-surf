//! Unsupported geometry restoration must fail delivery without killing a worker.
use serde_json::{json, Value};
use turbo_surf_render::PageSession;

#[tokio::test(flavor = "current_thread")]
async fn unsupported_geometry_reports_messageerror_on_worker_and_port() {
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
      globalThis.deliveryResults=[];
      const source=`
        const describe=(path,event)=>({path,type:event.type,trusted:event.isTrusted,
          nullData:event.data===null,ports:event.ports.length});
        onmessageerror=event=>postMessage(describe('worker',event));
        onmessage=({data})=>{
          if(data.port){
            data.port.onmessageerror=event=>postMessage(describe('port',event));
            data.port.onmessage=event=>postMessage({path:'port',value:event.data});
            postMessage({ready:true});
          }else postMessage({path:'worker',value:data});
        };
      `;
      globalThis.deliveryWorker=new Worker(URL.createObjectURL(new Blob([source],{type:'text/javascript'})));
      const channel=new MessageChannel();
      deliveryWorker.onmessage=({data})=>{
        if(data.ready){
          channel.port1.postMessage(new DOMRect(1,2,3,4));
          channel.port1.postMessage('port healthy');
        }else deliveryResults.push(data);
      };
      deliveryWorker.onerror=event=>deliveryResults.push({unexpected:event.message});
      deliveryWorker.postMessage(new DOMRect(1,2,3,4));
      deliveryWorker.postMessage('worker healthy');
      deliveryWorker.postMessage({port:channel.port2},[channel.port2]);
    "#).await.unwrap();
    page.eval("new Promise(resolve=>setTimeout(resolve,30))")
        .await
        .unwrap();
    let result: Value =
        serde_json::from_str(&page.eval_json_expression("deliveryResults").await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!([
            {"path":"worker","type":"messageerror","trusted":true,"nullData":true,"ports":0},
            {"path":"worker","value":"worker healthy"},
            {"path":"port","type":"messageerror","trusted":true,"nullData":true,"ports":0},
            {"path":"port","value":"port healthy"}
        ])
    );
    page.close();
}
