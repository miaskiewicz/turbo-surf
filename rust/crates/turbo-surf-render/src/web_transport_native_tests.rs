//! Host-side op tests. The production page never receives these native handles.
use super::*;
use deno_core::{JsRuntime, RuntimeOptions};
use serde_json::{json, Value};

deno_core::extension!(
    transport_test_ops,
    ops = [op_wt_ready, op_wt_close, op_wt_stop, op_wt_write,]
);

#[test]
fn native_resource_boundaries() {
    const NAME: &str = "runtime::web_transport_native::tests::native_resource_boundaries";
    if !std::env::args().any(|argument| argument == NAME) {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--nocapture", "--test-threads=1"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    crate::runtime::ensure_platform();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(30), check_resources())
                .await
                .unwrap();
        });
}

async fn eval(runtime: &mut JsRuntime, script: &str) -> Value {
    runtime.execute_script("<native-webtransport-test>", format!("globalThis.result=undefined;(async()=>{{{script}}})().then(value=>globalThis.result=value,error=>globalThis.result={{error:String(error)}})" )).unwrap();
    runtime.run_event_loop(Default::default()).await.unwrap();
    let value = runtime
        .execute_script(
            "<native-webtransport-result>",
            "JSON.stringify(globalThis.result)",
        )
        .unwrap();
    deno_core::scope!(scope, runtime);
    serde_json::from_str(&v8::Local::new(scope, value).to_rust_string_lossy(scope)).unwrap()
}

fn resource(
    runtime: &mut JsRuntime,
    options: client::ConnectOptions,
    connection: Option<Session>,
) -> Rc<Transport> {
    let owner = {
        deno_core::scope!(scope, runtime);
        let context = scope.get_current_context();
        v8::Weak::new(scope, context)
    };
    Rc::new(Transport {
        owner,
        options,
        network: Default::default(),
        origin: "https://page.test".into(),
        connection: RefCell::new(connection),
        local_close: RefCell::new(None),
        cancelled: watch::channel(false).0,
        reads: RefCell::new(HashMap::new()),
        writes: RefCell::new(HashMap::new()),
        next: RefCell::new(0),
    })
}

async fn check_resources() {
    let mut runtime = JsRuntime::new(RuntimeOptions {
        extensions: vec![transport_test_ops::init()],
        ..Default::default()
    });
    let state = runtime.op_state();
    let options = client::ConnectOptions {
        url: "https://127.0.0.1/".into(),
        hashes: None,
        protocols: vec![],
    };
    let cancelled = resource(&mut runtime, options, None);
    cancelled.cancel();
    assert_eq!(
        cancelled.add(None, None).unwrap_err().to_string(),
        "WebTransport session is closed"
    );
    table(&mut state.borrow_mut()).entries.insert(1, cancelled);
    assert_eq!(
        eval(
            &mut runtime,
            r#"
      const ops=Deno.core.ops;
      ops.op_wt_close(999,0,'');ops.op_wt_stop(999,1,true,3);
      const errors=[];
      for(const promise of [ops.op_wt_ready(1),ops.op_wt_write(999,1,new Uint8Array(65537))]) {
        try{await promise;errors.push('accepted')}catch(error){errors.push(error.message)}
      }
      return errors;
    "#
        )
        .await,
        json!([
            "WebTransport session is closed",
            "WebTransport write chunk exceeds 65536 bytes"
        ])
    );
    assert!(!state
        .borrow()
        .borrow::<Transports>()
        .entries
        .contains_key(&1));
    check_ready_policy_change(&mut runtime).await;
    check_live_streams(&mut runtime).await;
    drop(runtime);
    legacy_runtime_awaits_unref_transport_work().await;
    legacy_runtime_awaits_socket_and_fetch().await;
    legacy_runtime_waits_for_delayed_datagram().await;
    legacy_runtime_waits_for_delayed_event().await;
}

