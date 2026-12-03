//! Real localhost HTTP/3, without network mocks or certificate bypasses.
use serde_json::{json, Value};
use turbo_surf_render::PageSession;
use wtransport::{Endpoint, Identity, ServerConfig};

#[tokio::test(flavor = "current_thread")]
async fn webtransport_ready_uses_a_real_quic_handshake() {
    let identity = Identity::self_signed(["localhost", "127.0.0.1"]).unwrap();
    let hash = identity.certificate_chain().as_slice()[0]
        .hash()
        .as_ref()
        .to_vec();
    let server = Endpoint::server(
        ServerConfig::builder()
            .with_bind_address("127.0.0.1:0".parse().unwrap())
            .with_identity(identity)
            .build(),
    )
    .unwrap();
    let url = format!(
        "https://127.0.0.1:{}/echo",
        server.local_addr().unwrap().port()
    );
    let task = tokio::spawn(async move {
        let request = server.accept().await.await.unwrap();
        assert_eq!(request.path(), "/echo");
        assert_eq!(request.origin(), Some("https://page.test"));
        let connection = request.accept().await.unwrap();
        connection.accept_uni().await.unwrap_err()
    });
    let mut page = PageSession::open("<!doctype html>", "https://page.test/", "", "", 10000)
        .await
        .unwrap();
    let script = format!(
        r#"(async () => {{ const transport = new WebTransport({url}, {{ serverCertificateHashes: [{{ algorithm: 'sha-256', value: new Uint8Array({hash}) }}] }}); await transport.ready; const result = {{protocol: transport.protocol, incoming: transport.incomingBidirectionalStreams instanceof ReadableStream, datagrams: transport.datagrams.readable instanceof ReadableStream}}; await transport.datagrams.readable.cancel(); transport.close({{closeCode: 17, reason: 'done'}}); transport.close({{closeCode: 18, reason: 'ignored'}}); result.closed = await transport.closed; return result; }})()"#,
        url = json!(url),
        hash = json!(hash)
    );
    let result: Value =
        serde_json::from_str(&page.eval_json_expression(&script).await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!({"protocol":"", "incoming":true, "datagrams":true,"closed":{"closeCode":17,"reason":"done"}})
    );
    page.close();
    let close = tokio::time::timeout(std::time::Duration::from_secs(3), task)
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(close, wtransport::error::ConnectionError::ApplicationClosed(ref close) if close.code().into_inner() == 17 && close.reason() == b"done")
    );
}

#[path = "support/web_transport_server.rs"]
mod session_server;

