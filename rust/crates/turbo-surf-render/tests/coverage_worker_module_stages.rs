//! Worker imports settle in their own graph without document scheduler stages.
use serde_json::{json, Value};
use turbo_surf_render::PageSession;

#[tokio::test(flavor = "current_thread")]
async fn worker_dynamic_imports_wait_for_top_level_await_in_each_realm() {
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        10000,
    )
    .await
    .unwrap();
    let result = page
        .eval_json_expression(
            r#"(async()=>{
      const blob=source=>URL.createObjectURL(new Blob([source],{type:'text/javascript'}));
      const dependency=blob(`globalThis.loads=(globalThis.loads||0)+1;
        await new Promise(resolve=>setTimeout(resolve,10));
        export const value=21;export const count=globalThis.loads;
        export const own=typeof document==='undefined'&&typeof window==='undefined';`);
      const entry=blob(`import {value,count,own} from ${JSON.stringify(dependency)};
        await new Promise(resolve=>setTimeout(resolve,10));
        export const answer=value*2;export {count,own};`);
      const source=blob(`onmessage=async({data})=>{try{
        const first=await import(data),second=await import(data);
        postMessage({answer:first.answer,count:first.count,own:first.own,same:first===second,
          promiseOwn:Promise.resolve().constructor===Promise,dom:[typeof document,typeof window]});
        }catch(error){postMessage({error:String(error)})}}`);
      const run=type=>new Promise((resolve,reject)=>{
        const worker=new Worker(source,{type});
        worker.onmessage=({data})=>{worker.terminate();resolve(data)};
        worker.onerror=event=>{worker.terminate();reject(new Error(event.message))};
        worker.postMessage(entry);
      });
      return await Promise.all([run('classic'),run('module')]);
    })()"#,
        )
        .await
        .unwrap();
    let observed: Value = serde_json::from_str(&result).unwrap();
    let expected = json!({"answer":42,"count":1,"own":true,"same":true,"promiseOwn":true,"dom":["undefined","undefined"]});
    assert_eq!(observed, json!([expected, expected]));
    assert_eq!(
        page.eval_json_expression("typeof loads").await.unwrap(),
        "\"undefined\""
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_rejected_top_level_await_does_not_poison_later_imports() {
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        10000,
    )
    .await
    .unwrap();
    let result = page.eval_json_expression(r#"(async()=>{
      const blob=source=>URL.createObjectURL(new Blob([source],{type:'text/javascript'}));
      const failed=blob(`await new Promise((resolve,reject)=>setTimeout(()=>reject(new TypeError('worker-owned')),10));`);
      const good=blob(`await new Promise(resolve=>setTimeout(resolve,10));export default 42;`);
      const source=blob(`onmessage=async({data})=>{
        const errors=[];for(let i=0;i<2;i++)try{await import(data.failed)}catch(error){errors.push({message:error.message,own:error instanceof TypeError})}
        const result=await import(data.good);postMessage({errors,value:result.default,dom:typeof document});};`);
      return await new Promise((resolve,reject)=>{
        const worker=new Worker(source,{type:'module'});
        worker.onmessage=({data})=>{worker.terminate();resolve(data)};
        worker.onerror=event=>{worker.terminate();reject(new Error(event.message))};
        worker.postMessage({failed,good});
      });
    })()"#).await.unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&result).unwrap(),
        json!({"errors":[{"message":"worker-owned","own":true},{"message":"worker-owned","own":true}],"value":42,"dom":"undefined"})
    );
    assert_eq!(page.eval_json_expression("21*2").await.unwrap(), "42");
    page.close();
}
