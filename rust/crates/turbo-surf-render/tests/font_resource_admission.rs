//! Used fonts must not wait for unrelated image completion.
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use turbo_surf_render::PageSession;

const PNG: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 4, 0,
    0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 252, 255, 31, 0, 3, 3, 2, 0,
    239, 191, 225, 228, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];
const SHEET: &[u8] = b"@font-face{font-family:Admission;src:url('/font.woff2') format('woff2')}.used{font-family:Admission}";

struct State {
    used: bool,
    classic: bool,
    late: bool,
    script: tokio::sync::watch::Sender<bool>,
    font_before_classic: AtomicBool,
    parsed: tokio::sync::watch::Sender<bool>,
    image: tokio::sync::watch::Sender<bool>,
    font_before_image: AtomicBool,
    font_requests: AtomicUsize,
}

async fn ready(mut signal: tokio::sync::watch::Receiver<bool>) {
    while !*signal.borrow_and_update() {
        signal.changed().await.unwrap();
    }
}

async fn request_path(socket: &mut tokio::net::TcpStream) -> String {
    let mut bytes = Vec::new();
    while !bytes.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
        let mut buffer = [0; 1024];
        let count = socket.read(&mut buffer).await.unwrap();
        assert!(count > 0);
        bytes.extend_from_slice(&buffer[..count]);
        assert!(bytes.len() < 16384);
    }
    String::from_utf8(bytes)
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .into()
}

async fn respond(mut socket: tokio::net::TcpStream, state: Arc<State>) {
    let path = request_path(&mut socket).await;
    let (kind, body) = match path.as_str() {
        "/font.css" | "/dependency.css" => {
            if state.late {
                ready(state.parsed.subscribe()).await;
            }
            (
                "text/css",
                if path == "/dependency.css" {
                    b"p{color:green}".to_vec()
                } else {
                    SHEET.to_vec()
                },
            )
        }
        "/image.png" => {
            ready(state.image.subscribe()).await;
            ("image/png", PNG.to_vec())
        }
        "/parsed" => {
            state.parsed.send_replace(true);
            if !state.used {
                state.image.send_replace(true);
            }
            ("text/plain", b"parsed".to_vec())
        }
        "/blocked.js" => {
            ready(state.script.subscribe()).await;
            (
                "text/javascript",
                b"globalThis.classicExecuted=true;document.getElementById('target')?.classList.remove('used')".to_vec(),
            )
        }
        "/sheet-ready" => {
            state.script.send_replace(true);
            ("text/plain", b"sheet".to_vec())
        }
        "/font.woff2" => {
            if state.classic {
                state
                    .font_before_classic
                    .store(!*state.script.borrow(), Ordering::SeqCst);
            }
            state.font_requests.fetch_add(1, Ordering::SeqCst);
            state
                .font_before_image
                .store(!*state.image.borrow(), Ordering::SeqCst);
            state.image.send_replace(true);
            let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
                "../../../harness/detection/fixtures/fonts/ibm-plex-mono/IBMPlexMono-Regular.woff2",
            );
            ("font/woff2", std::fs::read(file).unwrap())
        }
        _ => panic!("unexpected request {path}"),
    };
    let head = format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",body.len());
    socket.write_all(head.as_bytes()).await.unwrap();
    socket.write_all(&body).await.unwrap();
}