#[tokio::test(flavor = "current_thread")]
async fn webtransport_exchanges_all_stream_types_datagrams_and_close_capsule() {
    let server = session_server::Server::start();
    let mut page = PageSession::open("<!doctype html>", "https://page.test/", "", "", 15000)
        .await
        .unwrap();
    page.eval_json_expression(&format!(
        "globalThis.__webTransportFixture = {}",
        json!({"url":server.url,"hash":server.hash})
    ))
    .await
    .unwrap();
    let probe = include_str!("../../../../harness/detection/web-transport-session-probe.js");
    let result: Value = serde_json::from_str(
        &page
            .eval_json_expression(probe.trim().trim_end_matches(';'))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(result, chrome_control()["result"]);
    assert_eq!(
        result,
        json!({"protocol":"echo","bidi":[1,2,3],"uni":[4,5],"offered":[8,9],"datagram":[6,7],"done":[100,111,110,101],"closed":{"closeCode":17,"reason":"done"}})
    );
    page.close();
    let observed = server.task.await.unwrap();
    assert_eq!(observed.origin, "https://page.test");
    assert_eq!(observed.path, "/echo");
    assert_eq!(observed.close_code, 17);
    assert_eq!(observed.reason, "done");
}

#[tokio::test(flavor = "current_thread")]
async fn webtransport_enforces_connect_src_and_does_not_send_a_handshake() {
    let identity = Identity::self_signed(["localhost", "127.0.0.1"]).unwrap();
    let endpoint = Endpoint::server(
        ServerConfig::builder()
            .with_bind_address("127.0.0.1:0".parse().unwrap())
            .with_identity(identity)
            .build(),
    )
    .unwrap();
    let url = format!(
        "https://127.0.0.1:{}/echo",
        endpoint.local_addr().unwrap().port()
    );
    let html =
        "<!doctype html><meta http-equiv='Content-Security-Policy' content=\"connect-src 'none'\">";
    let mut page = PageSession::open(html, "https://page.test/", "", "", 5000)
        .await
        .unwrap();
    let script = format!(
        r#"(async () => {{ const t = new WebTransport({url}); const result = await Promise.allSettled([t.ready, t.closed]); return result.map(value => [value.status, value.reason.name, value.reason.source, value.reason.streamErrorCode]); }})()"#,
        url = json!(url)
    );
    let result: Value =
        serde_json::from_str(&page.eval_json_expression(&script).await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!([
            ["rejected", "WebTransportError", "session", null],
            ["rejected", "WebTransportError", "session", null]
        ])
    );
    assert_eq!(endpoint.open_connections(), 0);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), endpoint.accept())
            .await
            .is_err()
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn webtransport_rejects_untrusted_and_wrong_hash_certificates() {
    let identity = Identity::self_signed(["localhost", "127.0.0.1"]).unwrap();
    let endpoint = Endpoint::server(
        ServerConfig::builder()
            .with_bind_address("127.0.0.1:0".parse().unwrap())
            .with_identity(identity)
            .build(),
    )
    .unwrap();
    let url = format!(
        "https://127.0.0.1:{}/echo",
        endpoint.local_addr().unwrap().port()
    );
    let server = tokio::spawn(async move {
        for _ in 0..3 {
            assert!(endpoint.accept().await.await.is_err());
        }
    });
    let mut page = PageSession::open("<!doctype html>", "https://page.test/", "", "", 10000)
        .await
        .unwrap();
    let script = format!(
        r#"(async () => {{ const out=[]; for (const options of [{{}},{{serverCertificateHashes:[{{algorithm:'sha-256',value:new Uint8Array(32)}}]}},{{serverCertificateHashes:[{{algorithm:'unknown',value:new Uint8Array(32)}}]}}]) {{ const t=new WebTransport({url},options); out.push(await Promise.allSettled([t.ready,t.closed]).then(values=>values.map(value=>[value.status,value.reason.name,value.reason.message]))); }} return out; }})()"#,
        url = json!(url)
    );
    let result: Value =
        serde_json::from_str(&page.eval_json_expression(&script).await.unwrap()).unwrap();
    let error = json!(["rejected", "WebTransportError", "Opening handshake failed."]);
    assert_eq!(
        result,
        json!([[error, error], [error, error], [error, error]])
    );
    page.close();
    tokio::time::timeout(std::time::Duration::from_secs(3), server)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn webtransport_datagram_properties_match_chrome_and_check_receivers() {
    let mut page = PageSession::open("<!doctype html>", "https://page.test/", "", "", 5000)
        .await
        .unwrap();
    let result: Value = serde_json::from_str(&page.eval_json_expression(r#"(() => {
      const t=new WebTransport('https://127.0.0.1:1'); t.ready.catch(()=>{});t.closed.catch(()=>{});
      const d=t.datagrams; const defaults=[d.maxDatagramSize,d.incomingMaxAge,d.outgoingMaxAge,d.incomingHighWaterMark,d.outgoingHighWaterMark];
      d.incomingHighWaterMark=2.5;d.outgoingHighWaterMark=-2;d.incomingMaxBufferedDatagrams=4;d.outgoingMaxAge=25;
      const changed=[d.incomingHighWaterMark,d.incomingMaxBufferedDatagrams,d.outgoingHighWaterMark,d.outgoingMaxAge];
      let negative,brand,construct;try{d.incomingMaxAge=-1}catch(e){negative=e.name}
      try{Object.getOwnPropertyDescriptor(WebTransportDatagramDuplexStream.prototype,'readable').get.call({})}catch(e){brand=e.name}
      try{new WebTransportBidirectionalStream()}catch(e){construct=e.name}
      t.close();return {defaults,changed,negative,brand,construct};
    })()"#).await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!({"defaults":[1024,null,null,1,1],"changed":[4,4,1,25],"negative":"RangeError","brand":"TypeError","construct":"TypeError"})
    );
    page.close();
}

