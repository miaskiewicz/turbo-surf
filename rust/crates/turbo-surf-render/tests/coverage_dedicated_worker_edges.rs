//! Worker edge behavior uses real guest realms, native messaging and fetch objects.
use serde_json::{json, Value};
use turbo_surf_render::PageSession;

async fn worker_result(source: &str, module: bool) -> Value {
    worker_result_at(source, module, "https://workers.example.test/").await
}

async fn worker_result_at(source: &str, module: bool, url: &str) -> Value {
    let mut page = PageSession::open("<!doctype html>", url, "", "", 5000)
        .await
        .unwrap();
    let program = format!(
        r#"
        globalThis.edgeResult = null;
        const source = {};
        const worker = new Worker(URL.createObjectURL(new Blob([source], {{type:'text/javascript'}})), {{type:{}}});
        worker.onmessage = event => {{ edgeResult=event.data; }};
        worker.onerror = event => {{ edgeResult={{unexpectedError:event.message}}; }};
    "#,
        serde_json::to_string(source).unwrap(),
        if module { "'module'" } else { "'classic'" }
    );
    page.eval(&program).await.unwrap();
    let result =
        serde_json::from_str(&page.eval_json_expression("edgeResult").await.unwrap()).unwrap();
    page.close();
    result
}

#[tokio::test(flavor = "current_thread")]
async fn worker_headers_and_response_preserve_bytes_and_consumption_rules() {
    let result = worker_result(r#"
      (async()=>{
        const headers = new Headers({'X-Z':' first ', 'X-A':'alpha'});
        headers.append('x-z','second');
        const copied = new Headers(headers);
        headers.set('x-z','replaced'); headers.delete('x-a'); headers.delete('missing');
        const iterable = new Headers([['X-A','one'],['x-a','two']]);
        const receiver={pairs:[]}; copied.forEach(function(value,name,owner){this.pairs.push([name,value,owner===copied]);},receiver);
        const response = new Response(new Uint8Array([99,2,3,88]).subarray(1,3), {status:201,statusText:'Created',headers:copied});
        const cloned = response.clone();
        const initial={type:response.type,status:response.status,text:response.statusText,ok:response.ok,url:response.url,redirected:response.redirected,used:response.bodyUsed,header:response.headers.get('x-z')};
        const bytes=Array.from(new Uint8Array(await response.arrayBuffer()));
        const failures=[];
        for(const operation of [()=>response.clone(),()=>response.text(),()=>Response.prototype.text.call({}),()=>new Response('',{status:199}),()=>new Response('',{status:600}),()=>new Response('body',{status:204}),()=>new Response('body',{status:205}),()=>new Response('body',{status:304}),()=>new Headers({'bad name':'x'}),()=>new Headers({'ok':'bad\nvalue'}),()=>headers.set('x-z','bad\nvalue'),()=>Headers.prototype.append.call({},'x','y'),()=>new Response('{').json()]) {
          try { await operation(); failures.push('accepted'); } catch(error) { failures.push(error.name); }
        }
        postMessage({initial,bytes,clone:Array.from(await cloned.bytes()),used:response.bodyUsed,
          empty:await new Response().text(),buffer:Array.from(await new Response(new Uint8Array([7,8]).buffer).bytes()),
          json:await new Response('{"answer":42}').json(),notOk:new Response('',{status:404}).ok,
          changed:Array.from(headers),missing:headers.get('absent'),has:headers.has('x-z'),gone:headers.has('x-a'),
          iterable:Array.from(iterable),keys:Array.from(copied.keys()),values:Array.from(copied.values()),pairs:receiver.pairs,failures});
      })().catch(error=>postMessage({unexpectedError:String(error)}));
    "#, false).await;
    assert_eq!(
        result,
        json!({
            "initial":{"type":"default","status":201,"text":"Created","ok":true,"url":"","redirected":false,"used":false,"header":"first, second"},
            "bytes":[2,3],"clone":[2,3],"used":true,"empty":"","buffer":[7,8],"json":{"answer":42},"notOk":false,
            "changed":[["x-z","replaced"]],"missing":null,"has":true,"gone":false,"iterable":[["x-a","one, two"]],
            "keys":["x-a","x-z"],"values":["alpha","first, second"],"pairs":[["x-a","alpha",true],["x-z","first, second",true]],
            "failures":["TypeError","TypeError","TypeError","RangeError","RangeError","TypeError","TypeError","TypeError","TypeError","TypeError","TypeError","TypeError","SyntaxError"]
        })
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_fetch_rejects_bad_requests_before_io_and_preserves_abort_reason() {
    let result=worker_result(r#"
      (async()=>{
        const controller=new AbortController(); controller.abort('owned-abort');
        const outcomes=[];
        for(const operation of [()=>fetch(),()=>fetch('http://['),()=>fetch('https://workers.example.test/',{body:'bad'}),()=>fetch('https://workers.example.test/',{method:'HEAD',body:'bad'}),()=>fetch('https://workers.example.test/',{signal:controller.signal})]) {
          try { await operation(); outcomes.push('accepted'); } catch(error) { outcomes.push(typeof error==='string'?error:error.name); }
        }
        postMessage(outcomes);
      })().catch(error=>postMessage({unexpectedError:String(error)}));
    "#,false).await;
    assert_eq!(
        result,
        json!([
            "TypeError",
            "TypeError",
            "TypeError",
            "TypeError",
            "owned-abort"
        ])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_globals_reject_illegal_calls_and_module_import_scripts() {
    let result=worker_result(r#"
      const failures=[];
      for(const operation of [()=>new WorkerGlobalScope(),()=>new DedicatedWorkerGlobalScope(),()=>new WorkerLocation(),()=>new MessagePort(),()=>postMessage(),()=>structuredClone(),()=>queueMicrotask(42),()=>MessagePort.prototype.postMessage.call({},'x'),()=>Object.getOwnPropertyDescriptor(MessagePort.prototype,'onmessage').get.call({}),()=>Object.getOwnPropertyDescriptor(MessagePort.prototype,'onmessage').set.call({},()=>{}),()=>Object.getOwnPropertyDescriptor(MessageChannel.prototype,'port1').get.call({}),()=>Object.getOwnPropertyDescriptor(MessageChannel.prototype,'port2').get.call({}),()=>MessagePort.prototype.start.call({}),()=>MessagePort.prototype.close.call({})]) {
        try { operation(); failures.push('accepted'); } catch(error) { failures.push(error.name); }
      }
      const errors=[onerror===null]; const errorHandler=()=>false; onerror=errorHandler; errors.push(onerror===errorHandler); onerror=42; errors.push(onerror===null);
      const channel=new MessageChannel();
      channel.port1.onmessage=()=>{}; channel.port1.onmessage=null;
      channel.port1.onmessageerror=()=>{}; channel.port1.onmessageerror=null;
      try { channel.port1.postMessage(); } catch(error) { failures.push(error.name); }
      let canceledCalls=0;
      const timer=setTimeout(()=>canceledCalls++,0);clearTimeout(timer);
      const repeat=setInterval(()=>canceledCalls++,0);clearInterval(repeat);
      setTimeout(()=>postMessage({failures,canceledCalls,errors,handler:channel.port1.onmessage,errorHandler:channel.port1.onmessageerror,clone:structuredClone({value:42},{transfer:[]}),location:String(location)===location.href,dom:typeof document}),5);
      channel.port1.close(); channel.port2.close();
    "#,false).await;
    assert_eq!(result["failures"], json!(vec!["TypeError"; 15]), "{result}");
    assert_eq!(result["canceledCalls"], 0);
    assert_eq!(result["errors"], json!([true, true, true]));
    assert_eq!(result["handler"], Value::Null);
    assert_eq!(result["errorHandler"], Value::Null);
    assert_eq!(result["clone"], json!({"value":42}));
    assert_eq!(result["location"], true);
    assert_eq!(result["dom"], "undefined");
    let module=worker_result("try { importScripts(); postMessage('accepted'); } catch(error) { postMessage(error.name); }",true).await;
    assert_eq!(module, "TypeError");
}

#[tokio::test(flavor = "current_thread")]
async fn worker_constructor_and_csp_reject_invalid_work_without_running_script() {
    let mut page = PageSession::open_with_response_headers(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        5000,
        "",
        Default::default(),
        &[("Content-Security-Policy".into(), "worker-src 'none'".into())],
    )
    .await
    .unwrap();
    page.eval(r#"
      globalThis.edgeFailures=[]; globalThis.blockedMessages=[]; globalThis.blockedErrors=[];
      for(const operation of [()=>Worker('x'),()=>new Worker(),()=>new Worker('http://['),()=>new Worker('x',{type:'invalid'}),()=>Worker.prototype.postMessage.call({},'x'),()=>Worker.prototype.terminate.call({})]) {
        try { operation(); edgeFailures.push('accepted'); } catch(error) { edgeFailures.push(error.name); }
      }
      const worker=new Worker(URL.createObjectURL(new Blob(["postMessage('ran')"],{type:'text/javascript'})));
      worker.onmessage=event=>blockedMessages.push(event.data);
      worker.onerror=event=>blockedErrors.push({type:event.type,trusted:event.isTrusted,message:typeof event.message,error:typeof event.error,errorEvent:event instanceof ErrorEvent});
      try { worker.postMessage(); } catch(error) { edgeFailures.push(error.name); }
      const buffer=new ArrayBuffer(4); worker.postMessage(buffer,{transfer:[buffer]});
      globalThis.blockedBufferLength=buffer.byteLength;
    "#).await.unwrap();
    let observed: Value = serde_json::from_str(
        &page
            .eval_json_expression(
                "({failures:edgeFailures,messages:blockedMessages,errors:blockedErrors,length:blockedBufferLength})",
            )
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        observed,
        json!({"failures":["TypeError","TypeError","TypeError","TypeError","TypeError","TypeError","TypeError"],"messages":[],"errors":[{"type":"error","trusted":true,"message":"undefined","error":"undefined","errorEvent":false}],"length":0})
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn classic_import_and_fetch_report_missing_local_blob() {
    let result=worker_result(r#"
      (async()=>{
        const failures=[];
        importScripts();
        for(const operation of [()=>importScripts('http://['),()=>importScripts('blob:https://workers.example.test/missing-script'),()=>fetch('blob:https://workers.example.test/missing-data')]) {
          try { await operation(); failures.push('accepted'); } catch(error) { failures.push(error.name); }
        }
        postMessage({failures,alive:6*7});
      })().catch(error=>postMessage({unexpectedError:String(error)}));
    "#,false).await;
    assert_eq!(
        result,
        json!({"failures":["TypeError","NetworkError","TypeError"],"alive":42})
    );
}

#[tokio::test(flavor = "current_thread")]
async fn unsupported_shared_and_service_workers_fail_explicitly() {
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
      globalThis.shellResults=[];
      for(const operation of [()=>SharedWorker('x'),()=>new SharedWorker(),()=>new SharedWorker('worker.js')]) {
        try { operation(); shellResults.push({accepted:true}); } catch(error) { shellResults.push({name:error.name,message:error.message}); }
      }
      navigator.serviceWorker.register('/service.js').then(()=>shellResults.push({accepted:true}),error=>shellResults.push({name:error.name,message:error.message}));
    "#).await.unwrap();
    let result: Value =
        serde_json::from_str(&page.eval_json_expression("shellResults").await.unwrap()).unwrap();
    assert_eq!(result.as_array().unwrap().len(), 4, "{result}");
    for entry in result.as_array().unwrap() {
        assert_eq!(entry["name"], "TypeError", "{entry}");
    }
    assert!(result[2]["message"]
        .as_str()
        .unwrap()
        .contains("Unsupported capability: SharedWorker execution"));
    assert!(result[3]["message"]
        .as_str()
        .unwrap()
        .contains("Unsupported capability: ServiceWorker"));
    page.close();
    let mut blocked = PageSession::open_with_response_headers(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        5000,
        "",
        Default::default(),
        &[("Content-Security-Policy".into(), "worker-src 'none'".into())],
    )
    .await
    .unwrap();
    let result=blocked.eval_json_expression("(()=>{try{new SharedWorker('worker.js');return 'accepted'}catch(error){return error.name}})()").await.unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&result).unwrap(),
        "SecurityError"
    );
    blocked.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_string_timers_stay_in_worker_realm_and_forward_arguments() {
    let result=worker_result(r#"
      setTimeout("globalThis.stringTimerScope = typeof document",0);
      setTimeout((left,right)=>postMessage({answer:left+right,scope:stringTimerScope,clone:structuredClone({value:7},{})}),0,20,22);
    "#,false).await;
    assert_eq!(
        result,
        json!({"answer":42,"scope":"undefined","clone":{"value":7}})
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_replaces_port_handler_without_duplicate_delivery() {
    let result=worker_result(r#"
      const channel=new MessageChannel();
      globalThis.oldCalls=0;
      channel.port1.onmessage=()=>oldCalls++;
      const handler=function(event){postMessage({value:event.data,oldCalls,handler:channel.port1.onmessage===handler,receiver:this===channel.port1,trusted:event.isTrusted,ports:event.ports.length},{});channel.port1.close();channel.port2.close();};
      channel.port1.onmessage=handler;
      channel.port1.start();
      channel.port2.postMessage(42,null);
    "#,false).await;
    assert_eq!(
        result,
        json!({"value":42,"oldCalls":0,"handler":true,"receiver":true,"trusted":true,"ports":0})
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_clone_failures_use_worker_dom_exception_and_keep_buffers_attached() {
    let result=worker_result(r#"
      const results=[];
      const buffer=new ArrayBuffer(4);
      for(const operation of [()=>structuredClone(()=>{}),()=>postMessage(()=>{}),()=>structuredClone(buffer,{transfer:[buffer,buffer]})]) {
        try { operation(); results.push({accepted:true}); } catch(error) { results.push({name:error.name,dom:error instanceof DOMException}); }
      }
      postMessage({results,length:buffer.byteLength});
    "#,false).await;
    assert_eq!(
        result,
        json!({"results":[{"name":"DataCloneError","dom":true},{"name":"DataCloneError","dom":true},{"name":"DataCloneError","dom":true}],"length":4})
    );
}

struct FetchServer {
    origin: String,
    slow_seen: std::sync::Arc<std::sync::atomic::AtomicBool>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl FetchServer {
    fn start() -> Self {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let halted = stop.clone();
        let slow_seen = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = slow_seen.clone();
        let thread = std::thread::spawn(move || {
            while !halted.load(std::sync::atomic::Ordering::Relaxed) {
                let Ok((mut socket, _)) = listener.accept() else {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    continue;
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                    .unwrap();
                let mut request = Vec::new();
                while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                    let mut chunk = [0; 1024];
                    let count = socket.read(&mut chunk).unwrap();
                    if count == 0 {
                        break;
                    }
                    request.extend_from_slice(&chunk[..count]);
                    assert!(request.len() < 65536);
                }
                let request = String::from_utf8_lossy(&request);
                let path = request.split_whitespace().nth(1).unwrap_or("");
                if path == "/slow" {
                    seen.store(true, std::sync::atomic::Ordering::Relaxed);
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
                let (status,extra,body)=match path {
                    "/cors" => ("200 OK","Access-Control-Allow-Origin: *\r\nAccess-Control-Expose-Headers: X-Visible\r\nX-Visible: yes\r\nX-Private: hidden\r\nSet-Cookie: hidden=secret; Path=/\r\n","cors-body"),
                    "/redirect" => ("302 Found","Location: /cors\r\nAccess-Control-Allow-Origin: *\r\n","redirect-body"),
                    _ => ("200 OK","X-Private: hidden\r\n","opaque-secret"),
                };
                let reply=format!("HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{body}",body.len());
                let _ = socket.write_all(reply.as_bytes());
            }
        });
        Self {
            origin,
            slow_seen,
            stop,
            thread: Some(thread),
        }
    }
}
impl Drop for FetchServer {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        self.thread.take().unwrap().join().unwrap();
    }
}

#[tokio::test(flavor = "current_thread")]
async fn worker_fetch_enforces_cors_opaque_and_forbidden_header_filters() {
    let same = FetchServer::start();
    let other = FetchServer::start();
    let source = format!(
        r#"
      (async()=>{{
        const same={},other={{origin:{}}};
        const own=await fetch(same+'/cors');
        const cors=await fetch(other.origin+'/cors');
        const opaque=await fetch(other.origin+'/opaque',{{mode:'no-cors'}});
        const manual=await fetch(same+'/redirect',{{redirect:'manual'}});
        let denied='accepted';try{{await fetch(other.origin+'/denied')}}catch(error){{denied=error.name}}
        const head=await fetch(same+'/cors',{{method:'HEAD'}}),headClone=head.clone();
        let cloneImmutable='accepted';try{{headClone.headers.set('x-visible','changed')}}catch(error){{cloneImmutable=error.name}}
        const controller=new AbortController();
        const pending=fetch(same+'/slow',{{signal:controller.signal}});
        setTimeout(()=>controller.abort('during-fetch'),100);
        let aborted='accepted';try{{await pending}}catch(error){{aborted=error}}

        const immutable=[];
        for(const operation of [()=>own.headers.set('x-visible','changed'),()=>own.headers.append('x-added','bad'),()=>own.headers.delete('x-visible')]) {{
          try{{operation();immutable.push('accepted')}}catch(error){{immutable.push(error.name)}}
        }}
        postMessage({{
          own:{{type:own.type,status:own.status,body:await own.text(),cookie:own.headers.get('set-cookie'),visible:own.headers.get('x-visible'),private:own.headers.get('x-private')}},
          cors:{{type:cors.type,status:cors.status,body:await cors.text(),cookie:cors.headers.get('set-cookie'),visible:cors.headers.get('x-visible'),private:cors.headers.get('x-private')}},
          opaque:{{type:opaque.type,status:opaque.status,ok:opaque.ok,url:opaque.url,body:await opaque.text(),headers:Array.from(opaque.headers)}},
          manual:{{type:manual.type,status:manual.status,body:await manual.text(),headers:Array.from(manual.headers)}},denied,immutable,aborted,head:{{body:await head.text(),used:head.bodyUsed,clone:await headClone.text(),cloneUsed:headClone.bodyUsed,cloneImmutable}}
        }});
      }})().catch(error=>postMessage({{unexpectedError:String(error)}}));
    "#,
        serde_json::to_string(&same.origin).unwrap(),
        serde_json::to_string(&other.origin).unwrap()
    );
    let result = worker_result_at(&source, false, &format!("{}/page", same.origin)).await;
    assert!(same.slow_seen.load(std::sync::atomic::Ordering::Relaxed));
    assert_eq!(
        result,
        json!({
            "own":{"type":"basic","status":200,"body":"cors-body","cookie":null,"visible":"yes","private":"hidden"},
            "cors":{"type":"cors","status":200,"body":"cors-body","cookie":null,"visible":"yes","private":null},
            "opaque":{"type":"opaque","status":0,"ok":false,"url":"","body":"","headers":[]},
            "manual":{"type":"opaqueredirect","status":0,"body":"","headers":[]},"denied":"TypeError","immutable":["TypeError","TypeError","TypeError"],"aborted":"during-fetch","head":{"body":"","used":false,"clone":"","cloneUsed":false,"cloneImmutable":"TypeError"}
        })
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_platform_results_cannot_recover_the_page_realm() {
    let result=worker_result(r#"
      (async()=>{
        const encoded=new TextEncoder().encode('worker');
        const cloned=structuredClone({answer:42});
        const urlPair=new URLSearchParams('a=b').entries().next().value;
        const randomInput=new Uint8Array(4),random=crypto.getRandomValues(randomInput);
        const digest=await crypto.subtle.digest('SHA-256',encoded);
        const channel=new MessageChannel();
        const headerPair=new Response('',{headers:{'X-Owned':'yes'}}).headers.entries().next().value;
        const stream=new ReadableStream({start(controller){controller.enqueue(encoded);controller.close();}});
        const read=await stream.getReader().read();
        let error;try{await crypto.subtle.digest('not-an-algorithm',encoded)}catch(caught){error=caught}
        let nativeError;try{await crypto.subtle.importKey('spki',new Uint8Array([0]),{name:'RSA-OAEP',hash:'SHA-256'},false,['encrypt'])}catch(caught){nativeError=caught}
        const values=[encoded,cloned,urlPair,random,digest,channel.port1,headerPair,read,read.value,error,nativeError];
        postMessage({
          escaped:values.map(value=>value.constructor.constructor('return typeof document')()),
          own:[encoded instanceof Uint8Array,cloned instanceof Object,urlPair instanceof Array,random instanceof Uint8Array,digest instanceof ArrayBuffer,channel.port1 instanceof MessagePort,headerPair instanceof Array,read instanceof Object,read.value instanceof Uint8Array,error instanceof Error,nativeError instanceof DOMException],
          nativeErrorName:nativeError.name,randomIdentity:random===randomInput,decoded:new TextDecoder().decode(encoded),pair:urlPair,header:headerPair,done:read.done,digestBytes:digest.byteLength,
          hidden:{window:typeof window,document:typeof document,Deno:typeof Deno}
        });
        channel.port1.close();channel.port2.close();
      })().catch(error=>postMessage({unexpectedError:String(error)}));
    "#,false).await;
    assert_eq!(
        result,
        json!({
            "escaped":vec!["undefined";11],"own":vec![true;11],"nativeErrorName":"DataError","randomIdentity":true,"decoded":"worker","pair":["a","b"],"header":["x-owned","yes"],"done":false,"digestBytes":32,
            "hidden":{"window":"undefined","document":"undefined","Deno":"undefined"}
        })
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_clone_getter_failures_preserve_the_original_thrown_value() {
    let result = worker_result(
        r#"
      const outcomes=[];
      for(const sentinel of [17,null,{name:'TypeError',message:'owned'}]) {
        const source={get value(){throw sentinel}};
        for(const operation of [()=>structuredClone(source),()=>postMessage(source)]) {
          try {operation();outcomes.push(false)}catch(caught){outcomes.push(caught===sentinel)}
        }
      }
      postMessage(outcomes);
    "#,
        false,
    )
    .await;
    assert_eq!(result, json!([true, true, true, true, true, true]));
}