async fn check(used: bool, late: bool, classic: bool, import: bool, change: &str) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let state = Arc::new(State {
        used,
        late,
        classic,
        script: tokio::sync::watch::channel(false).0,
        font_before_classic: AtomicBool::new(false),
        parsed: tokio::sync::watch::channel(false).0,
        image: tokio::sync::watch::channel(false).0,
        font_before_image: AtomicBool::new(false),
        font_requests: AtomicUsize::new(0),
    });
    let server_state = state.clone();
    let server = tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            tokio::spawn(respond(socket, server_state.clone()));
        }
    });
    let initial_class = if used && change.is_empty() || change == "classic" {
        "used"
    } else {
        ""
    };
    let use_font = "document.getElementById('target').className='used';";
    let dcl = if change == "dcl" { use_font } else { "" };
    let load = if change == "load" { use_font } else { "" };
    let sheet = if import {
        format!(
            "<style>@import url('/dependency.css');{}</style>",
            std::str::from_utf8(SHEET).unwrap()
        )
    } else {
        format!("<link rel=stylesheet href=/font.css onload=\"{load}fetch('/sheet-ready')\">")
    };
    let blocking = if classic {
        "<script src=/blocked.js></script>"
    } else {
        ""
    };
    let html = format!("<!doctype html><script>document.addEventListener('DOMContentLoaded',()=>{{{dcl}fetch('/parsed')}});addEventListener('load',()=>globalThis.fontDocumentLoaded=true)</script>{sheet}<p id=target class='{initial_class}'>font</p>{blocking}<img src=/image.png>");
    let opening = PageSession::open(&html, &base, "", "", 10000);
    tokio::pin!(opening);
    let (mut page, completed) =
        match tokio::time::timeout(std::time::Duration::from_secs(2), &mut opening).await {
            Ok(page) => (page.unwrap(), true),
            Err(_) => {
                state.image.send_replace(true);
                (opening.await.unwrap(), false)
            }
        };
    assert_eq!(
        page.eval_json_expression("fontDocumentLoaded")
            .await
            .unwrap(),
        "true"
    );
    let status = page
        .eval_json_expression("[...document.fonts].map(face=>face.status)")
        .await
        .unwrap();
    page.close();
    server.abort();
    assert!(
        completed,
        "font admission waited for unrelated image completion: status={status}, requests={}",
        state.font_requests.load(Ordering::SeqCst)
    );
    assert_eq!(
        state.font_requests.load(Ordering::SeqCst),
        usize::from(used)
    );
    assert_eq!(state.font_before_image.load(Ordering::SeqCst), used);
    assert!(!state.font_before_classic.load(Ordering::SeqCst));
    assert_eq!(
        status,
        if used {
            "[\"loaded\"]"
        } else {
            "[\"unloaded\"]"
        }
    );
}

#[tokio::test(flavor = "current_thread")]
async fn used_font_starts_when_late_stylesheet_applies_while_image_is_held() {
    check(true, true, false, false, "").await;
}

#[tokio::test(flavor = "current_thread")]
async fn unused_font_stays_lazy_after_late_stylesheet_and_document_load() {
    check(false, true, false, false, "").await;
}

#[tokio::test(flavor = "current_thread")]
async fn stylesheet_import_completion_releases_used_font_before_unrelated_image() {
    check(true, true, false, true, "").await;
}

#[tokio::test(flavor = "current_thread")]
async fn early_stylesheet_waits_for_parser_interactive_before_font_discovery() {
    check(false, false, true, false, "classic").await;
}