fn chrome_control() -> Value {
    use sha2::{Digest, Sha256};
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../harness/detection/fixtures/web-transport-session-chrome156.json"
    ))
    .unwrap();
    assert_eq!(fixture["browser"], "Chrome/156.0.8078.47");
    for (field, source) in [
        (
            "probeSha256",
            include_bytes!("../../../../harness/detection/web-transport-session-probe.js")
                .as_slice(),
        ),
        (
            "collectorSha256",
            include_bytes!(
                "../../../../harness/detection/web-transport-session-chrome-control.mjs"
            )
            .as_slice(),
        ),
        (
            "serverSha256",
            include_bytes!("support/web_transport_server.rs").as_slice(),
        ),
    ] {
        assert_eq!(fixture[field], format!("{:x}", Sha256::digest(source)));
    }
    fixture
}

#[tokio::test(flavor = "current_thread")]
async fn webtransport_stream_reset_and_stop_keep_the_application_codes() {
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
    let url = format!(
        "https://127.0.0.1:{}/echo",
        endpoint.local_addr().unwrap().port()
    );
    let task = tokio::spawn(async move {
        let session = endpoint
            .accept()
            .await
            .await
            .unwrap()
            .accept()
            .await
            .unwrap();
        let (mut send, mut recv) = session.accept_bi().await.unwrap();
        let mut first = [0];
        recv.read_exact(&mut first).await.unwrap();
        assert_eq!(first, [1]);
        send.reset(
            wtransport::VarInt::try_from_u64(web_transport_quinn::proto::error_to_http3(23))
                .unwrap(),
        )
        .unwrap();
        recv.stop(
            wtransport::VarInt::try_from_u64(web_transport_quinn::proto::error_to_http3(29))
                .unwrap(),
        );
        session.send_datagram(b"stopped").unwrap();
        session.accept_uni().await.unwrap_err()
    });
    let mut page = PageSession::open("<!doctype html>", "https://page.test/", "", "", 10000)
        .await
        .unwrap();
    let script = format!(
        r#"(async()=>{{const t=new WebTransport({url},{{serverCertificateHashes:[{{algorithm:'sha-256',value:new Uint8Array({hash})}}]}});await t.ready;const stream=await t.createBidirectionalStream();const writer=stream.writable.getWriter();await writer.write(new Uint8Array([1]));const reset=await stream.readable.getReader().read().then(()=>null,e=>[e.name,e.source,e.streamErrorCode]);await t.datagrams.readable.getReader().read();const stopped=await writer.write(new Uint8Array(65536)).then(()=>null,e=>[e.name,e.source,e.streamErrorCode]);t.close();await t.closed;return {{reset,stopped}};}})()"#,
        url = json!(url),
        hash = json!(hash)
    );
    let result: Value =
        serde_json::from_str(&page.eval_json_expression(&script).await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!({"reset":["WebTransportError","stream",23],"stopped":["WebTransportError","stream",29]})
    );
    page.close();
    task.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn removing_one_frame_closes_only_its_webtransport_session() {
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
    let url = format!(
        "https://127.0.0.1:{}",
        endpoint.local_addr().unwrap().port()
    );
    let server = tokio::spawn(async move {
        let first = endpoint.accept().await.await.unwrap();
        assert_eq!(first.path(), "/first");
        let first = first.accept().await.unwrap();
        let second = endpoint.accept().await.await.unwrap();
        assert_eq!(second.path(), "/second");
        let second = second.accept().await.unwrap();
        let (first_close, ()) = tokio::join!(first.accept_uni(), async {
            let bytes = second.receive_datagram().await.unwrap();
            assert_eq!(bytes.as_ref(), [7, 8]);
            second.send_datagram(bytes.as_ref()).unwrap();
        });
        let first_close = first_close.unwrap_err();
        assert!(
            matches!(first_close,wtransport::error::ConnectionError::ApplicationClosed(ref close) if close.code().into_inner()==0)
        );
        second.accept_uni().await.unwrap_err()
    });
    let mut page=PageSession::open("<!doctype html><iframe id='one' srcdoc='<body>one</body>'></iframe><iframe id='two' srcdoc='<body>two</body>'></iframe>","https://page.test/","","",10000).await.unwrap();
    let script = format!(
        r#"(async()=>{{const options={{serverCertificateHashes:[{{algorithm:'sha-256',value:new Uint8Array({hash})}}]}};const one=document.getElementById('one'),two=document.getElementById('two');const first=new one.contentWindow.WebTransport({url}+'/first',options);first.closed.catch(()=>{{}});await first.ready;const second=new two.contentWindow.WebTransport({url}+'/second',options);await second.ready;one.remove();await second.datagrams.writable.getWriter().write(new Uint8Array([7,8]));const bytes=Array.from((await second.datagrams.readable.getReader().read()).value);second.close({{closeCode:17}});await second.closed;return bytes;}})()"#,
        hash = json!(hash),
        url = json!(url)
    );
    let result: Value =
        serde_json::from_str(&page.eval_json_expression(&script).await.unwrap()).unwrap();
    assert_eq!(result, json!([7, 8]));
    page.close();
    let close = tokio::time::timeout(std::time::Duration::from_secs(3), server)
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(close,wtransport::error::ConnectionError::ApplicationClosed(ref close) if close.code().into_inner()==17)
    );
}

