//! Chrome-controlled Request behavior in a real dedicated worker realm.
use serde_json::{json, Value};
use turbo_surf_render::PageSession;

#[tokio::test(flavor = "current_thread")]
async fn worker_request_owns_copies_bodies_signals_and_fetch() {
    let mut page = PageSession::open("<!doctype html>", "https://example.test/", "", "", 5000)
        .await
        .unwrap();
    page.eval(r#"globalThis.requestResult = new Promise(resolve => {
      const source = `onmessage=async({data})=>{try{
        const r=new Request('https://example.test/x',{method:'post',body:'abc',headers:{'x-a':'v'}}),c=r.clone(),p=new Request(r);
        let errors=[]; for(const f of [()=>new Request(),()=>new Request('https://example.test/x',{method:'GET',body:'x'}),()=>new Request('https://example.test/x',{method:'TRACE'}),()=>new Request('https://example.test/x',{mode:'navigate'}),()=>new Request('https://example.test/x',{method:'POST',body:'x',credentials:'wrong'}),()=>Request.prototype.clone.call({})])try{f();errors.push('ok')}catch(e){errors.push(e.name)}
        const ctrl=new AbortController(),q=new Request(data,{signal:ctrl.signal}),response=await fetch(q);ctrl.abort('stop');
        postMessage({base:[r.url,r.method,r.bodyUsed,p.bodyUsed,c.bodyUsed,p.mode,p.credentials,p.redirect,p.referrer,p.referrerPolicy,p.cache,p.integrity,p.keepalive,p.destination,p.duplex,p.headers.get('content-type'),p.headers.get('x-a'),p.signal instanceof AbortSignal],p:await p.text(),clone:await c.text(),errors,fetch:await response.text(),aborted:q.signal.aborted,reason:q.signal.reason,dom:typeof document});
      }catch(e){postMessage({error:String(e)})}}`;
      const w=new Worker(URL.createObjectURL(new Blob([source],{type:'text/javascript'})));w.onmessage=e=>resolve(e.data);w.postMessage(URL.createObjectURL(new Blob(['worker bytes'])));
    });"#).await.unwrap();
    let result: Value =
        serde_json::from_str(&page.eval_json_expression("requestResult").await.unwrap()).unwrap();
    let chrome: Value =
        serde_json::from_str(include_str!("fixtures/worker_request_chrome159.json")).unwrap();
    for key in ["base", "p", "clone", "errors"] {
        assert_eq!(
            result[key], chrome[key],
            "Chrome worker Request control: {key}"
        );
    }
    assert_eq!(
        result,
        json!({"base":["https://example.test/x","POST",true,false,false,"cors","same-origin","follow","about:client","","default","",false,"","half","text/plain;charset=UTF-8","v",true],"p":"abc","clone":"abc","errors":["TypeError","TypeError","TypeError","TypeError","TypeError","TypeError"],"fetch":"worker bytes","aborted":true,"reason":"stop","dom":"undefined"})
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_request_fetch_posts_actual_bytes_and_consumes_original() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    std::env::set_var(
        "TURBO_SURF_ALLOWED_ORIGINS",
        serde_json::to_string(&[&origin]).unwrap(),
    );
    let server = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        let (mut stream, _) = loop {
            match listener.accept() {
                Ok(pair) => break pair,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(5))
                }
                Err(error) => panic!("listener: {error}"),
            }
        };
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(10)))
            .unwrap();
        let mut received = Vec::new();
        let mut buf = [0; 1024];
        loop {
            let n = stream.read(&mut buf).unwrap();
            received.extend_from_slice(&buf[..n]);
            if received.windows(4).any(|part| part == b"\r\n\r\n") || n == 0 {
                break;
            }
        }
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .unwrap();
        String::from_utf8(received).unwrap()
    });
    let mut page = PageSession::open("<!doctype html>", &format!("{origin}/page"), "", "", 5000)
        .await
        .unwrap();
    page.eval(r#"globalThis.httpRequest = new Promise(resolve=>{const code=`onmessage=async({data})=>{try{const request=new Request(data,{method:'POST',body:'abc',headers:{'X-Test':'yes'}});const response=await fetch(request);postMessage({used:request.bodyUsed,status:response.status,text:await response.text()})}catch(e){postMessage({error:String(e)})}}`;const w=new Worker(URL.createObjectURL(new Blob([code],{type:'text/javascript'})));w.onmessage=e=>resolve(e.data);w.postMessage(location.origin+'/upload')})"#).await.unwrap();
    let result: Value =
        serde_json::from_str(&page.eval_json_expression("httpRequest").await.unwrap()).unwrap();
    let request = server.join().unwrap();
    assert_eq!(
        result,
        json!({"used":true,"status":200,"text":"ok"}),
        "{request}"
    );
    assert!(request.starts_with("POST /upload "), "{request}");
    assert!(
        request.to_ascii_lowercase().contains("x-test: yes\r\n"),
        "{request}"
    );
    assert!(
        request
            .to_ascii_lowercase()
            .contains("content-type: text/plain;charset=utf-8\r\n"),
        "{request}"
    );
    assert!(request.ends_with("\r\n\r\nabc"), "{request}");
}

