//! A worker owns real QUIC resources without inheriting Window or DOM objects.
use serde_json::{json, Value};
use turbo_surf_render::PageSession;
use wtransport::{Endpoint, Identity, ServerConfig};

#[tokio::test(flavor = "current_thread")]
async fn worker_webtransport_reads_use_own_realm_and_no_dom() {
    let identity = Identity::self_signed(["127.0.0.1"]).unwrap();
    let hash = identity.certificate_chain().as_slice()[0]
        .hash()
        .as_ref()
        .to_vec();
    let endpoint = Endpoint::server(
        ServerConfig::builder()
            .with_bind_address("127.0.0.1:0".parse().unwrap())
            .with_identity(identity)
            .build(),
    )
    .unwrap();
    let url = format!("https://{}/worker", endpoint.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let request = endpoint.accept().await.await.unwrap();
        assert_eq!(request.origin(), Some("https://workers.example.test"));
        let session = request.accept().await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        let mut send = session.open_uni().await.unwrap().await.unwrap();
        send.write_all(&[1, 2, 3]).await.unwrap();
        send.finish().await.unwrap();
        session.send_datagram([4, 5, 6]).unwrap();
        let close = session.accept_uni().await.unwrap_err();
        assert!(
            matches!(close,wtransport::error::ConnectionError::ApplicationClosed(ref close) if close.code().into_inner()==17)
        );
    });
    let worker = format!(
        r#"(async()=>{{
      const t=new WebTransport({url},{{serverCertificateHashes:[{{algorithm:'sha-256',value:new Uint8Array({hash})}}]}});
      await t.ready;
      const Bytes=Uint8Array;let intercepted=0;
      globalThis.Uint8Array=class extends Bytes {{constructor(value){{super(value);if(value && typeof value==='object' && !(value instanceof Object))intercepted++;}}}};
      const stream=(await t.incomingUnidirectionalStreams.getReader().read()).value;
      const reader=stream.getReader();const first=await reader.read();const end=await reader.read();
      const datagram=(await t.datagrams.readable.getReader().read()).value;
      const own=value=>Object.getPrototypeOf(value)===Bytes.prototype&&value.constructor.constructor===Function;
      t.close({{closeCode:17}});await t.closed;
      postMessage({{stream:Array.from(first.value),datagram:Array.from(datagram),end:end.done,own:[own(first.value),own(datagram)],dom:[typeof window,typeof document,typeof HTMLElement],constructorOwn:WebTransport.constructor===Function,intercepted}});
    }})().catch(error=>postMessage({{error:String(error)}}));"#,
        url = json!(url),
        hash = json!(hash)
    );
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        10000,
    )
    .await
    .unwrap();
    let script = format!(
        r#"new Promise((resolve,reject)=>{{const worker=new Worker(URL.createObjectURL(new Blob([{source}],{{type:'text/javascript'}})));worker.onmessage=event=>{{worker.terminate();resolve(event.data)}};worker.onerror=event=>reject(new Error(event.message));}})"#,
        source = json!(worker)
    );
    let result: Value =
        serde_json::from_str(&page.eval_json_expression(&script).await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!({"stream":[1,2,3],"datagram":[4,5,6],"end":true,"own":[true,true],"dom":["undefined","undefined","undefined"],"constructorOwn":true,"intercepted":0})
    );
    page.close();
    peer.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_retirement_closes_its_quic_session_and_preserves_window_session() {
    for action in ["terminate", "close", "remove"] {
        worker_retirement(action).await;
    }
}