async fn check_ready_policy_change(runtime: &mut JsRuntime) {
    let oracle = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    oracle.set_nonblocking(true).unwrap();
    for (id, offline, expected) in [
        (3, false, "DOMAIN_NOT_ALLOWED"),
        (4, true, "Network is offline"),
    ] {
        let transport = resource(
            runtime,
            client::ConnectOptions {
                url: format!("https://{}/", oracle.local_addr().unwrap()),
                hashes: None,
                protocols: vec![],
            },
            None,
        );
        assert!(!transport.network.is_offline());
        assert!(!transport.network.access().needs_hop_admission());
        if offline {
            assert!(transport.network.set_offline(true));
        } else {
            transport
                .network
                .access()
                .set_allowed_hosts(&["localhost".into()])
                .unwrap();
        }
        table(&mut runtime.op_state().borrow_mut())
            .entries
            .insert(id, transport.clone());
        let result = eval(
            runtime,
            &format!("return await Deno.core.ops.op_wt_ready({id});"),
        )
        .await;
        let error = result["error"].as_str().unwrap();
        assert!(error.contains(expected), "{id}: {error}");
        assert!(!runtime
            .op_state()
            .borrow()
            .borrow::<Transports>()
            .entries
            .contains_key(&id));
        assert!(transport.connection.borrow().is_none());
        let repeated = eval(
            runtime,
            &format!("return await Deno.core.ops.op_wt_ready({id});"),
        )
        .await;
        assert!(repeated["error"]
            .as_str()
            .unwrap()
            .contains("WebTransport session is closed"));
        let mut packet = [0; 1500];
        assert_eq!(
            oracle.recv_from(&mut packet).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "denied ready must not send a QUIC packet"
        );
    }
}