#[tokio::test(flavor = "current_thread")]
async fn exact_font_readiness_source_covers_native_generation_and_style_ownership() {
    use deno_core::{InspectorSessionKind, JsRuntime, JsRuntimeInspector, RuntimeOptions};
    use std::{cell::RefCell, rc::Rc};
    const SOURCE: &str = include_str!("../src/font_resource_readiness.js");
    let mut runtime = JsRuntime::new(RuntimeOptions {
        inspector: true,
        ..Default::default()
    });
    let messages = Rc::new(RefCell::new(Vec::<serde_json::Value>::new()));
    let captured = messages.clone();
    let mut session = JsRuntimeInspector::create_local_session(
        runtime.inspector(),
        Box::new(move |message| {
            captured
                .borrow_mut()
                .push(serde_json::from_str(&message.content).unwrap())
        }),
        InspectorSessionKind::NonBlocking {
            wait_for_disconnect: false,
        },
    );
    session.post_message(1, "Profiler.enable", None::<serde_json::Value>);
    session.post_message(
        2,
        "Profiler.startPreciseCoverage",
        Some(serde_json::json!({"callCount":true,"detailed":true})),
    );
    runtime.execute_script("font_readiness_setup.js", r#"
      globalThis.__documentRuntimeState={readyState:"loading"};
      globalThis.__document={};globalThis.active=true;
      globalThis.ops={op_window_active(){return active}};
      globalThis.__resourceSetConstructor=Set;globalThis.__intrinsicApply=Reflect.apply;
      globalThis.__intrinsicSetAdd=Set.prototype.add;globalThis.__intrinsicSetDelete=Set.prototype.delete;
      globalThis.__setSize=value=>value.size;
      globalThis.__initialDynamicScriptGate=Promise.resolve();
      globalThis.__resourceThen=Function.prototype.call.bind(Promise.prototype.then);
      globalThis.updates=0;globalThis.tracked=[];
      globalThis.__G={fontStyleUpdate(){updates++;return[Promise.resolve(),Promise.resolve()]}};
      globalThis.__trackResource=load=>{tracked.push(load);return load};
    "#).unwrap();
    runtime
        .execute_script("font_resource_readiness.js", SOURCE)
        .unwrap();
    runtime.execute_script("font_readiness_contract.js",r#"
      function check(value,message){if(!value)throw Error(message)}
      active=false;__fontResourceStyleChanged();check(updates===0,"retired owner must not reenter font discovery");
      active=true;__fontResourceStyleChanged();check(updates===0,"loading document must wait");
      __documentRuntimeState.readyState="interactive";__fontLoadResources();
      check(updates===1&&tracked.length===2,"interactive styles must start and track loads");
      __fontLoadResources();check(updates===1,"clean styles must not repeat");
      __fontResourceStyleChanged();check(updates===2&&tracked.length===4,"late style must rearm admission");
      __G.fontStyleUpdate=undefined;__fontResourceStyleChanged();check(updates===2,"missing host hook must remain inert");
      __G.fontStyleUpdate=()=>{updates++;return[]};__documentRuntimeState.readyState="complete";
      __fontResourceStyleChanged();check(updates===3&&tracked.length===4,"unused faces must add no load work");
      __G.fontStyleUpdate=()=>{updates++;return[Promise.resolve()]};
      globalThis.releaseStyle=null;
      const style=new Promise(resolve=>releaseStyle=resolve);
      check(__trackStyleResource(style)===style,"style tracking preserves the original promise");
      __fontResourceStyleChanged();check(updates===3,"pending stylesheet must block style update");
      __fontResourceInputsChanged();__fontResourceInputsChanged();releaseStyle();
    "#).unwrap();
    runtime.run_event_loop(Default::default()).await.unwrap();
    runtime
        .execute_script(
            "font_readiness_settled.js",
            r#"
      check(updates===4,"style completion admits fonts exactly once");
      __fontResourceInputsChanged();__fontResourceInputsChanged();
    "#,
        )
        .unwrap();
    runtime.run_event_loop(Default::default()).await.unwrap();
    runtime
        .execute_script(
            "font_readiness_generation.js",
            r#"
      check(updates===5,"mutations coalesce into one native checkpoint");
      globalThis.releaseObsolete=null;
      const old=new Promise(resolve=>releaseObsolete=resolve);
      __trackStyleResource(old);__fontResourceInputsChanged();
      __resetFontReadiness();releaseObsolete();
    "#,
        )
        .unwrap();
    runtime.run_event_loop(Default::default()).await.unwrap();
    runtime
        .execute_script(
            "font_readiness_replacement.js",
            r#"
      check(updates===5,"old style and queued turn cannot rearm a replacement document");
      __fontLoadResources();check(updates===6,"replacement gets its own fresh style update");
      globalThis.rejectStyle=null;
      const failed=new Promise((resolve,reject)=>rejectStyle=reject);
      __trackStyleResource(failed);__fontResourceStyleChanged();
      check(updates===6,"pending failed style still blocks until completion");
      rejectStyle(Error("native-style-failure"));
    "#,
        )
        .unwrap();
    runtime.run_event_loop(Default::default()).await.unwrap();
    runtime
        .execute_script(
            "font_readiness_failed.js",
            r#"
      check(updates===7,"failed style releases only its own generation");
    "#,
        )
        .unwrap();
    session.post_message(3, "Profiler.takePreciseCoverage", None::<serde_json::Value>);
    let messages = messages.borrow();
    let response = messages.iter().find(|value| value["id"] == 3).unwrap();
    let script = response["result"]["result"]
        .as_array()
        .unwrap()
        .iter()
        .find(|value| value["url"] == "font_resource_readiness.js")
        .unwrap();
    for function in script["functions"].as_array().unwrap() {
        for range in function["ranges"].as_array().unwrap() {
            assert!(
                range["count"].as_u64().unwrap() > 0,
                "uncovered exact-source block: {range}"
            );
        }
    }
    if let Some(path) = std::env::var_os("TURBO_SURF_FONT_READINESS_COVERAGE") {
        std::fs::write(path, serde_json::to_vec_pretty(script).unwrap()).unwrap();
    }
}

#[tokio::test(flavor = "current_thread")]
async fn font_usage_enabled_by_dom_content_loaded_is_admitted_before_image() {
    check(true, false, true, false, "dcl").await;
}

#[tokio::test(flavor = "current_thread")]
async fn font_usage_enabled_by_link_load_is_admitted_before_image() {
    check(true, true, false, false, "load").await;
}

fn font_bytes() -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "../../../harness/detection/fixtures/fonts/ibm-plex-mono/IBMPlexMono-Regular.woff2",
        ),
    )
    .unwrap()
}

async fn reply(socket: &mut tokio::net::TcpStream, kind: &str, body: &[u8]) {
    let head = format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",body.len());
    if socket.write_all(head.as_bytes()).await.is_ok() {
        let _ = socket.write_all(body).await;
    }
}

