//! Module failures retain Chrome's primitive exception messages.
use serde_json::json;
use turbo_surf_render::PageSession;

#[tokio::test(flavor = "current_thread")]
async fn module_worker_primitive_failures_report_trusted_error_events() {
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
      globalThis.moduleFailures=Promise.all(['throw 17','throw null',"await Promise.reject('owned')"].map(source=>new Promise(resolve=>{
        const worker=new Worker(URL.createObjectURL(new Blob([source],{type:'text/javascript'})),{type:'module'});
        worker.onerror=event=>{event.preventDefault();resolve({message:event.message,type:event.constructor.name,trusted:event.isTrusted});worker.terminate()};
      })));
    "#).await.unwrap();
    let result: serde_json::Value =
        serde_json::from_str(&page.eval_json_expression("moduleFailures").await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!([
          {"message":"Uncaught 17","type":"ErrorEvent","trusted":true},
          {"message":"Uncaught null","type":"ErrorEvent","trusted":true},
          {"message":"Uncaught owned","type":"ErrorEvent","trusted":true}
        ])
    );
    assert_eq!(page.eval_json_expression("6*7").await.unwrap(), "42");
    page.close();
}