async fn check_live_streams(runtime: &mut JsRuntime) {
    use wtransport::{Endpoint, Identity, ServerConfig};
    let identity = Identity::self_signed(["127.0.0.1"]).unwrap();
    let hash = identity.certificate_chain().as_slice()[0]
        .hash()
        .as_ref()
        .to_vec();
    let mut limits = wtransport::config::QuicTransportConfig::default();
    limits.max_concurrent_uni_streams(1024_u32.into());
    let endpoint = Endpoint::server(
        ServerConfig::builder()
            .with_bind_address("127.0.0.1:0".parse().unwrap())
            .with_custom_transport(identity, limits)
            .build(),
    )
    .unwrap();
    let options = client::ConnectOptions {
        url: format!("https://{}/", endpoint.local_addr().unwrap()),
        hashes: Some(vec![hash]),
        protocols: vec![],
    };
    let (connected, peer) = tokio::join!(client::connect(&options, "https://page.test"), async {
        endpoint
            .accept()
            .await
            .await
            .unwrap()
            .accept()
            .await
            .unwrap()
    });
    let session = connected.unwrap();
    let transport = resource(runtime, options, Some(session.clone()));
    table(&mut runtime.op_state().borrow_mut())
        .entries
        .insert(2, transport.clone());
    let mut peer_reads = Vec::new();
    for _ in 0..MAX_STREAMS {
        let mut send = session.open_uni().await.unwrap();
        send.write_all(&[7]).await.unwrap();
        let mut recv = peer.accept_uni().await.unwrap();
        let mut byte = [0];
        assert_eq!(recv.read(&mut byte).await.unwrap(), Some(1));
        assert_eq!(byte, [7]);
        peer_reads.push(recv);
        transport.add(Some(send), None).unwrap();
    }
    let send = session.open_uni().await.unwrap();
    assert_eq!(
        transport.add(Some(send), None).unwrap_err().to_string(),
        "WebTransport stream limit reached"
    );
    assert_eq!(transport.writes.borrow().len(), MAX_STREAMS);
    let slot = transport.writes.borrow().get(&1).unwrap().clone();
    let locked = slot.value.lock().await;
    runtime.execute_script("<blocked-native-write>", "globalThis.pendingWrite=Deno.core.ops.op_wt_write(2,1,new Uint8Array([8])).then(()=> 'accepted',error=>error.message)").unwrap();
    let mut event_loop = Box::pin(runtime.run_event_loop(Default::default()));
    assert!(matches!(
        std::future::Future::poll(
            event_loop.as_mut(),
            &mut std::task::Context::from_waker(std::task::Waker::noop())
        ),
        std::task::Poll::Pending
    ));
    drop(event_loop);
    runtime
        .execute_script(
            "<cancel-blocked-native-write>",
            "Deno.core.ops.op_wt_stop(2,1,true,23)",
        )
        .unwrap();
    assert_eq!(*slot.stop.borrow(), Some(23));
    assert!(!transport.writes.borrow().contains_key(&1));
    drop(locked);
    assert_eq!(
        eval(runtime, "return await globalThis.pendingWrite;").await,
        json!("WebTransport session is closed")
    );
    let mut byte = [0];
    assert!(
        matches!(peer_reads[0].read(&mut byte).await, Err(wtransport::error::StreamReadError::Reset(code)) if web_transport_quinn::proto::error_from_http3(code.into_inner()) == Some(23))
    );
    let (mut send, recv) = session.open_bi().await.unwrap();
    send.write_all(&[11]).await.unwrap();
    let (mut peer_send, mut peer_recv) = peer.accept_bi().await.unwrap();
    let mut byte = [0];
    peer_recv.read_exact(&mut byte).await.unwrap();
    assert_eq!(byte, [11]);
    let id = transport.add(None, Some(recv)).unwrap();
    assert_eq!(eval(runtime,&format!("Deno.core.ops.op_wt_stop(2,{id},false,29);Deno.core.ops.op_wt_stop(2,{id},false,30);return true;")).await,json!(true));
    assert!(!transport.reads.borrow().contains_key(&id));
    assert!(
        matches!(peer_send.stopped().await, wtransport::error::StreamWriteError::Stopped(code) if web_transport_quinn::proto::error_from_http3(code.into_inner()) == Some(29))
    );
    drop(send);
    assert_eq!(eval(runtime,"Deno.core.ops.op_wt_close(2,17,'done');Deno.core.ops.op_wt_close(2,18,'ignored');return true;").await,json!(true));
    assert_eq!(transport.local_close.borrow().as_ref().unwrap().code, 17);
    let peer_close = peer.accept_bi().await.unwrap_err();
    assert!(
        matches!(peer_close, wtransport::error::ConnectionError::ApplicationClosed(ref close) if close.code().into_inner() == 17 && close.reason() == b"done")
    );
    session.closed().await;
    assert!(session.close_reason().is_some());
    assert_eq!(
        eval(
            runtime,
            "Deno.core.ops.op_wt_close(2,19,'late');return true;"
        )
        .await,
        json!(true)
    );
    assert_eq!(transport.local_close.borrow().as_ref().unwrap().code, 17);
    transport.cancel();
    assert!(transport.writes.borrow().is_empty());
}

#[path = "../tests/support/web_transport_server.rs"]
mod session_server;

async fn legacy_result(base: &str, script: String) -> Value {
    use super::super::{drain_event_loop_until_completion, install_dom, make_runtime, read_json};
    let mut runtime = make_runtime(base, "", "").unwrap();
    {
        let _activation = runtime.activation_key().enter();
        install_dom(&mut runtime, "<!doctype html>", base).unwrap();
        // The inbox wake already retains awaited unreferenced transport work.
        assert!(super::super::storage_events::waiter(&runtime.op_state().borrow()).is_some());
        assert!(!super::super::async_owner::enabled(&mut runtime));
    }
    runtime.park();
    let key = runtime.activation_key();
    key.during(async {
        let promise = runtime
            .execute_script("<legacy-transport-probe>", script)
            .unwrap();
        drain_event_loop_until_completion(&mut runtime, None, Some(&promise))
            .await
            .unwrap();
        let completion = runtime.resolve(promise);
        let value = runtime
            .with_event_loop_promise(completion, Default::default())
            .await
            .unwrap();
        serde_json::from_str::<Value>(&read_json(&mut runtime, value).unwrap()).unwrap()
    })
    .await
}