#[tokio::test(flavor = "current_thread")]
async fn set_content_does_not_inherit_pending_styles_or_old_font_admission() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let old_seen = tokio::sync::watch::channel(false).0;
    let old_release = tokio::sync::watch::channel(false).0;
    let new_before_old = Arc::new(AtomicBool::new(false));
    let old_fonts = Arc::new(AtomicUsize::new(0));
    let released = old_release.clone();
    let observed = old_seen.clone();
    let admitted = new_before_old.clone();
    let forbidden = old_fonts.clone();
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let seen = old_seen.clone();
            let release = old_release.clone();
            let admitted = admitted.clone();
            let forbidden = forbidden.clone();
            tokio::spawn(async move {
                match request_path(&mut socket).await.as_str() {
                    "/old.css" => {
                        seen.send_replace(true);
                        ready(release.subscribe()).await;
                        reply(
                            &mut socket,
                            "text/css",
                            b"@font-face{font-family:Old;src:url('/old.woff2')}p{font-family:Old}",
                        )
                        .await;
                    }
                    "/new.woff2" => {
                        admitted.store(!*release.borrow(), Ordering::SeqCst);
                        release.send_replace(true);
                        reply(&mut socket, "font/woff2", &font_bytes()).await;
                    }
                    "/old.woff2" => {
                        forbidden.fetch_add(1, Ordering::SeqCst);
                        reply(&mut socket, "font/woff2", &font_bytes()).await;
                    }
                    path => panic!("unexpected replacement request {path}"),
                }
            });
        }
    });
    let mut page = PageSession::open("<p>old document</p>", &base, "", "", 10000)
        .await
        .unwrap();
    page.eval_expression("const sheet=document.createElement('link');sheet.rel='stylesheet';sheet.href='/old.css';document.head.append(sheet);void 0").await.unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(3),
        ready(observed.subscribe()),
    )
    .await
    .unwrap();
    let completed = {
        let changing=page.set_content("<!doctype html><style>@font-face{font-family:Replacement;src:url('/new.woff2')}p{font-family:Replacement}</style><p>new document</p>","load",Some(10000));
        tokio::pin!(changing);
        let completed =
            match tokio::time::timeout(std::time::Duration::from_secs(3), &mut changing).await {
                Ok(result) => {
                    result.unwrap();
                    true
                }
                Err(_) => {
                    released.send_replace(true);
                    changing.await.unwrap();
                    false
                }
            };
        completed
    };
    assert_eq!(
        page.eval_json_expression(
            "document.readyState==='complete' && document.body.textContent==='new document'"
        )
        .await
        .unwrap(),
        "true"
    );
    assert_eq!(
        page.eval_json_expression("[...document.fonts].map(face=>face.status)")
            .await
            .unwrap(),
        "[\"loaded\"]"
    );
    page.close();
    server.abort();
    assert!(completed && new_before_old.load(Ordering::SeqCst));
    assert_eq!(old_fonts.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "current_thread")]
async fn retired_frame_stylesheet_completion_does_not_admit_fonts() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let seen = tokio::sync::watch::channel(false).0;
    let release = tokio::sync::watch::channel(false).0;
    let requests = Arc::new(AtomicUsize::new(0));
    let observed = seen.clone();
    let released = release.clone();
    let font_requests = requests.clone();
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let seen = seen.clone();
            let release = release.clone();
            let requests = requests.clone();
            tokio::spawn(async move {
                match request_path(&mut socket).await.as_str() {
                    "/retired.css" => {
                        seen.send_replace(true);
                        ready(release.subscribe()).await;
                        reply(&mut socket,"text/css",b"@font-face{font-family:Retired;src:url('/retired.woff2')}p{font-family:Retired}").await;
                    }
                    "/retired.woff2" => {
                        requests.fetch_add(1, Ordering::SeqCst);
                        reply(&mut socket, "font/woff2", &font_bytes()).await;
                    }
                    path => panic!("unexpected retired-frame request {path}"),
                }
            });
        }
    });
    let mut page = PageSession::open(
        "<iframe srcdoc='<p>child</p>'></iframe>",
        &base,
        "",
        "",
        10000,
    )
    .await
    .unwrap();
    page.eval_expression("const child=document.querySelector('iframe').contentDocument;const link=child.createElement('link');link.rel='stylesheet';link.href='/retired.css';child.head.append(link);void 0").await.unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(3),
        ready(observed.subscribe()),
    )
    .await
    .unwrap();
    page.eval_expression("document.querySelector('iframe').remove();void 0")
        .await
        .unwrap();
    released.send_replace(true);
    page.eval("").await.unwrap();
    assert_eq!(font_requests.load(Ordering::SeqCst), 0);
    assert_eq!(
        page.eval_json_expression("document.querySelector('iframe')===null")
            .await
            .unwrap(),
        "true"
    );
    page.close();
    server.abort();
}
