//! Error conversion must not expose the creator's document to a worker.
use serde_json::{json, Value};
use turbo_surf_render::PageSession;

#[tokio::test(flavor = "current_thread")]
async fn parent_error_getters_cannot_throw_a_document_into_a_worker() {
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
      globalThis.exceptionIsolation=null;
      globalThis.savedTypeErrorName=Object.getOwnPropertyDescriptor(TypeError.prototype,'name');
      Object.defineProperty(TypeError.prototype,'name',{get(){throw document},configurable:true});
      const source=`
        let result={accepted:true};
        try {setTimeout(()=>{},Symbol('invalid delay'))} catch(caught) {
          result={realm:caught.constructor.constructor('return typeof document')(),node:typeof caught.nodeType};
        }
        postMessage(result);
      `;
      const worker=new Worker(URL.createObjectURL(new Blob([source],{type:'text/javascript'})));
      worker.onmessage=event=>{exceptionIsolation=event.data};
      worker.onerror=event=>{exceptionIsolation={unexpectedError:event.message}};
    "#).await.unwrap();
    let result: Value = serde_json::from_str(
        &page
            .eval_json_expression("exceptionIsolation")
            .await
            .unwrap(),
    )
    .unwrap();
    page.eval("Object.defineProperty(TypeError.prototype,'name',savedTypeErrorName)")
        .await
        .unwrap();
    assert_eq!(result, json!({"realm":"undefined","node":"undefined"}));
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn parent_error_names_cannot_change_worker_error_classes() {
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
      globalThis.exceptionIsolation=null;
      globalThis.savedTypeErrorName=Object.getOwnPropertyDescriptor(TypeError.prototype,'name');
      Object.defineProperty(TypeError.prototype,'name',{value:'DataCloneError',configurable:true});
      const source=`
        let result={accepted:true};
        try {setTimeout(()=>{},Symbol('invalid delay'))} catch(caught) {
          result={name:caught.name,own:caught instanceof TypeError,
            realm:caught.constructor.constructor('return typeof document')()};
        }
        postMessage(result);
      `;
      const worker=new Worker(URL.createObjectURL(new Blob([source],{type:'text/javascript'})));
      worker.onmessage=event=>{exceptionIsolation=event.data};
      worker.onerror=event=>{exceptionIsolation={unexpectedError:event.message}};
    "#,
    )
    .await
    .unwrap();
    let result: Value = serde_json::from_str(
        &page
            .eval_json_expression("exceptionIsolation")
            .await
            .unwrap(),
    )
    .unwrap();
    page.eval("Object.defineProperty(TypeError.prototype,'name',savedTypeErrorName)")
        .await
        .unwrap();
    assert_eq!(
        result,
        json!({"name":"TypeError","own":true,"realm":"undefined"})
    );
    page.close();
}
