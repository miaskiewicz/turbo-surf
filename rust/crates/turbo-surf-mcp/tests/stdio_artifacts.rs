//! Real stdio tools, live file inputs, and application-triggered binary exports.
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdout, Command, Stdio};

struct Rpc {
    child: Child,
    output: BufReader<ChildStdout>,
    sequence: u64,
}

impl Rpc {
    fn open() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_turbo-surf-mcp"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            output,
            sequence: 0,
        }
    }
    fn call(&mut self, name: &str, args: Value) -> Result<Value, String> {
        self.sequence += 1;
        let request = json!({"jsonrpc":"2.0","id":self.sequence,"method":"tools/call","params":{"name":name,"arguments":args}});
        writeln!(self.child.stdin.as_mut().unwrap(), "{request}").unwrap();
        self.child.stdin.as_mut().unwrap().flush().unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        let response: Value = serde_json::from_str(&line).expect(&line);
        assert_eq!(response["id"], self.sequence);
        let text = response["result"]["content"][0]["text"]
            .as_str()
            .expect(&line);
        if response["result"]["isError"] == true {
            return Err(text.into());
        }
        serde_json::from_str(text).map_err(|error| format!("{error}: {text}"))
    }
    fn finish(mut self) {
        self.child.stdin.take();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success());
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "MCP EOF did not release its native work"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}
impl Drop for Rpc {
    fn drop(&mut self) {
        // Close stdin so the server exits on EOF and the coverage-instrumented
        // child flushes its profraw; SIGKILL only if it overstays the budget.
        drop(self.child.stdin.take());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while std::time::Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn stdio_uploads_drive_real_inputs_and_blob_artifacts_keep_binary_bytes() {
    let mut rpc = Rpc::open();
    let page=rpc.call("create_page",json!({"url":"https://files.test/","html":r#"<input type=file id=f multiple><input type=file id=single><script>globalThis.changes=[];document.addEventListener('change',e=>changes.push([e.target.id,e.isTrusted,e.target.files.length]));globalThis.exportBytes=()=>{const a=document.createElement('a');a.href=URL.createObjectURL(new Blob([new Uint8Array([0,255,128,10])],{type:'application/x-export'}));a.download='../../export.bin';document.body.append(a);a.click();};</script>"#})).unwrap();
    let target = page["target"].clone();
    let artifact = rpc
        .call(
            "artifact_create",
            json!({"name":"ref.bin","mime":"application/x-ref","bytesBase64":"AP+A"}),
        )
        .unwrap();
    rpc.call("set_input_files",json!({"target":target,"selector":"#f","files":[{"name":"doc.PDF","bytesBase64":"AP8="},{"artifactId":artifact["id"]}]})).unwrap();
    let observed=rpc.call("evaluate",json!({"target":target,"script":"(async()=>({changes,files:await Promise.all([...document.querySelector('#f').files].map(async f=>({name:f.name,type:f.type,bytes:[...new Uint8Array(await f.arrayBuffer())]})))}))()"})).unwrap();
    assert_eq!(
        observed,
        json!({"changes":[["f",true,2]],"files":[{"name":"doc.PDF","type":"application/pdf","bytes":[0,255]},{"name":"ref.bin","type":"application/x-ref","bytes":[0,255,128]}]})
    );
    assert!(rpc.call("set_input_files",json!({"target":target,"selector":"#single","files":[{"artifactId":artifact["id"]},{"artifactId":artifact["id"]}]})).is_err());
    rpc.call(
        "set_input_files",
        json!({"target":target,"selector":"#f","files":[]}),
    )
    .unwrap();
    assert_eq!(rpc.call("evaluate",json!({"script":"({count:document.querySelector('#f').files.length,last:changes.at(-1)})"})).unwrap(),json!({"count":0,"last":["f",true,0]}));
    rpc.call(
        "evaluate",
        json!({"script":"(()=>{exportBytes();return true})()"}),
    )
    .unwrap();
    let armed = rpc.call("download_arm", json!({"target":target})).unwrap();
    assert_eq!(
        rpc.call(
            "download_read",
            json!({"target":target,"downloadId":armed["downloadId"]})
        )
        .unwrap()["status"],
        "pending"
    );
    rpc.call(
        "evaluate",
        json!({"target":target,"script":"(()=>{Array.prototype.toJSON=function(){return typeof this[0]==='number'?[42]:this};Object.prototype.toJSON=function(){return Object.hasOwn(this,'bodyBytes')?{bodyBytes:[42]}:this};exportBytes();return true})()"}),
    )
    .unwrap();
    let download = rpc
        .call(
            "download_wait",
            json!({"target":target,"downloadId":armed["downloadId"]}),
        )
        .unwrap();
    assert_eq!(download["name"], "export.bin");
    assert_eq!(download["mime"], "application/x-export");
    let bytes = rpc
        .call("artifact_read", json!({"id":download["artifactId"]}))
        .unwrap();
    let actual = BASE64
        .decode(bytes["bytesBase64"].as_str().unwrap())
        .unwrap();
    assert_eq!(Sha256::digest(&actual), Sha256::digest([0, 255, 128, 10]));
    rpc.call("close_session", json!({})).unwrap();
    assert!(rpc
        .call("artifact_read", json!({"id":artifact["id"]}))
        .is_err());
    assert!(rpc
        .call("artifact_read", json!({"id":download["artifactId"]}))
        .is_err());
    rpc.call("create_page", json!({"html":"<input type=file id=f>"}))
        .unwrap();
    assert!(rpc
        .call(
            "set_input_files",
            json!({"selector":"#f","files":[{"artifactId":artifact["id"]}]})
        )
        .is_err());
    rpc.finish();
}

struct ExportServer {
    url: String,
    exports: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    held: std::sync::Arc<std::sync::atomic::AtomicBool>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl ExportServer {
    fn start() -> Self {
        use std::io::Read;
        use std::sync::{
            atomic::{AtomicBool, AtomicUsize, Ordering},
            Arc,
        };
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let exports = Arc::new(AtomicUsize::new(0));
        let count = exports.clone();
        let held = Arc::new(AtomicBool::new(false));
        let held_received = held.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            while !stopped.load(Ordering::Acquire) {
                let (mut socket, _) = match listener.accept() {
                    Ok(socket) => socket,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                        continue;
                    }
                    Err(error) => panic!("{error}"),
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(30)))
                    .unwrap();
                let mut request = Vec::new();
                let mut byte = [0];
                while !request.ends_with(b"\r\n\r\n") {
                    if socket.read(&mut byte).unwrap() == 0 {
                        break;
                    }
                    request.push(byte[0]);
                }
                let request = String::from_utf8_lossy(&request);
                if request.starts_with("GET /held ") {
                    socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=held.bin\r\nContent-Length: 3\r\nConnection: close\r\n\r\n").unwrap();
                    socket.flush().unwrap();
                    held_received.store(true, Ordering::Release);
                    while !stopped.load(Ordering::Acquire) {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                } else if request.starts_with("GET /inline ") {
                    socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/x-inline\r\nContent-Length: 3\r\nConnection: close\r\n\r\n").unwrap();
                    socket.write_all(&[0, 255, 1]).unwrap();
                } else if request.starts_with("GET /redirect ") {
                    socket.write_all(b"HTTP/1.1 302 Found\r\nLocation: /export\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                } else if request.starts_with("GET /broken ") {
                    socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=broken.bin\r\nContent-Length: 5\r\nConnection: close\r\n\r\n12").unwrap();
                } else if request.starts_with("GET /export ") {
                    assert!(
                        request
                            .to_ascii_lowercase()
                            .contains("cookie: auth=one-time"),
                        "{request}"
                    );
                    assert_eq!(
                        count.fetch_add(1, Ordering::AcqRel),
                        0,
                        "one-time export was fetched twice"
                    );
                    socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/x-authenticated\r\nContent-Disposition: attachment; filename=wrong.bin; filename*=UTF-8''..%2F..%2Fsecret.bin\r\nContent-Length: 5\r\nConnection: close\r\n\r\n").unwrap();
                    socket.flush().unwrap();
                    std::thread::sleep(std::time::Duration::from_millis(80));
                    socket.write_all(&[0, 255, 128, 10, 13]).unwrap();
                } else {
                    let html=b"<!doctype html><title>Original Page</title><a id=export href=/redirect target=_blank download>Export</a><script>globalThis.kept={value:7};</script>";
                    write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nSet-Cookie: auth=one-time; Path=/\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",html.len()).unwrap();
                    socket.write_all(html).unwrap();
                }
            }
        });
        Self {
            url,
            exports,
            held,
            stop,
            thread: Some(thread),
        }
    }
}
impl Drop for ExportServer {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        let result = self.thread.take().unwrap().join();
        if !std::thread::panicking() {
            result.unwrap();
        }
    }
}

#[test]
fn stdio_authenticated_attachment_keeps_page_and_never_refetches_export() {
    let server = ExportServer::start();
    let mut rpc = Rpc::open();
    let page = rpc
        .call("create_page", json!({"url":format!("{}/page",server.url)}))
        .unwrap();
    let target = page["target"].clone();
    let armed = rpc.call("download_arm", json!({"target":target})).unwrap();
    rpc.call("click", json!({"target":target,"selector":"#export"}))
        .unwrap();
    let download = rpc
        .call(
            "download_wait",
            json!({"target":target,"downloadId":armed["downloadId"],"timeout_ms":1000}),
        )
        .unwrap();
    assert_eq!(download["name"], "secret.bin");
    assert_eq!(download["mime"], "application/x-authenticated");
    let bytes = rpc
        .call("artifact_read", json!({"id":download["artifactId"]}))
        .unwrap();
    assert_eq!(
        BASE64
            .decode(bytes["bytesBase64"].as_str().unwrap())
            .unwrap(),
        [0, 255, 128, 10, 13]
    );
    assert_eq!(
        rpc.call(
            "evaluate",
            json!({"target":target,"script":"({value:kept.value,title:document.title})"})
        )
        .unwrap(),
        json!({"value":7,"title":"Original Page"})
    );
    assert_eq!(server.exports.load(std::sync::atomic::Ordering::Acquire), 1);
    rpc.call("close_target", json!({"id":target})).unwrap();
    assert!(rpc
        .call("artifact_read", json!({"id":download["artifactId"]}))
        .is_err());
    rpc.finish();
}

#[test]
fn stdio_uploads_and_blob_captures_use_the_actual_child_document() {
    let mut rpc = Rpc::open();
    let page=rpc.call("create_page",json!({"url":"https://frames.test/","html":r#"<input type=file id=f><iframe srcdoc="<input type='file' id='f' onchange='parent.report=[this.files.length,this.files[0].name,event.isTrusted]'>"></iframe>"#})).unwrap();
    let target = page["target"].clone();
    let targets = rpc.call("list_targets", json!({})).unwrap();
    let frame = targets["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["main"] == false)
        .unwrap()["id"]
        .clone();
    rpc.call("set_input_files",json!({"target":target,"frame":frame,"selector":"#f","files":[{"name":"child.txt","bytesBase64":"AP8="}]})).unwrap();
    assert_eq!(rpc.call("evaluate",json!({"target":target,"script":"({rootFiles:document.querySelector('#f').files.length,report})"})).unwrap(),json!({"rootFiles":0,"report":[1,"child.txt",true]}));
    let capture = rpc
        .call("download_arm", json!({"target":target,"frame":frame}))
        .unwrap();
    assert!(rpc
        .call(
            "download_read",
            json!({"target":target,"downloadId":capture["downloadId"]})
        )
        .is_err());
    rpc.call("evaluate",json!({"target":target,"frame":frame,"script":"(()=>{let a=document.createElement('a');a.href=URL.createObjectURL(new Blob([new Uint8Array([128,255])],{type:'application/child'}));a.download='child.bin';document.body.append(a);a.click();return true})()"})).unwrap();
    let download = rpc
        .call(
            "download_wait",
            json!({"target":target,"frame":frame,"downloadId":capture["downloadId"]}),
        )
        .unwrap();
    assert_eq!(download["mime"], "application/child");
    let bytes = rpc
        .call("artifact_read", json!({"id":download["artifactId"]}))
        .unwrap();
    assert_eq!(
        BASE64
            .decode(bytes["bytesBase64"].as_str().unwrap())
            .unwrap(),
        [128, 255]
    );
    rpc.call("evaluate",json!({"target":target,"script":"(()=>{document.querySelector('iframe').remove();return true})()"})).unwrap();
    assert!(rpc
        .call("artifact_read", json!({"id":download["artifactId"]}))
        .is_err());
    rpc.finish();
}

#[test]
fn stdio_revoked_blobs_do_not_fabricate_empty_exports_and_oversize_is_explicit() {
    let mut rpc = Rpc::open();
    rpc.call(
        "create_page",
        json!({"url":"https://limits.test/","html":"<body></body>"}),
    )
    .unwrap();
    let armed = rpc.call("download_arm", json!({})).unwrap();
    rpc.call("evaluate",json!({"script":"(()=>{let a=document.createElement('a');let u=URL.createObjectURL(new Blob(['x']));URL.revokeObjectURL(u);a.href=u;a.download='gone';document.body.append(a);a.click();return true})()"})).unwrap();
    assert_eq!(
        rpc.call("download_read", json!({"downloadId":armed["downloadId"]}))
            .unwrap()["status"],
        "pending"
    );
    assert!(rpc
        .call(
            "download_wait",
            json!({"downloadId":armed["downloadId"],"timeout_ms":100})
        )
        .unwrap_err()
        .contains("timed out"));
    rpc.call("download_delete", json!({"downloadId":armed["downloadId"]}))
        .unwrap();
    assert!(rpc
        .call("download_delete", json!({"downloadId":armed["downloadId"]}))
        .is_err());
    let armed = rpc.call("download_arm", json!({})).unwrap();
    rpc.call("evaluate",json!({"script":"(()=>{let a=document.createElement('a');a.href=URL.createObjectURL(new Blob([new Uint8Array(32*1024*1024+1)]));a.download='too-large';document.body.append(a);a.click();return true})()"})).unwrap();
    assert!(rpc
        .call("download_wait", json!({"downloadId":armed["downloadId"]}))
        .unwrap_err()
        .contains("33554432 bytes"));
    assert_eq!(
        rpc.call("artifact_list", json!({})).unwrap()["artifacts"],
        json!([])
    );
    assert_eq!(rpc.call("evaluate", json!({"script":"2+2"})).unwrap(), 4);
    rpc.finish();
}

#[test]
fn stdio_failed_http_body_never_returns_a_partial_artifact() {
    let server = ExportServer::start();
    let mut rpc = Rpc::open();
    let page = rpc
        .call("create_page", json!({"url":format!("{}/page",server.url)}))
        .unwrap();
    let capture = rpc
        .call("download_arm", json!({"target":page["target"]}))
        .unwrap();
    let _ = rpc.call(
        "evaluate",
        json!({"script":"(()=>{location.href='/broken';return true})()"}),
    );
    let error = rpc
        .call(
            "download_wait",
            json!({"target":page["target"],"downloadId":capture["downloadId"],"timeout_ms":1000}),
        )
        .unwrap_err();
    assert!(
        error.contains("failed") || error.contains("incomplete"),
        "{error}"
    );
    assert_eq!(
        rpc.call("artifact_list", json!({})).unwrap()["artifacts"],
        json!([])
    );
    rpc.finish();
}

#[test]
fn stdio_child_http_download_attribute_preserves_the_page_without_attachment_header() {
    let server = ExportServer::start();
    let mut rpc = Rpc::open();
    let page=rpc.call("create_page",json!({"url":format!("{}/page",server.url),"html":r#"<title>Kept</title><iframe srcdoc="<a id='d' href='/inline' download='child.bin' target='_blank'><span id='child-span'>Export</span></a>"></iframe>"#})).unwrap();
    let target = page["target"].clone();
    let targets = rpc.call("list_targets", json!({})).unwrap();
    let frame = targets["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["main"] == false)
        .unwrap()["id"]
        .clone();
    let armed = rpc
        .call("download_arm", json!({"target":target,"frame":frame}))
        .unwrap();
    rpc.call(
        "click",
        json!({"target":target,"frame":frame,"selector":"#child-span"}),
    )
    .unwrap();
    let download=rpc.call("download_wait",json!({"target":target,"frame":frame,"downloadId":armed["downloadId"],"timeout_ms":1000})).unwrap();
    assert_eq!(download["name"], "child.bin");
    assert_eq!(download["mime"], "application/x-inline");
    let file = rpc
        .call("artifact_read", json!({"id":download["artifactId"]}))
        .unwrap();
    assert_eq!(
        BASE64
            .decode(file["bytesBase64"].as_str().unwrap())
            .unwrap(),
        [0, 255, 1]
    );
    assert_eq!(
        rpc.call(
            "evaluate",
            json!({"target":target,"script":"document.title === 'Kept'"})
        )
        .unwrap(),
        true
    );
    assert_eq!(
        rpc.call("list_targets", json!({})).unwrap()["targets"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    rpc.finish();
}

#[test]
fn stdio_empty_download_burst_retains_first_capture_and_drops_old_exports() {
    let mut rpc = Rpc::open();
    rpc.call(
        "create_page",
        json!({"url":"https://files.test/","html":"<title>Files</title>"}),
    )
    .unwrap();
    let armed = rpc.call("download_arm", json!({})).unwrap();
    rpc.call("evaluate", json!({"script":"(()=>{for(let i=0;i<65;i++){const a=document.createElement('a');a.href=URL.createObjectURL(new Blob([]));a.download='empty-'+i;a.click()}return true})()"})).unwrap();
    let result = rpc
        .call("download_read", json!({"downloadId":armed["downloadId"]}))
        .unwrap();
    assert_eq!(result["status"], "complete");
    assert_eq!(result["name"], "empty-0");
    assert_eq!(result["size"], 0);
    let file = rpc
        .call("artifact_read", json!({"id":result["artifactId"]}))
        .unwrap();
    assert_eq!(file["bytesBase64"], "");
    let next = rpc.call("download_arm", json!({})).unwrap();
    assert_eq!(
        rpc.call("download_read", json!({"downloadId":next["downloadId"]}))
            .unwrap()["status"],
        "pending"
    );
    rpc.finish();
}

#[test]
fn stdio_upload_bytes_ignore_guest_file_iterators_and_report_event_constructor_failure() {
    let mut rpc = Rpc::open();
    rpc.call(
        "create_page",
        json!({"url":"https://files.test/","html":"<input id=f type=file>"}),
    )
    .unwrap();
    rpc.call("evaluate",json!({"script":"(()=>{globalThis.savedString=String;globalThis.savedNumber=Number;const iterator=Array.prototype[Symbol.iterator],Bytes=Uint8Array;Array.prototype[Symbol.iterator]=function(){if(this[0]?.name||this[0] instanceof Bytes)throw new Error('guest file iterator');return iterator.call(this)};globalThis.String=()=>{throw new Error('guest String')};globalThis.Number=()=>{throw new Error('guest Number')};globalThis.Uint8Array=class{constructor(){throw new Error('guest Uint8Array')}};return true})()"})).unwrap();
    let files = json!({"selector":"#f","files":[{"name":"exact.bin","mime":"application/x-exact","bytesBase64":"AP+A"}]});
    // The dependency's Event constructor still consults the realm's String.
    assert!(rpc
        .call("set_input_files", files.clone())
        .unwrap_err()
        .contains("guest String"));
    rpc.call("evaluate",json!({"script":"(()=>{globalThis.String=savedString;globalThis.Number=savedNumber;return true})()"})).unwrap();
    rpc.call("set_input_files", files).unwrap();
    let file=rpc.call("evaluate",json!({"script":"(async()=>{const f=document.querySelector('#f').files[0];const v=new DataView(await f.arrayBuffer());return {name:f.name,mime:f.type,bytes:Array.from({length:v.byteLength},(_,i)=>v.getUint8(i))}})()"})).unwrap();
    assert_eq!(file["name"], "exact.bin");
    assert_eq!(file["mime"], "application/x-exact");
    assert_eq!(file["bytes"], json!([0, 255, 128]));
    rpc.finish();
}

#[test]
fn stdio_named_files_stay_isolated_and_snapshot_reads_prune_retired_downloads() {
    let mut rpc = Rpc::open();
    let mut first_target = Value::Null;
    for name in ["one", "two"] {
        rpc.call("session_create", json!({"name":name})).unwrap();
        let page = rpc.call(
            "create_page",
            json!({"session_name":name,"url":"https://same.test/","html":"<input id=f type=file>"}),
        )
        .unwrap();
        if name == "one" {
            first_target = page["target"].clone();
        }
    }
    let upload = rpc
        .call(
            "artifact_create",
            json!({"session_name":"one","name":"owned.bin","bytesBase64":"AP8="}),
        )
        .unwrap();
    assert!(rpc
        .call(
            "set_input_files",
            json!({"session_name":"two","selector":"#f","files":[{"artifactId":upload["id"]}]})
        )
        .unwrap_err()
        .contains("unknown artifact"));
    rpc.call(
        "set_input_files",
        json!({"session_name":"one","selector":"#f","files":[{"artifactId":upload["id"]}]}),
    )
    .unwrap();
    let armed = rpc
        .call("download_arm", json!({"session_name":"one"}))
        .unwrap();
    let png = BASE64.encode(include_bytes!("../src/fixtures/snapshot-red.png"));
    let script = format!("(()=>{{const bytes=Uint8Array.from(atob({}),c=>c.charCodeAt(0));const a=document.createElement('a');a.href=URL.createObjectURL(new Blob([bytes],{{type:'image/png'}}));a.download='owned.png';a.click();return true}})()",json!(png));
    rpc.call("evaluate", json!({"session_name":"one","script":script}))
        .unwrap();
    let download = rpc
        .call(
            "download_wait",
            json!({"session_name":"one","downloadId":armed["downloadId"]}),
        )
        .unwrap();
    rpc.call(
        "close_target",
        json!({"session_name":"one","id":first_target}),
    )
    .unwrap();
    let error=rpc.call("snapshot_compare",json!({"session_name":"one","before":download["artifactId"],"after":download["artifactId"]})).unwrap_err();
    assert!(error.contains("unknown artifact"), "{error}");
    assert_eq!(
        rpc.call(
            "evaluate",
            json!({"session_name":"two","script":"document.querySelector('#f').files.length"})
        )
        .unwrap(),
        0
    );
    rpc.finish();
}

#[test]
fn stdio_arm_rejects_started_navigation_and_eof_releases_held_response() {
    let server = ExportServer::start();
    let mut rpc = Rpc::open();
    rpc.call(
        "create_page",
        json!({"url":format!("{}/page",server.url),"html":"<title>Kept</title>"}),
    )
    .unwrap();
    rpc.call("evaluate",json!({"script":format!("(()=>{{location.href={};return true}})()",json!(format!("{}/held",server.url)))})).unwrap();
    let error = rpc.call("download_arm", json!({})).unwrap_err();
    assert!(error.contains("navigation is already pending"), "{error}");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !server.held.load(std::sync::atomic::Ordering::Acquire) {
        assert!(
            std::time::Instant::now() < deadline,
            "native HTTP request never reached held fixture"
        );
        rpc.call("evaluate", json!({"script":"true"})).unwrap();
    }
    assert!(rpc
        .call("download_arm", json!({}))
        .unwrap_err()
        .contains("navigation is already pending"));
    rpc.finish();
}

#[test]
fn stdio_foreign_page_cannot_consume_or_destroy_an_armed_download() {
    let mut rpc = Rpc::open();
    let page = rpc
        .call(
            "create_page",
            json!({"url":"https://files.test/","html":"<title>Root</title>"}),
        )
        .unwrap();
    let root = page["target"].clone();
    rpc.call(
        "evaluate",
        json!({"target":root,"script":"(()=>{window.open('about:blank','other');return true})()"}),
    )
    .unwrap();
    let targets = rpc.call("list_targets", json!({})).unwrap();
    let other = targets["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|target| target["id"] != root)
        .unwrap()["id"]
        .clone();
    let armed = rpc.call("download_arm", json!({"target":root})).unwrap();
    assert!(rpc
        .call(
            "download_read",
            json!({"target":"missing-page","downloadId":armed["downloadId"]})
        )
        .is_err());
    let error = rpc
        .call(
            "download_read",
            json!({"target":other,"downloadId":armed["downloadId"]}),
        )
        .unwrap_err();
    assert!(error.contains("another target"), "{error}");
    assert_eq!(
        rpc.call(
            "download_read",
            json!({"target":root,"downloadId":armed["downloadId"]})
        )
        .unwrap()["status"],
        "pending"
    );
    rpc.call("evaluate",json!({"target":root,"script":"(()=>{const a=document.createElement('a');a.href=URL.createObjectURL(new Blob([new Uint8Array([8])]));a.download='real.bin';a.click();return true})()"})).unwrap();
    let download = rpc
        .call(
            "download_wait",
            json!({"target":root,"downloadId":armed["downloadId"]}),
        )
        .unwrap();
    assert_eq!(
        rpc.call("artifact_read", json!({"id":download["artifactId"]}))
            .unwrap()["bytesBase64"],
        "CA=="
    );
    let armed = rpc.call("download_arm", json!({"target":other})).unwrap();
    assert_eq!(
        rpc.call(
            "download_read",
            json!({"target":other,"downloadId":armed["downloadId"]})
        )
        .unwrap()["status"],
        "pending"
    );
    rpc.call("evaluate",json!({"target":other,"script":"(()=>{const a=document.createElement('a');a.href=URL.createObjectURL(new Blob([new Uint8Array([9])]));a.download='popup.bin';a.click();return true})()"})).unwrap();
    let download = rpc
        .call(
            "download_wait",
            json!({"target":other,"downloadId":armed["downloadId"]}),
        )
        .unwrap();
    assert_eq!(
        rpc.call("artifact_read", json!({"id":download["artifactId"]}))
            .unwrap()["bytesBase64"],
        "CQ=="
    );
    rpc.finish();
}

#[test]
fn stdio_navigation_during_download_wait_retires_the_original_capture() {
    let server = ExportServer::start();
    let mut rpc = Rpc::open();
    let page = rpc
        .call(
            "create_page",
            json!({"url":format!("{}/page",server.url),"html":"<title>Before</title>"}),
        )
        .unwrap();
    let target = page["target"].clone();
    let armed = rpc.call("download_arm", json!({"target":target})).unwrap();
    rpc.call(
        "evaluate",
        json!({"target":target,"script":"(()=>{location.href='/next';return true})()"}),
    )
    .unwrap();
    let error = rpc
        .call(
            "download_wait",
            json!({"target":target,"downloadId":armed["downloadId"],"timeout_ms":5000}),
        )
        .unwrap_err();
    assert!(error.contains("another target or document"), "{error}");
    assert_eq!(
        rpc.call(
            "evaluate",
            json!({"target":target,"script":"document.title==='Original Page'"})
        )
        .unwrap(),
        true
    );
    assert!(rpc
        .call("download_delete", json!({"downloadId":armed["downloadId"]}))
        .unwrap_err()
        .contains("unknown download"));
    assert_eq!(
        rpc.call("artifact_list", json!({})).unwrap()["artifacts"],
        json!([])
    );
    rpc.finish();
}

#[test]
fn stdio_cross_origin_download_attribute_performs_normal_navigation() {
    let server = ExportServer::start();
    let mut rpc = Rpc::open();
    let page = rpc.call("create_page", json!({"url":"https://files.test/","html":format!("<a id=link href='{}/next' download='must-not-export.html'>Next</a>", server.url)})).unwrap();
    let target = page["target"].clone();
    let armed = rpc.call("download_arm", json!({"target":target})).unwrap();
    rpc.call("click", json!({"target":target,"selector":"#link"}))
        .unwrap();
    let error = rpc
        .call(
            "download_wait",
            json!({"target":target,"downloadId":armed["downloadId"],"timeout_ms":5000}),
        )
        .unwrap_err();
    assert!(
        error.contains("another target or document") || error.contains("unknown download capture"),
        "{error}"
    );
    assert_eq!(
        rpc.call(
            "evaluate",
            json!({"target":target,"script":"({title:document.title,url:location.href})"})
        )
        .unwrap(),
        json!({"title":"Original Page","url":format!("{}/next",server.url)})
    );
    assert_eq!(
        rpc.call("artifact_list", json!({})).unwrap(),
        json!({"artifacts": []})
    );
    rpc.finish();
}

#[test]
fn stdio_completed_download_survives_full_artifact_store() {
    let mut rpc = Rpc::open();
    let page = rpc
        .call(
            "create_page",
            json!({"url":"https://files.test/","html":"<title>Files</title>"}),
        )
        .unwrap();
    let target = page["target"].clone();
    let mut ids = Vec::new();
    for _ in 0..256 {
        ids.push(
            rpc.call("artifact_create", json!({"name":"empty","bytesBase64":""}))
                .unwrap()["id"]
                .clone(),
        );
    }
    let capture = rpc.call("download_arm", json!({"target":target})).unwrap();
    rpc.call("evaluate", json!({"target":target,"script":"(()=>{const a=document.createElement('a');a.href=URL.createObjectURL(new Blob([new Uint8Array([0,255,1])]));a.download='export.bin';a.click();return true})()"})).unwrap();
    let args = json!({"target":target,"downloadId":capture["downloadId"],"timeout_ms":1000});
    assert!(rpc
        .call("download_wait", args.clone())
        .unwrap_err()
        .contains("artifact count cap"));
    rpc.call("artifact_delete", json!({"id":ids[0]})).unwrap();
    let download = rpc.call("download_wait", args).unwrap();
    let file = rpc
        .call("artifact_read", json!({"id":download["artifactId"]}))
        .unwrap();
    assert_eq!(
        BASE64
            .decode(file["bytesBase64"].as_str().unwrap())
            .unwrap(),
        [0, 255, 1]
    );
    rpc.finish();
}