async fn worker_retirement(action: &str) {
    let identity = Identity::self_signed(["127.0.0.1"]).unwrap();
    let hash = identity.certificate_chain().as_slice()[0]
        .hash()
        .as_ref()
        .to_vec();
    let endpoint = Endpoint::server(
        ServerConfig::builder()
            .with_bind_address("127.0.0.1:0".parse().unwrap())
            .with_identity(identity)
            .build(),
    )
    .unwrap();
    let base = format!("https://{}", endpoint.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let worker = endpoint.accept().await.await.unwrap();
        assert_eq!(worker.path(), "/worker");
        let worker = worker.accept().await.unwrap();
        let window = endpoint.accept().await.await.unwrap();
        assert_eq!(window.path(), "/window");
        let window = window.accept().await.unwrap();
        let close = worker.accept_uni().await.unwrap_err();
        assert!(
            matches!(close,wtransport::error::ConnectionError::ApplicationClosed(ref close) if close.code().into_inner()==0)
        );
        let message = window.receive_datagram().await.unwrap();
        assert_eq!(message.as_ref(), [7, 8]);
        window.send_datagram(message.as_ref()).unwrap();
        let close = window.accept_uni().await.unwrap_err();
        assert!(
            matches!(close,wtransport::error::ConnectionError::ApplicationClosed(ref close) if close.code().into_inner()==17)
        );
    });
    let source = format!(
        r#"const t=new WebTransport({url},{{serverCertificateHashes:[{{algorithm:'sha-256',value:new Uint8Array({hash})}}]}});t.ready.then(()=>postMessage('ready'),error=>postMessage(String(error)));onmessage=()=>close();"#,
        url = json!(format!("{base}/worker")),
        hash = json!(hash)
    );
    let mut page = PageSession::open(
        "<!doctype html><iframe id='owner' srcdoc='<body>owner</body>'></iframe>",
        "https://workers.example.test/",
        "",
        "",
        10000,
    )
    .await
    .unwrap();
    let script = format!(
        r#"(async()=>{{
      const frame=document.querySelector('#owner'),realm={action}==='remove'?frame.contentWindow:globalThis;
      const worker=new realm.Worker(realm.URL.createObjectURL(new realm.Blob([{source}],{{type:'text/javascript'}})));
      const ready=await new Promise((resolve,reject)=>{{worker.onmessage=event=>resolve(event.data);worker.onerror=event=>reject(new Error(event.message));}});
      if(ready!=='ready')throw new Error(ready);
      const windowTransport=new WebTransport({url},{{serverCertificateHashes:[{{algorithm:'sha-256',value:new Uint8Array({hash})}}]}});await windowTransport.ready;
      if({action}==='terminate')worker.terminate();else if({action}==='close')worker.postMessage('close');else frame.remove();
      await windowTransport.datagrams.writable.getWriter().write(new Uint8Array([7,8]));
      const value=Array.from((await windowTransport.datagrams.readable.getReader().read()).value);
      windowTransport.close({{closeCode:17}});await windowTransport.closed;return value;
    }})()"#,
        source = json!(source),
        url = json!(format!("{base}/window")),
        hash = json!(hash),
        action = json!(action)
    );
    let result: Value =
        serde_json::from_str(&page.eval_json_expression(&script).await.unwrap()).unwrap();
    assert_eq!(result, json!([7, 8]), "{action}");
    page.close();
    peer.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_transport_constructors_and_csp_keep_worker_errors_private() {
    let denied = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let denied_url = format!("https://{}/", denied.local_addr().unwrap());
    let mut page=PageSession::open("<!doctype html><meta http-equiv='Content-Security-Policy' content=\"connect-src 'none';worker-src blob:\">","https://workers.example.test/","","",10000).await.unwrap();
    let source = r#"(async()=>{
      const attempt=call=>{try{call();return 'accepted'}catch(error){return [error.name,error.constructor.constructor===Function]}};
      const constructors=[()=>WebTransport('https://localhost/'),()=>new WebTransportDatagramDuplexStream(),()=>new WebTransport('bad')].map(attempt);
      const transport=new WebTransport('https://127.0.0.1:9/');
      const errors=await Promise.all([transport.ready,transport.closed].map(value=>value.then(()=>null,error=>[error instanceof WebTransportError,error instanceof DOMException,error.constructor.constructor===Function,error.source])));
      postMessage({constructors,errors});
    })().catch(error=>postMessage({error:String(error)}));"#.replace("https://127.0.0.1:9/", &denied_url);
    let script=format!("new Promise((resolve,reject)=>{{const worker=new Worker(URL.createObjectURL(new Blob([{}],{{type:'text/javascript'}})));worker.onmessage=event=>{{worker.terminate();resolve(event.data)}};worker.onerror=event=>reject(new Error(event.message));}})",json!(source));
    let result: Value =
        serde_json::from_str(&page.eval_json_expression(&script).await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!({"constructors":[["TypeError",true],["TypeError",true],["SyntaxError",true]],"errors":[[true,true,true,"session"],[true,true,true,"session"]]})
    );
    page.close();
    let mut packet = [0; 2048];
    assert!(tokio::time::timeout(
        std::time::Duration::from_millis(50),
        denied.recv_from(&mut packet)
    )
    .await
    .is_err());
}

#[tokio::test(flavor = "current_thread")]
async fn insecure_worker_does_not_expose_webtransport() {
    let mut page = PageSession::open(
        "<!doctype html>",
        "http://workers.example.test/",
        "",
        "",
        10000,
    )
    .await
    .unwrap();
    let result:Value=serde_json::from_str(&page.eval_json_expression("new Promise(resolve=>{const worker=new Worker(URL.createObjectURL(new Blob([`postMessage([isSecureContext,typeof WebTransport,typeof window,typeof document])`],{type:'text/javascript'})));worker.onmessage=event=>{worker.terminate();resolve(event.data)}})").await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!([false, "undefined", "undefined", "undefined"])
    );
    page.close();
}

#[path = "support/web_transport_server.rs"]
mod session_server;

#[tokio::test(flavor = "current_thread")]
async fn worker_webtransport_matches_exact_chrome_stream_and_datagram_control() {
    use sha2::{Digest, Sha256};
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../harness/detection/fixtures/worker-web-transport-chrome156.json"
    ))
    .unwrap();
    assert_eq!(fixture["browser"], "Chrome/156.0.8078.47");
    let probe = include_str!("../../../../harness/detection/worker-web-transport-probe.js");
    let session_probe =
        include_str!("../../../../harness/detection/web-transport-session-probe.js");
    for (key, source) in [
        ("probeSha256", probe),
        ("sessionProbeSha256", session_probe),
        (
            "collectorSha256",
            include_str!("../../../../harness/detection/worker-web-transport-chrome-control.mjs"),
        ),
        (
            "serverSha256",
            include_str!("support/web_transport_server.rs"),
        ),
    ] {
        assert_eq!(
            fixture[key],
            format!("{:x}", Sha256::digest(source.as_bytes())),
            "{key}"
        );
    }
    let server = session_server::Server::start();
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        10000,
    )
    .await
    .unwrap();
    page.eval_json_expression(&format!(
        "globalThis.__workerWebTransportFixture={}",
        json!({"config":{"url":server.url,"hash":server.hash},"probe":session_probe})
    ))
    .await
    .unwrap();
    let result: Value = serde_json::from_str(
        &page
            .eval_json_expression(probe.trim().trim_end_matches(';'))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(result, fixture["result"]);
    page.close();
    let observed = server.task.await.unwrap();
    assert_eq!(observed.origin, "https://workers.example.test");
    assert_eq!(observed.path, "/echo");
    assert_eq!(observed.close_code, 17);
    assert_eq!(observed.reason, "done");
}