#[tokio::test(flavor = "current_thread")]
async fn webtransport_reader_cancel_and_writer_abort_reach_the_peer() {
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
    let url = format!(
        "https://127.0.0.1:{}/echo",
        endpoint.local_addr().unwrap().port()
    );
    let server = tokio::spawn(async move {
        let session = endpoint
            .accept()
            .await
            .await
            .unwrap()
            .accept()
            .await
            .unwrap();
        let (mut send, mut recv) = session.accept_bi().await.unwrap();
        let mut bytes = [0];
        recv.read_exact(&mut bytes).await.unwrap();
        assert_eq!(bytes, [1]);
        session.send_datagram(b"ready").unwrap();
        let (reset, stopped) = tokio::join!(
            async {
                let result = recv.read(&mut bytes).await;
                result
            },
            async {
                let result = send.stopped().await;
                result
            }
        );
        assert!(
            matches!(reset,Err(wtransport::error::StreamReadError::Reset(code)) if web_transport_quinn::proto::error_from_http3(code.into_inner())==Some(31))
        );
        assert!(
            matches!(stopped,wtransport::error::StreamWriteError::Stopped(code) if web_transport_quinn::proto::error_from_http3(code.into_inner())==Some(27))
        );
        session.send_datagram(b"cancelled").unwrap();
        session.accept_uni().await.unwrap_err()
    });
    let mut page = PageSession::open("<!doctype html>", "https://page.test/", "", "", 10000)
        .await
        .unwrap();
    let script = format!(
        r#"(async()=>{{const t=new WebTransport({url},{{serverCertificateHashes:[{{algorithm:'sha-256',value:new Uint8Array({hash})}}]}});await t.ready;const stream=await t.createBidirectionalStream();const writer=stream.writable.getWriter();await writer.write(new Uint8Array([1]));const datagrams=t.datagrams.readable.getReader();const ready=Array.from((await datagrams.read()).value);if(ready.join(',')!=='114,101,97,100,121')throw Error('Missing peer acknowledgement');await stream.readable.cancel(new WebTransportError('cancel',{{streamErrorCode:27}}));await writer.abort(new WebTransportError('abort',{{streamErrorCode:31}}));const result=Array.from((await datagrams.read()).value);t.close();await t.closed;return result;}})()"#,
        url = json!(url),
        hash = json!(hash)
    );
    let result: Value =
        serde_json::from_str(&page.eval_json_expression(&script).await.unwrap()).unwrap();
    assert_eq!(result, json!([99, 97, 110, 99, 101, 108, 108, 101, 100]));
    page.close();
    server.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn webtransport_validates_urls_protocols_hash_buffers_and_receivers() {
    let mut page = PageSession::open(
        "<!doctype html><meta http-equiv='Content-Security-Policy' content=\"connect-src 'none'\">",
        "https://page.test/",
        "",
        "",
        10000,
    )
    .await
    .unwrap();
    let result:Value=serde_json::from_str(&page.eval_json_expression(r#"(async()=>{
      const attempt=call=>{try{call();return 'accepted'}catch(e){return e.name}};
      const constructors=[
        ()=>WebTransport('https://localhost/'),()=>new WebTransport(),()=>new WebTransport('bad'),
        ()=>new WebTransport('http://localhost/'),()=>new WebTransport('https://localhost/#'),
        ()=>new WebTransport('https://localhost/',{protocols:['']}),
        ()=>new WebTransport('https://localhost/',{protocols:['a','a']}),
        ()=>new WebTransport('https://localhost/',{protocols:['é']}),
        ()=>new WebTransport('https://localhost/',{serverCertificateHashes:[{algorithm:'sha-256',value:1}]}),
        ()=>WebTransportError(),()=>new WebTransportError('',{source:'bad'}),
        ()=>new WebTransportDatagramDuplexStream(),
      ].map(attempt);
      const readyGet=Object.getOwnPropertyDescriptor(WebTransport.prototype,'ready').get;
      const brands=[()=>readyGet.call(null),()=>readyGet.call(()=>{}),()=>WebTransport.prototype.close.call({})].map(attempt);
      const t=new WebTransport('https://localhost/',{protocols:['a a'],serverCertificateHashes:[{algorithm:'unknown',value:new ArrayBuffer(32)}]});
      const before=await t.createBidirectionalStream().then(()=>null,e=>e.name);
      const failure=await Promise.allSettled([t.ready,t.closed]);await Promise.resolve();const ended=await t.datagrams.readable.getReader().read().then(()=>null,e=>e.name);t.close();
      const d=t.datagrams;d.incomingMaxAge=0;d.outgoingMaxAge=null;d.incomingHighWaterMark=Infinity;d.outgoingHighWaterMark=2.5;d.incomingMaxBufferedDatagrams=0;d.outgoingMaxBufferedDatagrams=-1;
      const settings=[d.incomingMaxAge,d.outgoingMaxAge,d.incomingHighWaterMark,d.outgoingHighWaterMark,d.incomingMaxBufferedDatagrams,d.outgoingMaxBufferedDatagrams,attempt(()=>{d.outgoingMaxAge=NaN})];
      const error=new WebTransportError('code',{streamErrorCode:7});
      return {constructors,brands,before,ended,failed:failure.map(x=>x.reason.name),settings,error:[error.message,error.source,error.streamErrorCode]};
    })()"#).await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!({
            "constructors":["TypeError","TypeError","SyntaxError","SyntaxError","SyntaxError","SyntaxError","SyntaxError","SyntaxError","TypeError","TypeError","TypeError","TypeError"],
            "brands":["TypeError","TypeError","TypeError"],"before":"InvalidStateError","ended":"WebTransportError","failed":["WebTransportError","WebTransportError"],
            "settings":[null,null,1,4294967295_u32,1,4294967295_u32,"RangeError"],"error":["code","stream",7]
        })
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn webtransport_connection_loss_rejects_pending_streams_and_datagrams() {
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
    let url = format!(
        "https://127.0.0.1:{}/echo",
        endpoint.local_addr().unwrap().port()
    );
    let server = tokio::spawn(async move {
        let session = endpoint
            .accept()
            .await
            .await
            .unwrap()
            .accept()
            .await
            .unwrap();
        let (_send, mut recv) = session.accept_bi().await.unwrap();
        let mut first = [0];
        recv.read_exact(&mut first).await.unwrap();
        assert_eq!(first, [1]);
        session.send_datagram(b"ready").unwrap();
        assert_eq!(session.receive_datagram().await.unwrap().as_ref(), b"break");
        session.close(wtransport::VarInt::from_u32(0), b"connection lost");
        endpoint.wait_idle().await;
    });
    let mut page = PageSession::open("<!doctype html>", "https://page.test/", "", "", 10000)
        .await
        .unwrap();
    let script = format!(
        r#"(async()=>{{const t=new WebTransport({url},{{serverCertificateHashes:[{{algorithm:'sha-256',value:new Uint8Array({hash})}}]}});await t.ready;const stream=await t.createBidirectionalStream();await stream.writable.getWriter().write(new Uint8Array([1]));const datagrams=t.datagrams.readable.getReader();await datagrams.read();const pending=[stream.readable.getReader().read(),t.incomingUnidirectionalStreams.getReader().read(),t.incomingBidirectionalStreams.getReader().read(),datagrams.read(),t.closed];await t.datagrams.writable.getWriter().write(new TextEncoder().encode('break'));return (await Promise.allSettled(pending)).map(value=>[value.status,value.reason.name,value.reason.source]);}})()"#,
        url = json!(url),
        hash = json!(hash)
    );
    let result: Value =
        serde_json::from_str(&page.eval_json_expression(&script).await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!([
            ["rejected", "WebTransportError", "stream"],
            ["rejected", "WebTransportError", "session"],
            ["rejected", "WebTransportError", "session"],
            ["rejected", "WebTransportError", "session"],
            ["rejected", "WebTransportError", "session"]
        ])
    );
    page.close();
    server.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn webtransport_clean_close_finishes_incoming_streams_and_limits_utf8_reason() {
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
    let url = format!(
        "https://127.0.0.1:{}/echo",
        endpoint.local_addr().unwrap().port()
    );
    let server = tokio::spawn(async move {
        for _ in 0..2 {
            let session = endpoint
                .accept()
                .await
                .await
                .unwrap()
                .accept()
                .await
                .unwrap();
            let close = session.accept_uni().await.unwrap_err();
            let wtransport::error::ConnectionError::ApplicationClosed(close) = close else {
                panic!("expected close capsule")
            };
            assert_eq!(close.reason(), "é".repeat(512).as_bytes());
        }
    });
    let mut page = PageSession::open("<!doctype html>", "https://page.test/", "", "", 10000)
        .await
        .unwrap();
    let script = format!(
        r#"(async()=>{{const results=[];for(const readFirst of [true,false]){{const t=new WebTransport({url},{{serverCertificateHashes:[{{algorithm:'sha-256',value:new Uint8Array({hash})}}]}});await t.ready;const incoming=t.incomingUnidirectionalStreams.getReader().read();const pending=readFirst?t.datagrams.readable.getReader().read():null;t.close({{reason:'é'.repeat(600)}});await t.closed;const earlier=await incoming;const later=await t.incomingBidirectionalStreams.getReader().read();const datagram=await(pending??t.datagrams.readable.getReader().read());const create=await t.createUnidirectionalStream().then(()=>null,e=>e.name);t.close();results.push([earlier.done,later.done,datagram.done,create]);}}return results;}})()"#,
        url = json!(url),
        hash = json!(hash)
    );
    let result: Value =
        serde_json::from_str(&page.eval_json_expression(&script).await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!([
            [true, true, true, "InvalidStateError"],
            [true, true, true, "InvalidStateError"]
        ])
    );
    page.close();
    server.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn webtransport_drops_expired_queued_and_oversized_outgoing_datagrams() {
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
    let url = format!(
        "https://127.0.0.1:{}/echo",
        endpoint.local_addr().unwrap().port()
    );
    let server = tokio::spawn(async move {
        let request = endpoint.accept().await.await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        let session = request.accept().await.unwrap();
        let bytes = session.receive_datagram().await.unwrap();
        assert_eq!(bytes.as_ref(), [4]);
        session.send_datagram(bytes.as_ref()).unwrap();
        session.accept_uni().await.unwrap_err()
    });
    let mut page = PageSession::open("<!doctype html>", "https://page.test/", "", "", 10000)
        .await
        .unwrap();
    let script = format!(
        r#"(async()=>{{const t=new WebTransport({url},{{serverCertificateHashes:[{{algorithm:'sha-256',value:new Uint8Array({hash})}}]}});t.datagrams.outgoingMaxAge=1;const writer=t.datagrams.writable.getWriter();const queued=[writer.write(new Uint8Array([1])),writer.write(new Uint8Array([2])),writer.write(new Uint8Array([3]))];await t.ready;await Promise.all(queued);t.datagrams.outgoingMaxAge=null;t.datagrams.outgoingHighWaterMark=Infinity;await writer.write(new Uint8Array(t.datagrams.maxDatagramSize+1));await writer.write(new Uint8Array([4]));const reader=t.datagrams.readable.getReader();const bytes=Array.from((await reader.read()).value);const pending=reader.read();await new Promise(resolve=>setTimeout(resolve,0));await reader.cancel();const cancelled=(await pending).done;t.close();await t.closed;return {{bytes,cancelled}};}})()"#,
        url = json!(url),
        hash = json!(hash)
    );
    let result: Value =
        serde_json::from_str(&page.eval_json_expression(&script).await.unwrap()).unwrap();
    assert_eq!(result, json!({"bytes":[4],"cancelled":true}));
    page.close();
    server.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn webtransport_bounds_incoming_datagrams_and_expires_old_entries() {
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
    let url = format!(
        "https://127.0.0.1:{}/echo",
        endpoint.local_addr().unwrap().port()
    );
    let server = tokio::spawn(async move {
        let session = endpoint
            .accept()
            .await
            .await
            .unwrap()
            .accept()
            .await
            .unwrap();
        let (mut send, mut recv) = session.accept_bi().await.unwrap();
        for expected in 1..=8 {
            let mut command = [0];
            recv.read_exact(&mut command).await.unwrap();
            assert_eq!(command, [expected]);
            if [1, 2, 3, 5, 7].contains(&expected) {
                session.send_datagram(command).unwrap();
            }
            if expected == 6 {
                tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            }
            send.write_all(&command).await.unwrap();
        }
        session.accept_uni().await.unwrap_err()
    });
    let mut page = PageSession::open("<!doctype html>", "https://page.test/", "", "", 10000)
        .await
        .unwrap();
    let script = format!(
        r#"(async()=>{{const t=new WebTransport({url},{{serverCertificateHashes:[{{algorithm:'sha-256',value:new Uint8Array({hash})}}]}});await t.ready;t.datagrams.incomingHighWaterMark=2;const control=await t.createBidirectionalStream();const writer=control.writable.getWriter(),reader=control.readable.getReader();const command=async value=>{{await writer.write(new Uint8Array([value]));const ack=await reader.read();if(ack.value[0]!==value)throw Error('wrong control acknowledgement')}};for(const value of [1,2,3,4])await command(value);const datagrams=t.datagrams.readable.getReader();const kept=[Array.from((await datagrams.read()).value),Array.from((await datagrams.read()).value)];await command(5);await command(6);t.datagrams.incomingMaxAge=1;t.datagrams.incomingMaxAge=null;await command(7);await command(8);const fresh=Array.from((await datagrams.read()).value);await reader.cancel();await writer.abort(new WebTransportError('stop'));t.close();await t.closed;return {{kept,fresh}};}})()"#,
        url = json!(url),
        hash = json!(hash)
    );
    let result: Value =
        serde_json::from_str(&page.eval_json_expression(&script).await.unwrap()).unwrap();
    assert_eq!(result, json!({"kept":[[2],[3]],"fresh":[7]}));
    page.close();
    server.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn webtransport_chunks_large_buffer_views_without_losing_offsets_or_bytes() {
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
    let url = format!(
        "https://127.0.0.1:{}/echo",
        endpoint.local_addr().unwrap().port()
    );
    let server = tokio::spawn(async move {
        let session = endpoint
            .accept()
            .await
            .await
            .unwrap()
            .accept()
            .await
            .unwrap();
        let mut recv = session.accept_uni().await.unwrap();
        let mut bytes = Vec::new();
        let mut chunk = [0; 4096];
        while let Some(length) = recv.read(&mut chunk).await.unwrap() {
            bytes.extend_from_slice(&chunk[..length]);
            assert!(bytes.len() <= 131076);
        }
        let mut expected = (1..=131073)
            .map(|value| (value % 251) as u8)
            .collect::<Vec<_>>();
        expected.extend_from_slice(&[9, 8, 7]);
        assert_eq!(bytes, expected);
        session.send_datagram(b"complete").unwrap();
        session.accept_uni().await.unwrap_err()
    });
    let mut page = PageSession::open("<!doctype html>", "https://page.test/", "", "", 10000)
        .await
        .unwrap();
    let script = format!(
        r#"(async()=>{{const t=new WebTransport({url},{{serverCertificateHashes:[{{algorithm:'sha-256',value:new Uint8Array({hash})}}]}});await t.ready;const stream=await t.createUnidirectionalStream();const writer=stream.getWriter();const bytes=new Uint8Array(131075);for(let i=0;i<bytes.length;i++)bytes[i]=i%251;await writer.write(new DataView(bytes.buffer,1,131073));await writer.write(new Uint8Array([9,8,7]).buffer);await writer.close();const done=Array.from((await t.datagrams.readable.getReader().read()).value);t.close();await t.closed;return done;}})()"#,
        url = json!(url),
        hash = json!(hash)
    );
    let result: Value =
        serde_json::from_str(&page.eval_json_expression(&script).await.unwrap()).unwrap();
    assert_eq!(result, json!([99, 111, 109, 112, 108, 101, 116, 101]));
    page.close();
    server.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn webtransport_caps_pending_sessions_and_releases_cancelled_slots() {
    let blackhole = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let blocked_url = format!("https://{}/pending", blackhole.local_addr().unwrap());
    let server = session_server::Server::start();
    let mut page = PageSession::open("<!doctype html>", "https://page.test/", "", "", 15000)
        .await
        .unwrap();
    let script = format!(
        r#"(async()=>{{
          const pending=Array.from({{length:32}},()=>new WebTransport({blocked_url}));
          const overflow=new WebTransport({blocked_url});
          const rejected=await Promise.allSettled([overflow.ready,overflow.closed]);
          const statuses=rejected.map(x=>[x.status,x.reason.name]);
          for(const transport of pending)transport.close();
          const cancelled=await Promise.allSettled(pending.flatMap(t=>[t.ready,t.closed]));
          globalThis.__webTransportFixture={fixture};
          return {{statuses,cancelled:cancelled.filter(x=>x.status==='rejected'&&x.reason.name==='WebTransportError').length}};
        }})()"#,
        blocked_url = json!(blocked_url),
        fixture = json!({"url":server.url,"hash":server.hash})
    );
    let result: Value =
        serde_json::from_str(&page.eval_json_expression(&script).await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!({"statuses":[["rejected","WebTransportError"],["rejected","WebTransportError"]],"cancelled":64})
    );
    let probe = include_str!("../../../../harness/detection/web-transport-session-probe.js");
    let replacement: Value = serde_json::from_str(
        &page
            .eval_json_expression(probe.trim().trim_end_matches(';'))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(replacement, chrome_control()["result"]);
    page.close();
    let observed = server.task.await.unwrap();
    assert_eq!(observed.close_code, 17);
}
