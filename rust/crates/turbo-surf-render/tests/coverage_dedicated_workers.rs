//! Dedicated workers execute in a DOM-free realm owned by their creator.
use serde_json::{json, Value};
use turbo_surf_render::PageSession;

#[tokio::test(flavor = "current_thread")]
async fn blob_worker_executes_and_clones_messages_without_exposing_a_window() {
    let mut page = PageSession::open(
        "<!doctype html><body></body>",
        "https://workers.example.test/",
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    page.eval(
        r#"
        globalThis.workerResult = null;
        const source = `onmessage = ({data}) => postMessage({
          answer: data.number * 2,
          ownRealm: data instanceof Object,
          window: typeof window, document: typeof document,
          element: typeof Element, html: typeof HTMLElement,
          parent: typeof parent, opener: typeof opener,
          self: self === globalThis,
          brand: Object.prototype.toString.call(self),
          escaped: postMessage.constructor('return typeof document')()
        });`;
        const url = URL.createObjectURL(new Blob([source], {type:'text/javascript'}));
        globalThis.testWorker = new Worker(url);
        testWorker.onmessage = ({data}) => { workerResult = data; };
        testWorker.onerror = event => { workerResult = {error: event.message}; };
        testWorker.postMessage({number: 21});
    "#,
    )
    .await
    .unwrap();
    let result: Value =
        serde_json::from_str(&page.eval_json_expression("workerResult").await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!({
            "answer":42, "ownRealm":true, "window":"undefined", "document":"undefined",
            "element":"undefined", "html":"undefined", "parent":"undefined", "opener":"undefined",
            "self":true, "brand":"[object DedicatedWorkerGlobalScope]", "escaped":"undefined"
        })
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_transfers_buffers_and_ports_and_runs_timers_after_microtasks() {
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
      globalThis.events = [];
      globalThis.portReply = null;
      const source = `onmessage = ({data, ports}) => {
        const bytes = new Uint8Array(data.buffer);
        ports[0].postMessage({bytes:Array.from(bytes), port:ports[0] instanceof MessagePort});
        queueMicrotask(() => postMessage('microtask'));
        setTimeout(() => { postMessage('timer'); close(); }, 2);
      };`;
      const worker = new Worker(URL.createObjectURL(new Blob([source], {type:'text/javascript'})));
      worker.onmessage = ({data}) => events.push(data);
      worker.onerror = event => events.push(event.message);
      const channel = new MessageChannel();
      channel.port1.onmessage = ({data}) => { portReply = data; };
      const buffer = new Uint8Array([0,127,255]).buffer;
      worker.postMessage({buffer}, [buffer,channel.port2]);
      globalThis.detached = buffer.byteLength;
    "#,
    )
    .await
    .unwrap();
    let observed: Value = serde_json::from_str(
        &page
            .eval_json_expression("({events,portReply,detached})")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        observed,
        json!({"events":["microtask","timer"],"portReply":{"bytes":[0,127,255],"port":true},"detached":0})
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_modules_use_their_own_module_graph() {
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
      globalThis.moduleResult = null;
      const dependency = URL.createObjectURL(new Blob(['export const value = 21;'], {type:'text/javascript'}));
      const source = `import {value} from '${dependency}';
        await Promise.resolve();
        onmessage = () => postMessage({answer:value*2, document:typeof document, url:import.meta.url});`;
      globalThis.moduleURL = URL.createObjectURL(new Blob([source], {type:'text/javascript'}));
      const worker = new Worker(moduleURL, {type:'module'});
      worker.onmessage = ({data}) => { moduleResult = data; };
      worker.onerror = event => { moduleResult = {error:event.message}; };
      worker.postMessage('start');
    "#).await.unwrap();
    let observed: Value = serde_json::from_str(
        &page
            .eval_json_expression("({...moduleResult,correctURL:moduleResult?.url===moduleURL})")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(observed["answer"], 42, "{observed}");
    assert_eq!(observed["document"], "undefined");
    assert_eq!(observed["correctURL"], true);
    page.close();
}

struct WorkerServer {
    base: String,
    requests: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
fn read_worker_request(stream: &mut std::net::TcpStream) -> String {
    use std::io::Read;
    let mut bytes = Vec::new();
    loop {
        let mut chunk = [0; 8192];
        let length = stream.read(&mut chunk).unwrap_or(0);
        if length == 0 {
            return String::new();
        }
        bytes.extend_from_slice(&chunk[..length]);
        let request = String::from_utf8_lossy(&bytes);
        let Some(end) = request.find("\r\n\r\n") else {
            continue;
        };
        let length = request[..end]
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().unwrap())
            })
            .unwrap_or(0);
        if bytes.len() >= end + 4 + length {
            return request.into_owned();
        }
    }
}

impl WorkerServer {
    fn start(routes: Vec<(&'static str, &'static str, &'static str)>) -> Self {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (seen, halt) = (requests.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            while !halt.load(std::sync::atomic::Ordering::Relaxed) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    continue;
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                    .unwrap();
                let request = read_worker_request(&mut stream);
                if request.is_empty() {
                    continue;
                }
                let path = request.split_whitespace().nth(1).unwrap_or("");
                let route = routes.iter().find(|(target, _, _)| *target == path);
                let (status, body, headers) = route
                    .map_or(("404 Not Found", "missing", ""), |(_, body, headers)| {
                        ("200 OK", *body, *headers)
                    });
                seen.lock().unwrap().push(request);
                let response = format!("HTTP/1.1 {status}\r\nContent-Type: text/javascript\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}", body.len());
                let _ = stream.write_all(response.as_bytes());
            }
        });
        Self {
            base,
            requests,
            stop,
            thread: Some(thread),
        }
    }
}
impl Drop for WorkerServer {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        self.thread.take().unwrap().join().unwrap();
    }
}