async fn legacy_runtime_awaits_unref_transport_work() {
    let server = session_server::Server::start();
    let script = format!(
        "globalThis.__webTransportFixture={};\n{}",
        json!({"url":server.url,"hash":server.hash}),
        include_str!("../../../../harness/detection/web-transport-session-probe.js")
    );
    let result = legacy_result("https://page.test/", script).await;
    assert_eq!(
        result,
        json!({"protocol":"echo","bidi":[1,2,3],"uni":[4,5],"offered":[8,9],"datagram":[6,7],"done":[100,111,110,101],"closed":{"closeCode":17,"reason":"done"}})
    );
    let observed = server.task.await.unwrap();
    assert_eq!(observed.origin, "https://page.test");
    assert_eq!(observed.path, "/echo");
    assert_eq!(observed.close_code, 17);
    assert_eq!(observed.reason, "done");
}

#[path = "../tests/network_transports_server.rs"]
mod socket_server;

async fn legacy_runtime_awaits_socket_and_fetch() {
    let server = socket_server::TransportServer::start(&[("/", "native-fetch-result")]);
    let base = format!("http://127.0.0.1:{}/", server.port);
    let script = format!(
        r#"(async()=>{{
      const socket=new WebSocket('ws://127.0.0.1:{port}/ws/echo');
      await new Promise((resolve,reject)=>{{socket.onopen=resolve;socket.onerror=reject;}});
      const body=await (await fetch('/')).text();
      const closed=new Promise(resolve=>socket.onclose=event=>resolve([event.code,event.reason,event.wasClean]));
      socket.close(1000,'done');
      return {{body,closed:await closed}};
    }})()"#,
        port = server.port
    );
    assert_eq!(
        legacy_result(&base, script).await,
        json!({"body":"native-fetch-result","closed":[1000,"done",true]})
    );
}

async fn legacy_runtime_waits_for_delayed_datagram() {
    use wtransport::{Endpoint, Identity, ServerConfig};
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
    let url = format!("https://{}/", endpoint.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let session = endpoint
            .accept()
            .await
            .await
            .unwrap()
            .accept()
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(75)).await;
        session.send_datagram(b"delayed").unwrap();
        let close = session.accept_uni().await.unwrap_err();
        assert!(
            matches!(close,wtransport::error::ConnectionError::ApplicationClosed(ref close) if close.code().into_inner()==17)
        );
    });
    let script = format!(
        r#"(async()=>{{const t=new WebTransport({url},{{serverCertificateHashes:[{{algorithm:'sha-256',value:new Uint8Array({hash})}}]}});await t.ready;const data=Array.from((await t.datagrams.readable.getReader().read()).value);t.close({{closeCode:17}});await t.closed;return data;}})()"#,
        url = json!(url),
        hash = json!(hash)
    );
    assert_eq!(
        legacy_result("https://page.test/", script).await,
        json!([100, 101, 108, 97, 121, 101, 100])
    );
    peer.await.unwrap();
}

async fn legacy_runtime_waits_for_delayed_event() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            socket.read_exact(&mut byte).await.unwrap();
            head.push(byte[0]);
        }
        assert!(head.starts_with(b"GET /events "));
        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\r\n").await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(75)).await;
        socket.write_all(b"data: delayed-event\n\n").await.unwrap();
        let mut byte = [0];
        assert_eq!(socket.read(&mut byte).await.unwrap(), 0);
    });
    assert_eq!(legacy_result(&base,"new Promise((resolve,reject)=>{const source=new EventSource('/events');source.onmessage=event=>{source.close();resolve(event.data)};source.onerror=reject;})".into()).await,json!("delayed-event"));
    peer.await.unwrap();
}
