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

// The native host callback boundary replaces exceptions before JS realm conversion.
async fn foreign_timer_error(throw_source: &str) -> Value {
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    let program = format!(
        r#"
      globalThis.exceptionIsolation=null;
      globalThis.savedSetDelete=Set.prototype.delete;
      Set.prototype.delete=function(value){{
        if(value==='foreign-timer-error'){{ {throw_source} }}
        return Reflect.apply(savedSetDelete,this,[value]);
      }};
      const source=`
        try {{clearTimeout('foreign-timer-error');postMessage({{accepted:true}})}}
        catch(caught) {{postMessage({{name:caught.name,message:caught.message,
          ownDOM:caught instanceof DOMException,ownError:caught instanceof Error,
          realm:caught.constructor.constructor('return typeof document')(),
          node:typeof caught.nodeType}})}};
      `;
      const worker=new Worker(URL.createObjectURL(new Blob([source],{{type:'text/javascript'}})));
      worker.onmessage=event=>{{exceptionIsolation=event.data;worker.terminate()}};
      worker.onerror=event=>{{exceptionIsolation={{unexpectedError:event.message}};worker.terminate()}};
    "#
    );
    page.eval(&program).await.unwrap();
    let result = serde_json::from_str(
        &page
            .eval_json_expression("exceptionIsolation")
            .await
            .unwrap(),
    )
    .unwrap();
    page.eval("Set.prototype.delete=savedSetDelete")
        .await
        .unwrap();
    page.close();
    result
}

#[tokio::test(flavor = "current_thread")]
async fn foreign_dom_exception_from_timer_host_is_sanitized_in_worker_realm() {
    let result =
        foreign_timer_error("throw new DOMException('host timer blocked','QuotaExceededError');")
            .await;
    assert_eq!(
        result,
        json!({"name":"Error","message":"Worker host callback failed",
          "ownDOM":false,"ownError":true,"realm":"undefined","node":"undefined"})
    );
}

#[tokio::test(flavor = "current_thread")]
async fn foreign_error_message_getter_cannot_throw_document_into_worker() {
    let result = foreign_timer_error(
        "const error=new TypeError('host timer blocked');Object.defineProperty(error,'message',{get(){throw document}});throw error;",
    )
    .await;
    assert_eq!(
        result,
        json!({"name":"Error","message":"Worker host callback failed",
          "ownDOM":false,"ownError":true,"realm":"undefined","node":"undefined"})
    );
}