#[tokio::test(flavor = "current_thread")]
async fn http_worker_import_scripts_and_fetch_use_worker_url_and_policy() {
    let server = WorkerServer::start(vec![
        ("/scripts/worker.js", "importScripts('helper.js'); onmessage=async()=>{const r=await fetch('answer.json'); postMessage({answer:(await r.json()).value+helper, location:location.pathname, text:(await fetch('answer.json',{method:'POST',body:new Uint8Array([65,66,67]),signal:new AbortController().signal})).status});};", "Content-Security-Policy: script-src 'self'; connect-src 'self'\r\n"),
        ("/scripts/helper.js", "globalThis.helper=2;", ""),
        ("/scripts/answer.json", "{\"value\":40}", ""),
    ]);
    let mut page = PageSession::open_with_response_headers(
        "<!doctype html>",
        &format!("{}/page", server.base),
        "",
        "",
        5000,
        "",
        Default::default(),
        &[(
            "Content-Security-Policy".into(),
            "worker-src 'self'; script-src 'none'".into(),
        )],
    )
    .await
    .unwrap();
    page.eval(
        r#"
      globalThis.httpResult = null;
      const worker = new Worker('/scripts/worker.js');
      worker.onmessage = ({data}) => { httpResult=data; };
      worker.onerror = event => { httpResult={error:event.message}; };
      worker.postMessage(null);
    "#,
    )
    .await
    .unwrap();
    let observed: Value =
        serde_json::from_str(&page.eval_json_expression("httpResult").await.unwrap()).unwrap();
    assert_eq!(
        observed,
        json!({"answer":42,"location":"/scripts/worker.js","text":200}),
        "requests: {:?}",
        server.requests.lock().unwrap()
    );
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 4, "{requests:?}");
    assert!(requests[0]
        .to_ascii_lowercase()
        .contains("sec-fetch-dest: worker\r\n"));
    assert!(requests[1].starts_with("GET /scripts/helper.js "));
    assert!(requests[2].starts_with("GET /scripts/answer.json "));
    assert!(requests[3].starts_with("POST /scripts/answer.json "));
    assert!(requests[3].ends_with("\r\n\r\nABC"), "{}", requests[3]);
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_transfers_streams_and_clones_native_crypto_keys() {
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
      globalThis.streamResult = null;
      globalThis.streamErrors = [];
      const source = `onmessage = async ({data}) => {
        const reader = data.stream.getReader();
        const first = await reader.read(), end = await reader.read();
        const digest = await crypto.subtle.sign('HMAC', data.key, first.value);
        postMessage({bytes:Array.from(first.value), end:end.done, key:data.key instanceof CryptoKey, digest:Array.from(new Uint8Array(digest)), hidden:typeof document}, [digest]);
      };`;
      const worker = new Worker(URL.createObjectURL(new Blob([source], {type:'text/javascript'})));
      worker.onmessage = ({data}) => { streamResult=data; };
      worker.onerror = event => streamErrors.push(event.message);
      worker.onmessageerror = () => streamErrors.push('messageerror');
      (async () => {
        const key = await crypto.subtle.importKey('raw', new Uint8Array([1,2,3]), {name:'HMAC',hash:'SHA-256'}, true, ['sign']);
        const stream = new ReadableStream({start(controller){controller.enqueue(new Uint8Array([4,5,6]));controller.close();}});
        worker.postMessage({stream,key}, [stream]);
      })();
    "#).await.unwrap();
    let observed: Value = serde_json::from_str(
        &page
            .eval_json_expression("({result:streamResult,errors:streamErrors})")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(observed["errors"], json!([]), "{observed}");
    assert_eq!(observed["result"]["bytes"], json!([4, 5, 6]), "{observed}");
    assert_eq!(observed["result"]["end"], true);
    assert_eq!(observed["result"]["key"], true);
    assert_eq!(observed["result"]["hidden"], "undefined");
    assert_eq!(
        observed["result"]["digest"],
        json!([
            82, 240, 189, 150, 114, 130, 162, 115, 84, 172, 240, 65, 114, 208, 150, 68, 173, 56,
            217, 65, 16, 145, 73, 108, 212, 185, 228, 60, 27, 126, 238, 21
        ])
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_reports_errors_and_can_cancel_propagation() {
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
      globalThis.failures = [];
      globalThis.workerEvents = [];
      const source = `addEventListener("error", event => {
        postMessage({message:event.message, trusted:event.isTrusted});
        if(event.message === 'Uncaught Error: handled') event.preventDefault();
      });
      onmessage = () => { throw new Error('handled'); };
      setTimeout(() => { throw new Error('timer failure'); }, 1);`;
      const worker = new Worker(URL.createObjectURL(new Blob([source], {type:'text/javascript'})));
      worker.onmessage = ({data}) => workerEvents.push(data);
      worker.onerror = event => failures.push(event.message);
      worker.postMessage(null);
    "#,
    )
    .await
    .unwrap();
    let result: Value = serde_json::from_str(
        &page
            .eval_json_expression("({failures,workerEvents})")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        result["failures"],
        json!(["Uncaught Error: timer failure"]),
        "{result}"
    );
    let events = result["workerEvents"].as_array().unwrap();
    assert_eq!(events.len(), 2, "{result}");
    assert!(
        events.contains(&json!({"message":"Uncaught Error: handled","trusted":true})),
        "{result}"
    );
    assert!(
        events.contains(&json!({"message":"Uncaught Error: timer failure","trusted":true})),
        "{result}"
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_termination_stops_work_and_clone_errors_leave_buffers_attached() {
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
      globalThis.termination = [];
      const worker = new Worker(URL.createObjectURL(new Blob([`postMessage('loaded'); setInterval(()=>postMessage('late'),10); onmessage=()=>postMessage('message');`], {type:'text/javascript'})));
      worker.onmessage = ({data}) => { termination.push(data); worker.terminate(); worker.terminate(); worker.postMessage('ignored'); };
      const buffer = new ArrayBuffer(4);
      try { worker.postMessage({buffer, uncloneable:()=>{}}, [buffer]); } catch(error) { termination.push(error.name); }
      termination.push(buffer.byteLength);
    "#).await.unwrap();
    let result: Value =
        serde_json::from_str(&page.eval_json_expression("termination").await.unwrap()).unwrap();
    assert_eq!(result, json!(["DataCloneError", 4, "loaded"]));
    assert_eq!(page.eval_json_expression("6*7").await.unwrap(), "42");
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_transfers_writable_and_transform_streams() {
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
      globalThis.writes = [];
      globalThis.transformResult = null;
      globalThis.transferFailure = null;
      const source = `onmessage = async ({data}) => {
        try {
          const sink = data.sink.getWriter(); await sink.write('worker-write'); await sink.close();
          const reader = data.transform.readable.getReader();
          const writer = data.transform.writable.getWriter();
          const read = reader.read(); await writer.write(21); await writer.close();
          postMessage({answer:(await read).value, done:(await reader.read()).done});
        } catch(error) { postMessage({error:String(error)}); }
      };`;
      const worker = new Worker(URL.createObjectURL(new Blob([source], {type:'text/javascript'})));
      worker.onmessage = ({data}) => {transformResult=data};
      worker.onerror = event => {transferFailure=event.message};
      const sink = new WritableStream({write(value){writes.push(value)},close(){writes.push('closed')}});
      const transform = new TransformStream({transform(value,controller){controller.enqueue(value*2)}});
      worker.postMessage({sink,transform}, [sink,transform]);
    "#).await.unwrap();
    let result: Value = serde_json::from_str(
        &page
            .eval_json_expression("({writes,transformResult,transferFailure})")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        result,
        json!({"writes":["worker-write","closed"],"transformResult":{"answer":42,"done":true},"transferFailure":null})
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_legacy_error_handler_gets_five_arguments_and_cancels() {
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
      globalThis.legacyError = null;
      globalThis.parentErrors = [];
      const worker = new Worker(URL.createObjectURL(new Blob([`onerror=function(message,file,line,column,error){postMessage({message,count:arguments.length,error:error instanceof Error});return true};setTimeout(()=>{throw new Error('handled')},0);`], {type:'text/javascript'})));
      worker.onmessage = ({data}) => {legacyError=data};
      worker.onerror = event => parentErrors.push(event.message);
    "#).await.unwrap();
    let result: Value = serde_json::from_str(
        &page
            .eval_json_expression("({legacyError,parentErrors})")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        result,
        json!({"legacyError":{"message":"Uncaught Error: handled","count":5,"error":true},"parentErrors":[]})
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_matches_pinned_chrome_execution_control() {
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    page.eval(include_str!(
        "../../../../harness/detection/dedicated-worker-probe.js"
    ))
    .await
    .unwrap();
    let result: Value = serde_json::from_str(
        &page
            .eval_json_expression("__workerControlResult")
            .await
            .unwrap(),
    )
    .unwrap();
    let chrome: Value = serde_json::from_str(include_str!(
        "../../../../harness/detection/dedicated-worker-chrome156.json"
    ))
    .unwrap();
    assert_eq!(chrome["browser"], "Chrome/158.0.8127.108");
    assert_eq!(result, chrome["result"]);
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_top_level_exception_retains_its_realm_and_error_details() {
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
      globalThis.topLevelError=null;
      globalThis.topLevelParent=[];
      const worker=new Worker(URL.createObjectURL(new Blob([`onerror=function(message,file,line,column,error){postMessage({message,ownError:error instanceof Error,line:line>0,file:file.startsWith('blob:')});return true};throw new Error('top-level');`],{type:'text/javascript'})));
      worker.onmessage=({data})=>{topLevelError=data};
      worker.onerror=e=>topLevelParent.push(e.message);
    "#).await.unwrap();
    let result: Value = serde_json::from_str(
        &page
            .eval_json_expression("({topLevelError,topLevelParent})")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        result,
        json!({"topLevelError":{"message":"Uncaught Error: top-level","ownError":true,"line":true,"file":true},"topLevelParent":[]})
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn opaque_creator_worker_keeps_blob_storage_key_for_modules_and_fetch() {
    let mut page = PageSession::open(
        "<!doctype html>",
        "data:text/html,worker-owner",
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    page.eval(r#"
      globalThis.opaqueResult=null;
      const dependency=URL.createObjectURL(new Blob(['export const value=40'],{type:'text/javascript'}));
      const data=URL.createObjectURL(new Blob(['2'],{type:'text/plain'}));
      const source=`import {value} from '${dependency}'; const body=await fetch('${data}'); postMessage({answer:value+Number(await body.text()),location:location.origin});`;
      const worker=new Worker(URL.createObjectURL(new Blob([source],{type:'text/javascript'})),{type:'module'});
      worker.onmessage=({data})=>{opaqueResult=data};
      worker.onerror=event=>{opaqueResult={error:event.message}};
    "#).await.unwrap();
    let result: Value =
        serde_json::from_str(&page.eval_json_expression("opaqueResult").await.unwrap()).unwrap();
    assert_eq!(result, json!({"answer":42,"location":"null"}));
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn runaway_worker_is_stopped_by_the_render_watchdog() {
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        1000,
    )
    .await
    .unwrap();
    let error=page.eval(r#"
      globalThis.runawayWorker=new Worker(URL.createObjectURL(new Blob(['while(true){}'],{type:'text/javascript'})));
    "#).await.unwrap_err();
    assert!(
        error.contains("budget") || error.contains("terminated"),
        "{error}"
    );
    let value = page.eval_json_expression("6*7").await.unwrap();
    assert_eq!(value, "42");
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_close_finishes_current_task_and_terminated_posts_still_clone() {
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
      globalThis.closingMessages=[];
      globalThis.closedClone=null;
      const worker=new Worker(URL.createObjectURL(new Blob([`close();postMessage('current task');setTimeout(()=>postMessage('late'),0);`],{type:'text/javascript'})));
      worker.onmessage=({data})=>closingMessages.push(data);
      const stopped=new Worker(URL.createObjectURL(new Blob([`postMessage('must not run');`],{type:'text/javascript'})));
      stopped.onmessage=({data})=>closingMessages.push(data);
      stopped.terminate();
      const buffer=new ArrayBuffer(4);let getter=0;
      stopped.postMessage({get value(){getter++;return 42},buffer},[buffer]);
      closedClone={getter,length:buffer.byteLength};
    "#).await.unwrap();
    let result: Value = serde_json::from_str(
        &page
            .eval_json_expression("({closingMessages,closedClone})")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        result,
        json!({"closingMessages":["current task"],"closedClone":{"getter":1,"length":0}})
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_sends_new_streams_and_retransfers_received_transform() {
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
      globalThis.outgoingResult=null;
      globalThis.transformBack=null;
      globalThis.outgoingErrors=[];
      const source=`postMessage('ready');onmessage=({data})=>{
        if(data.transform){postMessage({transform:data.transform},[data.transform]);return;}
        const readable=new ReadableStream({start(c){c.enqueue(42);c.close()}});
        postMessage({readable}, {transfer:[readable]});
      };`;
      const worker=new Worker(URL.createObjectURL(new Blob([source],{type:'text/javascript'})));
      worker.onerror=e=>outgoingErrors.push(e.message);
      worker.onmessage=async({data})=>{
        try {
          if(data==='ready') {worker.postMessage('start',{});return;}
          if(data.readable){const reader=data.readable.getReader();outgoingResult=[(await reader.read()).value,(await reader.read()).done];
            const transform=new TransformStream({transform(v,c){c.enqueue(v*2)}});worker.postMessage({transform},{transfer:[transform]});return;}
          const reader=data.transform.readable.getReader(),writer=data.transform.writable.getWriter();
          const read=reader.read();await writer.write(21);await writer.close();transformBack=[(await read).value,(await reader.read()).done];
        }catch(error){outgoingErrors.push(String(error))}
      };
    "#).await.unwrap();
    let result: Value = serde_json::from_str(
        &page
            .eval_json_expression("({outgoingResult,transformBack,outgoingErrors})")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        result,
        json!({"outgoingResult":[42,true],"transformBack":[42,true],"outgoingErrors":[]})
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_script_load_failure_reports_plain_error_and_discards_pending_messages() {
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
      globalThis.loadFailure=null;
      globalThis.loadMessages=[];
      const worker=new Worker('blob:https://workers.example.test/missing');
      worker.onerror=e=>{loadFailure={type:e.type,trusted:e.isTrusted,errorEvent:e instanceof ErrorEvent}};
      worker.onmessage=e=>loadMessages.push(e.data);
      worker.postMessage({value:42});
    "#).await.unwrap();
    let result: Value = serde_json::from_str(
        &page
            .eval_json_expression("({loadFailure,loadMessages})")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        result,
        json!({"loadFailure":{"type":"error","trusted":true,"errorEvent":false},"loadMessages":[]})
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn terminating_worker_with_pending_fetch_does_not_poison_owner() {
    let server=WorkerServer::start(vec![
        ("/worker.js", "fetch('/pending').then(()=>postMessage('late')).catch(()=>postMessage('aborted'));postMessage('started');", ""),
        ("/pending", "response", ""),
    ]);
    let mut page = PageSession::open(
        "<!doctype html>",
        &format!("{}/page", server.base),
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    page.eval(
        r#"
      globalThis.retiredMessages=[];
      const worker=new Worker('/worker.js');
      worker.onmessage=({data})=>{retiredMessages.push(data);worker.terminate()};
    "#,
    )
    .await
    .unwrap();
    let result: Value =
        serde_json::from_str(&page.eval_json_expression("retiredMessages").await.unwrap()).unwrap();
    assert_eq!(result, json!(["started"]));
    assert_eq!(page.eval_json_expression("6*7").await.unwrap(), "42");
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn removing_creator_frame_retires_its_worker() {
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
      globalThis.frameWorkerMessages=[];
      const frame=document.createElement('iframe');
      const child=`const worker=new Worker(URL.createObjectURL(new Blob(['let count=0;setInterval(()=>postMessage(count++),1)'],{type:'text/javascript'})));worker.onmessage=({data})=>{parent.frameWorkerMessages.push(data);frameElement.remove()};`;
      frame.srcdoc='<script>'+child+'<\/script>';
      document.body.append(frame);
    "#).await.unwrap();
    let result:Value=serde_json::from_str(&page.eval_json_expression("({messages:frameWorkerMessages,frames:document.querySelectorAll('iframe').length})").await.unwrap()).unwrap();
    assert_eq!(result, json!({"messages":[0],"frames":0}));
    assert_eq!(page.eval_json_expression("6*7").await.unwrap(), "42");
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn module_worker_credentials_apply_to_entry_and_import_graph() {
    let server = WorkerServer::start(vec![
        (
            "/omit.js",
            "import value from './omit-dep.js';postMessage(value+2);",
            "",
        ),
        ("/omit-dep.js", "export default 40;", ""),
        (
            "/include.js",
            "import value from './include-dep.js';postMessage(value+2);",
            "",
        ),
        ("/include-dep.js", "export default 40;", ""),
    ]);
    let mut page = PageSession::open(
        "<!doctype html>",
        &format!("{}/page", server.base),
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    page.eval(
        r#"
      document.cookie='worker_cookie=1; SameSite=Lax';
      globalThis.credentialResults={};
      globalThis.credentialDone=Promise.all(['omit','include'].map(credentials=>new Promise(resolve=>{
        const worker=new Worker('/'+credentials+'.js',{type:'module',credentials});
        worker.onmessage=({data})=>{credentialResults[credentials]=data;resolve()};
        worker.onerror=e=>{credentialResults[credentials]=e.message;resolve()};
      }))).then(()=>credentialResults);
      try{new Worker('/omit.js',{credentials:'invalid'})}catch(e){credentialResults.invalid=e.name}
    "#,
    )
    .await
    .unwrap();
    let result: Value =
        serde_json::from_str(&page.eval_json_expression("credentialDone").await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!({"omit":42,"include":42,"invalid":"TypeError"})
    );
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 4, "{requests:?}");
    for request in &*requests {
        let includes = request.starts_with("GET /include");
        assert_eq!(
            request
                .to_ascii_lowercase()
                .contains("cookie: worker_cookie=1\r\n"),
            includes,
            "{request}"
        );
    }
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_queue_rejects_oversize_transfer_without_detaching_buffer() {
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
      globalThis.queueAdmission=null;
      globalThis.queueReply=null;
      const worker=new Worker(URL.createObjectURL(new Blob(['onmessage=({data})=>postMessage(data);'],{type:'text/javascript'})));
      worker.onmessage=({data})=>{queueReply=data};
      const buffer=new ArrayBuffer(17*1024*1024);
      try{worker.postMessage(buffer,[buffer]);queueAdmission='accepted'}catch(error){queueAdmission={name:error.name,length:buffer.byteLength}}
      worker.postMessage(42);
    "#).await.unwrap();
    let result: Value = serde_json::from_str(
        &page
            .eval_json_expression("({queueAdmission,queueReply})")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        result,
        json!({"queueAdmission":{"name":"RangeError","length":17*1024*1024},"queueReply":42})
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_module_syntax_error_reports_to_owner_without_poisoning_page() {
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
      globalThis.moduleFailure=null;
      const worker=new Worker(URL.createObjectURL(new Blob(['export const = 1'],{type:'text/javascript'})),{type:'module'});
      worker.onerror=event=>{moduleFailure={message:event.message,trusted:event.isTrusted}};
    "#).await.unwrap();
    let result: Value =
        serde_json::from_str(&page.eval_json_expression("moduleFailure").await.unwrap()).unwrap();
    assert!(
        result["message"]
            .as_str()
            .is_some_and(|text| text.contains("Unexpected token")),
        "{result}"
    );
    assert_eq!(result["trusted"], true);
    assert_eq!(page.eval_json_expression("6*7").await.unwrap(), "42");
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_entry_and_import_scripts_require_javascript_mime() {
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
      globalThis.mimeResult={};
      const bad=URL.createObjectURL(new Blob(["globalThis.wrongMimeRan=true;postMessage('wrong MIME ran');"],{type:'text/html'}));
      const denied=new Worker(bad);
      denied.onmessage=e=>{mimeResult.unexpected=e.data};
      denied.onerror=e=>{mimeResult.entry={type:e.type,trusted:e.isTrusted,errorEvent:e instanceof ErrorEvent}};
      const source=`let error;try{importScripts('${bad}')}catch(e){error=e.name}postMessage({error,executed:typeof wrongMimeRan});`;
      const worker=new Worker(URL.createObjectURL(new Blob([source],{type:'text/javascript'})));
      worker.onmessage=({data})=>{mimeResult.import=data};
    "#).await.unwrap();
    let result: Value =
        serde_json::from_str(&page.eval_json_expression("mimeResult").await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!({"entry":{"type":"error","trusted":true,"errorEvent":false},"import":{"error":"NetworkError","executed":"undefined"}})
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn data_worker_has_opaque_origin_and_preserves_secure_creator_fact() {
    let server = WorkerServer::start(vec![("/data", "must not be fetched", "")]);
    let mut page = PageSession::open(
        "<!doctype html>",
        &format!("{}/page", server.base),
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    page.eval(&format!(r#"
      globalThis.dataResult=null;
      const source="fetch({url},{{mode:'same-origin'}}).then(()=>postMessage({{unexpected:true}})).catch(error=>postMessage({{origin,secure:isSecureContext,isolated:crossOriginIsolated,location:location.origin,error:error.name}}));";
      const worker=new Worker('data:text/javascript,'+encodeURIComponent(source));
      worker.onmessage=({{data}})=>{{dataResult=data}};
      worker.onerror=e=>{{dataResult={{unexpectedError:e.message}}}};
    "#,url=serde_json::to_string(&format!("{}/data",server.base)).unwrap().replace('"',"\\\""))).await.unwrap();
    let result: Value =
        serde_json::from_str(&page.eval_json_expression("dataResult").await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!({"origin":"null","secure":true,"isolated":false,"location":"null","error":"TypeError"})
    );
    assert!(server.requests.lock().unwrap().is_empty());
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn opaque_data_worker_keeps_agent_cluster_shared_memory_without_exposing_constructor() {
    let mut page = PageSession::open_with_response_headers(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        5000,
        "",
        Default::default(),
        &[
            ("Cross-Origin-Opener-Policy".into(), "same-origin".into()),
            ("Cross-Origin-Embedder-Policy".into(), "require-corp".into()),
        ],
    )
    .await
    .unwrap();
    page.eval(r#"
      globalThis.sharedWorkerResult=null;
      globalThis.sharedBlobResult=null;
      globalThis.sharedWorkerBuffer=new SharedArrayBuffer(4);
      const worker=new Worker('data:text/javascript,'+encodeURIComponent("onmessage=({data})=>{new Uint8Array(data)[0]=42;postMessage({type:Object.prototype.toString.call(data),length:data.byteLength,isolated:crossOriginIsolated,sab:typeof SharedArrayBuffer,origin})};"));
      worker.onmessage=({data})=>{sharedWorkerResult=data};
      worker.postMessage(sharedWorkerBuffer);
      const blob=new Worker(URL.createObjectURL(new Blob(["onmessage=({data})=>{new Uint8Array(data)[1]=7;postMessage({isolated:crossOriginIsolated,sab:typeof SharedArrayBuffer,origin})};"],{type:'text/javascript'})));
      blob.onmessage=({data})=>{sharedBlobResult=data};
      blob.postMessage(sharedWorkerBuffer);
    "#).await.unwrap();
    let result:Value=serde_json::from_str(&page.eval_json_expression("({result:sharedWorkerResult,blob:sharedBlobResult,shared:Array.from(new Uint8Array(sharedWorkerBuffer)),isolated:crossOriginIsolated})").await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!({"result":{"type":"[object SharedArrayBuffer]","length":4,"isolated":false,"sab":"undefined","origin":"null"},"blob":{"isolated":true,"sab":"function","origin":"https://workers.example.test"},"shared":[42,7,0,0],"isolated":true})
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn opaque_creator_module_graph_uses_its_own_blob_storage_key() {
    let mut page = PageSession::open(
        "<!doctype html>",
        "data:text/html,opaque-module-owner",
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    page.eval(r#"const source=URL.createObjectURL(new Blob(['export default 42'],{type:'text/javascript'}));globalThis.opaqueModuleDone=import(source).then(module=>({answer:module.default,origin}));"#).await.unwrap();
    let result: Value =
        serde_json::from_str(&page.eval_json_expression("opaqueModuleDone").await.unwrap())
            .unwrap();
    assert_eq!(result, json!({"answer":42,"origin":"null"}));
    page.close();
}