#[tokio::test(flavor = "current_thread")]
async fn worker_request_preserves_binary_and_rejects_invalid_or_consumed_bodies() {
    let mut page = PageSession::open("<!doctype html>", "https://example.test/", "", "", 5000)
        .await
        .unwrap();
    page.eval(r#"globalThis.requestEdges=new Promise(resolve=>{const code=`onmessage=async()=>{try{
      const a=new Request('https://example.test/binary',{method:'PUT',body:new Uint8Array([9,0,255,1,8]).subarray(1,4)}),b=a.clone();
      const bytes=Array.from(await a.bytes()),copy=Array.from(new Uint8Array(await b.arrayBuffer()));
      const errors=[];for(const f of [()=>a.clone(),()=>new Request(a),()=>Request.prototype.bytes.call({}),()=>new Request('https://example.test/x',{method:'bad space'}),()=>new Request('https://example.test/x',{redirect:'bad'}),()=>new Request('https://example.test/x',{signal:{}}),()=>new Request('https://example.test/x',{method:'POST',body:new ReadableStream()}),()=>new Request('https://example.test/x',{method:'POST',body:new URLSearchParams('a=b')})])try{await f();errors.push('ok')}catch(e){errors.push(e.name)}
      const empty=new Request('https://example.test/empty');const first=await empty.text(),second=await empty.text();
      const controller=new AbortController();controller.abort('reason');const aborted=new Request('https://example.test/x',{signal:controller.signal});let rejected;try{await fetch(aborted)}catch(e){rejected=e}
      postMessage({bytes,copy,used:a.bodyUsed,errors,empty:[first,second,empty.bodyUsed],rejected});
    }catch(e){postMessage({error:String(e)})}}`;const w=new Worker(URL.createObjectURL(new Blob([code],{type:'text/javascript'})));w.onmessage=e=>resolve(e.data);w.postMessage(0)})"#).await.unwrap();
    let result: Value =
        serde_json::from_str(&page.eval_json_expression("requestEdges").await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!({"bytes":[0,255,1],"copy":[0,255,1],"used":true,"errors":["TypeError","TypeError","TypeError","TypeError","TypeError","TypeError","TypeError","TypeError"],"empty":["","",false],"rejected":"reason"})
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_request_readable_body_locks_and_disturbs_actual_bytes() {
    let mut page = PageSession::open("<!doctype html>", "https://example.test/", "", "", 5000)
        .await
        .unwrap();
    page.eval(r#"globalThis.streamResult=new Promise(resolve=>{const code=`onmessage=async()=>{try{const r=new Request('https://example.test/x',{method:'POST',body:'abc'}),body=r.body,reader=body.getReader(),before=r.bodyUsed;let locked;try{r.clone();locked=false}catch(e){locked=e.name}let lockedRead;try{await r.text();lockedRead=false}catch(e){lockedRead=e.name}const first=await reader.read(),end=await reader.read();let used;try{await r.text();used=false}catch(e){used=e.name}const empty=new Request('https://example.test/x');postMessage({stream:body instanceof ReadableStream,before,locked,lockedRead,bytes:Array.from(first.value),done:first.done,end:end.done,used,after:r.bodyUsed,empty:empty.body===null})}catch(e){postMessage({error:String(e)})}}`;const w=new Worker(URL.createObjectURL(new Blob([code],{type:'text/javascript'})));w.onmessage=e=>resolve(e.data);w.postMessage(0)})"#).await.unwrap();
    let result: Value =
        serde_json::from_str(&page.eval_json_expression("streamResult").await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!({"stream":true,"before":false,"locked":"TypeError","lockedRead":"TypeError","bytes":[97,98,99],"done":false,"end":true,"used":"TypeError","after":true,"empty":true})
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_request_preserves_blob_body_bytes_and_mime() {
    let mut page = PageSession::open("<!doctype html>", "https://example.test/", "", "", 5000)
        .await
        .unwrap();
    page.eval(r#"globalThis.blobRequest=new Promise(resolve=>{const code=`onmessage=async()=>{try{const blob=new Blob([new Uint8Array([0,255,1])],{type:'APPLICATION/X-BINARY'}),request=new Request('https://example.test/x',{method:'POST',body:blob}),copy=request.clone(),result=await request.blob();postMessage({mime:request.headers.get('content-type'),resultType:result.type,bytes:Array.from(new Uint8Array(await result.arrayBuffer())),copy:Array.from(await copy.bytes()),used:request.bodyUsed})}catch(e){postMessage({error:String(e)})}}`;const w=new Worker(URL.createObjectURL(new Blob([code],{type:'text/javascript'})));w.onmessage=e=>resolve(e.data);w.postMessage(0)})"#).await.unwrap();
    let result: Value =
        serde_json::from_str(&page.eval_json_expression("blobRequest").await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!({"mime":"application/x-binary","resultType":"application/x-binary","bytes":[0,255,1],"copy":[0,255,1],"used":true})
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_request_uncommon_methods_stream_cancel_and_json_behave() {
    let mut page = PageSession::open("<!doctype html>", "https://example.test/", "", "", 5000)
        .await
        .unwrap();
    page.eval(r#"globalThis.requestMore=new Promise(resolve=>{const code=`onmessage=async()=>{try{
      const url='https://example.test/x',custom=new Request(url,{method:'mIxEd'}),plain=new Request(url,null);
      const consumed=new Request(url,{method:'POST',body:'abc'});await consumed.text();let readError;try{await consumed.body.getReader().read()}catch(e){readError=e.name}
      const canceled=new Request(url,{method:'POST',body:'x'});await canceled.body.cancel();let cloneError;try{canceled.clone()}catch(e){cloneError=e.name}
      const jsonRequest=new Request(url,{method:'POST',body:'{"n":3}'}),json=await jsonRequest.json();
      const emptyType=new Request(url,{method:'POST',body:new Uint8Array([5])}),blob=await emptyType.blob();
      postMessage({method:custom.method,plain:plain.method,readError,cloneError,canceled:canceled.bodyUsed,json,blobType:blob.type,blobBytes:Array.from(new Uint8Array(await blob.arrayBuffer()))});
    }catch(e){postMessage({error:String(e)})}}`;const w=new Worker(URL.createObjectURL(new Blob([code],{type:'text/javascript'})));w.onmessage=e=>resolve(e.data);w.postMessage(0)})"#).await.unwrap();
    let result: Value =
        serde_json::from_str(&page.eval_json_expression("requestMore").await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!({"method":"mIxEd","plain":"GET","readError":"TypeError","cloneError":"TypeError","canceled":true,"json":{"n":3},"blobType":"","blobBytes":[5]})
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_request_uses_real_typed_array_storage_despite_shadowed_getters() {
    let mut page = PageSession::open("<!doctype html>", "https://example.test/", "", "", 5000)
        .await
        .unwrap();
    page.eval(r#"globalThis.shadowed=new Promise(resolve=>{const code=`onmessage=async()=>{try{const data=new Uint8Array([9,0,255,1,8]).subarray(1,4);for(const key of ['buffer','byteOffset','byteLength'])Object.defineProperty(data,key,{get(){throw new Error('guest '+key)}});const view=new DataView(new Uint8Array([9,0,255,1,8]).buffer,1,3);for(const key of ['buffer','byteOffset','byteLength'])Object.defineProperty(view,key,{get(){throw new Error('guest '+key)}});Object.setPrototypeOf(view,null);const req=new Request('https://example.test/x',{method:'POST',body:data}),other=new Request('https://example.test/x',{method:'POST',body:view});postMessage({bytes:Array.from(await req.bytes()),view:Array.from(await other.bytes())})}catch(e){postMessage({error:String(e)})}}`;const w=new Worker(URL.createObjectURL(new Blob([code],{type:'text/javascript'})));w.onmessage=e=>resolve(e.data);w.postMessage(0)})"#).await.unwrap();
    let result: Value =
        serde_json::from_str(&page.eval_json_expression("shadowed").await.unwrap()).unwrap();
    assert_eq!(result, json!({"bytes":[0,255,1],"view":[0,255,1]}));
}
