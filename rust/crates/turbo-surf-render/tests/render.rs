//! Render-tier integration tests. These drive deno_core (which boots V8 its own
//! way), so they live in a SEPARATE test binary from the lib unit tests, keeping
//! each V8 platform initialization in its own process (the binding's standalone-V8
//! tests run in the turbo-dom-browser-env crate).

use turbo_surf_render::{
    render_html, render_html_async, render_hydrate, render_hydrate_with_budget, render_page,
    render_page_pooled, render_page_with_budget, run_engine_with_dom, run_with_dom, PageSession,
    DEFAULT_RENDER_BUDGET_MS, SCRIPT_BOUNDARY,
};

#[test]
fn page_diagnostics_use_stderr_and_preserve_stdio_protocol_output() {
    const CHILD: &str = "TURBO_SURF_DIAGNOSTIC_STREAM_CHILD";
    if std::env::var_os(CHILD).is_some() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(render_hydrate(
                "<body><script>console.log('surf-console-stream-marker');setTimeout(()=>{throw Error('surf-timer-stream-marker')},0);throw Error('surf-script-stream-marker')</script></body>",
                "https://example.test/",
            ))
            .unwrap();
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "page_diagnostics_use_stderr_and_preserve_stdio_protocol_output",
        ])
        .env(CHILD, "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    for marker in [
        "surf-console-stream-marker",
        "surf-script-stream-marker",
        "surf-timer-stream-marker",
    ] {
        assert!(
            !stdout.contains(marker),
            "page output corrupted stdout: {stdout}"
        );
        assert!(
            stderr.contains(marker),
            "missing stderr diagnostic {marker}: {stderr}"
        );
    }
}

#[tokio::test]
async fn deferred_classics_download_concurrently_and_execute_in_document_order() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = Arc::new(AtomicUsize::new(0));
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let counters = (requests.clone(), active.clone(), peak.clone());
    let server = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let (requests, active, peak) = counters.clone();
            tokio::spawn(async move {
                let mut buffer = [0; 4096];
                let count = stream.read(&mut buffer).await.unwrap();
                let request = String::from_utf8_lossy(&buffer[..count]);
                let path = request.split_whitespace().nth(1).unwrap();
                let index: usize = path.trim_matches('/').parse().unwrap();
                requests.fetch_add(1, Ordering::SeqCst);
                peak.fetch_max(active.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                // A barrier measures overlap without asserting wall-clock performance.
                let _ = tokio::time::timeout(std::time::Duration::from_millis(500), async {
                    while requests.load(Ordering::SeqCst) < 3 {
                        tokio::task::yield_now().await;
                    }
                })
                .await;
                tokio::time::sleep(std::time::Duration::from_millis((2 - index) as u64 * 20)).await;
                let body =
                    format!("order.push({index});document.body.dataset.order=order.join(',');");
                let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/javascript\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                stream.write_all(response.as_bytes()).await.unwrap();
                active.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    let html = render_hydrate(
        "<head><script>window.order=[]</script><script defer src=/0></script><script defer src=/1></script><script defer src=/2></script></head><body></body>",
        &format!("http://127.0.0.1:{port}/"),
    )
    .await
    .unwrap();
    server.abort();
    assert!(html.contains("data-order=\"0,1,2\""), "{html}");
    assert_eq!(requests.load(Ordering::SeqCst), 3);
    assert_eq!(
        peak.load(Ordering::SeqCst),
        3,
        "deferred downloads must overlap"
    );
}

#[tokio::test]
async fn idle_scalar_evaluations_do_not_scan_the_dom_signature() {
    let mut session = PageSession::open(
        &format!("<body>{}</body>", "<input value=abc>".repeat(5000)),
        "https://example.test/",
        "",
        "",
        DEFAULT_RENDER_BUDGET_MS,
    )
    .await
    .unwrap();
    session
        .eval_engine("const original=__tsNs.domSig;globalThis.signatureScans=0;__tsNs.domSig=()=>{signatureScans++;return original()};")
        .await
        .unwrap();
    session
        .eval("signatureScans=0;globalThis.__RESULT=42")
        .await
        .unwrap();
    assert_eq!(
        session
            .eval_expression("String(signatureScans)")
            .await
            .unwrap(),
        "0",
        "genuinely idle evaluations do not need a settling heuristic"
    );
    session
        .eval("setTimeout(()=>{document.querySelector('input').value='updated'},0)")
        .await
        .unwrap();
    assert_eq!(
        session
            .eval_expression("document.querySelector('input').value")
            .await
            .unwrap(),
        "updated",
        "pending timer work still settles before returning"
    );
}

// The deno_core `Deno` global must NOT leak to page scope — `'Deno' in window` /
// `typeof window.Deno` is the single most-checked browserless/electron tell. Bootstrap
// captures the op table into closures then deletes the global. This also exercises the
// REUSED-isolate path (run_with_dom re-runs bootstrap after the delete), so it verifies
// the Symbol-stash recovery keeps ops working across re-bootstrap. Runs twice to hit reuse.
#[test]
fn deno_global_is_deleted_from_page_scope() {
    for _ in 0..2 {
        let out = run_with_dom(
            "<body></body>",
            "JSON.stringify({\
               t: typeof globalThis.Deno,\
               inWin: ('Deno' in globalThis),\
               ownName: Object.getOwnPropertyNames(globalThis).includes('Deno'),\
               clockOk: (typeof performance.now() === 'number' && performance.now() > 0),\
             })",
        )
        .unwrap();
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["t"], "undefined", "typeof Deno must be undefined: {v}");
        assert_eq!(v["inWin"], false, "'Deno' in window must be false: {v}");
        assert_eq!(
            v["ownName"], false,
            "Deno absent from getOwnPropertyNames: {v}"
        );
        // Ops still work after the delete (clock reads through the captured op ref).
        assert_eq!(
            v["clockOk"], true,
            "performance.now (op_now_perf) works post-delete: {v}"
        );
    }
}

// Real sites that ship WASM (fonts, image codecs, crypto, analytics) call
// `WebAssembly.instantiateStreaming` / `compileStreaming`. Without a JS handler
// registered via `Deno.core.setWasmStreamingCallback`, deno_core panics the
// render process: "wasm streaming callback invoked before the JS handler was
// set" (turbo-surf#247). The bootstrap must install the handler before any
// page script can run.
#[test]
fn wasm_streaming_is_wired_up_before_page_scripts() {
    let out = run_with_dom(
        "<body></body>",
        "(() => {\
            try {\
              const bytes = new Uint8Array([0,0x61,0x73,0x6d,1,0,0,0]);\
              const response = new Response(bytes, { headers: { 'Content-Type': 'application/wasm' } });\
              const promise = WebAssembly.instantiateStreaming(Promise.resolve(response));\
              return JSON.stringify({ isPromise: promise instanceof Promise });\
            } catch (e) {\
              return JSON.stringify({ err: String(e && e.message || e) });\
            }\
          })()",
    )
    .expect("WebAssembly.instantiateStreaming must not panic the render process");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert!(
        v.get("err").is_none(),
        "instantiateStreaming threw: {v} — the JS wasm-streaming handler is not installed"
    );
    assert_eq!(
        v["isPromise"], true,
        "instantiateStreaming must return a Promise: {v}"
    );
}

// window.addEventListener/removeEventListener/dispatchEvent must be INHERITED (from
// EventTarget.prototype via Window.prototype), NOT window own-props — real Chrome:
// window.hasOwnProperty('addEventListener') === false. They must still work + be native-shaped.
#[test]
fn window_event_methods_are_inherited_not_own() {
    let out = run_with_dom(
        "<body></body>",
        "(() => { let fired = false; const h = () => { fired = true; }; \
           globalThis.addEventListener('x', h); globalThis.dispatchEvent(Object.assign(new Event('x'))); \
           return JSON.stringify({ \
             ownAEL: Object.prototype.hasOwnProperty.call(globalThis, 'addEventListener'), \
             ownRM: Object.prototype.hasOwnProperty.call(globalThis, 'removeEventListener'), \
             ownDE: Object.prototype.hasOwnProperty.call(globalThis, 'dispatchEvent'), \
             inherited: (typeof globalThis.addEventListener === 'function'), \
             etOwns: Object.prototype.hasOwnProperty.call(globalThis.EventTarget.prototype, 'addEventListener'), \
             noProto: !('prototype' in globalThis.addEventListener), \
             native: Function.prototype.toString.call(globalThis.addEventListener).includes('[native code]'), \
             fired, \
           }); })()",
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        v["ownAEL"], false,
        "window must NOT own addEventListener: {v}"
    );
    assert_eq!(
        v["ownRM"], false,
        "window must NOT own removeEventListener: {v}"
    );
    assert_eq!(v["ownDE"], false, "window must NOT own dispatchEvent: {v}");
    assert_eq!(
        v["inherited"], true,
        "window.addEventListener still resolves (inherited): {v}"
    );
    assert_eq!(
        v["etOwns"], true,
        "EventTarget.prototype owns addEventListener: {v}"
    );
    assert_eq!(
        v["noProto"], true,
        "inherited addEventListener has no own prototype: {v}"
    );
    assert_eq!(
        v["native"], true,
        "inherited addEventListener is native-shaped: {v}"
    );
    assert_eq!(
        v["fired"], true,
        "addEventListener/dispatchEvent still function end-to-end: {v}"
    );
}

// turbo-surf's internal render machinery must NOT sit as `__*` string globals on window
// (getOwnPropertyNames(window) would expose them — a bot tell; real Chrome has none). They live
// on the engine namespace instead, a V8 private page script cannot reach (turbo-dom#222).
#[test]
fn internal_globals_are_off_window() {
    let out = run_with_dom(
        "<body></body>",
        "JSON.stringify({\
           names: Object.getOwnPropertyNames(globalThis).filter(k => k.startsWith('__')),\
           runTimersOnWin: ('__runTimers' in globalThis),\
           hydrateOnWin: ('__hydrate' in globalThis),\
           nsHidden: globalThis[Symbol.for('ts')] === undefined && Object.getOwnPropertySymbols(globalThis).length === 0,\
           nsSymbolInNames: Object.getOwnPropertyNames(globalThis).includes('Symbol(ts)'),\
         })",
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    // The names we've moved must be gone from window own-prop NAMES + `in` checks — the
    // turbo-surf-defined ones AND the turbo-dom-browser-env binding's window internals.
    for n in [
        "__runTimers",
        "__hydrate",
        "__domSig",
        "__pendingWork",
        "__pendingFetchCount",
        "__tcGetBy",
        "__loadFrame",
        "__frameRealm",
        "__takeModuleScript",
        // binding (turbo-dom-browser-env) internals, now namespaced there too:
        "__makeFrameRealm",
        "__winListeners",
        "__ttEvent",
        // import.meta rewrite target (namespaced def + rewrite output):
        "__importMeta",
    ] {
        assert!(
            !v["names"].as_array().unwrap().iter().any(|x| x == n),
            "{n} must not be a window own-prop name: {v}"
        );
    }
    assert_eq!(v["runTimersOnWin"], false, "__runTimers not on window: {v}");
    assert_eq!(v["hydrateOnWin"], false, "__hydrate not on window: {v}");
    // The engine namespace is a V8 private (turbo-dom#222): no page route reaches it.
    assert_eq!(v["nsHidden"], true, "engine namespace unreachable: {v}");
    let engine = run_engine_with_dom(
        "<body></body>",
        "return [typeof __tsNs.runTimers, typeof __tsNs.hydrate].join()",
    )
    .unwrap();
    assert_eq!(
        engine, "function,function",
        "runTimers/hydrate reachable by the engine"
    );
    // The Symbol namespace is a Symbol key (not a string), so it's absent from getOwnPropertyNames.
    assert_eq!(
        v["nsSymbolInNames"], false,
        "Symbol namespace absent from own-prop NAMES: {v}"
    );
}

// Error.stack must NOT name page scripts "<page>" — a real Chrome inline script shows the
// document URL (here about:blank), and "<page>" is a turbo-surf tell BotGuard parses from stacks.
#[test]
fn page_script_stack_is_not_named_page() {
    let out = run_with_dom(
        "<body></body>",
        "(() => { try { (function trigger(){ null.x; })(); } catch (e) { return e.stack || ''; } return ''; })()",
    )
    .unwrap();
    assert!(
        !out.contains("<page>"),
        "stack must not contain '<page>': {out}"
    );
    assert!(
        out.contains("about:blank"),
        "inline script stack names the document (about:blank): {out}"
    );
}

// --- per-script isolation: a throw in one <script> doesn't abort the rest -----
// A browser runs each <script> as a separate top-level program: an uncaught error in
// one does NOT stop later scripts, and top-level let/const/function/var still populate
// the shared realm scope so a later script sees them. The render tier splits a
// page-script bundle on SCRIPT_BOUNDARY and runs each part on its own.
#[tokio::test]
async fn a_throwing_script_does_not_abort_later_scripts() {
    let base = "http://localhost/";
    let html = "<body><div id='o'></div></body>";
    // Part 1 throws (simulates google's `_._DumpException` cascade); part 2 declares a
    // top-level `let` + `function`; part 3 reads them and writes the DOM — so passing
    // proves both isolation (part 3 ran) AND shared realm scope (it saw part 2's decls).
    let bundle = [
        r#"throw new Error("boom from script 1");"#,
        r#"let PART2 = "ran"; function greet(){ return "hi:" + PART2; }"#,
        r#"document.getElementById('o').textContent = greet();"#,
    ]
    .join(SCRIPT_BOUNDARY);

    let out = render_page(html, base, &bundle).await.unwrap();
    assert!(
        out.contains("hi:ran"),
        "later scripts run past a throw and share realm scope: {out}"
    );
}

// set_fingerprint is a PROCESS-global override; serialize the tests that read or
// mutate it so a parallel override can't leak into a default-assuming test.
static FP_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
// Serializes tests that install the process-global WebGL executor hook (set_webgl_fn), so their
// renders don't race each other's hook value under cargo's parallel test threads.
static WEBGL_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

// The legacy pooled entry point reuses its worker, but each page needs an isolated
// realm, including non-configurable globals, lexical bindings and built-in objects.
#[tokio::test]
async fn pooled_render_scrubs_cross_page_globals() {
    let base = "http://localhost/";
    let leak = (
        "<body><div id='o'></div></body>",
        r#"window.LEAK = "A"; document.getElementById('o').textContent = "A:" + (window.SEEN || "none"); window.SEEN = "fromA";"#,
    );
    let reader = (
        "<body><div id='o'></div></body>",
        r#"document.getElementById('o').textContent = "B:" + (window.LEAK || "clean") + ":" + (window.SEEN || "none");"#,
    );

    let fresh_leak = render_page(leak.0, base, leak.1).await.unwrap();
    let fresh_reader = render_page(reader.0, base, reader.1).await.unwrap();
    assert!(
        fresh_reader.contains("B:clean:none"),
        "fresh reader sees no leaked globals: {fresh_reader}"
    );

    // Interleave through the pooled path; each page must match its fresh render.
    for i in 0..3 {
        let a = render_page_pooled(leak.0, base, leak.1, DEFAULT_RENDER_BUDGET_MS)
            .await
            .unwrap();
        let b = render_page_pooled(reader.0, base, reader.1, DEFAULT_RENDER_BUDGET_MS)
            .await
            .unwrap();
        assert_eq!(a, fresh_leak, "pooled leak page parity, iter {i}");
        assert_eq!(b, fresh_reader, "pooled reader saw A's globals, iter {i}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn pooled_render_isolates_lexical_bindings_and_builtin_mutations() {
    let html = "<body><p id=result></p></body>";
    let base = "https://isolation.test/";
    let writer = r#"let lexical = 'first'; const constant = 1;
        Object.prototype.pageMutation = 'leak'; Array.prototype.pageMutation = 'leak';
        Object.defineProperty(window, 'permanentPageValue', {value: 'leak'});
        document.querySelector('#result').textContent = lexical;"#;
    let reader = r#"let lexical = 'second'; const constant = 2;
        document.querySelector('#result').textContent = [lexical,constant,
          String(({}).pageMutation),String([].pageMutation),typeof permanentPageValue].join('|');"#;
    for _ in 0..2 {
        let first = render_page_pooled(html, base, writer, DEFAULT_RENDER_BUDGET_MS)
            .await
            .unwrap();
        assert!(first.contains(">first</p>"), "{first}");
        let second = render_page_pooled(html, base, reader, DEFAULT_RENDER_BUDGET_MS)
            .await
            .unwrap();
        assert!(
            second.contains("second|2|undefined|undefined|undefined"),
            "{second}"
        );
    }
}

// --- reads over a real parsed DOM -------------------------------------------
#[test]
fn reads_real_parsed_dom() {
    assert_eq!(
        run_with_dom(
            "<html><body><h1 id='title'>Hello</h1></body></html>",
            "document.querySelector('h1').textContent"
        )
        .unwrap(),
        "Hello"
    );
    assert_eq!(
        run_with_dom(
            "<html><body><h1 id='title'>Hello</h1></body></html>",
            "document.getElementById('title').getAttribute('id')"
        )
        .unwrap(),
        "title"
    );
}

#[test]
fn query_selector_all_returns_list() {
    let n = run_with_dom(
        "<ul><li>a</li><li>b</li><li>c</li></ul>",
        "String(document.querySelectorAll('li').length)",
    )
    .unwrap();
    assert_eq!(n, "3");
}

#[test]
fn scoped_query_within_element() {
    let txt = run_with_dom(
        "<div id='a'><span class='x'>1</span></div><span class='x'>2</span>",
        "document.getElementById('a').querySelector('.x').textContent",
    )
    .unwrap();
    assert_eq!(txt, "1");
}

#[test]
fn element_api_surface() {
    // tagName / innerHTML / outerHTML / body / mutate + reserialize, all within one
    // render (the binding holds the tree for the life of the install).
    let out = run_with_dom(
        "<html><body><div id='a' class='c'>hi</div></body></html>",
        r#"
        const el = document.querySelector('#a');
        el.setAttribute('data-x', '1');
        el.id = 'b';
        JSON.stringify({
          tag: el.tagName,
          inner: el.innerHTML,
          outer: el.outerHTML,
          hasBody: document.body !== null,
          dataX: el.getAttribute('data-x'),
          byNewId: document.getElementById('b') !== null,
        });
        "#,
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["tag"], "DIV", "{out}");
    assert!(v["inner"].as_str().unwrap().contains("hi"), "{out}");
    assert!(
        v["outer"].as_str().unwrap().contains("class=\"c\""),
        "{out}"
    );
    assert_eq!(v["hasBody"], true, "{out}");
    assert_eq!(v["dataX"], "1", "{out}");
    assert_eq!(v["byNewId"], true, "{out}");
}

#[test]
fn window_and_navigator_present() {
    assert_eq!(
        run_with_dom("<body></body>", "String(window === globalThis)").unwrap(),
        "true"
    );
}

// window.postMessage delivers a `message` event to this realm's window listeners (the
// reCAPTCHA/BotGuard host-protocol scheduler drives itself over it). Async via the
// timer queue, so drain before asserting delivery.
#[test]
fn window_post_message_delivers_to_listeners() {
    let out = run_engine_with_dom(
        "<body></body>",
        r#"
        globalThis.__got = "";
        window.addEventListener('message', function (e) { globalThis.__got = String(e.data) + ':' + (e.source === window); });
        window.postMessage('hi', '*');
        __tsNs.runTimers();
        return globalThis.__got;
        "#,
    )
    .unwrap();
    assert_eq!(out, "hi:true");
}

// A render-only process has no PNG encoder. Never label synthetic draw hashes as PNG.
#[test]
fn canvas_png_without_host_reports_missing_capability() {
    let draw = |text: &str| {
        run_with_dom(
            "<body></body>",
            &format!(
                r#"(() => {{
            const c = document.createElement('canvas'); c.width = 200; c.height = 50;
            const x = c.getContext('2d');
            x.fillStyle = '#f60'; x.fillRect(0, 0, 200, 50);
            x.font = '16px sans-serif'; x.fillStyle = '#039';
            x.fillText({text:?}, 10, 30);
            return c.toDataURL();
            }})()"#,
                text = text
            ),
        )
        .unwrap_err()
    };
    for text in ["BotGuard-probe-A", "BotGuard-probe-A", "BotGuard-probe-B"] {
        let error = draw(text);
        assert!(
            error.contains("Canvas PNG encoding is unavailable"),
            "{error}"
        );
    }
}

// Page JS that profiles the browser must see a coherent real-Chrome navigator,
// not the old `turbo-surf`/`turbo-test` tell — the no-Chromium env emulation that
// gets past consistency-only anti-bot gates (see ENV_BOOTSTRAP in runtime.rs).
#[test]
fn navigator_looks_like_chrome() {
    let _g = FP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    turbo_surf_render::set_fingerprint("{}"); // defaults (render_html = fresh isolate)
                                              // Dump the identity surface into a DOM attribute so one fresh render asserts
                                              // it all deterministically (run_with_dom caches its isolate, so it can't
                                              // observe the current override).
    let probe = "document.body.setAttribute('data-n', [\
        navigator.userAgent.includes('Chrome/') && navigator.userAgent.includes('Macintosh'),\
        navigator.platform, navigator.vendor, navigator.webdriver,\
        navigator.plugins.length > 0, typeof window.chrome,\
        navigator.connection.effectiveType, navigator.userAgentData.platform,\
        typeof fetch.toString].join('|'))";
    let out = turbo_surf_render::render_html("<body></body>", probe).unwrap();
    assert!(
        out.contains("data-n=\"true|MacIntel|Google Inc.|false|true|object|4g|macOS|function\""),
        "navigator not coherent Chrome: {out}"
    );
}

// Legacy navigation-timing + Prioritized Task Scheduling shims: google's homepage JS
// reads performance.timing / performance.navigation / window.scheduler; deno_core ships
// none, so without the ENV_BOOTSTRAP shims an anti-bot consistency check sees `undefined`
// where real Chrome has objects. Assert presence + coherent shape.
#[tokio::test]
async fn legacy_timing_and_scheduler_are_present() {
    let probe = "document.body.setAttribute('data-t', [\
        typeof performance.timing, performance.timing.navigationStart > 0,\
        typeof performance.navigation, performance.navigation.type,\
        typeof scheduler, typeof scheduler.postTask, typeof scheduler.yield,\
        typeof sessionStorage, typeof performance.memory,\
        performance.memory.jsHeapSizeLimit > 0, document.scrollingElement === document.documentElement].join('|'))";
    let out = render_page(
        "<!doctype html><body></body>",
        "https://example.test/",
        probe,
    )
    .await
    .unwrap();
    assert!(
        out.contains(
            "data-t=\"object|true|object|0|object|function|function|object|object|true|true\""
        ),
        "legacy timing / scheduler / storage shims missing or wrong shape: {out}"
    );
    // sessionStorage must actually store (round-trip), not just exist.
    let rt = "sessionStorage.setItem('k','v'); \
        document.body.setAttribute('data-s', sessionStorage.getItem('k') + '|' + sessionStorage.length)";
    let out2 = render_page("<body></body>", "https://example.test/", rt)
        .await
        .unwrap();
    assert!(
        out2.contains("data-s=\"v|1\""),
        "sessionStorage round-trip: {out2}"
    );
}

// Messaging APIs: the MessageChannel scheduler idiom (React/google), window.postMessage, and
// BroadcastChannel all deliver real MessageEvent instances; ports are MessagePort instances; and
// the constructors report native `.toString()` (were object-literal stubs / un-native-marked).
#[tokio::test]
async fn messaging_apis_deliver_message_events() {
    let script = r#"
        var log = [];
        var ch = new MessageChannel();
        ch.port1.onmessage = function(e){ log.push('mc:' + e.data + ':' + (e instanceof MessageEvent) + ':' + (ch.port1 instanceof MessagePort)); };
        ch.port2.postMessage(42);
        window.addEventListener('message', function(e){ log.push('wm:' + e.data + ':' + (e instanceof MessageEvent)); });
        window.postMessage('hi', '*');
        var b1 = new BroadcastChannel('x'), b2 = new BroadcastChannel('x');
        b2.onmessage = function(e){ log.push('bc:' + e.data); };
        b1.postMessage('cast');
        // A message posted BEFORE a listener exists is queued and flushed when onmessage is later
        // assigned (setting onmessage implies start()).
        var ch2 = new MessageChannel();
        ch2.port2.postMessage('early');
        setTimeout(function(){ ch2.port1.onmessage = function(e){ log.push('q:' + e.data); }; }, 5);
        var natv = Function.prototype.toString.call(MessageChannel).indexOf('[native code]') >= 0
                && Function.prototype.toString.call(MessageEvent).indexOf('[native code]') >= 0
                && Function.prototype.toString.call(BroadcastChannel).indexOf('[native code]') >= 0;
        setTimeout(function(){ document.body.setAttribute('data-pm', log.sort().join('|') + '||native:' + natv); }, 60);
    "#;
    let out = turbo_surf_render::render_page("<body></body>", "https://x.test/", script)
        .await
        .unwrap();
    for want in [
        "mc:42:true:true",
        "wm:hi:true",
        "bc:cast",
        "q:early",
        "native:true",
    ] {
        assert!(out.contains(want), "missing {want:?} in messaging: {out}");
    }
}

// Observers must be three DISTINCT constructors (real Chrome: IntersectionObserver !==
// ResizeObserver !== MutationObserver, each with its own .name — collapsing them is a trivial
// === / .name tell), PerformanceObserver.supportedEntryTypes must be populated, and
// IntersectionObserver must fire one initial async entry per observed element.
#[tokio::test]
async fn observers_are_distinct_and_intersection_fires_an_entry() {
    let script = r#"
        var distinct = (IntersectionObserver !== ResizeObserver)
            && (ResizeObserver !== MutationObserver) && (IntersectionObserver !== MutationObserver);
        var names = IntersectionObserver.name + ',' + ResizeObserver.name + ',' + MutationObserver.name;
        var perfTypes = PerformanceObserver.supportedEntryTypes.length;
        document.body.setAttribute('data-obs', distinct + '|' + names + '|' + perfTypes);
        var el = document.createElement('div'); document.body.appendChild(el);
        var io = new IntersectionObserver(function(entries, obs){
            var e = entries[0];
            document.body.setAttribute('data-io', entries.length + ':' + e.isIntersecting
                + ':' + (typeof e.intersectionRatio) + ':' + (e.boundingClientRect ? 'rect' : 'norect'));
        });
        io.observe(el);
    "#;
    let out = turbo_surf_render::render_page("<body></body>", "https://x.test/", script)
        .await
        .unwrap();
    assert!(
        out.contains("data-obs=\"true|IntersectionObserver,ResizeObserver,MutationObserver|"),
        "observers must be distinct with correct names: {out}"
    );
    assert!(
        !out.contains("data-obs=\"true|IntersectionObserver,ResizeObserver,MutationObserver|0\""),
        "PerformanceObserver.supportedEntryTypes must be non-empty: {out}"
    );
    // The empty div is a zero-height box at the top of the viewport: like Chrome, the initial
    // entry reports it as (edge-adjacent) intersecting.
    assert!(
        out.contains("data-io=\"1:true:number:rect\""),
        "IntersectionObserver must fire one initial entry (isIntersecting:true, ratio number, rect): {out}"
    );
}

// Fingerprint parity closed against real Chrome (the Chrome-vs-turbo-surf detection
// differential): navigator.permissions.query exists + is native + returns a spec-shaped
// PermissionStatus; document.characterSet is "UTF-8"; window.location class-tags as
// "[object Location]"; and a WebGL context is `instanceof WebGLRenderingContext` with a
// native, prototype-resident getParameter (and webgl/webgl2 protos are distinct, and
// location is NOT an instanceof the GL ctor). Each was a live tell before these fixes.
#[tokio::test]
async fn fingerprint_parity_permissions_location_charset_webgl() {
    let script = r#"
        var nat = function(f){ try { return Function.prototype.toString.call(f).includes('[native code]'); } catch(e){ return 'throw'; } };
        var out = {};
        // permissions
        out.permType = typeof (navigator.permissions && navigator.permissions.query);
        out.permNative = nat(navigator.permissions.query);
        // characterSet + location tag
        out.charset = document.characterSet;
        out.locTag = Object.prototype.toString.call(location);
        // webgl identity
        var gl = document.createElement('canvas').getContext('webgl');
        var C = window.WebGLRenderingContext, C2 = window.WebGL2RenderingContext;
        out.instOf = gl instanceof C;
        out.protoGetParam = 'getParameter' in C.prototype;
        out.getParamNative = nat(C.prototype.getParameter);
        out.protosDiffer = C.prototype !== C2.prototype;
        out.locationNotGl = !(location instanceof C);
        // permission state resolves (async) — write it after the promise settles
        navigator.permissions.query({name:'notifications'}).then(function(s){
            document.body.setAttribute('data-perm-state', s.state + ':' + s.name);
        });
        document.body.setAttribute('data-fp', JSON.stringify(out));
    "#;
    let out = render_page("<body></body>", "https://x.test/", script)
        .await
        .unwrap();
    // The snapshot lands in an HTML attribute, so `"` serializes as `&quot;`.
    let q = |s: &str| s.replace('"', "&quot;");
    let want = [
        (
            r#""permType":"function""#,
            "permissions.query is a function",
        ),
        (r#""permNative":true"#, "permissions.query is native-masked"),
        (r#""charset":"UTF-8""#, "document.characterSet is UTF-8"),
        (
            r#""locTag":"[object Location]""#,
            "location class-tags as Location",
        ),
        (r#""instOf":true"#, "gl instanceof WebGLRenderingContext"),
        (
            r#""protoGetParam":true"#,
            "getParameter is prototype-resident",
        ),
        (r#""getParamNative":true"#, "getParameter is native"),
        (r#""protosDiffer":true"#, "webgl/webgl2 protos are distinct"),
        (
            r#""locationNotGl":true"#,
            "location is not instanceof the GL ctor",
        ),
    ];
    for (needle, why) in want {
        assert!(out.contains(&q(needle)), "{why}: {out}");
    }
    assert!(
        out.contains(r#"data-perm-state="prompt:notifications""#),
        "permissions.query resolves to a spec-shaped PermissionStatus: {out}"
    );
}

// Timing coherence: the observable clock (performance.now / Date.now) must reflect the virtual
// timer clock, so a `setTimeout(100)` callback observes ~100ms elapsed (a real browser does; the
// old pure-wall-clock showed ~0 — a hard tell), while staying coherent (`timeOrigin + now ==
// Date.now`). performance.now is real sub-ms monotonic (no flatline under a tight loop).
#[tokio::test]
async fn clock_reflects_virtual_time_and_is_coherent() {
    let wall_before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
        * 1000.;
    let script = r#"
        var d0 = Date.now(), p0 = performance.now();
        setTimeout(function(){
            var d1 = Date.now(), p1 = performance.now();
            // Date() formats whole seconds; bound its own clock read before checking its format.
            const callBefore = Date.now(), called = Date(), callAfter = Date.now();
            const parsedCall = typeof called === 'string' ? Date.parse(called) : NaN;
            document.body.setAttribute('data-t', JSON.stringify({
                dateDelta: d1 - d0,
                perfDelta: Math.round((p1 - p0) * 10) / 10,
                coherent: Math.round(performance.timeOrigin + performance.now() - Date.now()),
                origin: performance.timeOrigin,
                dateNowNative: Function.prototype.toString.call(Date.now).includes('[native code]'),
                dateNowName: Date.now.name,
                dateStatics: ['now','parse','UTC'].every(name=>{const d=Object.getOwnPropertyDescriptor(Date,name);return !d.enumerable&&d.configurable&&d.writable;}),
                dateNowHasProto: ('prototype' in Date.now),
                // Constructor coherence + shape (Finding 2): new Date()/+new Date() read the SAME
                // coherent clock as Date.now(), and the shim keeps native shape + Date semantics.
                plusDateVsNow: Math.abs((+new Date()) - Date.now()),
                dateCtorNative: Function.prototype.toString.call(Date).includes('[native code]'),
                dateCall: typeof called === 'string' && Number.isFinite(parsedCall) &&
                    parsedCall >= Math.floor(callBefore / 1000) * 1000 &&
                    parsedCall <= Math.floor(callAfter / 1000) * 1000 &&
                    called === new Date(parsedCall).toString(),
                dateCallSnapshot: {before: callBefore, called, after: callAfter, parsed: parsedCall},
                dateUTC: Date.UTC(2000,0,1),
                dateParse: Date.parse('2000-01-01T00:00:00Z'),
                reflectUnmodified: (()=>{const original=Reflect.construct;Reflect.construct=()=>{throw Error('modified');};try{return new Date(42).getTime()===42;}finally{Reflect.construct=original;}})(),
                dateCtorName: Date.name,
                dateCtorLen: Date.length,
                dateCtorConstructor: ((new Date()).constructor === Date),
                dateInstanceof: ((new Date()) instanceof Date),
                // Subclassing must survive the ctor wrap (Reflect.construct + new.target): a broken
                // wrapper (plain new __RealDate) is a builtin-integrity tell.
                subclassInstanceof: (() => { class MyDate extends Date {} return (new MyDate()) instanceof MyDate; })(),
                subclassMethod: (() => { class MyDate extends Date { foo() { return 7; } } return (new MyDate()).foo(); })(),
                dateTag: Object.prototype.toString.call(new Date()),
                plainObjTag: Object.prototype.toString.call({}),
                arrTag: Object.prototype.toString.call([]),
                objProtoHasTag: (Symbol.toStringTag in Object.prototype),
                dateArgWorks: (new Date(2021, 0, 15).getFullYear()),
            }));
        }, 100);
    "#;
    let out = render_page("<body></body>", "https://x.test/", script)
        .await
        .unwrap();
    let s = out
        .split("data-t=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&s.replace("&quot;", "\"")).unwrap();
    let dd = v["dateDelta"].as_f64().unwrap();
    let pd = v["perfDelta"].as_f64().unwrap();
    assert!(
        (100.0..200.0).contains(&dd),
        "setTimeout(100) observes ~100ms on Date.now: {v}"
    );
    assert!(
        (100.0..200.0).contains(&pd),
        "setTimeout(100) observes ~100ms on performance.now: {v}"
    );
    // The two clock reads are microseconds apart (real hrtime advances between them) + Date.now
    // floors, so the coherence residual is 0 or ±1 — same as a real browser, not a hard 0.
    assert!(
        v["coherent"].as_f64().unwrap().abs() <= 1.0,
        "timeOrigin + performance.now() ≈ Date.now() (±1): {v}"
    );
    let wall_after = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
        * 1000.;
    let origin = v["origin"].as_f64().unwrap();
    assert!(
        (wall_before..=wall_after).contains(&origin),
        "timeOrigin is the actual host wall clock: {v}"
    );
    assert_eq!(v["dateCall"], true, "{v}");
    assert_eq!(v["dateStatics"], true, "{v}");
    assert_eq!(v["reflectUnmodified"], true, "{v}");
    assert_eq!(v["dateUTC"], 946684800000_u64, "{v}");
    assert_eq!(v["dateParse"], 946684800000_u64, "{v}");
    // The coherent-clock override must not leak the arrow's JS source — Date.now has to look
    // native (toString + name + no own prototype), like real Chrome, else it's an anti-hook tell.
    assert_eq!(
        v["dateNowNative"], true,
        "Date.now.toString() reports [native code]: {v}"
    );
    assert_eq!(v["dateNowName"], "now", "Date.now.name is 'now': {v}");
    assert_eq!(
        v["dateNowHasProto"], false,
        "Date.now has no own prototype (native-fn shape): {v}"
    );
    // Constructor coherence: +new Date() tracks the coherent Date.now() (was ~100ms behind after
    // the drain — the virtual time only reached Date.now). Allow a small residual (floor + the
    // microseconds between the two reads), same spirit as the perf/Date coherence above.
    assert!(
        v["plusDateVsNow"].as_f64().unwrap() <= 2.0,
        "+new Date() is coherent with Date.now() (±2ms): {v}"
    );
    // The Date shim keeps native shape + full Date semantics.
    assert_eq!(
        v["dateCtorNative"], true,
        "Date.toString() is [native code]: {v}"
    );
    assert_eq!(v["dateCtorName"], "Date", "Date.name is 'Date': {v}");
    assert_eq!(v["dateCtorLen"], 7, "Date.length is 7: {v}");
    assert_eq!(
        v["dateCtorConstructor"], true,
        "(new Date()).constructor === Date: {v}"
    );
    assert_eq!(v["dateInstanceof"], true, "new Date() instanceof Date: {v}");
    assert_eq!(
        v["subclassInstanceof"], true,
        "class extends Date keeps its prototype chain: {v}"
    );
    assert_eq!(
        v["subclassMethod"], 7,
        "Date subclass methods are reachable: {v}"
    );
    assert_eq!(
        v["dateTag"], "[object Date]",
        "class-tag is [object Date]: {v}"
    );
    assert_eq!(v["dateArgWorks"], 2021, "new Date(y,m,d) still works: {v}");
    // Regression guard for the Object.prototype pollution the review surfaced: a node-branding pass
    // was tagging document.implementation's proto (== Object.prototype), so EVERY un-branded object
    // read "[object DOMImplementation]". Object.prototype must carry no Symbol.toStringTag, and the
    // universal tags must be correct.
    assert_eq!(
        v["objProtoHasTag"], false,
        "Object.prototype has no Symbol.toStringTag: {v}"
    );
    assert_eq!(
        v["plainObjTag"], "[object Object]",
        "toString.call({{}}) is [object Object]: {v}"
    );
    assert_eq!(
        v["arrTag"], "[object Array]",
        "toString.call([]) is [object Array]: {v}"
    );
}

// A real WebGL context exposes the full set of ~298 enum constants (VERTEX_SHADER, TRIANGLES, …)
// on its prototype. Ours had only the handful patchGl set — so `gl.VERTEX_SHADER` was undefined,
// a fingerprint tell AND a functional break (real WebGL code / the GPU bridge get `undefined` enum
// args). Verify the constants are present with the correct standard values, on the prototype.
#[tokio::test]
async fn webgl_context_exposes_enum_constants() {
    let script = r#"
        var gl = document.createElement('canvas').getContext('webgl');
        var proto = Object.getPrototypeOf(gl);
        var constCount = Object.getOwnPropertyNames(proto).filter(function(k){
            return /^[A-Z0-9_]+$/.test(k) && typeof gl[k] === 'number';
        }).length;
        var out = {
            VERTEX_SHADER: gl.VERTEX_SHADER, FRAGMENT_SHADER: gl.FRAGMENT_SHADER,
            ARRAY_BUFFER: gl.ARRAY_BUFFER, TRIANGLES: gl.TRIANGLES, FLOAT: gl.FLOAT,
            RGBA: gl.RGBA, UNSIGNED_BYTE: gl.UNSIGNED_BYTE, COLOR_BUFFER_BIT: gl.COLOR_BUFFER_BIT,
            constCount: constCount, onProto: !Object.prototype.hasOwnProperty.call(gl, 'VERTEX_SHADER'),
        };
        document.body.setAttribute('data-gl', JSON.stringify(out));
    "#;
    let out = render_page("<body></body>", "https://x.test/", script)
        .await
        .unwrap();
    let s = out
        .split("data-gl=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&s.replace("&quot;", "\"")).unwrap();
    // Standard WebGL enum values (spec constants).
    assert_eq!(v["VERTEX_SHADER"], 35633, "{v}");
    assert_eq!(v["FRAGMENT_SHADER"], 35632, "{v}");
    assert_eq!(v["ARRAY_BUFFER"], 34962, "{v}");
    assert_eq!(v["TRIANGLES"], 4, "{v}");
    assert_eq!(v["FLOAT"], 5126, "{v}");
    assert_eq!(v["RGBA"], 6408, "{v}");
    assert_eq!(v["UNSIGNED_BYTE"], 5121, "{v}");
    assert_eq!(v["COLOR_BUFFER_BIT"], 16384, "{v}");
    assert!(
        v["constCount"].as_i64().unwrap() >= 290,
        "full WebGL1 enum set (~298): {v}"
    );
    assert_eq!(
        v["onProto"], true,
        "constants live on the prototype, not the instance: {v}"
    );
}

// The window surface must have real Chrome's breadth — a `X in window` / `typeof` presence check
// for a common interface / on* handler / bar object must pass (our old ~527 own props vs Chrome's
// ~1235 was a surface tell). Spot-check representatives across the three groups + the count floor.
#[tokio::test]
async fn window_surface_matches_chrome_breadth() {
    let script = r#"
        var iface = ['AudioBufferSourceNode','Bluetooth','CSSStyleValue','Cache','BatteryManager',
                     'BarcodeDetector','GPUDevice','SpeechSynthesisUtterance','USBDevice'];
        var onh = ['onbeforeunload','onpointerrawupdate','onbeforeinstallprompt','ongamepadconnected'];
        var misc = ['locationbar','menubar','scrollbars','crossOriginIsolated','isSecureContext','caches'];
        var out = {
            count: Object.getOwnPropertyNames(globalThis).length,
            ifaceMissing: iface.filter(function(n){ return typeof globalThis[n] !== 'function'; }),
            onMissing: onh.filter(function(n){ return !(n in globalThis); }),
            miscMissing: misc.filter(function(n){ return !(n in globalThis); }),
            onclickNull: globalThis.onclick === null && ('onclick' in globalThis),
            barVisible: globalThis.locationbar && globalThis.locationbar.visible === true,
        };
        document.body.setAttribute('data-w', JSON.stringify(out));
    "#;
    let out = render_page("<body></body>", "https://x.test/", script)
        .await
        .unwrap();
    let s = out
        .split("data-w=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&s.replace("&quot;", "\"")).unwrap();
    assert!(
        v["count"].as_i64().unwrap() >= 1000,
        "window own-prop count near Chrome's ~1235: {v}"
    );
    assert_eq!(
        v["ifaceMissing"],
        serde_json::json!([]),
        "all common interfaces present: {v}"
    );
    assert_eq!(
        v["onMissing"],
        serde_json::json!([]),
        "all on* handler slots present: {v}"
    );
    assert_eq!(
        v["miscMissing"],
        serde_json::json!([]),
        "misc window props present: {v}"
    );
    assert_eq!(
        v["onclickNull"], true,
        "on* handlers are null like Chrome: {v}"
    );
    assert_eq!(v["barVisible"], true, "bar objects have visible:true: {v}");
}

// navigator must be a real `Navigator` INSTANCE like Chrome: zero own properties, all members on
// `Navigator.prototype` (Chrome exposes ~84), `navigator instanceof Navigator`, and the identity
// props (userAgent/webdriver) resolved via native-marked prototype getters (not own data props —
// the old plain-object navigator had 26 own props + a thin 15-member proto, a structural tell).
#[tokio::test]
async fn navigator_is_a_prototype_backed_instance() {
    let script = r#"
        var np = Object.getPrototypeOf(navigator);
        var wd = Object.getOwnPropertyDescriptor(Navigator.prototype, 'webdriver');
        var ua = Object.getOwnPropertyDescriptor(Navigator.prototype, 'userAgent');
        var out = {
            instOwn: Object.getOwnPropertyNames(navigator).length,
            protoCount: Object.getOwnPropertyNames(np).length,
            isInstance: navigator instanceof Navigator,
            protoIsNavProto: np === Navigator.prototype,
            tag: Object.prototype.toString.call(navigator),
            webdriver: navigator.webdriver,
            webdriverViaGetter: !!(wd && wd.get),
            uaViaGetter: !!(ua && ua.get),
            uaGetterNative: ua && ua.get ? Function.prototype.toString.call(ua.get).indexOf('[native code]') >= 0 : false,
            // A member we stub must still be present + object-shaped (React reads scheduling.isInputPending).
            hasScheduling: typeof navigator.scheduling === 'object' && typeof navigator.scheduling.isInputPending === 'function',
            // Chrome 158 install surface (turbo-surf#556): navigator.install is present as a
            // prototype method but honestly unsupported (no embedder install service) — it must
            // reject, never resolve. The 13 ad-auction / Protected-Audience members Chrome 158
            // dropped must be gone from the prototype and `in` navigator.
            hasInstall: typeof navigator.install === 'function'
                && Object.getOwnPropertyDescriptor(Navigator.prototype, 'install') !== undefined,
            installOnInstance: Object.prototype.hasOwnProperty.call(navigator, 'install'),
            adAuctionGone: ['adAuctionComponents','canLoadAdAuctionFencedFrame',
                'clearOriginJoinedAdInterestGroups','createAuctionNonce','deprecatedReplaceInURN',
                'deprecatedRunAdAuctionEnforcesKAnonymity','deprecatedURNToURL',
                'getInterestGroupAdAuctionData','joinAdInterestGroup','leaveAdInterestGroup',
                'protectedAudience','runAdAuction','updateAdInterestGroups']
                .every(function(n){ return !(n in navigator) && !(n in Navigator.prototype); }),
        };
        document.body.setAttribute('data-nav', JSON.stringify(out));
        // navigator.install must reject (honest unsupported) — recorded after the promise settles.
        navigator.install().then(
            function(){ document.body.setAttribute('data-install', 'resolved'); },
            function(e){ document.body.setAttribute('data-install', e && e.name); }
        );
    "#;
    let out = render_page("<body></body>", "https://x.test/", script)
        .await
        .unwrap();
    let s = out
        .split("data-nav=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&s.replace("&quot;", "\"")).unwrap();
    assert_eq!(
        v["instOwn"], 0,
        "navigator has zero own properties (a real instance): {v}"
    );
    assert_eq!(
        v["protoCount"].as_i64().unwrap(),
        72,
        "Navigator.prototype has the branded Chrome 158 member count (71 + constructor): {v}"
    );
    assert_eq!(v["isInstance"], true, "navigator instanceof Navigator: {v}");
    assert_eq!(
        v["protoIsNavProto"], true,
        "immediate proto is Navigator.prototype: {v}"
    );
    assert_eq!(v["tag"], "[object Navigator]", "class tag: {v}");
    assert_eq!(v["webdriver"], false, "webdriver false: {v}");
    assert_eq!(
        v["webdriverViaGetter"], true,
        "webdriver is a prototype getter, not an own prop: {v}"
    );
    assert_eq!(
        v["uaViaGetter"], true,
        "userAgent is a prototype getter: {v}"
    );
    assert_eq!(
        v["uaGetterNative"], true,
        "the userAgent getter reports native: {v}"
    );
    assert_eq!(
        v["hasScheduling"], true,
        "navigator.scheduling.isInputPending present (React): {v}"
    );
    // Chrome 158 install surface (turbo-surf#556): navigator.install is a prototype method, carries
    // no own property on the instance, and the dropped ad-auction members are gone.
    assert_eq!(
        v["hasInstall"], true,
        "navigator.install is a Navigator.prototype method (Chrome 158): {v}"
    );
    assert_eq!(
        v["installOnInstance"], false,
        "navigator.install lives on the prototype, not the instance: {v}"
    );
    assert_eq!(
        v["adAuctionGone"], true,
        "Chrome 158 dropped the 13 ad-auction / Protected-Audience Navigator members: {v}"
    );
    // navigator.install() is honestly unsupported: it rejects with NotSupportedError, never resolves.
    assert!(
        out.contains(r#"data-install="NotSupportedError""#),
        "navigator.install() rejects (no embedder install service): {out}"
    );
}

// Chrome 158 global interface inventory (turbo-surf#556): the window must drop the XSLTProcessor
// constructor (removed in branded 158.0.8127.107) and expose the install surface the producer
// (turbo-dom browser-env, turbo-dom#598/#599/#600) now provides for real — HTMLInstallElement,
// InstallResultEvent, CanvasPaintEvent, ElementGeometryUpdateEvent, ElementImage,
// TrustedHTMLParserOptions and the `oninstallresult` handler slot — never surf-side name-only
// stubs. The ProtectedAudience interface constructor stays (only the Navigator members went).
#[tokio::test]
async fn chrome158_global_interface_inventory() {
    let script = r#"
        var present = function(n){ return typeof globalThis[n] === 'function'; };
        // ElementImage is host-produced: `new ElementImage()` must throw (honest, not a bare stub).
        var elementImageThrows = false;
        try { new ElementImage(); } catch (e) { elementImageThrows = true; }
        // InstallResultEvent is a real constructable Event subclass with a readonly `result`.
        var installEvent = null;
        try {
            var ev = new InstallResultEvent('installresult', { result: 'success' });
            installEvent = (ev instanceof Event) + ':' + ev.result;
        } catch (e) { installEvent = 'threw:' + e.name; }
        var out = {
            xsltGone: typeof globalThis.XSLTProcessor === 'undefined' && !('XSLTProcessor' in globalThis),
            htmlInstall: present('HTMLInstallElement'),
            installResult: present('InstallResultEvent'),
            canvasPaint: present('CanvasPaintEvent'),
            elementGeometry: present('ElementGeometryUpdateEvent'),
            elementImage: present('ElementImage'),
            trustedParserOptions: present('TrustedHTMLParserOptions'),
            onInstallResult: 'oninstallresult' in globalThis,
            // The Protected-Audience INTERFACE (capital) survives Chrome 158; only the Navigator
            // members were dropped.
            protectedAudienceIface: present('ProtectedAudience'),
            elementImageThrows: elementImageThrows,
            installEvent: installEvent,
        };
        document.body.setAttribute('data-iface', JSON.stringify(out));
    "#;
    let out = render_page("<body></body>", "https://x.test/", script)
        .await
        .unwrap();
    let s = out
        .split("data-iface=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&s.replace("&quot;", "\"")).unwrap();
    assert_eq!(
        v["xsltGone"], true,
        "Chrome 158 dropped window.XSLTProcessor: {v}"
    );
    for (key, name) in [
        ("htmlInstall", "HTMLInstallElement"),
        ("installResult", "InstallResultEvent"),
        ("canvasPaint", "CanvasPaintEvent"),
        ("elementGeometry", "ElementGeometryUpdateEvent"),
        ("elementImage", "ElementImage"),
        ("trustedParserOptions", "TrustedHTMLParserOptions"),
    ] {
        assert_eq!(
            v[key], true,
            "{name} is exposed by the producer browser-env: {v}"
        );
    }
    assert_eq!(
        v["onInstallResult"], true,
        "the oninstallresult handler slot is present: {v}"
    );
    assert_eq!(
        v["protectedAudienceIface"], true,
        "the ProtectedAudience interface constructor survives Chrome 158: {v}"
    );
    assert_eq!(
        v["elementImageThrows"], true,
        "ElementImage is host-produced and non-constructable (honest): {v}"
    );
    assert_eq!(
        v["installEvent"], "true:success",
        "InstallResultEvent constructs as an Event with a readonly result: {v}"
    );
}

// Anti-tamper native-fn SHAPE: a real native function reports "[native code]" from toString AND
// has NO own `prototype` property (a `function`-expression shim does — a stealth-detection tell,
// e.g. `'prototype' in HTMLCanvasElement.prototype.toDataURL` is false in Chrome). The toString
// trap itself, and our canvas/event shims, must match: native toString + no own prototype +
// ownKeys == [length,name]. Guards the concise-method/nativize fix.
#[tokio::test]
async fn masked_native_functions_have_no_prototype() {
    let script = r#"
        var FPT = Function.prototype.toString;
        var nat = function(f){ try { return FPT.call(f).indexOf('[native code]') >= 0; } catch(e){ return false; } };
        var proto = function(f){ return Object.prototype.hasOwnProperty.call(f, 'prototype'); };
        var out = {};
        // The toString trap must look native + shapeless.
        out.fptNative = nat(FPT);
        out.fptNoProto = !proto(FPT);
        out.fptKeys = Object.getOwnPropertyNames(FPT).sort().join(',');
        // Canvas + WebGL + event shims.
        var c = document.createElement('canvas');
        out.toDataURLNative = nat(c.toDataURL); out.toDataURLNoProto = !proto(c.toDataURL);
        out.getContextNative = nat(c.getContext); out.getContextNoProto = !proto(c.getContext);
        var gl = c.getContext('webgl');
        out.getParameterNative = nat(gl.getParameter); out.getParameterNoProto = !proto(gl.getParameter);
        out.addELNative = nat(document.addEventListener); out.addELNoProto = !proto(document.addEventListener);
        document.body.setAttribute('data-nf', JSON.stringify(out));
    "#;
    let out = render_page("<body></body>", "https://x.test/", script)
        .await
        .unwrap();
    let s = out
        .split("data-nf=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let v: serde_json::Value = serde_json::from_str(&s.replace("&quot;", "\"")).unwrap();
    for k in [
        "fptNative",
        "fptNoProto",
        "toDataURLNative",
        "toDataURLNoProto",
        "getContextNative",
        "getContextNoProto",
        "getParameterNative",
        "getParameterNoProto",
        "addELNative",
        "addELNoProto",
    ] {
        assert_eq!(v[k], true, "{k} must hold (native + no own prototype): {v}");
    }
    assert_eq!(
        v["fptKeys"], "length,name",
        "toString trap ownKeys match native: {v}"
    );
}

// Window/screen geometry must be physically coherent like a real browser window: the viewport
// is SHORTER than the window (tab strip + omnibox chrome), so outerHeight > innerHeight; widths
// are equal (no side chrome); availHeight < screen height (menubar); and a Mac profile reports
// 30-bit color. Equal inner/outer height (the old default) is impossible for a real window.
#[tokio::test]
async fn window_and_screen_geometry_is_coherent() {
    let script = r#"
        var o = {
            iw: window.innerWidth, ih: window.innerHeight,
            ow: window.outerWidth, oh: window.outerHeight,
            sw: screen.width, sh: screen.height,
            aw: screen.availWidth, ah: screen.availHeight,
            vw: visualViewport.width, vh: visualViewport.height,
            cd: screen.colorDepth, pd: screen.pixelDepth,
        };
        document.body.setAttribute('data-geo', JSON.stringify(o));
    "#;
    let out = render_page("<body></body>", "https://x.test/", script)
        .await
        .unwrap();
    let s = out
        .split("data-geo=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let g: serde_json::Value = serde_json::from_str(&s.replace("&quot;", "\"")).unwrap();
    let n = |k: &str| g[k].as_i64().unwrap();
    // Height containment chain: screen.height >= availHeight >= outerHeight > innerHeight
    // (window fits ON the screen; viewport fits IN the window under the tab strip + omnibox).
    assert!(
        n("sh") >= n("ah") && n("ah") >= n("oh") && n("oh") > n("ih"),
        "height chain screen>=avail>=outer>inner (window fits on screen, chrome above viewport): {g}"
    );
    // Width containment: outerWidth == innerWidth (no side chrome), both <= screen width.
    assert_eq!(
        n("ow"),
        n("iw"),
        "outerWidth equals innerWidth (no side chrome): {g}"
    );
    assert!(n("aw") <= n("sw"), "availWidth <= screen width: {g}");
    assert!(
        n("ow") <= n("aw"),
        "window width fits the available screen: {g}"
    );
    assert!(
        n("ah") < n("sh"),
        "availHeight < screen height (menubar reserved): {g}"
    );
    // visualViewport (unpinched) must equal the layout viewport — a mismatch is an incoherence tell.
    assert_eq!(n("vw"), n("iw"), "visualViewport.width == innerWidth: {g}");
    assert_eq!(
        n("vh"),
        n("ih"),
        "visualViewport.height == innerHeight: {g}"
    );
    // macOS profile → 30-bit wide-gamut color, and pixelDepth mirrors colorDepth.
    assert_eq!(n("cd"), 30, "macOS default colorDepth is 30-bit: {g}");
    assert_eq!(n("pd"), n("cd"), "pixelDepth mirrors colorDepth: {g}");
}

// disconnect() before the async initial entry fires must cancel it — Chrome delivers the entry
// on a later task, and a page that observes-then-disconnects synchronously sees no callback.
// (A stale callback firing after disconnect is both wrong and a behavioural tell.)
#[tokio::test]
async fn intersection_observer_disconnect_cancels_initial_entry() {
    let script = r#"
        var fired = false;
        var el = document.createElement('div'); document.body.appendChild(el);
        var io = new IntersectionObserver(function(){ fired = true; });
        io.observe(el);
        io.disconnect(); // synchronous, before the scheduled initial entry
        // Give the scheduled timer a chance, then record whether the callback (wrongly) ran.
        setTimeout(function(){ document.body.setAttribute('data-io-fired', String(fired)); }, 5);
    "#;
    let out = turbo_surf_render::render_page("<body></body>", "https://x.test/", script)
        .await
        .unwrap();
    assert!(
        out.contains("data-io-fired=\"false\""),
        "disconnect() before the initial entry must cancel the callback: {out}"
    );
}

// Page-load lifecycle: the main document/window must fire the real sequence — readyState
// loading → interactive (+readystatechange, DOMContentLoaded) → complete (+readystatechange,
// window load, pageshow) — in order, with DOMContentLoaded BEFORE load. A collector that gates
// init on these otherwise never runs (the binding's readyState was a frozen 'complete', no events).
#[tokio::test]
async fn page_load_lifecycle_fires_in_order() {
    let script = r#"
        var log = [];
        document.body.setAttribute('data-rs0', document.readyState); // during scripts: "loading"
        document.addEventListener('readystatechange', function(){ log.push('rsc:' + document.readyState); });
        document.addEventListener('DOMContentLoaded', function(){ log.push('DCL:' + document.readyState); });
        window.addEventListener('DOMContentLoaded', function(){ log.push('winDCL'); });
        window.addEventListener('load', function(){
            log.push('load:' + document.readyState);
            document.body.setAttribute('data-seq', log.join('|'));
        });
        window.addEventListener('pageshow', function(){ log.push('pageshow'); });
    "#;
    let out = turbo_surf_render::render_page("<body></body>", "https://x.test/", script)
        .await
        .unwrap();
    assert!(
        out.contains(r#"data-rs0="loading""#),
        "readyState is 'loading' during scripts: {out}"
    );
    let i = out
        .find(r#"data-seq=""#)
        .expect("load fired + wrote the sequence")
        + 10;
    let j = out[i..].find('"').unwrap() + i;
    let seq = &out[i..j];
    let dcl = seq
        .find("DCL:interactive")
        .unwrap_or_else(|| panic!("DOMContentLoaded at interactive: {seq}"));
    let load = seq
        .find("load:complete")
        .unwrap_or_else(|| panic!("window load at complete: {seq}"));
    assert!(
        dcl < load,
        "DOMContentLoaded must fire BEFORE window load: {seq}"
    );
    assert!(
        seq.contains("rsc:interactive") && seq.contains("rsc:complete"),
        "readystatechange transitions: {seq}"
    );
    assert!(
        seq.contains("winDCL"),
        "DOMContentLoaded reaches window listeners: {seq}"
    );
}

// Human-input synthesizer edge cases: empty typing, delay bounds, and a degenerate A==B path
// must all behave sanely (no empty/NaN/non-monotonic output, no throw).
#[test]
fn human_input_edge_cases() {
    let script = format!(
        "{hi}\n;JSON.stringify({{\
          emptyType: __hi.typePlan('', 100),\
          delayFixed: __hi.delay(100, 0),\
          delayInRange: (function(){{ for (var i=0;i<80;i++){{ var d=__hi.delay(10,40); if(d<10||d>50) return false; }} return true; }})(),\
          ab: (function(){{ var p=__hi.path(5,5,5,5,'human'); var mono=true; for(var i=1;i<p.length;i++) if(p[i].t<=p[i-1].t) mono=false; return {{ len:p.length, mono:mono, lastx:p[p.length-1].x, lasty:p[p.length-1].y }}; }})(),\
        }})",
        hi = turbo_surf_render::HUMAN_INPUT_JS
    );
    let out = turbo_surf_render::run_with_dom("<body></body>", &script).unwrap();
    let v: serde_json::Value =
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("json {e}: {out}"));
    assert_eq!(
        v["emptyType"]["events"].as_array().map(|a| a.len()),
        Some(0),
        "empty text → no key events"
    );
    assert_eq!(
        v["emptyType"]["end"], 100.0,
        "empty typing keeps the base clock"
    );
    assert_eq!(v["delayFixed"], 100.0, "delay(base,0) == base (no jitter)");
    assert_eq!(
        v["delayInRange"], true,
        "delay stays within [base, base+jitter]"
    );
    assert!(
        v["ab"]["len"].as_u64().unwrap_or(0) >= 1,
        "degenerate A==B path still yields samples"
    );
    assert_eq!(
        v["ab"]["mono"], true,
        "A==B path timestamps still strictly increase"
    );
    assert_eq!(v["ab"]["lastx"], 5.0, "A==B path ends at the target x");
    assert_eq!(v["ab"]["lasty"], 5.0, "A==B path ends at the target y");
}

// WebGL bridge with NO host executor installed: readPixels must fall back to the synthetic
// binding's readback without throwing (the executor is optional; only present under gpu-metal).
#[test]
fn webgl_readpixels_falls_back_without_host_fn() {
    let _g = WEBGL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    turbo_surf_render::set_webgl_fn(Box::new(|_w, _h, _calls| None)); // executor declines
    let script = r#"
        var c=document.createElement('canvas'); c.width=2; c.height=2;
        var gl=c.getContext('webgl');
        var px=new Uint8Array(2*2*4);
        var threw=false; try { gl.readPixels(0,0,2,2,0x1908,0x1401,px); } catch(e){ threw=true; }
        document.body.setAttribute('data-fb', threw ? 'threw' : 'ok');
    "#;
    let out = turbo_surf_render::render_html("<body></body>", script).unwrap();
    assert!(
        out.contains(r#"data-fb="ok""#),
        "readPixels must not throw when no executor is installed: {out}"
    );
}

// WebGL→GPU bridge plumbing (no real GPU): with a stub executor installed, the isolate's WebGL
// context must RECORD a page's gl.* calls and, on readPixels, fill the destination from the
// executor's returned framebuffer. Proves the recorder + op boundary + readPixels flip/slice
// end to end; the real GPU executor is exercised separately under `gpu-metal`.
#[test]
fn webgl_readpixels_uses_the_host_executor() {
    let _g = WEBGL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Stub: return a solid-red RGBA framebuffer of the requested size.
    turbo_surf_render::set_webgl_fn(Box::new(|w, h, _calls| {
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            px.extend_from_slice(&[255u8, 0, 0, 255]);
        }
        Some(px)
    }));
    let script = r#"
        var c = document.createElement('canvas'); c.width = 4; c.height = 4;
        var gl = c.getContext('webgl');
        var b = gl.createBuffer(); gl.bindBuffer(0x8892, b);
        gl.bufferData(0x8892, new Float32Array([0,0, 1,0, 0,1]), 0x88E4);
        var vs = gl.createShader(0x8B31); gl.shaderSource(vs, 'void main(){}'); gl.compileShader(vs);
        gl.viewport(0,0,4,4); gl.clearColor(0,0,0,1); gl.clear(0x4000);
        gl.drawArrays(0x0004, 0, 3);
        var px = new Uint8Array(4*4*4);
        gl.readPixels(0,0,4,4,0x1908,0x1401,px);
        document.body.setAttribute('data-px', px[0]+','+px[1]+','+px[2]+','+px[3]);
    "#;
    let out = turbo_surf_render::render_html("<body></body>", script).unwrap();
    assert!(
        out.contains(r#"data-px="255,0,0,255""#),
        "readPixels must be filled from the host executor's framebuffer: {out}"
    );
}

// Script-created input stays untrusted; Chrome owns a nonconfigurable accessor
// on every Event instance, with an origin-relative creation timestamp.
#[test]
fn script_synthesized_input_preserves_browser_event_trust_contract() {
    let script = format!(
        "{hi}\n;(() => {{\
          const seen = {{}};\
          const el = document.createElement('div'); document.body.appendChild(el);\
          window.addEventListener('mousemove', e => {{ seen.win = e.isTrusted; }});\
          window.dispatchEvent(__hi.ev('MouseEvent','mousemove',{{clientX:3,clientY:4}}));\
          document.addEventListener('mousemove', e => {{ seen.doc = e.isTrusted; }});\
          document.dispatchEvent(__hi.ev('MouseEvent','mousemove',{{clientX:3,clientY:4}}));\
          el.addEventListener('click', e => {{ seen.node = e.isTrusted; }});\
          el.dispatchEvent(__hi.ev('MouseEvent','click',{{}}));\
          seen.plain = new MouseEvent('mousemove',{{}}).isTrusted;\
          const d = Object.getOwnPropertyDescriptor(new Event('probe'),'isTrusted');\
          seen.ownAccessor = !!(d && typeof d.get === 'function' && !d.configurable && !d.set);\
          seen.ts = __hi.ev('MouseEvent','mousemove',{{}}).timeStamp;\
          return JSON.stringify(seen);\
        }})()",
        hi = turbo_surf_render::HUMAN_INPUT_JS
    );
    let out =
        turbo_surf_render::run_with_dom("<body id=\"ts-trusted-evt\"></body>", &script).unwrap();
    let v: serde_json::Value =
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("json {e}: {out}"));
    assert_eq!(
        v["win"], false,
        "window listener must see isTrusted:false: {out}"
    );
    assert_eq!(
        v["doc"], false,
        "document listener must see isTrusted:false: {out}"
    );
    assert_eq!(
        v["node"], false,
        "node listener must see isTrusted:false: {out}"
    );
    assert_eq!(
        v["plain"], false,
        "an ordinary script event must be isTrusted:false: {out}"
    );
    assert_eq!(
        v["ownAccessor"], true,
        "isTrusted must be an own nonconfigurable accessor: {out}"
    );
    // The synthesized event's timeStamp must ride the hi-res clock (performance.now, origin-relative)
    // — NOT the binding's `new Event()` default of Date.now() (a ~1.7e12 epoch). Assert it's an
    // origin-relative magnitude (0 < ts < 1e6 ms ≈ under 16 min since timeOrigin), which cleanly
    // separates performance.now() from the epoch. (Fractionality is not asserted: on Chrome's 0.1ms
    // grid a hi-res stamp can legitimately land on an integer, so that would be a flaky proxy.)
    let ts = v["ts"].as_f64().unwrap();
    assert!(
        (0.0..1_000_000.0).contains(&ts),
        "timeStamp is origin-relative (performance.now), not the Date.now epoch: {out}"
    );
}

fn synth_path(mode: &str, ax: f64, ay: f64, bx: f64, by: f64) -> Vec<(f64, f64, f64)> {
    let script = format!(
        "{hi}\n;JSON.stringify(__hi.path({ax},{ay},{bx},{by},'{mode}'))",
        hi = turbo_surf_render::HUMAN_INPUT_JS
    );
    let out = turbo_surf_render::run_with_dom("<body></body>", &script).unwrap();
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    v.as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["x"].as_f64().unwrap(),
                p["y"].as_f64().unwrap(),
                p["t"].as_f64().unwrap(),
            )
        })
        .collect()
}

// Perpendicular distance of (px,py) from the infinite line through A→B.
fn perp_dist(a: (f64, f64), b: (f64, f64), p: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = (dx * dx + dy * dy).sqrt().max(1.0);
    ((p.0 - a.0) * dy - (p.1 - a.1) * dx).abs() / len
}

// STEP 2 — a straight-line A→B pointer sequence: collinear, monotonic, correct endpoints.
#[test]
fn straight_path_is_linear_a_to_b() {
    let pts = synth_path("straight", 0.0, 0.0, 300.0, 0.0);
    assert!(pts.len() >= 7, "enough steps: {}", pts.len());
    assert_eq!(pts.first().unwrap().0.round(), 0.0);
    assert_eq!(pts.last().unwrap().0.round(), 300.0);
    // All on the y=0 line, x monotonic non-decreasing, time strictly increasing.
    let a = (0.0, 0.0);
    let b = (300.0, 0.0);
    for w in pts.windows(2) {
        assert!(w[1].0 >= w[0].0 - 0.5, "x monotonic: {:?}", w);
        assert!(w[1].2 > w[0].2, "time increasing: {:?}", w);
    }
    let max_dev = pts
        .iter()
        .map(|&(x, y, _)| perp_dist(a, b, (x, y)))
        .fold(0.0_f64, f64::max);
    assert!(
        max_dev < 1.5,
        "straight path must not curve, max dev = {max_dev}"
    );
}

// STEP 3 — a HUMAN path A→B must look real: it curves (bows off the straight line), carries
// coordinate noise, and its velocity varies (non-uniform time deltas) — the input-entropy a
// BotGuard-class scorer looks for. Statistical, tolerant of the RNG (run a few seeds).
#[test]
fn human_path_curves_with_noise_and_varying_velocity() {
    let a = (0.0, 0.0);
    let b = (300.0, 120.0);
    // Aggregate a few generations so a single unlucky RNG draw can't flake the assertions.
    let mut curved = 0;
    let mut varied_velocity = 0;
    let mut noisy = 0;
    let runs = 6;
    for _ in 0..runs {
        let pts = synth_path("human", a.0, a.1, b.0, b.1);
        assert!(pts.len() >= 7, "enough steps");
        assert_eq!(pts.first().unwrap().0.round(), 0.0, "starts at A.x");
        assert_eq!(pts.first().unwrap().1.round(), 0.0, "starts at A.y");
        assert_eq!(pts.last().unwrap().0.round(), 300.0, "ends at B.x");
        assert_eq!(pts.last().unwrap().1.round(), 120.0, "ends at B.y");

        // Curvature: max perpendicular deviation from the A→B chord.
        let max_dev = pts
            .iter()
            .map(|&(x, y, _)| perp_dist(a, b, (x, y)))
            .fold(0.0_f64, f64::max);
        if max_dev > 8.0 {
            curved += 1;
        }

        // Sampling model: inter-event Δt clusters near a browser's ~10–15ms pointer-sampling
        // rate (NOT a per-ms firehose) — mean Δt in a sane band.
        let dts: Vec<f64> = pts.windows(2).map(|w| w[1].2 - w[0].2).collect();
        let dt_mean = dts.iter().sum::<f64>() / dts.len() as f64;
        assert!(
            dt_mean > 8.0 && dt_mean < 22.0,
            "Δt must be ~sampling rate, got {dt_mean}"
        );
        // Velocity variation now lives in SPACE (uniform sampling time, varying distance): the
        // ease profile makes mid-flight steps far longer than the slow ends.
        let dists: Vec<f64> = pts
            .windows(2)
            .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
            .collect();
        let dmean = dists.iter().sum::<f64>() / dists.len() as f64;
        let dvar = dists.iter().map(|d| (d - dmean).powi(2)).sum::<f64>() / dists.len() as f64;
        if dmean > 0.0 && dvar.sqrt() / dmean > 0.25 {
            varied_velocity += 1;
        }

        // Noise: interior points must not lie exactly on a smooth monotone-in-x line — check that
        // some steps deviate from the local linear interpolation of their neighbours.
        let mut wobble = 0.0_f64;
        for w in pts.windows(3) {
            let midx = (w[0].0 + w[2].0) / 2.0;
            let midy = (w[0].1 + w[2].1) / 2.0;
            wobble = wobble.max(((w[1].0 - midx).powi(2) + (w[1].1 - midy).powi(2)).sqrt());
        }
        if wobble > 0.7 {
            noisy += 1;
        }
        // Time strictly increasing always.
        for win in pts.windows(2) {
            assert!(win[1].2 > win[0].2, "time strictly increasing");
        }
    }
    assert!(
        curved >= runs - 1,
        "human path must curve off the chord ({curved}/{runs})"
    );
    assert!(
        varied_velocity >= runs - 1,
        "human path velocity must vary ({varied_velocity}/{runs})"
    );
    assert!(
        noisy >= runs - 1,
        "human path must carry coordinate noise ({noisy}/{runs})"
    );
}

// Full composable interaction — the real-user Google flow: move to the search box, click it
// (mousedown→dwell→mouseup→click), focus, type a query, move to the Search button, click it.
// Every gesture must fire its real event family (move stream + enter/over, down/up/click, focus/
// focusin, key down/press/input/up, blur/focusout on the focus change) in the right order.
#[tokio::test]
async fn sequence_plays_full_google_like_flow() {
    let html = "<body><input id='q' type='text'><button id='btn'>Search</button></body>";
    let script = format!(
        "{hi}\n;(() => {{\
          const rec = [];\
          const R = () => (e) => rec.push(e.type);\
          const doc = ['mousemove','mousedown','mouseup','click','mouseover','mouseout',\
            'pointerdown','pointerup','pointermove','keydown','keypress','keyup','input','focusin','focusout'];\
          for (const t of doc) document.addEventListener(t, R(), true);\
          const q = document.getElementById('q'), btn = document.getElementById('btn');\
          for (const el of [q, btn]) for (const t of ['mouseenter','mouseleave','focus','blur']) el.addEventListener(t, R());\
          __hi.sequence(document, [\
            {{ move: {{ toX: 100, toY: 30, el: q }} }}, {{ click: q }}, {{ focus: q }},\
            {{ type: 'weather' }}, {{ move: {{ toX: 260, toY: 31, el: btn }} }}, {{ click: btn }}\
          ], {{ startDelay: 40, startJitter: 40 }}).then(() => {{ document.body.setAttribute('data-seq', JSON.stringify(rec)); }});\
        }})()",
        hi = turbo_surf_render::HUMAN_INPUT_JS
    );
    let out = turbo_surf_render::render_page(html, "https://x.test/", &script)
        .await
        .unwrap();
    let start = out
        .find("data-seq=\"")
        .expect("sequence completed + recorded")
        + 10;
    let end = out[start..].find('"').unwrap() + start;
    let raw = out[start..end].replace("&quot;", "\"");
    let rec: Vec<String> =
        serde_json::from_str(&raw).unwrap_or_else(|e| panic!("seq json {e}: {raw}"));

    let has = |t: &str| rec.iter().any(|e| e == t);
    let first = |t: &str| rec.iter().position(|e| e == t);
    let last = |t: &str| rec.iter().rposition(|e| e == t);
    // Every family fired.
    for t in [
        "mousemove",
        "mousedown",
        "mouseup",
        "click",
        "keydown",
        "keyup",
        "input",
    ] {
        assert!(has(t), "missing {t} in sequence: {rec:?}");
    }
    assert!(
        has("mouseover") || has("mouseenter"),
        "no hover-enter: {rec:?}"
    );
    assert!(has("focus") || has("focusin"), "no focus: {rec:?}");
    assert!(
        has("blur") || has("focusout"),
        "no blur (button click must blur the input): {rec:?}"
    );
    // Realistic counts + ordering.
    assert_eq!(
        rec.iter().filter(|e| *e == "keydown").count(),
        7,
        "one keydown per char of 'weather': {rec:?}"
    );
    assert!(
        first("mousemove") < first("mousedown"),
        "move precedes the first press: {rec:?}"
    );
    let focus_at = first("focus").or_else(|| first("focusin")).unwrap();
    assert!(
        focus_at < first("keydown").unwrap(),
        "focus precedes typing: {rec:?}"
    );
    let blur_at = first("blur").or_else(|| first("focusout")).unwrap();
    assert!(
        blur_at > last("keydown").unwrap(),
        "blur happens after typing (on the button click): {rec:?}"
    );
    assert!(
        blur_at < last("click").unwrap(),
        "blur precedes the final button click: {rec:?}"
    );
}

// Timing fidelity: a BotGuard-class collector reads performance.now ×100+ and checks Chrome's
// clock shape — origin-relative (now() ≈ Date.now()-timeOrigin, NOT epoch), fractional, monotonic,
// 100µs-grid resolution, with a fractional timeOrigin. The old shim returned integer epoch ms.
#[test]
fn perf_clock_matches_chrome_shape() {
    let probe = r#"
        var a = performance.now(), b = performance.now();
        var deltas = [], prev = performance.now();
        for (var i=0;i<3000;i++){ var n=performance.now(); if(n>prev) deltas.push(n-prev); prev=n; }
        var minD = deltas.length ? Math.min.apply(null, deltas) : -1;
        JSON.stringify({
          origin_relative: performance.now() < 1e9,                 // ~seconds since nav, not epoch
          origin_fractional: (performance.timeOrigin % 1) !== 0,
          monotonic: b >= a,
          min_delta_grid: Math.abs(minD - 0.1) < 1e-6,              // 100µs quantum
          scale_ok: Math.abs((Date.now() - performance.timeOrigin) - performance.now()) < 50,
        })
    "#;
    let out = turbo_surf_render::run_with_dom("<body></body>", probe).unwrap();
    let v: serde_json::Value =
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("clock json: {e}: {out}"));
    assert_eq!(
        v["origin_relative"], true,
        "now() must be origin-relative, not epoch: {out}"
    );
    assert_eq!(
        v["origin_fractional"], true,
        "timeOrigin must be fractional: {out}"
    );
    assert_eq!(v["monotonic"], true, "now() must be monotonic: {out}");
    assert_eq!(
        v["min_delta_grid"], true,
        "min non-zero delta must be the 0.1ms grid: {out}"
    );
    assert_eq!(
        v["scale_ok"], true,
        "now() must ≈ Date.now()-timeOrigin: {out}"
    );
}

// rAF must deliver a fractional, origin-relative DOMHighResTimeStamp on the perf.now scale (the
// old shim passed no argument). Async: the virtual event loop fires the frame timer.
#[tokio::test]
async fn raf_passes_highres_timestamp() {
    let html = "<body></body>";
    let script = "requestAnimationFrame(function(ts){ \
        document.body.setAttribute('data-raf', JSON.stringify({ num: typeof ts === 'number', \
        origin: ts < 1e9, near: Math.abs(ts - performance.now()) < 60 })); });";
    let out = turbo_surf_render::render_page(html, "https://x.test/", script)
        .await
        .unwrap();
    assert!(out.contains(r#"data-raf="#), "rAF callback ran: {out}");
    assert!(
        out.contains("&quot;num&quot;:true") || out.contains("\"num\":true"),
        "rAF arg is a number: {out}"
    );
    assert!(
        out.contains("&quot;origin&quot;:true") || out.contains("\"origin\":true"),
        "rAF arg origin-relative: {out}"
    );
}

// rAF batching: real Chrome gives every rAF callback scheduled for one frame the SAME timestamp,
// and a callback that re-schedules runs on the NEXT frame (a later timestamp). A per-callback
// incrementing clock is a tell.
#[tokio::test]
async fn raf_batches_one_frame_timestamp_and_reschedules_next() {
    let script = r#"
        var log = [];
        function f(t){ log.push(t); }
        requestAnimationFrame(f);
        requestAnimationFrame(f);
        requestAnimationFrame(function(t){ log.push(t); requestAnimationFrame(function(t2){ log.push('R'+t2); }); });
        setTimeout(function(){ document.body.setAttribute('data-raf', JSON.stringify(log)); }, 120);
    "#;
    let out = turbo_surf_render::render_page("<body></body>", "https://x.test/", script)
        .await
        .unwrap();
    let i = out.find(r#"data-raf=""#).expect("rAF frames ran") + 10;
    let j = out[i..].find('"').unwrap() + i;
    let raw = out[i..j].replace("&quot;", "\"");
    let log: Vec<serde_json::Value> =
        serde_json::from_str(&raw).unwrap_or_else(|e| panic!("raf json {e}: {raw}"));
    assert!(log.len() >= 4, "3 same-frame + 1 rescheduled: {raw}");
    let t0 = log[0].as_f64().unwrap();
    assert_eq!(
        log[1].as_f64(),
        Some(t0),
        "same-frame rAFs share one timestamp"
    );
    assert_eq!(
        log[2].as_f64(),
        Some(t0),
        "same-frame rAFs share one timestamp"
    );
    let resched = log[3].as_str().unwrap();
    let t2: f64 = resched.strip_prefix('R').unwrap().parse().unwrap();
    assert!(
        t2 > t0,
        "a re-scheduled rAF fires on a LATER frame ({t2} > {t0})"
    );
}

// Anti-bot fingerprint fidelity vs real Chrome (measured diffs it must close): (1) canvas/WebGL
// context methods must report native `.toString()`, not JS source (anti-tamper); (2) the WebGL
// identity must be the real GPU (ANGLE Metal / Apple), not SwiftShader, with real limits +
// extension count; (3) the greased UA-CH brand must be `Not_A Brand;v=8` in the middle slot,
// matching the on-wire sec-ch-ua; (4) pdfViewerEnabled/mimeTypes/Notification coherence.
#[test]
fn chrome_fingerprint_identity_is_coherent() {
    let probe = r#"
        var c1 = document.createElement('canvas');
        var gl = c1.getContext('webgl');
        var dbg = gl.getExtension('WEBGL_debug_renderer_info');
        var ts = Function.prototype.toString;
        var out = {
          renderer: gl.getParameter(dbg.UNMASKED_RENDERER_WEBGL),
          vendor: gl.getParameter(dbg.UNMASKED_VENDOR_WEBGL),
          maxTex: gl.getParameter(gl.MAX_TEXTURE_SIZE),
          extCount: gl.getSupportedExtensions().length,
          getParamNative: ts.call(gl.getParameter).indexOf('[native code]') >= 0,
          toDataURLNative: ts.call(document.createElement('canvas').toDataURL).indexOf('[native code]') >= 0,
          getContextNative: ts.call(document.createElement('canvas').getContext).indexOf('[native code]') >= 0,
          brands: navigator.userAgentData.brands.map(function(b){return b.brand+' '+b.version;}).join(','),
          deviceMemory: navigator.deviceMemory,
          pdf: navigator.pdfViewerEnabled,
          mimeLen: navigator.mimeTypes.length,
          notif: (typeof Notification !== 'undefined') ? Notification.permission : 'absent',
          tz: Intl.DateTimeFormat().resolvedOptions().timeZone,
        };
        document.body.setAttribute('data-fp', JSON.stringify(out));
    "#;
    let out = turbo_surf_render::render_html("<body></body>", probe).unwrap();
    let start = out.find("data-fp=\"").expect("data-fp present") + 9;
    let end = out[start..].find('"').unwrap() + start;
    let raw = out[start..end]
        .replace("&quot;", "\"")
        .replace("&amp;", "&");
    let v: serde_json::Value =
        serde_json::from_str(&raw).unwrap_or_else(|e| panic!("fp json: {e}: {raw}"));

    let renderer = v["renderer"].as_str().unwrap_or("");
    assert!(
        renderer == "ANGLE (Apple, ANGLE Metal Renderer: Apple M1, Unspecified Version)",
        "standalone render presents a Chrome-on-macOS WebGL identity: {renderer}"
    );
    assert!(
        !renderer.contains("SwiftShader"),
        "SwiftShader leak: {renderer}"
    );
    assert_eq!(v["vendor"], "Google Inc. (Apple)");
    assert_eq!(v["maxTex"], 16384);
    assert_eq!(v["extCount"], 39);
    assert_eq!(
        v["getParamNative"], true,
        "getParameter.toString must be native"
    );
    assert_eq!(
        v["toDataURLNative"], true,
        "toDataURL.toString must be native"
    );
    assert_eq!(
        v["getContextNative"], true,
        "getContext.toString must be native"
    );
    // The default release's major-seeded GREASE brand order matches the wire header.
    let release = turbo_surf_core::browser::default_release();
    let brands = turbo_surf_core::fingerprint::brand_versions(
        release.major,
        &release.major.to_string(),
        false,
    )
    .iter()
    .map(|item| format!("{} {}", item.brand, item.version))
    .collect::<Vec<_>>()
    .join(",");
    assert_eq!(v["brands"], brands);
    assert_eq!(v["deviceMemory"], release.default_device_memory);
    assert_eq!(v["pdf"], true);
    assert_eq!(v["mimeLen"], 2);
    assert_eq!(v["notif"], "default");
    assert!(
        v["tz"].as_str().map(|s| !s.is_empty()).unwrap_or(false),
        "timezone present"
    );
}

// Runtime fingerprint override: every navigator field has a default and is
// controllable via set_fingerprint (the MCP `set_fingerprint` tool). Uses
// render_html (a fresh isolate per call, so ENV_BOOTSTRAP re-reads the override),
// writing the values into the DOM to assert on the hydrated output.
#[test]
fn fingerprint_override_applies_and_resets() {
    let _g = FP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let probe = "document.body.setAttribute('data-fp', \
        navigator.platform + '|' + navigator.hardwareConcurrency + '|' + \
        navigator.languages.join(',') + '|' + screen.width + '|' + \
        navigator.userAgentData.brands.find(b=>b.brand==='Google Chrome').version + '|' + navigator.deviceMemory)";

    turbo_surf_render::set_fingerprint(
        r#"{"platform":"Win32","hardwareConcurrency":16,"languages":["en-GB","en"],
            "screen":{"width":2560,"height":1440},"chromeMajor":150}"#,
    );
    let out = turbo_surf_render::render_html("<body></body>", probe).unwrap();
    assert!(
        out.contains("data-fp=\"Win32|16|en-GB,en|2560|150|8\""),
        "override not applied: {out}"
    );

    // Reset restores the registry default release's macOS defaults.
    turbo_surf_render::set_fingerprint("{}");
    let out = turbo_surf_render::render_html("<body></body>", probe).unwrap();
    let release = turbo_surf_core::browser::default_release();
    let expected = format!(
        "data-fp=\"MacIntel|8|en-US,en|1920|{}|{}\"",
        release.major, release.default_device_memory
    );
    assert!(out.contains(&expected), "reset to defaults failed: {out}");
}

// Native-function fidelity: page JS that does `fetch.toString()` (a common
// anti-bot probe) must see "[native code]", not our polyfill's JS source — and
// the toString trap must report itself native too.
#[test]
fn shimmed_builtins_report_native() {
    assert_eq!(
        run_with_dom("<body></body>", "fetch.toString()").unwrap(),
        "function fetch() { [native code] }"
    );
    assert_eq!(
        run_with_dom("<body></body>", "setTimeout.toString()").unwrap(),
        "function setTimeout() { [native code] }"
    );
    assert_eq!(
        run_with_dom("<body></body>", "Function.prototype.toString.toString()").unwrap(),
        "function toString() { [native code] }"
    );
    // A genuine page function must still reveal its JS source (we only mask shims).
    assert_eq!(
        run_with_dom("<body></body>", "(function foo(){return 1}).toString()").unwrap(),
        "function foo(){return 1}"
    );
}

// Setting `location.href` must DECOMPOSE the URL into pathname/search/hash/host/etc.
// Next's app-router reads usePathname()/useSearchParams() off these; a static location
// (browser_env's plain object) left pathname at "/" so the payroll login route guard saw
// a protected route and rendered "Redirecting…" instead of the form.
#[test]
fn location_href_decomposes_into_components() {
    let out = run_with_dom(
        "<body></body>",
        r#"
        location.href = "https://app.example/login?next=%2Fhome&x=1#frag";
        JSON.stringify({
          pathname: location.pathname, search: location.search, hash: location.hash,
          host: location.host, hostname: location.hostname, protocol: location.protocol,
          origin: location.origin,
        });
        "#,
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["pathname"], "/login", "{out}");
    assert_eq!(v["search"], "?next=%2Fhome&x=1", "{out}");
    assert_eq!(v["hash"], "#frag", "{out}");
    assert_eq!(v["host"], "app.example", "{out}");
    assert_eq!(v["protocol"], "https:", "{out}");
    assert_eq!(v["origin"], "https://app.example", "{out}");
}

// FormData — PropelAuth + form libs build credential payloads with it during hydration;
// deno_core ships none, so the login bundle crashed with "FormData is not defined".
#[test]
fn form_data_present_and_spec_shaped() {
    let out = run_with_dom(
        "<body></body>",
        r#"
        const fd = new FormData();
        fd.append("a", "1"); fd.append("a", "2"); fd.set("b", "3"); fd.set("a", "9");
        JSON.stringify({
          a: fd.getAll("a"), b: fd.get("b"), hasB: fd.has("b"),
          entries: [...fd.entries()],
        });
        "#,
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        v["a"],
        serde_json::json!(["9"]),
        "set must replace all: {out}"
    );
    assert_eq!(v["b"], "3", "{out}");
    assert_eq!(v["hasB"], true, "{out}");
}

// The interactive-SPA capability: a LIVE PageSession keeps the hydrated app's JS alive,
// so a dispatched event re-enters a delegated listener (the way React 17+ delegates all
// events at the root) and the re-render is observable — none of which works on the
// stateless render_* paths (they serialize + reset, killing the running app). This is
// the foundation for driving an authenticated SPA login through the shim.
#[tokio::test]
async fn live_session_dispatches_events_into_running_app() {
    // A root-delegated click listener (React-style): one listener on `document`, the
    // handler reads event.target and re-renders. Clicking the (deep) button must bubble
    // up to it. Also a controlled-input-style `input` listener mirroring value → text.
    let html = r#"<body>
      <div id="app">
        <button id="btn">+</button>
        <span data-test-id="count">0</span>
        <input id="field" />
        <span data-test-id="echo"></span>
      </div>
      <script>
        let n = 0;
        document.addEventListener('click', (e) => {
          if (e.target && e.target.id === 'btn') {
            n++;
            document.querySelector('[data-test-id="count"]').textContent = String(n);
          }
        });
        document.addEventListener('input', (e) => {
          if (e.target && e.target.id === 'field') {
            document.querySelector('[data-test-id="echo"]').textContent = e.target.value;
          }
        });
      </script>
    </body>"#;

    let mut session = PageSession::open(
        html,
        "https://example.test/",
        "",
        "",
        DEFAULT_RENDER_BUDGET_MS,
    )
    .await
    .expect("session opens");

    // Dispatch a bubbling click on the deep button — must reach the document listener.
    let click = r#"document.getElementById('btn').dispatchEvent(
        new MouseEvent('click', { bubbles: true, cancelable: true }));"#;
    session.eval(click).await.unwrap();
    assert!(
        session.serialize().contains(r#"data-test-id="count">1<"#),
        "delegated click handler must run + re-render: {}",
        session.serialize()
    );

    // State persists across ops — a second click increments again (proves the app is
    // alive between calls, not re-hydrated from a string each time).
    session.eval(click).await.unwrap();
    assert!(
        session.serialize().contains(r#"data-test-id="count">2<"#),
        "running app state must persist across ops: {}",
        session.serialize()
    );

    // Controlled-input: set value + dispatch `input` → the delegated handler mirrors it.
    let fill = r#"const f = document.getElementById('field'); f.value = 'hello';
        f.dispatchEvent(new InputEvent('input', { bubbles: true }));"#;
    session.eval(fill).await.unwrap();
    assert!(
        session
            .serialize()
            .contains(r#"data-test-id="echo">hello<"#),
        "input event must reach the controlled-input handler: {}",
        session.serialize()
    );

    session.close();
}

// RSC soft-nav must preserve the target's QUERY STRING. Next App Router client
// navigation (`router.push('/x?employeeIds=42')`) fetches the target's RSC flight with
// an `RSC` header; we record the target on `the engine namespace.rscNav` and the live-session driver hard-
// reloads it. Recording only `u.pathname` dropped the query, so the off-cycle termination
// flow (which passes the selected employee as `?employeeIds=`) landed on the bare route and
// `waitForURL(/…\/termination\?employeeIds=/)` never matched. The recorded target must keep
// the app query but STRIP Next's internal `_rsc` cache-buster (a hard reload carrying `_rsc`
// returns a flight payload, not HTML).
#[tokio::test]
async fn rsc_soft_nav_preserves_query_and_strips_rsc_param() {
    let html = r#"<body><div id="app">people</div></body>"#;
    let mut session = PageSession::open(
        html,
        "https://example.test/entity/x/admin/people/active",
        "",
        "",
        DEFAULT_RENDER_BUDGET_MS,
    )
    .await
    .expect("session opens");

    let nav = session
        .eval_engine(
            r#"__tsNs.rscNav = '';
        globalThis.fetch('/entity/x/admin/payroll/off-cycle/new/termination?employeeIds=42&_rsc=abc123',
            { headers: { RSC: '1' } }).catch(() => {});
        globalThis.__RESULT = __tsNs.rscNav || '';"#,
        )
        .await
        .unwrap();
    assert_eq!(
        nav, "/entity/x/admin/payroll/off-cycle/new/termination?employeeIds=42",
        "__tsNs.rscNav must preserve the app query string (employeeIds) and drop Next's _rsc param"
    );

    session.close();
}

// the engine namespace.tcResolveScoped must apply a Locator.filter({hasNotText}) BEFORE indexing, so
// `cards.filter({hasNotText: x}).first().getByTestId('y')` scopes the child to the SAME
// element the static read path picks. The pay-schedule delete-409 guard does exactly this
// (target a SEEDED card by filtering OUT the just-created one); without filter-in-scope the
// child resolved against the unfiltered set → the toggle click landed on the wrong card and
// its delete button never revealed.
#[tokio::test]
async fn scoped_resolve_applies_filter_before_indexing() {
    let html = r#"<body>
      <div class="card"><span>alpha cycle</span><button data-test-id="del">x</button></div>
      <div class="card"><span>beta seeded</span><button data-test-id="del">x</button></div>
    </body>"#;
    let mut session = PageSession::open(
        html,
        "https://example.test/",
        "",
        "",
        DEFAULT_RENDER_BUDGET_MS,
    )
    .await
    .expect("session opens");

    // Scope: `.card` filtered to NOT contain "alpha cycle", first → the beta card; leaf = its
    // del button. The resolved element's parent card text must be the BETA card's.
    let card_text = session
        .eval_engine(
            r#"__tsNs.tcResolveScoped(
            [{ sel: '.card', idx: 0, filter: { hasNotText: 'alpha cycle' } }],
            { selector: '[data-test-id="del"]' });
        const arr = JSON.parse(globalThis.__RESULT);
        const all = document.querySelectorAll('*');
        const el = arr.length ? all[arr[0].idx] : null;
        globalThis.__RESULT = el ? el.parentNode.textContent : 'NONE';"#,
        )
        .await
        .unwrap();
    assert!(
        card_text.contains("beta seeded") && !card_text.contains("alpha"),
        "filtered scope must resolve the del button inside the BETA card, got: {card_text}"
    );

    session.close();
}

// Mirrors the payroll /login hydration crash: the page's client JS (Next.js +
// the PropelAuth SDK) uses WHATWG `URL` / `URLSearchParams` while building the
// login form. deno_core doesn't ship those globals, so hydration died with
// "ReferenceError: URL is not defined" and the `login-email-input` never
// rendered. The render tier must provide them.
#[test]
fn whatwg_url_available_for_hydration() {
    let html = render_html(
        "<body><div id='root'></div></body>",
        r#"
        const u = new URL("https://app.example/login?next=%2Fhome");
        const sp = new URLSearchParams(u.search);
        const root = document.getElementById('root');
        const input = document.createElement('input');
        input.setAttribute('data-testid', 'login-email-input');
        input.setAttribute('data-next', sp.get('next'));
        input.setAttribute('data-host', u.hostname);
        input.setAttribute('data-proto', u.protocol);
        root.appendChild(input);
        "#,
    )
    .unwrap();
    assert!(
        html.contains(r#"data-testid="login-email-input""#),
        "login form should render after hydration: {html}"
    );
    assert!(
        html.contains(r#"data-next="/home""#),
        "URLSearchParams.get must decode: {html}"
    );
    assert!(
        html.contains(r#"data-host="app.example""#),
        "URL.hostname must parse: {html}"
    );
    assert!(
        html.contains(r#"data-proto="https:""#),
        "URL.protocol must parse: {html}"
    );
}

// document.createTreeWalker — MUI's DataGrid / focus-trap walks the tree with it; its
// absence threw "createTreeWalker is not a function" and blanked the whole page.
#[test]
fn create_tree_walker_walks_the_dom() {
    let out = run_with_dom(
        "<body><div id='r'><a id='a1'>1</a><span><a id='a2'>2</a></span><a id='a3'>3</a></div></body>",
        r#"
        const root = document.getElementById('r');
        const w = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT, {
          acceptNode: (n) => n.tagName === 'A' ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_SKIP,
        });
        const ids = [];
        let n; while ((n = w.nextNode())) ids.push(n.getAttribute('id'));
        ids.join(',');
        "#,
    )
    .unwrap();
    assert_eq!(
        out, "a1,a2,a3",
        "TreeWalker must visit accepted <a> in document order"
    );
}

// Host evaluation runs outside a page script. External classic scripts receive
// their real currentScript element in the lifecycle/resource regression suite.
#[test]
fn host_evaluation_has_no_current_script() {
    let out = run_with_dom(
        "<body><div id='root'></div></body>",
        "String(document.currentScript === null)",
    )
    .unwrap();
    assert_eq!(out, "true");
}

// Shadow content belongs to its independent native root. A light-DOM HTML snapshot
// preserves the host but cannot serialize a shadow tree as ordinary children.
#[test]
fn attach_shadow_keeps_native_tree_content_separate_from_light_dom() {
    let html=render_html("<body><div id='host'></div></body>",r#"
        const host=document.createElement('div');document.getElementById('host').appendChild(host);
        const root=host.attachShadow({mode:'open'});root.host.setAttribute('data-host-ok','1');
        const input=document.createElement('input');input.setAttribute('data-testid','shadow-input');root.appendChild(input);
        host.setAttribute('data-shadow-live',String(root instanceof ShadowRoot && root.nodeType===11
          && root.querySelector('input')===input && host.querySelector('input')===null
          && input.getRootNode()===root && host.shadowRoot===root));
    "#).unwrap();
    assert!(
        !html.contains(r#"data-testid="shadow-input""#),
        "shadow children must stay outside serialized light DOM: {html}"
    );
    assert!(
        html.contains(r#"data-host-ok="1""#),
        "ShadowRoot.host preserves native host identity: {html}"
    );
    assert!(
        html.contains(r#"data-shadow-live="true""#),
        "shadow nodes must remain queryable in the live native root: {html}"
    );
}

// The React Server Components client reads the flight payload as a ReadableStream,
// and fetch/abortable work needs AbortController. deno_core ships neither.
#[tokio::test]
async fn readable_stream_and_abort_controller_present() {
    let html = render_page(
        "<body><div id='root'></div></body>",
        "about:blank",
        r#"
        (async () => {
          const rs = new ReadableStream({
            start(c) { c.enqueue("alpha"); c.enqueue("beta"); c.close(); },
          });
          const reader = rs.getReader();
          let parts = [];
          for (;;) { const { value, done } = await reader.read(); if (done) break; parts.push(value); }
          const ac = new AbortController();
          const aborted0 = ac.signal.aborted;
          ac.abort();
          document.getElementById('root').setAttribute('data-parts', parts.join(','));
          document.getElementById('root').setAttribute('data-abort', String(aborted0) + '->' + String(ac.signal.aborted));
        })();
        "#,
    )
    .await
    .unwrap();
    assert!(
        html.contains(r#"data-parts="alpha,beta""#),
        "ReadableStream reader must yield chunks: {html}"
    );
    assert!(
        // Chrome 156 escapes `>` in serialized attribute values.
        html.contains(r#"data-abort="false-&gt;true""#),
        "AbortController.abort must flip signal: {html}"
    );
}

// RSC flight is a STREAMING producer: the controller is enqueued/closed LATER than the
// first read() (flight rows arrive as `__next_f` pushes; close fires on DOMContentLoaded).
// A read() that hits an empty-but-OPEN stream must PARK until the next enqueue/close —
// returning {done:true} there truncates the flight mid-stream and the render never
// converges. This drives the producer from a timer AFTER the reader has already parked.
#[tokio::test]
async fn readable_stream_parks_for_async_producer() {
    let html = render_page(
        "<body><div id='root'></div></body>",
        "about:blank",
        r#"
        (async () => {
          let ctrl;
          const rs = new ReadableStream({ start(c) { ctrl = c; } }); // empty at start
          // Producer runs on later turns, AFTER read() has parked on the empty stream.
          setTimeout(() => ctrl.enqueue("one"), 0);
          setTimeout(() => ctrl.enqueue("two"), 0);
          setTimeout(() => ctrl.close(), 0);
          const reader = rs.getReader();
          const parts = [];
          for (;;) { const { value, done } = await reader.read(); if (done) break; parts.push(value); }
          document.getElementById('root').setAttribute('data-parts', parts.join(','));
        })();
        "#,
    )
    .await
    .unwrap();
    assert!(
        html.contains(r#"data-parts="one,two""#),
        "reader must park on an empty-open stream and resume on later enqueue/close, \
         not report EOF early: {html}"
    );
}

// File / Blob / FileReader / Headers — auth SDKs + analytics (PostHog) reference these
// during hydration; their absence aborted PostHog init ("File/Headers is not defined")
// and a fetch Response with no `headers` crashed Next's RSC client navigation
// (`res.headers.get('content-type')`). Verify the globals exist and the fetch Response
// exposes a working `headers`.
#[tokio::test]
async fn web_platform_globals_for_hydration() {
    let out = render_html(
        "<body><div id='root'></div></body>",
        r#"
        const fr = new FileReader();
        const f = new File(["hi"], "a.txt", { type: "text/plain" });
        const h = new Headers({ "Content-Type": "text/x-component" });
        const out = document.getElementById('root');
        out.setAttribute('data-file', String(f.name) + ":" + String(f.size));
        out.setAttribute('data-blob', String(new Blob(["abcd"]).size));
        out.setAttribute('data-hdr', String(h.get("content-type")));   // case-insensitive
        out.setAttribute('data-types', [typeof File, typeof Blob, typeof FileReader, typeof Headers].join(','));
        "#,
    )
    .unwrap();
    assert!(out.contains(r#"data-file="a.txt:2""#), "File: {out}");
    assert!(out.contains(r#"data-blob="4""#), "Blob.size: {out}");
    assert!(
        out.contains(r#"data-hdr="text/x-component""#),
        "Headers.get (ci): {out}"
    );
    assert!(
        out.contains(r#"data-types="function,function,function,function""#),
        "all four globals defined: {out}"
    );
}

// Constructable stylesheets (emotion/MUI) + the extra HTML*Element constructors the
// binding's ctor list omits. A missing `CSSStyleSheet`/`HTMLDialogElement`
// reference aborted the chunk mid-hydration and blanked the whole tree.
#[tokio::test]
async fn constructable_stylesheet_and_extra_html_element_ctors() {
    let out = render_html(
        "<body><dialog id='d'></dialog><div id='root'></div></body>",
        r#"
        const sheet = new CSSStyleSheet();
        sheet.replaceSync("a{color:red}");
        sheet.insertRule("b{color:blue}", 0);
        document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
        const root = document.getElementById('root');
        root.setAttribute('data-rules', String(sheet.cssRules.length));
        root.setAttribute('data-adopted', String(document.adoptedStyleSheets.length));
        root.setAttribute('data-ctors', [typeof CSSStyleSheet, typeof HTMLDialogElement, typeof HTMLTableRowElement].join(','));
        // tag-keyed instanceof on a real node
        root.setAttribute('data-isdialog', String(document.getElementById('d') instanceof HTMLDialogElement));
        "#,
    )
    .unwrap();
    assert!(out.contains(r#"data-rules="2""#), "cssRules: {out}");
    assert!(
        out.contains(r#"data-adopted="1""#),
        "adoptedStyleSheets: {out}"
    );
    assert!(
        out.contains(r#"data-ctors="function,function,function""#),
        "ctors defined: {out}"
    );
    assert!(
        out.contains(r#"data-isdialog="true""#),
        "dialog node instanceof HTMLDialogElement: {out}"
    );
}

// crypto.subtle.digest (real SHA-256), BroadcastChannel, and WebSocket — auth SDKs
// (PropelAuth) + analytics use these during hydration. WebSocket must not hang/throw.
#[tokio::test]
async fn crypto_subtle_websocket_broadcastchannel_present() {
    let html = render_page(
        "<body><div id='root'></div></body>",
        "https://example.test/",
        r#"
        (async () => {
          const buf = await crypto.subtle.digest("SHA-256", new TextEncoder().encode("abc"));
          const hex = Array.from(new Uint8Array(buf)).map((b) => b.toString(16).padStart(2, "0")).join("");
          const root = document.getElementById("root");
          root.setAttribute("data-sha", hex);
          root.setAttribute("data-ws", typeof WebSocket);
          root.setAttribute("data-bc", typeof BroadcastChannel);
          const ws = new WebSocket("wss://x/y"); // must not throw or hang
          root.setAttribute("data-ws-state", String(ws.readyState));
          const bc = new BroadcastChannel("t"); let got = "";
          const bc2 = new BroadcastChannel("t"); bc2.onmessage = (e) => { got = e.data; root.setAttribute("data-bc-msg", got); };
          bc.postMessage("ping");
        })();
        "#,
    )
    .await
    .unwrap();
    assert!(
        html.contains(
            r#"data-sha="ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad""#
        ),
        "SHA-256(\"abc\") must match the known vector: {html}"
    );
    assert!(
        html.contains(r#"data-ws="function""#) && html.contains(r#"data-ws-state="0""#),
        "WebSocket stub present + CONNECTING: {html}"
    );
    assert!(
        html.contains(r#"data-bc="function""#),
        "BroadcastChannel present: {html}"
    );
    assert!(
        html.contains(r#"data-bc-msg="ping""#),
        "BroadcastChannel delivers same-name messages: {html}"
    );
}

// Web globals deno_core lacks but app bundles use (TextEncoder/Decoder round-trip,
// crypto.getRandomValues, btoa/atob). A bundle touching any of these mid-hydration
// would otherwise crash with "X is not defined".
#[test]
fn encoding_crypto_base64_globals_present() {
    let out = run_with_dom(
        "<body></body>",
        r#"
        const enc = new TextEncoder().encode("héllo");
        const back = new TextDecoder().decode(enc);
        const rnd = new Uint8Array(4); crypto.getRandomValues(rnd);
        JSON.stringify({ roundtrip: back, bytes: enc.length, uuid: typeof crypto.randomUUID, b64: btoa("hi"), un: atob(btoa("hi")) });
        "#,
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["roundtrip"], "héllo", "{out}");
    assert_eq!(v["bytes"], 6, "héllo is 6 UTF-8 bytes: {out}");
    assert_eq!(
        v["uuid"], "undefined",
        "about:blank is not a secure context"
    );
    assert_eq!(v["b64"], "aGk=", "{out}");
    assert_eq!(v["un"], "hi", "{out}");
}

// The `CSS` interface (CSS.supports / CSS.escape). Google's deferred `xjs` bundle — and
// feature-detecting UI/CSS-in-JS libraries generally — reference the `CSS` global at
// load; deno_core ships none, so the bundle aborted mid-hydration with
// "CSS is not defined" (seen on google.com). A minimal namespace with a working
// `supports` (parses the value shape, always "supported" headless) + spec `escape`.
#[test]
fn css_interface_global_present() {
    let out = run_with_dom(
        "<body></body>",
        r#"
        JSON.stringify({
          t: typeof CSS,
          fn: typeof CSS.supports,
          sup2: CSS.supports("display", "flex"),
          sup1: CSS.supports("(display: grid)"),
          esc: CSS.escape("a.b#c"),
          escLead: CSS.escape("1x"),
        });
        "#,
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["t"], "object", "window.CSS is a namespace object: {out}");
    assert_eq!(v["fn"], "function", "{out}");
    assert_eq!(v["sup2"], true, "{out}");
    assert_eq!(v["sup1"], true, "{out}");
    // CSS.escape escapes CSS-syntax chars; a leading digit is escaped as a hex code point.
    assert_eq!(v["esc"], "a\\.b\\#c", "{out}");
    assert_eq!(v["escLead"], "\\31 x", "{out}");
}

// XMLHttpRequest must expose the EventTarget surface (`addEventListener` / `removeEventListener`)
// like a real XHR — Google's home-page bundle wires its request via
// `req.addEventListener('load'/'readystatechange', …)` rather than the `onload` property, and
// our stub only had the `on*` props, so it crashed with
// "b.i.req.addEventListener is not a function" and aborted the module.
#[tokio::test]
async fn xhr_add_event_listener_fires_load() {
    let port = spawn_json_server(r#"{"ok":1}"#).await;
    let html = render_page(
        "<body><div id='root'>loading</div></body>",
        &base(port),
        r#"
        const xhr = new XMLHttpRequest();
        let states = 0;
        xhr.addEventListener('readystatechange', () => { states++; });
        xhr.addEventListener('load', () => {
          document.getElementById('root').textContent = 'loaded:' + xhr.status + ':' + (states > 0);
        });
        xhr.open('GET', '/data.json');
        xhr.send();
        "#,
    )
    .await
    .unwrap()
    .replace("&nbsp;", " ");
    assert!(
        html.contains("loaded:200:true"),
        "xhr.addEventListener('load') must fire + readystatechange listeners run: {html}"
    );
}

// Opening a post-parse stream replaces the tree while preserving Document identity.
// https://html.spec.whatwg.org/multipage/dynamic-markup-insertion.html#document-open-steps
#[test]
fn document_open_close_replace_tree_and_preserve_document() {
    let html = render_html(
        "<body><div id='keep'>x</div></body>",
        r#"
        const old = document.getElementById('keep');
        if (Object.hasOwn(document, 'readyState')) throw Error('own readiness descriptor');
        const read = Object.getOwnPropertyDescriptor(Document.prototype, 'readyState').get;
        const d = document.open();
        const opened = document.readyState;
        if (read.call(d) !== opened) throw Error('borrowed readiness getter');
        d.write("<p class='wrote'>hi</p>");
        document.close();
        const wrote = document.querySelector('.wrote');
        wrote.setAttribute('data-open-ok', String(d === document));
        wrote.setAttribute('data-old-detached', String(!old.isConnected && old.ownerDocument === d));
        wrote.setAttribute('data-phases', opened + ':' + document.readyState);
        "#,
    )
    .unwrap();
    assert!(
        html.contains(r#"data-open-ok="true""#),
        "document.open() must return the document: {html}"
    );
    assert!(
        html.contains(r#"class="wrote""#),
        "document.write after open() must land: {html}"
    );
    assert!(
        !html.contains(r#"id="keep""#) && html.contains(r#"data-old-detached="true""#),
        "document.open() must detach the old tree without changing its owner: {html}"
    );
    assert!(
        html.contains(r#"data-phases="loading:complete""#),
        "document.close() must finish the new input stream: {html}"
    );
}

// performance.mark()/measure() must return the PerformanceEntry they create — Nike's
// Boomerang timing code destructures `const {startTime} = window.performance.mark(name)`
// (and reads `.duration`/`.entryType` off the measure), so a `mark()` returning undefined
// crashed with "Cannot destructure property 'startTime' of … as it is undefined".
#[test]
fn performance_mark_measure_return_entries() {
    let out = run_with_dom(
        "<body></body>",
        r#"
        const m = performance.mark("boot");
        const ms = performance.measure("span", "boot");
        JSON.stringify({
          sType: typeof m.startTime, dur: m.duration, et: m.entryType, nm: m.name,
          msStart: typeof ms.startTime, msDur: typeof ms.duration, msEt: ms.entryType, msNm: ms.name,
        });
        "#,
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["sType"], "number", "mark().startTime is a number: {out}");
    assert_eq!(v["dur"], 0, "a mark has zero duration: {out}");
    assert_eq!(v["et"], "mark", "{out}");
    assert_eq!(v["nm"], "boot", "{out}");
    assert_eq!(v["msStart"], "number", "{out}");
    assert_eq!(v["msDur"], "number", "{out}");
    assert_eq!(v["msEt"], "measure", "{out}");
    assert_eq!(v["msNm"], "span", "{out}");
}

// React 18's scheduler drains its work queue via a MessageChannel (port2.postMessage
// → port1.onmessage). Without it, scheduled work (the hydration/mount the entry
// queues) never runs and nothing paints. MessageChannel must route a message to the
// other port's onmessage, drained by the timer/hydration pump.
#[test]
fn message_channel_drives_scheduled_work() {
    let html = render_html(
        "<body><div id='root'></div></body>",
        r#"
        const ch = new MessageChannel();
        ch.port1.onmessage = () => {
          const i = document.createElement('input');
          i.setAttribute('data-testid', 'scheduled');
          document.getElementById('root').appendChild(i);
        };
        ch.port2.postMessage(null); // schedule work — must reach port1.onmessage
        "#,
    )
    .unwrap();
    assert!(
        html.contains(r#"data-testid="scheduled""#),
        "MessageChannel must deliver to the other port's onmessage: {html}"
    );
}

// --- hydration (the headline tier-3 capability) -----------------------------
#[test]
fn page_script_hydrates_then_serializes() {
    let html = render_html(
        "<html><body><div id='app'></div></body></html>",
        r#"
        const app = document.getElementById('app');
        app.innerHTML = '<p class="msg">hydrated</p>';
        setTimeout(() => {
          const span = document.createElement('span');
          span.textContent = 'fromtimer';
          app.appendChild(span);
        }, 10);
        "#,
    )
    .unwrap();
    assert!(
        html.contains(r#"<p class="msg">hydrated</p>"#),
        "got: {html}"
    );
    assert!(html.contains("<span>fromtimer</span>"), "got: {html}");
}

#[tokio::test]
async fn mock_spa_hydrates_into_root() {
    // A framework-shaped bundle: mounts into #root, holds state, re-renders after an
    // effect (setTimeout) — the SPA hydration path end to end.
    let bundle = r#"
        const root = document.getElementById('root');
        let state = { count: 0, items: ['a', 'b'] };
        function render() {
          root.innerHTML = '';
          const app = document.createElement('div');
          app.setAttribute('class', 'app');
          const h = document.createElement('h1');
          h.textContent = 'Count: ' + state.count;
          app.appendChild(h);
          const ul = document.createElement('ul');
          for (const it of state.items) {
            const li = document.createElement('li');
            li.textContent = it;
            ul.appendChild(li);
          }
          app.appendChild(ul);
          root.appendChild(app);
        }
        render();                                   // initial mount
        setTimeout(() => {                          // effect → setState → re-render
          state.count = 5;
          state.items.push('c');
          render();
        }, 10);
    "#;
    let html = render_page(
        "<html><body><div id='root'></div></body></html>",
        "https://x.test/",
        bundle,
    )
    .await
    .unwrap()
    .replace("&nbsp;", " ");
    assert!(html.contains(r#"<div class="app">"#), "got: {html}");
    assert!(html.contains("<h1>Count: 5</h1>"), "got: {html}");
    assert!(html.contains("<li>c</li>"), "got: {html}");
}

#[tokio::test]
async fn async_promise_hydration_resolves() {
    let html = render_html_async(
        "<html><body><div id='app'></div></body></html>",
        r#"
        Promise.resolve().then(() => {
          document.getElementById('app').innerHTML = '<p>micro</p>';
        });
        (async () => {
          await new Promise((r) => setTimeout(r, 5));
          const s = document.createElement('span');
          s.textContent = 'awaited';
          document.getElementById('app').appendChild(s);
        })();
        "#,
    )
    .await
    .unwrap();
    assert!(html.contains("<p>micro</p>"), "got: {html}");
    assert!(html.contains("<span>awaited</span>"), "got: {html}");
}

// --- DOM shims the render tier adds for real-world bundles (jQuery etc.) -----
#[test]
fn get_elements_by_tag_name_on_detached_subtree() {
    // jQuery's support probe builds a DETACHED div and reads
    // `div.getElementsByTagName('input')[0]`; the native query matches only
    // connected nodes, so the extension walks `children` instead.
    let out = run_with_dom(
        "<body></body>",
        r#"
        const div = document.createElement('div');
        div.innerHTML = '<input type="checkbox"><span>x</span><input>';
        JSON.stringify({
          inputs: div.getElementsByTagName('input').length,
          all: div.getElementsByTagName('*').length,
          last: div.lastChild ? String(div.lastChild.tagName) : null,
          lastEl: div.lastElementChild ? String(div.lastElementChild.tagName) : null,
        });
        "#,
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["inputs"], 2, "{out}");
    assert_eq!(v["all"], 3, "{out}");
    assert_eq!(v["last"], "INPUT", "{out}");
    assert_eq!(v["lastEl"], "INPUT", "{out}");
}

#[test]
fn document_write_appends_to_body() {
    let html = render_html(
        "<html><body></body></html>",
        r#"
        document.write("<div class='quote'>one</div>");
        document.write("<div class='quote'>two</div>");
        "#,
    )
    .unwrap();
    let n = html.matches(r#"class="quote""#).count();
    assert_eq!(n, 2, "got: {html}");
    assert!(
        html.contains(">one<") && html.contains(">two<"),
        "got: {html}"
    );
}

// The SPA differentiator: webpack's `__webpack_require__.e` injects a <script src>
// chunk at runtime and waits for its `onload` before mounting the app. A node DOM
// that only appends the <script> never runs it → the loader hangs → nothing paints.
// render_hydrate must FETCH + EXECUTE the injected chunk and fire onload, so the
// form (login-email-input) the onload builds actually renders.
#[tokio::test]
async fn dynamic_script_injection_runs_and_fires_onload() {
    let port = spawn_json_server("globalThis.__chunkRan = true;").await;
    let html = r#"<body><div id="root"></div>
      <script>
        const s = document.createElement('script');
        s.src = '/chunk.js';
        s.onload = () => {
          const i = document.createElement('input');
          i.setAttribute('data-testid', 'login-email-input');
          i.setAttribute('data-chunk', String(globalThis.__chunkRan === true));
          document.getElementById('root').appendChild(i);
        };
        document.head.appendChild(s);
      </script></body>"#;
    let out = render_hydrate(html, &base(port)).await.unwrap();
    assert!(
        out.contains(r#"data-testid="login-email-input""#),
        "injected chunk's onload must run and render the form: {out}"
    );
    assert!(
        out.contains(r#"data-chunk="true""#),
        "the injected chunk's own code must have executed: {out}"
    );
}

// Module-capable runtimes (us, every modern browser) SKIP `<script nomodule>` and
// run the module build instead. The hydration pump must honor this: a page's legacy
// polyfill bundle (e.g. Next's core-js `polyfill-nomodule`) overwrites native
// Promise/queueMicrotask with impls whose microtask scheduler is inert here, so
// running it makes the page's promises never settle and the render never converges.
// Both spellings appear in the wild: `nomodule` (HTML) and `noModule` (Next's
// server-rendered serialization of the React `noModule` prop).
#[tokio::test]
async fn nomodule_scripts_are_skipped() {
    for attr in ["nomodule", "noModule=\"\""] {
        let html = format!(
            r#"<body><div id="root"></div>
              <script {attr}>
                const bad = document.createElement('input');
                bad.setAttribute('data-testid', 'nomodule-ran');
                document.getElementById('root').appendChild(bad);
              </script>
              <script>
                const ok = document.createElement('input');
                ok.setAttribute('data-testid', 'module-ran');
                document.getElementById('root').appendChild(ok);
              </script></body>"#
        );
        let out = render_hydrate(&html, "https://example.test/")
            .await
            .unwrap();
        assert!(
            !out.contains(r#"data-testid="nomodule-ran""#),
            "[{attr}] nomodule script must NOT run: {out}"
        );
        assert!(
            out.contains(r#"data-testid="module-ran""#),
            "[{attr}] the non-nomodule script must still run: {out}"
        );
    }
}

// Dev-build support (B): an injected script that reads `import.meta.url` must NOT
// abort the page. We run every <script> as a CLASSIC script, where `import.meta` is a
// SyntaxError ("Cannot use 'import.meta' outside a module") — a turbopack `next dev`
// HMR runtime trips exactly this. The rewrite maps it onto the `globalThis.__importMeta` global, so
// the read works AND a following script still runs.
#[tokio::test]
async fn import_meta_in_injected_script_does_not_abort_page() {
    let html = r#"<body><div id="root"></div>
      <script>
        const u = import.meta.url;
        const a = document.createElement('div');
        a.setAttribute('data-testid', 'import-meta');
        a.setAttribute('data-url', String(u));
        document.getElementById('root').appendChild(a);
      </script>
      <script>
        const b = document.createElement('div');
        b.setAttribute('data-testid', 'after-import-meta');
        document.getElementById('root').appendChild(b);
      </script></body>"#;
    let out = render_hydrate(html, "https://app.test/dashboard")
        .await
        .unwrap();
    assert!(
        out.contains(r#"data-testid="import-meta""#),
        "the import.meta script must run (not abort): {out}"
    );
    assert!(
        out.contains(r#"data-url="https://app.test/dashboard""#),
        "import.meta.url must read the page URL: {out}"
    );
    assert!(
        out.contains(r#"data-testid="after-import-meta""#),
        "the FOLLOWING script must still run after the import.meta one: {out}"
    );
}

// Dev-build support (B): a script using real `import`/`export` STATEMENTS can't run
// classically (no module loader headless) — it must be SKIPPED gracefully so the rest
// of the page still hydrates, not abort the whole pump.
#[tokio::test]
async fn esm_import_export_statements_skip_gracefully() {
    for esm in [
        "import x from '/y.js';",
        "export const v = 1;",
        "export {};",
    ] {
        let html = format!(
            r#"<body><div id="root"></div>
              <script>{esm}</script>
              <script>
                const ok = document.createElement('div');
                ok.setAttribute('data-testid', 'after-esm');
                document.getElementById('root').appendChild(ok);
              </script></body>"#
        );
        let out = render_hydrate(&html, "https://app.test/").await.unwrap();
        assert!(
            out.contains(r#"data-testid="after-esm""#),
            "[{esm}] a following script must still run after a skipped ESM script: {out}"
        );
    }
}

// Dev-build support (A): a page whose hydration never reaches idle (a dev-mode React
// loop) must return the BEST-EFFORT partial DOM rendered before the budget tripped,
// not an error — that partial render is what readable-error probes read.
#[tokio::test]
async fn hydrate_returns_partial_dom_on_budget_exceed() {
    // A first script renders real content, then a second spins forever. Pre-budget the
    // content is in the DOM; the spin trips the watchdog. We must get the content back.
    let html = r#"<body><div id="root"></div>
      <script>
        const m = document.createElement('div');
        m.setAttribute('data-testid', 'rendered-before-spin');
        document.getElementById('root').appendChild(m);
      </script>
      <script>while (true) {}</script></body>"#;
    let out = render_hydrate_with_budget(html, "https://app.test/", "", "", 300)
        .await
        .expect("budget-exceed must return best-effort DOM, not Err");
    assert!(
        out.contains(r#"data-testid="rendered-before-spin""#),
        "partial DOM rendered before the budget must be returned: {out}"
    );
}

// Dev-build support (A): a live session whose open() loops past the budget must still
// open (keeping the partial render + the live app), not fail.
#[tokio::test]
async fn live_session_opens_best_effort_on_budget_exceed() {
    let html = r#"<body><div id="root"></div>
      <script>
        const m = document.createElement('div');
        m.setAttribute('data-testid', 'open-partial');
        document.getElementById('root').appendChild(m);
      </script>
      <script>while (true) {}</script></body>"#;
    let mut session = PageSession::open(html, "https://app.test/", "", "", 300)
        .await
        .expect("open() must succeed best-effort on a budget-exceed");
    let out = session.serialize();
    session.close();
    assert!(
        out.contains(r#"data-testid="open-partial""#),
        "the live session must keep the partial render: {out}"
    );
}

// --- network: fetch / XHR over the tier-1 stack -----------------------------
#[tokio::test]
async fn mock_spa_fetches_data_via_xhr() {
    let port = spawn_json_server(r#"{"title":"From XHR"}"#).await;
    let bundle = r#"
        const xhr = new XMLHttpRequest();
        xhr.open('GET', '/data.json');
        xhr.onload = () => {
          const d = JSON.parse(xhr.responseText);
          document.getElementById('root').textContent = d.title;
        };
        xhr.send();
    "#;
    let html = render_page(
        "<body><div id='root'>loading</div></body>",
        &base(port),
        bundle,
    )
    .await
    .unwrap()
    .replace("&nbsp;", " ");
    assert!(html.contains("From XHR"), "got: {html}");
}

// XHR must expose the fuller transfer surface anti-bot/analytics collectors read:
// responseType-typed `response`, response headers, statusText, and the DONE constant.
#[tokio::test]
async fn xhr_exposes_response_type_headers_and_states() {
    let port = spawn_json_server(r#"{"tok":"abc","n":7}"#).await;
    let bundle = r#"
        const xhr = new XMLHttpRequest();
        xhr.responseType = 'json';
        const states = [];
        xhr.open('GET', '/token');
        xhr.addEventListener('readystatechange', () => states.push(xhr.readyState));
        xhr.addEventListener('load', () => {
          const r = xhr.response;                      // parsed JSON (responseType=json)
          const ct = xhr.getResponseHeader('content-type') || '';
          const all = xhr.getAllResponseHeaders();
          const done = (xhr.readyState === XMLHttpRequest.DONE);
          const sawHeaders = states.indexOf(2) >= 0 && states.indexOf(3) >= 0 && states.indexOf(4) >= 0;
          document.getElementById('root').textContent =
            r.tok + ':' + r.n + '|ct=' + ct.split(';')[0] + '|all=' + (all.indexOf('content-type') >= 0)
            + '|done=' + done + '|states=' + sawHeaders + '|st=' + xhr.status;
        });
        xhr.send();
    "#;
    let html = render_page(
        "<body><div id='root'>loading</div></body>",
        &base(port),
        bundle,
    )
    .await
    .unwrap();
    assert!(
        html.contains("abc:7|ct=application/json|all=true|done=true|states=true|st=200"),
        "XHR responseType/headers/states surface: {html}"
    );
}

// `navigator.sendBeacon` must ACTUALLY deliver its payload (a POST over the tier-1 net
// stack, sharing the cookie jar) — the way an anti-bot collector ships its token — not
// merely return `true`. The hydration drain must wait for the fire-and-forget POST to
// land before serializing. Verified against a localhost server that records the request.
#[tokio::test]
async fn send_beacon_actually_posts_the_payload() {
    let (port, seen) = spawn_capture_server().await;
    let bundle = r#"
        const ok = navigator.sendBeacon('/collect', 'token=deadbeef');
        document.getElementById('root').textContent = 'queued=' + ok;
    "#;
    let html = render_page("<body><div id='root'>x</div></body>", &base(port), bundle)
        .await
        .unwrap();
    assert!(
        html.contains("queued=true"),
        "sendBeacon returns true synchronously: {html}"
    );
    let req = { seen.lock().unwrap().clone() };
    let req = req.expect("beacon POST reached the server");
    assert!(
        req.starts_with("POST /collect "),
        "beacon is a POST to the target: {req}"
    );
    assert!(
        req.contains("token=deadbeef"),
        "beacon delivers the payload body: {req}"
    );
}

// A `.toString()` on the beacon (a JS closure) must read native — a collector's
// anti-tamper flags polyfilled source.
#[test]
fn send_beacon_reports_native() {
    assert_eq!(
        run_with_dom("<body></body>", "navigator.sendBeacon.toString()").unwrap(),
        "function sendBeacon() { [native code] }"
    );
}

#[tokio::test]
async fn fetch_over_net_hydrates_from_localhost() {
    let port = spawn_json_server(r#"{"msg":"from-fetch"}"#).await;
    let html = render_page(
        "<html><body><div id='app'></div></body></html>",
        &base(port),
        r#"
        (async () => {
          const r = await fetch('/data.json');
          const j = await r.json();
          document.getElementById('app').textContent = j.msg + ':' + r.status;
        })();
        "#,
    )
    .await
    .unwrap();
    assert!(html.contains("from-fetch:200"), "got: {html}");
}

#[tokio::test]
async fn fetch_network_failure_rejects_with_type_error_instead_of_a_response() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let html = render_page(
        "<html><body><div id='app'></div></body></html>",
        &base(port),
        r#"
        (async () => {
          let resolved = false;
          try {
            await fetch('/x');
            resolved = true;
          } catch (error) {
            document.getElementById('app').textContent =
              'resolved=' + resolved + '/type=' + (error instanceof TypeError) +
              '/name=' + error.name;
          }
        })();
        "#,
    )
    .await
    .unwrap();
    assert!(
        html.contains("resolved=false/type=true/name=TypeError"),
        "got: {html}"
    );
}

// --- cookies + budget -------------------------------------------------------
#[tokio::test]
async fn document_cookie_bridge_roundtrips() {
    let html = render_page(
        "<html><body></body></html>",
        "https://x.test/",
        "document.cookie = 'a=1'; document.body.textContent = document.cookie;",
    )
    .await
    .unwrap();
    assert!(html.contains("a=1"), "got: {html}");
}

#[tokio::test]
async fn runaway_script_hits_render_budget() {
    let err = render_page_with_budget(
        "<body><div id='app'></div></body>",
        "https://x.test/",
        "while (true) {}",
        200,
    )
    .await
    .unwrap_err();
    assert!(err.contains("budget exceeded"), "got: {err}");
}

// A self-rescheduling `setTimeout` (analytics SDKs poll this way) must fire a BROWSER-LIKE,
// BOUNDED number of times — gated by the virtual clock — not spin to the raw count cap and
// starve the render. Without the virtual clock this loop fired ~100k times and the page
// never committed.
#[test]
fn virtual_clock_bounds_self_rescheduling_timers() {
    let out = render_html(
        "<body><div id='root'></div></body>",
        r#"
        let n = 0;
        (function poll() {
          n++;
          document.getElementById('root').setAttribute('data-n', String(n));
          setTimeout(poll, 100); // reschedules forever
        })();
        "#,
    )
    .unwrap();
    let n: usize = out
        .split("data-n=\"")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    // 15000ms virtual budget / 100ms ≈ 150 fires — bounded, NOT the old 100000 cap.
    assert!(
        n > 10 && n < 1000,
        "self-rescheduling poll bounded by virtual clock, got {n}: {out}"
    );
}

// `<iframe>.contentWindow` must expose the realm's builtins. Analytics SDKs (PostHog) read
// the native prototype of a builtin off a throwaway iframe's contentWindow; if it's missing
// they recreate an iframe on EVERY lookup (700+ churn that starves the render). With a real
// contentWindow the lookup succeeds + caches, so no churn.
#[test]
fn iframe_content_window_exposes_builtins() {
    let out = render_html(
        "<body><div id='root'></div></body>",
        r#"
        let ok = 0;
        for (let i = 0; i < 5; i++) {
          const f = document.createElement('iframe');
          document.body.appendChild(f);
          const w = f.contentWindow;
          if (w && w.Array && w.Array.prototype && w.Object && w.Object.prototype) ok++;
          document.body.removeChild(f);
        }
        document.getElementById('root').setAttribute('data-ok', String(ok));
        "#,
    )
    .unwrap();
    assert!(
        out.contains(r#"data-ok="5""#),
        "iframe.contentWindow exposes builtins: {out}"
    );
}

// Repro of the payroll wizard's partial hydration: a code-split bundle attaches its
// interactivity from a DYNAMICALLY injected <script> (webpack's
// `__webpack_require__.e`: appendChild a <script>, await its `onload`, then the chunk
// runs and wires handlers). If the render tier doesn't run a runtime-injected script
// AND fire its `load` so the awaiting promise resolves, the dependent code never runs
// and the element stays "un-hydrated" (no click handler) — exactly the dead
// "Add Manually" button. This must pass for the dynamic-import hydration path to work.
#[tokio::test]
async fn dynamically_injected_script_runs_and_fires_load() {
    let port = spawn_js_server("globalThis.__wireHandlers();").await;
    let html = r#"<body>
      <div id="app">
        <button id="btn">go</button>
        <span data-test-id="status">cold</span>
      </div>
      <script>
        // The "chunk": when it runs it wires the delegated click handler and marks ready.
        function loadChunk() {
          return new Promise((resolve, reject) => {
            const s = document.createElement('script');
            s.src = "/chunk.js";
            s.onload = () => resolve();
            s.onerror = () => reject(new Error('chunk failed'));
            document.head.appendChild(s);
          });
        }
        globalThis.__wireHandlers = () => {
          document.addEventListener('click', (e) => {
            if (e.target && e.target.id === 'btn') {
              document.querySelector('[data-test-id="status"]').textContent = 'hydrated';
            }
          });
        };
        // Like a lazy boundary: load the chunk, then mark the boundary resolved.
        loadChunk().then(() => {
          document.querySelector('[data-test-id="status"]').textContent = 'ready';
        });
      </script>
    </body>"#;

    let mut session = PageSession::open(
        html,
        &format!("http://127.0.0.1:{port}/"),
        "",
        "",
        DEFAULT_RENDER_BUDGET_MS,
    )
    .await
    .expect("session opens");

    // After hydration the boundary's promise must have resolved (chunk ran + onload fired).
    assert!(
        session
            .serialize()
            .contains(r#"data-test-id="status">ready<"#),
        "dynamic chunk must run and its load event resolve the awaiting promise: {}",
        session.serialize()
    );

    // And the handler the chunk wired must be live.
    session
        .eval(r#"document.getElementById('btn').dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }));"#)
        .await
        .unwrap();
    assert!(
        session
            .serialize()
            .contains(r#"data-test-id="status">hydrated<"#),
        "handler wired by the injected chunk must fire on click: {}",
        session.serialize()
    );

    session.close();
}

// PERMANENT headless-hydration harness (general rule: every hydration issue we fix
// gets a committable repro here). This fixture is REAL React 18 streaming SSR: a
// <Suspense> boundary that suspended on the server (streams its content late + a
// `$RC` completion script that walks the `<!--$?-->…<!--/$-->` comment markers and
// calls the dehydrated boundary's `_reactRetry`). React/ReactDOM UMD are inlined and
// `hydrateRoot` runs. The dehydrated boundary MUST hydrate in the render isolate —
// proven by the button's onClick firing (sets `window.__clicked`). Regenerate with
// tests/fixture-gen/gen-react-streaming.mjs. (Guards the comment-marker + `_reactRetry`
// hydration path; the Next App Router RSC-flight variant is tracked in HEADLESS-HYDRATION.md.)
#[tokio::test]
async fn react18_streaming_suspense_boundary_hydrates() {
    let html = include_str!("fixtures/react-streaming-hydration.html");
    let mut session = PageSession::open(
        html,
        "https://example.test/",
        "",
        "",
        DEFAULT_RENDER_BUDGET_MS,
    )
    .await
    .expect("session opens");

    // The $RC completion swapped the streamed content in (button replaces fallback).
    let serialized = session.serialize();
    assert!(
        serialized.contains(r#"data-test-id="lazy-btn"#) && !serialized.contains(r#"id="fb""#),
        "streamed boundary content must replace the fallback: {serialized}"
    );

    // The dehydrated boundary must HYDRATE: clicking the button runs its React onClick.
    session
        .eval(r#"document.getElementById('btn').dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true })); globalThis.__RESULT = String(!!window.__clicked);"#)
        .await
        .unwrap();
    let clicked = session
        .eval(r#"globalThis.__RESULT = String(!!window.__clicked);"#)
        .await
        .unwrap();
    assert_eq!(
        clicked, "true",
        "the streamed/dehydrated Suspense boundary must hydrate (onClick must fire)"
    );

    session.close();
}

// Document-rooted hydration: Next.js App Router hydrates the WHOLE document
// (`ReactDOMClient.hydrateRoot(document, <App/>)`), not a div. This guards that a
// document-level root reaches hydrateRoot without throwing, React marks `document` as a
// root container, and the tree COMMITS + is interactive (the button's onClick fires).
// Fixture: tests/fixture-gen/gen-react-document.mjs (React/ReactDOM UMD inlined).
#[tokio::test]
async fn react_document_root_hydrates_and_commits() {
    let html = include_str!("fixtures/react-document-hydration.html");
    let mut session = PageSession::open(
        html,
        "https://example.test/",
        "",
        "",
        DEFAULT_RENDER_BUDGET_MS,
    )
    .await
    .expect("session opens");

    let err = session
        .eval(r#"globalThis.__RESULT = String(window.__hydrateError || "");"#)
        .await
        .unwrap();
    assert_eq!(err, "", "hydrateRoot(document) must not throw");
    let called = session
        .eval(r#"globalThis.__RESULT = String(!!window.__hydrateCalled);"#)
        .await
        .unwrap();
    assert_eq!(called, "true", "hydrateRoot(document) must be reached");
    // Clicking the button must fire its React onClick — proves the document root COMMITTED
    // its fiber tree onto the SSR DOM and wired delegated listeners.
    session
        .eval(r#"document.querySelector('[data-test-id="doc-btn"]').dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true })); globalThis.__RESULT = "";"#)
        .await
        .unwrap();
    let clicked = session
        .eval_engine(r#"globalThis.__RESULT = String(!!window.__clicked);"#)
        .await
        .unwrap();
    assert_eq!(
        clicked, "true",
        "document-rooted React app must hydrate + be interactive (onClick must fire)"
    );

    session.close();
}

// Client-side export capture: `URL.createObjectURL(blob)` → `<a download href=…>` →
// `link.click()` must be recorded in `the engine namespace.downloads` (filename + bytes) so the shim's
// page.waitForEvent('download') + download.path() work (CSV-template / file exports).
#[tokio::test]
async fn createobjecturl_anchor_download_is_captured() {
    let html = r#"<body><a id="dl">x</a>
      <script>
        var blob = new Blob(["a,b,c\n1,2,3"], { type: "text/csv" });
        var url = URL.createObjectURL(blob);
        var a = document.getElementById('dl');
        a.setAttribute('download', 'template.csv');
        a.setAttribute('href', url);
        a.click();
        // Chrome resolves the URL when the click starts the download.
        URL.revokeObjectURL(url);
      </script></body>"#;
    let mut session = PageSession::open(
        html,
        "https://example.test/",
        "",
        "",
        DEFAULT_RENDER_BUDGET_MS,
    )
    .await
    .expect("session opens");
    // The capture lives on the engine namespace, which only driver scripts reach.
    let out = session
        .eval_engine_json_expression("((__tsNs.downloads || [])[0] || {})")
        .await
        .unwrap();
    session.close();
    let download: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        download["filename"], "template.csv",
        "download filename must be captured: {out}"
    );
    assert_eq!(
        download["bodyBytes"],
        serde_json::json!(b"a,b,c\n1,2,3".to_vec()),
        "download blob bytes must be captured exactly: {out}"
    );
}

// the engine namespace.tcGetBy resolves getByRole/getByText/getByLabel IN the live isolate, returning each
// match's LIVE document-order index (querySelectorAll('*') position) so the shim dispatches
// on the SAME node it matched (a re-serialized snapshot can reorder portal'd nodes → wrong
// index). Guards role + accessible-name matching + that the returned idx maps to the right
// live element.
#[tokio::test]
async fn live_getby_returns_live_indices() {
    let html = r#"<body>
      <div><span>x</span><button>Cancel</button></div>
      <ul role="listbox"><li role="option">Alice</li><li role="option">Bob</li></ul>
    </body>"#;
    let mut session = PageSession::open(
        html,
        "https://example.test/",
        "",
        "",
        DEFAULT_RENDER_BUDGET_MS,
    )
    .await
    .expect("session opens");
    // role=option → two matches; verify each idx points at an <li role=option> in the live tree.
    let r = session
        .eval_engine(r#"__tsNs.tcGetBy('role','option',null);
          var hits=JSON.parse(globalThis.__RESULT);
          var all=Array.prototype.slice.call(document.querySelectorAll('*'));
          globalThis.__RESULT = JSON.stringify(hits.map(function(h){ var e=all[h.idx]; return e.tagName+'/'+e.getAttribute('role')+'/'+e.textContent; }));"#)
        .await
        .unwrap();
    assert_eq!(
        r, r#"["LI/option/Alice","LI/option/Bob"]"#,
        "role=option must resolve to the two <li> by their live indices"
    );
    // role=button with accessible-name filter → the Cancel button only.
    let b = session
        .eval_engine(r#"__tsNs.tcGetBy('role','button','Cancel');
          var hits=JSON.parse(globalThis.__RESULT);
          var all=Array.prototype.slice.call(document.querySelectorAll('*'));
          globalThis.__RESULT = JSON.stringify(hits.map(function(h){ return all[h.idx].tagName+':'+all[h.idx].textContent; }));"#)
        .await
        .unwrap();
    assert_eq!(
        b, r#"["BUTTON:Cancel"]"#,
        "role=button + name must resolve the Cancel button"
    );
    session.close();
}

// A click on a React PORTAL'd element (createPortal, here under createRoot(document.body),
// portal into body) must fire its onClick — the MUI Autocomplete/Dialog/Menu case (options
// render in a Popper portal to <body>; their onClick drives selection). React attaches
// delegated listeners per container (completeWork HostPortal → listenToAllSupportedEvents
// (containerInfo)); this guards that a click dispatched on a deep leaf of the portal'd <li>
// runs the <li>'s onClick (records its data-option-index). Fixture: gen-react-currenttarget.mjs.
#[tokio::test]
async fn portal_element_onclick_dispatches() {
    let html = include_str!("fixtures/react-currenttarget.html");
    let mut session = PageSession::open(
        html,
        "https://example.test/",
        "",
        "",
        DEFAULT_RENDER_BUDGET_MS,
    )
    .await
    .expect("session opens");
    // Let the post-hydration effect mount the portal.
    for _ in 0..5 {
        session
            .eval_engine(r#"if(__tsNs.runTimers)__tsNs.runTimers(2000); globalThis.__RESULT = String(!!document.getElementById('leaf'));"#)
            .await
            .unwrap();
    }
    session
        .eval(r#"var l=document.getElementById('leaf'); if(l) l.dispatchEvent(new MouseEvent('click',{bubbles:true,cancelable:true})); globalThis.__RESULT="";"#)
        .await
        .unwrap();
    let ct = session
        .eval(r#"globalThis.__RESULT = String(window.__ct);"#)
        .await
        .unwrap();
    session.close();
    assert_eq!(
        ct, "2",
        "portal'd <li> onClick must fire (currentTarget's data-option-index)"
    );
}

// `document.location` must mirror `window.location` (a browser invariant). Next's dev RSC
// flight client reads `document.location.origin` (findSourceMapURL, replaying server
// console entries); when `document.location` was undefined it threw "reading 'origin' of
// undefined", which aborted the WHOLE flight stream → the App Router page silently never
// hydrated. Guards the fix at its root.
#[tokio::test]
async fn document_location_mirrors_window_location() {
    let html = r#"<body><div id="root"></div>
      <script>
        var r = document.getElementById('root');
        r.setAttribute('data-has', String(!!document.location));
        r.setAttribute('data-origin', String(document.location && document.location.origin));
        r.setAttribute('data-href', String(document.location && document.location.href));
      </script></body>"#;
    let out = render_hydrate(html, "https://app.test/some/path")
        .await
        .unwrap();
    assert!(
        out.contains(r#"data-has="true""#),
        "document.location must be defined: {out}"
    );
    assert!(
        out.contains(r#"data-origin="https://app.test""#),
        "document.location.origin must read the page origin: {out}"
    );
    assert!(
        out.contains(r#"data-href="https://app.test/some/path""#),
        "document.location.href must read the page URL: {out}"
    );
}

// The REAL react-server-dom-turbopack flight client (createFromReadableStream) must
// instantiate + parse a flight stream containing a client reference in our env, without
// throwing. Guards that the bundled flight client runs headless (process polyfill, stream
// reading, manifest resolution). Fixture: tests/fixture-gen/gen-flight-client.mjs.
#[tokio::test]
async fn flight_client_instantiates_and_parses() {
    let html = include_str!("fixtures/flight-client.html");
    let mut session = PageSession::open(
        html,
        "https://example.test/",
        "",
        "",
        DEFAULT_RENDER_BUDGET_MS,
    )
    .await
    .expect("session opens");
    let started = session
        .eval(r#"globalThis.__RESULT = String(!!window.__flightStarted);"#)
        .await
        .unwrap();
    let flight_err = session
        .eval(r#"globalThis.__RESULT = String(window.__flightError || "");"#)
        .await
        .unwrap();
    session.close();
    assert_eq!(
        flight_err, "",
        "flight client must instantiate without throwing"
    );
    assert_eq!(
        started, "true",
        "createFromReadableStream must run + begin parsing the flight stream"
    );
}

// The exact App Router client-hydration SHAPE that wasn't committing in headless
// turbopack: hydrateRoot(document, …) called INSIDE React.startTransition, with a Suspense
// boundary whose child suspends on a thenable that resolves later (mimicking the RSC
// flight client awaiting a client-reference chunk). Must commit + be interactive once the
// thenable resolves. Fixture: tests/fixture-gen/gen-react-transition-suspense.mjs.
#[tokio::test]
async fn react_transition_document_suspense_commits() {
    let html = include_str!("fixtures/react-transition-suspense.html");
    let mut session = PageSession::open(
        html,
        "https://example.test/",
        "",
        "",
        DEFAULT_RENDER_BUDGET_MS,
    )
    .await
    .expect("session opens");

    let err = session
        .eval(r#"globalThis.__RESULT = String(window.__hydrateError || "");"#)
        .await
        .unwrap();
    assert_eq!(
        err, "",
        "startTransition hydrateRoot(document) must not throw"
    );

    // The suspended child resolves (its thenable fires via the virtual timer); the tree
    // must COMMIT — clicking the (now-real) button fires its onClick.
    session
        .eval(r#"var b=document.querySelector('[data-test-id="tx-btn"]'); if(b){b.dispatchEvent(new MouseEvent('click',{bubbles:true,cancelable:true}));} globalThis.__RESULT = b ? "present" : "absent";"#)
        .await
        .unwrap();
    let clicked = session
        .eval(r#"globalThis.__RESULT = String(!!window.__clicked);"#)
        .await
        .unwrap();
    assert_eq!(
        clicked, "true",
        "transition+Suspense hydration on document must commit + be interactive after the thenable resolves"
    );

    session.close();
}

// Expando persistence: React stores its root + every fiber as an EXPANDO property on
// the DOM node (`container.__reactContainer$<rand>`, `node.__reactFiber$<rand>`). App
// Router hydrates the whole `document` (`hydrateRoot(document, …)`), so the container
// expando lands on the `document` object itself, and fibers land on documentElement/
// body/etc. If the DOM binding silently drops arbitrary JS properties on these special
// nodes, React "hydrates" but nothing is reachable → 0 fibers, no error. Guard that a
// plain JS property set+read round-trips on document, documentElement, head and body.
#[tokio::test]
async fn expando_properties_persist_on_document_and_root_nodes() {
    let html = r#"<html><head></head><body><div id="root"></div>
      <script>
        document.__tcProbe = 'doc';
        document.documentElement.__tcProbe = 'html';
        document.head.__tcProbe = 'head';
        document.body.__tcProbe = 'body';
        var r = document.getElementById('root');
        r.setAttribute('data-doc', String(document.__tcProbe));
        r.setAttribute('data-html', String(document.documentElement.__tcProbe));
        r.setAttribute('data-head', String(document.head.__tcProbe));
        r.setAttribute('data-body', String(document.body.__tcProbe));
      </script></body></html>"#;
    let out = render_hydrate(html, "https://example.test/").await.unwrap();
    for (attr, want) in [
        ("data-doc", "doc"),
        ("data-html", "html"),
        ("data-head", "head"),
        ("data-body", "body"),
    ] {
        assert!(
            out.contains(&format!(r#"{attr}="{want}""#)),
            "expando on {attr} node must persist (React root/fibers depend on it): {out}"
        );
    }
}

// Expandos on DYNAMICALLY-CREATED elements: React stores each fiber as `node.__reactFiber$
// <rand>` on the node it creates during render. For PORTAL'd content (MUI Dialog/Popper/
// Menu — createElement'd into a portal container, not hydrated from SSR), if a created
// node can't hold a JS expando, React commits the DOM but no fiber is reachable → event
// delegation can't find handlers → the portal renders but is DEAD (onClick never fires).
// Guard that a createElement'd + appended node round-trips an expando, before and after
// it's in the tree.
#[tokio::test]
async fn expando_properties_persist_on_created_elements() {
    let html = r#"<html><head></head><body><div id="root"></div>
      <script>
        var made = document.createElement('li');
        made.__tcFiber = 'before-append';
        var r = document.getElementById('root');
        r.setAttribute('data-before', String(made.__tcFiber));
        document.body.appendChild(made);
        made.__tcFiber2 = 'after-append';
        // re-fetch the same node from the live tree and read the expando back
        var again = document.body.lastElementChild;
        r.setAttribute('data-after', String(again.__tcFiber));
        r.setAttribute('data-after2', String(again.__tcFiber2));
      </script></body></html>"#;
    let out = render_hydrate(html, "https://example.test/").await.unwrap();
    for (attr, want) in [
        ("data-before", "before-append"),
        ("data-after", "before-append"),
        ("data-after2", "after-append"),
    ] {
        assert!(
            out.contains(&format!(r#"{attr}="{want}""#)),
            "expando on a created element must persist (React fibers on portal'd nodes depend on it): {out}"
        );
    }
}

// ESM support (foundation): a `<script type="module">` must EVALUATE, not be skipped.
// Next dev / turbopack serve their app as ES modules; the classic render tier used to
// skip any `import`/`export` script, so dev builds never hydrated. This guards the
// minimal module-eval path (no imports → no loader needed).
#[tokio::test]
async fn esm_inline_module_script_evaluates() {
    // A real ESM module (has `export`/`import` syntax) — the classic tier skipped these.
    let html = r#"<body><div id="app">x</div>
      <script type="module">export const tag = 'ok'; document.getElementById('app').setAttribute('data-esm', tag);</script>
    </body>"#;
    let out = render_hydrate(html, "https://example.test/").await.unwrap();
    assert!(
        out.contains(r#"data-esm="ok""#),
        "inline ESM module script must evaluate: {out}"
    );
}

// ESM loader: a `<script type="module">` that `import`s a sibling module must fetch +
// link it over the host net (the `NetModuleLoader`). This is the real dev-build path —
// the app entry module pulls its dependency graph by URL.
#[tokio::test]
async fn esm_module_import_graph_loads_over_net() {
    let port = spawn_js_server("export const v = 'imported-ok';").await;
    let html = r#"<body><div id="app">x</div>
      <script type="module">import { v } from '/mod.mjs'; document.getElementById('app').setAttribute('data-v', v);</script>
    </body>"#;
    let out = render_hydrate(html, &base(port)).await.unwrap();
    assert!(
        out.contains(r#"data-v="imported-ok""#),
        "ESM import graph must load over the net + evaluate: {out}"
    );
}

// ESM dev-build path: turbopack/webpack serve app chunks as CLASSIC `<script src>`
// (no `type=module`) whose BODY is an ES module (top-level import/export). The classic
// tier used to skip any import/export script, so those chunks never ran. Now a src chunk
// with an ESM body is handed to the module pump keyed by its src URL, so its import graph
// resolves relative to that URL. Guards item (1): src-ESM chunks hydrate.
#[tokio::test]
async fn esm_src_chunk_with_module_body_loads_and_resolves_imports() {
    // /chunk.mjs is an ESM that imports a sibling /dep.mjs and writes the result to DOM.
    let port = spawn_paths_js_server(&[
        (
            "/chunk.mjs",
            "import { v } from '/dep.mjs'; document.getElementById('app').setAttribute('data-chunk', v);",
        ),
        ("/dep.mjs", "export const v = 'chunk-ok';"),
    ])
    .await;
    // CLASSIC script element (no type=module) — exactly how dev chunks are served.
    let html = r#"<body><div id="app">x</div><script src="/chunk.mjs"></script></body>"#;
    let out = render_hydrate(html, &base(port)).await.unwrap();
    assert!(
        out.contains(r#"data-chunk="chunk-ok""#),
        "classic <script src> with an ESM body must route to the module pump + resolve its imports: {out}"
    );
}

// The render tier exposes a coherent WebGL context whose identity is spoofed (in ENV_BOOTSTRAP)
// to this host's real Chrome/ANGLE-Metal profile — the GPU identity a fingerprinter reads
// (UNMASKED_VENDOR/RENDERER via WEBGL_debug_renderer_info, VENDOR/RENDERER, MAX_TEXTURE_SIZE)
// plus deterministic, content-dependent readback. A null context is a headless tell, and the
// binding's default was SwiftShader ("ANGLE (Google, … SwiftShader)") — itself a headless/VM
// signal; we present the coherent Apple-Metal signature instead (see fix #3).
#[test]
fn webgl_does_not_invent_adapter_identity_without_host_metadata() {
    let out = run_with_dom(
        "<body></body>",
        r#"(() => {
          const c = document.createElement('canvas'); c.width = 128; c.height = 128;
          const gl = c.getContext('webgl');
          if (!gl) return 'NULL';
          const d = gl.getExtension('WEBGL_debug_renderer_info');
          return [
            gl.getParameter(gl.VENDOR),
            gl.getParameter(gl.RENDERER),
            gl.getParameter(d.UNMASKED_VENDOR_WEBGL),
            gl.getParameter(d.UNMASKED_RENDERER_WEBGL),
            gl.getParameter(gl.MAX_TEXTURE_SIZE),
            gl.getSupportedExtensions().indexOf('WEBGL_debug_renderer_info') >= 0,
          ].join('||');
        })()"#,
    )
    .unwrap();
    assert!(
        out.contains("WebKit||WebKit WebGL||Google Inc. (Apple)"),
        "standalone metadata: {out}"
    );
    assert!(
        out.contains("ANGLE (Apple, ANGLE Metal Renderer: Apple M1, Unspecified Version)"),
        "absent adapter presents a Chrome-on-macOS renderer: {out}"
    );
    assert!(
        !out.contains("SwiftShader"),
        "SwiftShader signature must be gone: {out}"
    );
    // Readback content-dependence is now owned by the WebGL→GPU bridge (see
    // `webgl_readpixels_uses_the_host_executor` + the gpu-metal e2e), not this identity check.
    assert!(
        out.contains("||16384||true"),
        "max-texture (16384) + debug ext present: {out}"
    );
}

// reCAPTCHA-shaped bframe handshake, end to end and offline. A page bundle stands in for
// the main reCAPTCHA VM (whose execute() creates the cross-origin bframe iframe and drives
// the challenge over postMessage); a localhost server serves the bframe DOCUMENT + its own
// VM. The render tier must: upgrade the bframe iframe to a real second realm, fetch the
// frame + its VM over the net stack, run that VM inside the realm, and bridge the parent↔
// bframe postMessage so the token reply reaches the parent and execute() resolves.
#[tokio::test]
async fn recaptcha_bframe_handshake_resolves_with_a_client_token() {
    // The bframe document loads its own VM by <script src>; the VM greets the parent on
    // load, and on the challenge posts a client-computed token back through e.source.
    let port = spawn_recaptcha_bframe_server().await;
    let base = base(port);
    // Stand-in for reCAPTCHA's main VM: execute() creates the bframe, posts the challenge
    // once the frame signals ready, and resolves the token onto #token.
    let bundle = format!(
        r#"
        const out = document.getElementById('token');
        let resolved = '';
        function execute() {{
          const iframe = document.createElement('iframe');
          window.addEventListener('message', (e) => {{
            const m = e.data || {{}};
            if (m.type === 'bframe-ready' && e.source === iframe.contentWindow) {{
              // Post the challenge INTO the bframe realm.
              iframe.contentWindow.postMessage({{ type: 'challenge', c: 'SITEKEY-XYZ' }}, '*');
            }} else if (m.type === 'token' && e.source === iframe.contentWindow) {{
              resolved = m.token;
              out.setAttribute('data-token', resolved);
              out.textContent = 'RESOLVED:' + resolved;
            }}
          }});
          iframe.src = '{base}recaptcha/api2/bframe?k=SITEKEY-XYZ';
          document.body.appendChild(iframe);
        }}
        execute();
        "#
    );
    let html = render_page(
        "<html><body><div id='token'>pending</div></body></html>",
        &base,
        &bundle,
    )
    .await
    .unwrap();
    assert!(
        html.contains("RESOLVED:bframe-token-"),
        "execute() must resolve with the client token the bframe VM posted back: {html}"
    );
    assert!(
        html.contains(r#"data-token="bframe-token-SITEKEY-XYZ""#),
        "the token must echo the challenge the parent posted into the bframe realm: {html}"
    );
    // The bframe realm's own (detached) document must NOT leak into the parent's serialized
    // tree: exactly one <body>, and no bframe/recaptcha frame content injected into the page.
    // (The trailing empty <head> is a pre-existing render_page serialization artifact present
    // on every render, unrelated to the child realm — not asserted on here.)
    assert!(
        html.matches("<body").count() == 1
            && !html.contains("frame-vm")
            && !html.contains("<script"),
        "the child realm DOM must stay out of the parent's serialized tree: {html}"
    );
}

// A generic iframe (here via `srcdoc`, so it stays offline) must instantiate a REAL child
// realm: its contentWindow/contentDocument are DISTINCT from the top window/document — not the
// old top-pointing stub (whose `contentWindow === window` is a hard bot-tell).
#[tokio::test]
async fn iframe_realm_has_distinct_window_and_document() {
    let html = render_page(
        "<body><div id='root'></div></body>",
        "http://localhost/",
        r#"
        const f = document.createElement('iframe');document.body.appendChild(f);
        f.srcdoc = "<div>child</div>";
        const root = document.getElementById('root');
        root.setAttribute('data-win', String(f.contentWindow !== window));
        root.setAttribute('data-doc', String(f.contentDocument !== document));
        root.setAttribute('data-wobj', String(!!f.contentWindow && f.contentWindow.document === f.contentDocument));
        "#,
    )
    .await
    .unwrap();
    assert!(
        html.contains(r#"data-win="true""#)
            && html.contains(r#"data-doc="true""#)
            && html.contains(r#"data-wobj="true""#),
        "iframe realm must expose a DISTINCT window/document: {html}"
    );
}

// A `srcdoc` iframe runs its OWN inline script inside the child realm: the script mutates the
// CHILD document (title + an appended node), and the child's contentDocument reflects that
// while the TOP document does not.
#[tokio::test]
async fn iframe_srcdoc_inline_script_mutates_child_document_only() {
    let html = render_page(
        "<body><div id='root'></div></body>",
        "http://localhost/",
        r#"
        const f = document.createElement('iframe');document.body.appendChild(f);
        f.srcdoc = "<scr" + "ipt>"
          + "document.title='child-was-here';"
          + "var e=document.createElement('span');e.id='made';document.body.appendChild(e);"
          + "var r=top.document.getElementById('root');"
          + "r.setAttribute('data-child-doc-title', document.title);"
          + "r.setAttribute('data-distinct-doc', String(document !== top.document));"
          + "r.setAttribute('data-top-title-differs', String(top.document.title !== document.title));"
          + "r.setAttribute('data-child-has-made', String(!!document.getElementById('made')));"
          + "</scr" + "ipt>";
        // keep a reference so the created iframe isn't a churn candidate
        globalThis.__f = f;
        "#,
    )
    .await
    .unwrap();
    assert!(
        html.contains(r#"data-child-doc-title="child-was-here""#),
        "the child's inline script must run in the CHILD document: {html}"
    );
    assert!(
        html.contains(r#"data-distinct-doc="true""#)
            && html.contains(r#"data-top-title-differs="true""#),
        "the child document must be distinct from the top document (mutation stays child-local): {html}"
    );
    assert!(
        html.contains(r#"data-child-has-made="true""#),
        "the node the child script appended must be visible in the child document: {html}"
    );
    // The child realm's own (detached) DOM must not leak into the parent's serialized tree.
    assert!(
        !html.contains("id=\"made\"") && !html.contains("<span"),
        "the child realm DOM must stay out of the parent's serialized tree: {html}"
    );
}

// The frame tree: window.length equals the child-frame count, window/frames are indexable, and
// a child's `parent` is the (real) parent window — so `frames[0].parent === window`.
#[tokio::test]
async fn iframe_frame_tree_length_and_parent_link() {
    let html = render_page(
        "<body><div id='root'></div></body>",
        "http://localhost/",
        r#"
        const f1 = document.createElement('iframe');document.body.appendChild(f1); f1.srcdoc = "<div>a</div>";
        const f2 = document.createElement('iframe');document.body.appendChild(f2); f2.srcdoc = "<div>b</div>";
        const root = document.getElementById('root');
        root.setAttribute('data-len', String(window.length));
        root.setAttribute('data-frames-len', String(frames.length));
        root.setAttribute('data-f0-is-win', String(frames[0] === f1.contentWindow));
        root.setAttribute('data-f0-parent', String(!!frames[0] && frames[0].parent === window));
        root.setAttribute('data-f1-idx', String(window[1] === f2.contentWindow));
        "#,
    )
    .await
    .unwrap();
    assert!(
        html.contains(r#"data-len="2""#) && html.contains(r#"data-frames-len="2""#),
        "window.length / frames.length must equal the child-frame count: {html}"
    );
    assert!(
        html.contains(r#"data-f0-is-win="true""#)
            && html.contains(r#"data-f1-idx="true""#)
            && html.contains(r#"data-f0-parent="true""#),
        "frames[i]/window[i] must index child windows and frames[0].parent === window: {html}"
    );
}

// A grandchild iframe (an iframe created inside another iframe's srcdoc script) gets its OWN
// realm: its `parent` is the immediate child window, and its `top` walks to the REAL top window.
#[tokio::test]
async fn grandchild_iframe_realm_tops_out_at_the_real_top_window() {
    let html = render_page(
        "<body><div id='root'></div></body>",
        "http://localhost/",
        r#"
        const f = document.createElement('iframe');document.body.appendChild(f);
        f.srcdoc = "<scr" + "ipt>"
          + "var g=document.createElement('iframe');document.body.appendChild(g);"
          + "g.srcdoc='<div>gc</div>';"
          + "var gw=g.contentWindow;"
          + "var r=top.document.getElementById('root');"
          + "r.setAttribute('data-gc-top-is-top', String(gw.top === top));"
          + "r.setAttribute('data-gc-parent-is-child', String(gw.parent === window));"
          + "r.setAttribute('data-gc-distinct', String(gw !== window && gw !== top));"
          + "</scr" + "ipt>";
        globalThis.__f = f;
        "#,
    )
    .await
    .unwrap();
    assert!(
        html.contains(r#"data-gc-top-is-top="true""#),
        "the grandchild's top must be the real top window: {html}"
    );
    assert!(
        html.contains(r#"data-gc-parent-is-child="true""#)
            && html.contains(r#"data-gc-distinct="true""#),
        "the grandchild's parent must be the immediate child window, distinct from top: {html}"
    );
}

// A self-replicating frame bomb (each frame's srcdoc creates another with the same srcdoc) must
// be bounded by the depth cap: beyond ~12 levels the loader hands back an inert stub instead of
// recursing forever, so the render completes and the observed depth is capped.
#[tokio::test]
async fn nested_iframe_depth_cap_stops_the_recursion() {
    let html = render_page_with_budget(
        "<body><div id='root'></div></body>",
        "http://localhost/",
        r#"
        window.__BOMB = "<scr" + "ipt>"
          + "var t=top;t.__depthReached=(t.__depthReached||0)+1;"
          + "try{t.document.getElementById('root').setAttribute('data-depth', String(t.__depthReached));}catch(e){}"
          + "var f=document.createElement('iframe');document.body.appendChild(f);f.srcdoc=t.__BOMB;"
          + "</scr" + "ipt>";
        const f0 = document.createElement('iframe');document.body.appendChild(f0);
        f0.srcdoc = window.__BOMB;
        "#,
        // The exact depth bound, rather than concurrent host load, is this contract.
        60_000,
    )
    .await
    .unwrap();
    // The cap is 12: the depth-12 frame's script runs (and creates a depth-13 host), but the
    // depth-13 frame is an inert stub whose script never runs — so the deepest recorded depth
    // is exactly 12 and the recursion terminated (render returned Ok).
    assert!(
        html.contains(r#"data-depth="12""#),
        "the nested-frame depth must be capped at 12 (no runaway recursion): {html}"
    );
}

// --- helpers ----------------------------------------------------------------
// Serves the reCAPTCHA bframe document (text/html) + its VM (application/javascript). The
// bframe VM runs in the iframe's second realm: on load it posts `bframe-ready` to the parent,
// and on the `challenge` it posts a `token` back through e.source (→ the parent).
async fn spawn_recaptcha_bframe_server() -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            let mut b = [0u8; 4096];
            let n = s.read(&mut b).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&b[..n]).to_string();
            let path = req
                .split_whitespace()
                .nth(1)
                .unwrap_or("/")
                .split('?')
                .next()
                .unwrap_or("/")
                .to_string();
            let (ctype, body): (&str, String) = if !path.ends_with(".js") {
                (
                    "text/html",
                    r#"<!DOCTYPE html><html><head><script src="/recaptcha/api2/frame-vm.js"></script></head><body></body></html>"#.to_string(),
                )
            } else {
                (
                    "application/javascript",
                    // Runs inside the child realm: `window`/`parent`/`addEventListener`/
                    // `postMessage` are the realm's. Greet the parent on load; answer the
                    // challenge with a token derived from it, posted back through e.source.
                    r#"
                    addEventListener('message', function (e) {
                      var m = e.data || {};
                      if (m.type === 'challenge') {
                        e.source.postMessage({ type: 'token', token: 'bframe-token-' + m.c }, '*');
                      }
                    });
                    addEventListener('load', function () {
                      parent.postMessage({ type: 'bframe-ready' }, '*');
                    });
                    "#
                    .to_string(),
                )
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nConnection: close\r\n\r\n{body}"
            );
            let _ = s.write_all(resp.as_bytes()).await;
            let _ = s.flush().await;
        }
    });
    port
}

// Serves distinct JS bodies per request path (matched against the request line) —
// for ESM import graphs where the chunk and its dependency differ.
async fn spawn_paths_js_server(routes: &[(&'static str, &'static str)]) -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    let routes: Vec<(String, String)> = routes
        .iter()
        .map(|(p, b)| ((*p).to_string(), (*b).to_string()))
        .collect();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            // Buffer must hold the whole request: the in-V8 fetch now sends a
            // full Chrome header set (~700 B), and reading less leaves bytes
            // unread so the close-after-write RST-truncates the client's read.
            let mut b = [0u8; 4096];
            let n = s.read(&mut b).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&b[..n]).to_string();
            let path = req
                .split_whitespace()
                .nth(1)
                .unwrap_or("/")
                .split('#')
                .next()
                .unwrap_or("/")
                .to_string();
            let body = routes
                .iter()
                .find(|(p, _)| *p == path)
                .map(|(_, b)| b.as_str())
                .unwrap_or("");
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/javascript\r\nConnection: close\r\n\r\n{body}"
            );
            let _ = s.write_all(resp.as_bytes()).await;
            let _ = s.flush().await;
        }
    });
    port
}

// Serves any path with the given JS body (application/javascript) — for ESM imports.
async fn spawn_js_server(body: &'static str) -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            let mut b = [0u8; 4096];
            let _ = s.read(&mut b).await;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/javascript\r\nConnection: close\r\n\r\n{body}"
            );
            let _ = s.write_all(resp.as_bytes()).await;
            let _ = s.flush().await;
        }
    });
    port
}

async fn spawn_json_server(body: &'static str) -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            let mut b = [0u8; 4096];
            let _ = s.read(&mut b).await;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{body}"
            );
            let _ = s.write_all(resp.as_bytes()).await;
            let _ = s.flush().await;
        }
    });
    port
}

fn base(port: u16) -> String {
    format!("http://127.0.0.1:{port}/")
}

// Records the FIRST request it receives (request line + headers + body) into the shared
// slot, then replies 204 — for asserting a fire-and-forget POST (sendBeacon) actually
// went out over the net stack.
async fn spawn_capture_server() -> (u16, std::sync::Arc<std::sync::Mutex<Option<String>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(None::<String>));
    let seen_srv = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            let mut b = [0u8; 8192];
            let n = s.read(&mut b).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&b[..n]).to_string();
            {
                let mut g = seen_srv.lock().unwrap();
                if g.is_none() {
                    *g = Some(req);
                }
            }
            let _ = s
                .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                .await;
            let _ = s.flush().await;
        }
    });
    (port, seen)
}

// CSS :hover-revealed content (a hover dropdown / menu) must become visible when the shim
// hovers the trigger. turbo-dom's cascade does not apply the :hover pseudo-class (no pointer
// state), so a menu shown via `.trigger:hover .menu { display:block }` stays display:none and
// waitFor(visible) hangs. the engine namespace.tcApplyHover marks the hovered chain with [data-tc-hover], rewrites
// each stylesheet rule's `:hover` → `[data-tc-hover]`, and applies the matched rules' decls
// INLINE so both the JS getComputedStyle and rtdom's native cascade (is_visible) see the reveal.
// Real case: the app's UserMenu (overridden to open on hover) — the logout item lives in a
// `&:hover .user-menu` dropdown; the auth-logout e2e hovers the menu then clicks logout.
#[tokio::test]
async fn hover_reveals_css_hover_menu() {
    // Real shape: the dropdown is `visibility:hidden`, revealed by an emotion-style NESTED
    // `&:hover .dd { visibility:visible }` under the trigger's class (`&` = the trigger). The
    // flattener must resolve `&` to `.menu` and apply visibility inline on hover.
    let html = r#"<style>.dd{visibility:hidden}.menu{color:red;&:hover .dd{visibility:visible}}</style>
      <body><div class="menu" id="m"><span>trigger</span><div class="dd" id="d">logout</div></div></body>"#;
    let mut session = PageSession::open(
        html,
        "https://example.test/",
        "",
        "",
        DEFAULT_RENDER_BUDGET_MS,
    )
    .await
    .expect("session opens");
    // The `<style>` rule lives in rtdom's cascade (which is_visible reads); this env's
    // getComputedStyle doesn't parse <style> text, so assert on the inline style
    // the engine namespace.tcApplyHover applies — exactly what feeds the Rust cascade / is_visible.
    let before = session
        .eval(r#"globalThis.__RESULT = document.getElementById('d').style.visibility || '';"#)
        .await
        .unwrap();
    assert_eq!(before, "", "no inline visibility before hover");
    session
        .eval_engine(
            r#"__tsNs.tcApplyHover(document.getElementById('m')); globalThis.__RESULT = 'ok';"#,
        )
        .await
        .unwrap();
    let after = session
        .eval(r#"globalThis.__RESULT = document.getElementById('d').style.visibility || '';"#)
        .await
        .unwrap();
    assert_eq!(
        after, "visible",
        "hovering resolves the nested &:hover rule + applies visibility inline"
    );
    // is_visible reads the SERIALIZED snapshot, not the live DOM — the applied inline style
    // must survive serialization or the shim's waitFor(state:'visible') never observes it.
    let snap = session.serialize();
    assert!(
        snap.contains("visibility") && snap.contains("visible"),
        "serialized snapshot must carry the applied inline visibility: {snap}"
    );
    session.close();
}

// the engine namespace.tcGetBy(kind,value,name,root) scopes role/text/label matching to within elements matching
// `root` (descendant-or-self) — backs the shim's `parentLocator.getByRole/getByText/getByLabel`,
// so `step.getByTestId('x').getByRole('combobox')` drives the combobox INSIDE that step, not the
// first one in the document. idx stays the GLOBAL position so the shim dispatches on `*`[idx].
#[tokio::test]
async fn tcgetby_scopes_to_root() {
    let html = r#"<body>
      <div id="a"><div role="combobox">A</div></div>
      <div id="b"><div role="combobox">B</div></div>
    </body>"#;
    let mut session = PageSession::open(
        html,
        "https://example.test/",
        "",
        "",
        DEFAULT_RENDER_BUDGET_MS,
    )
    .await
    .expect("session opens");
    let unscoped = session
        .eval_engine(
            r#"__tsNs.tcGetBy('role','combobox',null,null);
               globalThis.__RESULT = String(JSON.parse(globalThis.__RESULT).length);"#,
        )
        .await
        .unwrap();
    assert_eq!(unscoped, "2", "unscoped sees both comboboxes");
    let scoped = session
        .eval_engine(
            r#"__tsNs.tcGetBy('role','combobox',null,'#a');
               var h = JSON.parse(globalThis.__RESULT);
               var all = Array.prototype.slice.call(document.querySelectorAll('*'));
               globalThis.__RESULT = h.length + ':' + (h[0] ? all[h[0].idx].textContent : '');"#,
        )
        .await
        .unwrap();
    assert_eq!(scoped, "1:A", "root='#a' scopes to the combobox inside #a");
    session.close();
}

// nth-scoped descendant resolution: `steps.nth(i).getByTestId('x').getByRole('combobox')` must
// drive the combobox inside the i-th step, not the first in the document. A CSS-concat selector
// can't express "the nth match's subtree", so the shim carries a scope CHAIN of {sel, idx} and
// the engine namespace.tcResolveScoped walks it (picking idx at each level) before matching the leaf (a selector OR
// a getBy). idx stays the GLOBAL position so the shim dispatches on `*`[idx]. Backs the
// payroll-approval-chain flow (two steps, each configured independently).
#[tokio::test]
async fn tcresolvescoped_walks_nth_chain() {
    let html = r#"<body>
      <div class="s"><div data-testid="x"><div role="combobox">A</div></div></div>
      <div class="s"><div data-testid="x"><div role="combobox">B</div></div></div>
    </body>"#;
    let mut session = PageSession::open(
        html,
        "https://example.test/",
        "",
        "",
        DEFAULT_RENDER_BUDGET_MS,
    )
    .await
    .expect("session opens");
    // getBy leaf scoped to the 2nd step → combobox "B"
    let b = session
        .eval_engine(
            r#"__tsNs.tcResolveScoped(
                 [{"sel":".s","idx":1},{"sel":"[data-testid=\"x\"]","idx":null}],
                 {"getBy":{"kind":"role","value":"combobox","name":null}});
               var h = JSON.parse(globalThis.__RESULT);
               var all = Array.prototype.slice.call(document.querySelectorAll('*'));
               globalThis.__RESULT = h.length + ':' + (h[0] ? all[h[0].idx].textContent : '');"#,
        )
        .await
        .unwrap();
    assert_eq!(b, "1:B", "scope chain picks the 2nd step's combobox");
    // selector leaf scoped to the 1st step → its [data-testid=x]
    let a = session
        .eval_engine(
            r#"__tsNs.tcResolveScoped([{"sel":".s","idx":0}], {"selector":"[data-testid=\"x\"]"});
               var h = JSON.parse(globalThis.__RESULT);
               var all = Array.prototype.slice.call(document.querySelectorAll('*'));
               globalThis.__RESULT = h.length + ':' + (h[0] ? all[h[0].idx].querySelector('[role=combobox]').textContent : '');"#,
        )
        .await
        .unwrap();
    assert_eq!(a, "1:A", "selector leaf scoped to the 1st step");
    session.close();
}

// --- render-tier cookie-jar plumbing ---------------------------------------
// The session jar must capture cookies established DURING a page's life from BOTH
// sources a browser has: `document.cookie` writes AND `Set-Cookie` on the page's own
// fetch/XHR responses. This is what lets a later navigation carry a session the page's
// JS earned (e.g. Google's homepage-JS consent handshake minting `NID`).

// `document.cookie = "NID=…"` in page JS must land in the session jar (op_cookie_set
// bridges the in-isolate document.cookie to the shared CookieJar).
#[tokio::test]
async fn render_tier_document_cookie_write_reaches_jar() {
    let mut session = PageSession::open(
        "<html><body></body></html>",
        "https://example.test/",
        "",
        "",
        DEFAULT_RENDER_BUDGET_MS,
    )
    .await
    .expect("session opens");
    session
        .eval(
            r#"document.cookie = "NID=js_written_session; path=/";
               globalThis.__RESULT = document.cookie;"#,
        )
        .await
        .unwrap();
    let jar = session.cookies();
    assert!(
        jar.contains("NID") && jar.contains("js_written_session"),
        "document.cookie write must reach the session jar, got: {jar}"
    );
    session.close();
}

// A render-tier `fetch()` whose response mints a cookie via `Set-Cookie` — INCLUDING on
// a redirect hop — must land that cookie in the session jar. This proves op_fetch's
// per-hop Set-Cookie ingestion (the browser-equivalent path that earns Google's `NID`,
// which is set on the consent `/save` 302).
#[tokio::test]
async fn render_tier_fetch_set_cookie_on_redirect_reaches_jar() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let base = format!("http://127.0.0.1:{port}/");
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            let mut b = [0u8; 4096];
            let n = s.read(&mut b).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&b[..n]).to_string();
            let line = req.lines().next().unwrap_or("").to_string();
            // GET /mint → 302 to /done, minting NID on the redirect hop (as Google's
            // consent /save does). Anything else → 200.
            let resp = if line.starts_with("GET /mint") {
                "HTTP/1.1 302 Found\r\nSet-Cookie: NID=fetch_earned_session; Path=/\r\nLocation: /done\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
            } else {
                let body = "<html><body>done</body></html>";
                format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body)
            };
            let _ = s.write_all(resp.as_bytes()).await;
            let _ = s.flush().await;
        }
    });

    let mut session = PageSession::open(
        "<html><body></body></html>",
        &base,
        "",
        "",
        DEFAULT_RENDER_BUDGET_MS,
    )
    .await
    .expect("session opens");
    // Fire the fetch from page JS and await it (eval drains to quiescence, and op_fetch
    // is counted in the private in-flight fetch count so the drain waits for it).
    session
        .eval(&format!(
            r#"globalThis.__RESULT = 'pending';
               (async () => {{ try {{ await fetch("{base}mint"); }} catch (e) {{}}
                              globalThis.__RESULT = 'done'; }})();"#
        ))
        .await
        .unwrap();
    let jar = session.cookies();
    assert!(
        jar.contains("NID") && jar.contains("fetch_earned_session"),
        "Set-Cookie on the fetch's 302 hop must reach the session jar, got: {jar}"
    );
    session.close();
}

#[tokio::test]
async fn blank_iframes_have_native_independent_intrinsics_and_global_bindings() {
    let html = render_page(
        "<body><div id='root'></div></body>",
        "http://localhost/",
        r#"
        const first = document.createElement('iframe');
        const second = document.createElement('iframe');
        document.body.appendChild(first);
        document.body.appendChild(second);
        const cw = first.contentWindow;
        const root = document.getElementById('root');
        root.setAttribute('data-array', String(cw.Array !== Array && cw.Array !== second.contentWindow.Array));
        root.setAttribute('data-function', String(cw.Function !== Function));
        root.setAttribute('data-literal', String(cw.eval('[]') instanceof cw.Array && !(cw.eval('[]') instanceof Array)));
        root.setAttribute('data-global', String(new cw.Function('return globalThis')() === cw));
        cw.Array.prototype.childOnly = 42;
        root.setAttribute('data-prototype', String(Array.prototype.childOnly === undefined));
        cw.eval('var frameGlobal = 7;');
        root.setAttribute('data-persistent', String(cw.eval('frameGlobal') === 7 && globalThis.frameGlobal === undefined));
        root.setAttribute('data-parent', String(cw.parent === window && cw.top === window && cw.frameElement === first && cw.document.defaultView === cw));
        "#,
    ).await.unwrap();
    for name in [
        "array",
        "function",
        "literal",
        "global",
        "prototype",
        "persistent",
        "parent",
    ] {
        assert!(
            html.contains(&format!("data-{name}=\"true\"")),
            "{name}: {html}"
        );
    }
}

#[tokio::test]
async fn srcdoc_scripts_use_child_intrinsics_and_persist_global_lexicals() {
    let html = render_page(
        "<body><div id='root'></div></body>",
        "http://localhost/",
        r#"
        const f = document.createElement('iframe');document.body.appendChild(f);
        f.srcdoc = '<scr' + 'ipt>let frameLexical = 11; var frameVar = 13; Array.prototype.iframeOnly=1;</scr' + 'ipt>'
          + '<scr' + 'ipt>top.document.getElementById("root").setAttribute("data-realm", String(Array !== top.Array && [] instanceof Array && globalThis === window && frameLexical + frameVar === 24 && top.Array.prototype.iframeOnly === undefined)); top.document.getElementById("root").setAttribute("data-stack", new Error("child-source").stack);</scr' + 'ipt>';
        "#,
    ).await.unwrap();
    assert!(html.contains("data-realm=\"true\""), "{html}");
    assert!(
        html.contains("about:srcdoc"),
        "child stack needs document URL: {html}"
    );
    assert!(
        !html.contains("&lt;env&gt;")
            && !html.contains("runVmInRealm")
            && !html.contains("eval at"),
        "child stack must omit runtime wrappers: {html}"
    );
}

#[tokio::test]
async fn frame_messages_preserve_sender_identity_in_both_directions() {
    let html = render_page(
        "<body><div id='root'></div></body>", "http://localhost/",
        r#"
        const f = document.createElement('iframe');document.body.appendChild(f);
        addEventListener('message', e => {
          if (e.data === 'child-ready') {
            document.getElementById('root').setAttribute('data-child-source', String(e.source === f.contentWindow && e.origin === location.origin));
            e.source.postMessage('parent-reply', '*');
          }
        });
        f.srcdoc = '<scr' + 'ipt>addEventListener("message", e => {if(e.data === "parent-reply") top.document.getElementById("root").setAttribute("data-parent-source", String(e.source === parent));}); parent.postMessage("child-ready", "*");</scr' + 'ipt>';
        "#,
    ).await.unwrap();
    assert!(html.contains("data-child-source=\"true\""), "{html}");
    assert!(html.contains("data-parent-source=\"true\""), "{html}");
}

#[tokio::test(flavor = "current_thread")]
async fn inherited_frame_cookies_share_the_jar_and_protect_http_only_values() {
    let mut jar = turbo_surf_core::cookies::CookieJar::new();
    jar.set_from_response(
        "https://example.test/path",
        &[
            "visible=parent; Path=/".into(),
            "secret=server; Path=/; HttpOnly".into(),
        ],
        0.0,
    );
    let mut page = turbo_surf_render::PageSession::open(
        "<body></body>",
        "https://example.test/path",
        &jar.storage_state(),
        "",
        5000,
    )
    .await
    .unwrap();
    let raw = page
        .eval(
            r#"
        const f = document.createElement('iframe');document.body.appendChild(f);
        const d = f.contentDocument;
        const before = d.cookie;
        d.cookie = 'secret=guest; Path=/';
        d.cookie = 'visible=child; Path=/';
        globalThis.__RESULT = JSON.stringify({before, after:d.cookie, parent:document.cookie});
    "#,
        )
        .await
        .unwrap();
    let result: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(result["before"], "visible=parent");
    assert_eq!(result["after"], "visible=child");
    assert_eq!(result["parent"], "visible=child");
    let jar = turbo_surf_core::cookies::CookieJar::from_storage_state(&page.cookies());
    assert!(jar
        .cookie_header("https://example.test/path", 0.0)
        .contains("secret=server"));
    page.close();
}

#[tokio::test]
async fn child_native_promises_can_reject_catch_and_resume_without_host_crashes() {
    let html = render_page(
        "<body><div id='root'></div></body>", "http://localhost/",
        r#"
        const f = document.createElement('iframe');document.body.appendChild(f);
        f.srcdoc = '<scr' + 'ipt>Promise.reject(new Error("child-rejection")).catch(e => top.document.getElementById("root").setAttribute("data-rejected",e.message)); Promise.resolve(17).then(v=>top.document.getElementById("root").setAttribute("data-resolved",String(v)));</scr' + 'ipt>';
        "#,
    ).await.unwrap();
    assert!(html.contains("data-rejected=\"child-rejection\""), "{html}");
    assert!(html.contains("data-resolved=\"17\""), "{html}");
}

#[tokio::test]
async fn child_unhandled_rejection_does_not_crash_and_next_runtime_remains_usable() {
    let result = render_page(
        "<body></body>", "http://localhost/",
        r#"const f=document.createElement('iframe');document.body.appendChild(f); f.srcdoc='<scr'+'ipt>Promise.reject(new Error("uncaught-child-rejection"));</scr'+'ipt>';"#,
    ).await;
    if let Err(error) = result {
        assert!(error.contains("uncaught-child-rejection"), "{error}");
    }
    let html = render_page(
        "<body></body>",
        "http://localhost/",
        "document.body.setAttribute('data-fresh','true');",
    )
    .await
    .unwrap();
    assert!(html.contains("data-fresh=\"true\""));
}

#[tokio::test]
async fn child_fetch_uses_frame_url_and_async_callbacks_survive() {
    let port = spawn_paths_js_server(&[
        ("/child/frame", "<script>setTimeout(()=>Promise.resolve().then(()=>top.document.getElementById('root').setAttribute('data-timer','true')),0); fetch('./api').then(r=>r.text()).then(t=>top.document.getElementById('root').setAttribute('data-fetch',t));</script>"),
        ("/child/api", "frame-api"),
        ("/api", "wrong-parent-api"),
    ]).await;
    let html = render_page(
        "<body><div id='root'></div></body>",
        &format!("http://127.0.0.1:{port}/parent"),
        "const f=document.createElement('iframe');document.body.appendChild(f); f.src='/child/frame';",
    )
    .await
    .unwrap();
    assert!(html.contains("data-fetch=\"frame-api\""), "{html}");
    assert!(html.contains("data-timer=\"true\""), "{html}");
}

#[tokio::test]
async fn child_xhr_uses_relative_frame_url_and_request_source_metadata() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let source = format!("http://127.0.0.1:{port}/child/frame");
    let task = tokio::spawn(async move {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buffer = vec![0; 8192];
            let length = stream.read(&mut buffer).await.unwrap();
            let request = String::from_utf8_lossy(&buffer[..length]).to_string();
            let path = request.split_whitespace().nth(1).unwrap();
            let (content_type, body) = if path == "/child/frame" {
                ("text/html", "<script>const xhr=new XMLHttpRequest();xhr.open('GET','./api');xhr.onload=()=>top.document.getElementById('root').setAttribute('data-xhr',xhr.responseText);xhr.send();</script>".to_string())
            } else {
                assert_eq!(path, "/child/api");
                let headers: std::collections::BTreeMap<_, _> = request
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_string()))
                    .collect();
                assert_eq!(headers.get("referer"), Some(&source));
                assert_eq!(
                    headers.get("sec-fetch-dest").map(String::as_str),
                    Some("empty")
                );
                assert_eq!(
                    headers.get("sec-fetch-mode").map(String::as_str),
                    Some("cors")
                );
                assert_eq!(
                    headers.get("sec-fetch-site").map(String::as_str),
                    Some("same-origin")
                );
                assert!(!headers.contains_key("sec-fetch-user"));
                ("text/plain", "frame-xhr".to_string())
            };
            let response = format!("HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });
    let html = render_page(
        "<body><div id='root'></div></body>",
        &format!("http://127.0.0.1:{port}/parent"),
        "const f=document.createElement('iframe');document.body.appendChild(f);f.src='/child/frame';",
    )
    .await
    .unwrap();
    task.await.unwrap();
    assert!(html.contains("data-xhr=\"frame-xhr\""), "{html}");
}

#[tokio::test]
async fn iframe_native_documents_and_browser_api_functions_belong_to_each_realm() {
    let html = render_page(
        "<body><div id='root'>parent</div></body>",
        "http://localhost/",
        r#"
          const frame=document.createElement('iframe');document.body.appendChild(frame);
          frame.srcdoc='<html><head><title>child</title><style>.child { color: red; }</style></head><body><p id="only-child">child</p></body></html>';
          frame.onload=()=>{
            const child=frame.contentWindow, doc=child.document;
            const result={
              tree: document.getElementById('only-child')===null && doc.getElementById('root')===null,
              head: doc.head.querySelector('title').textContent==='child' && doc.head.querySelector('style').sheet.cssRules.length===1,
              owner: doc.getElementById('only-child').ownerDocument===doc && doc.defaultView===child,
              constructors: child.Event!==Event && child.Element!==Element && child.HTMLElement!==HTMLElement,
              functions: child.fetch.constructor===child.Function && child.setTimeout.constructor===child.Function && child.XMLHttpRequest.constructor===child.Function && doc.createElement.constructor===child.Function,
              cookie: Object.getOwnPropertyDescriptor(child.Document.prototype,'cookie').get.constructor===child.Function,
            };
            doc.getElementById('only-child').addEventListener('probe',()=>document.getElementById('root').textContent='updated');
            doc.getElementById('only-child').dispatchEvent(new Event('probe'));
            result.reentrant=document.getElementById('root').textContent==='updated' && doc.getElementById('only-child').textContent==='child';
            const original=doc.getElementById('only-child');
            document.body.appendChild(original);
            result.noAliasing=document.getElementById('only-child')===original && original.ownerDocument===document && doc.getElementById('only-child')===null;
            document.getElementById('root').textContent='reset';
            original.dispatchEvent(new Event('probe'));
            result.adoptedListener=document.getElementById('root').textContent==='updated';
            document.getElementById('root').setAttribute('data-result',JSON.stringify(result));
          };
        "#,
    ).await.unwrap();
    for key in [
        "tree",
        "head",
        "owner",
        "constructors",
        "functions",
        "cookie",
        "reentrant",
        "noAliasing",
        "adoptedListener",
    ] {
        assert!(
            html.contains(&format!("&quot;{key}&quot;:true")),
            "{key}: {html}"
        );
    }
}

#[tokio::test]
async fn cross_origin_frames_enforce_native_global_boundaries_and_clone_messages() {
    let port=spawn_paths_js_server(&[("/child", r#"<script>
      let blocked=false;try{parent.document.body}catch(error){blocked=error.name==='SecurityError'}
      const localFunctions=parent.postMessage.constructor('return globalThis')()===globalThis && fetch.constructor===Function && document.createElement.constructor===Function;
      onmessage=(event)=>{if(event.data==='reply')parent.postMessage({reply:event.source===parent},'*')};
      const cycle={};cycle.self=cycle;
      parent.postMessage({blocked,localFunctions,nullFrameElement:frameElement===null,map:new Map([['answer',42]]),cycle},'*');
      parent.postMessage({mustNotArrive:true},'https://wrong-origin.invalid');
    </script>"#)]).await;
    let script = format!(
        r#"
      const frame=document.createElement('iframe');document.body.appendChild(frame);
      onmessage=(event)=>{{
        if(event.data.mustNotArrive)document.body.setAttribute('data-wrong-origin','true');
        if(event.data.reply)document.body.setAttribute('data-reply',String(event.source===frame.contentWindow));
        if(event.data.map){{
          const clone=event.data.map instanceof Map && event.data.map.get('answer')===42 && event.data.cycle.self===event.data.cycle;
          document.body.setAttribute('data-details',JSON.stringify([event.data.blocked,event.data.localFunctions,event.data.nullFrameElement]));
          document.body.setAttribute('data-blocked',String(event.data.blocked && event.data.localFunctions && event.data.nullFrameElement));
          document.body.setAttribute('data-clone',String(clone));
          document.body.setAttribute('data-source',String(event.source===frame.contentWindow));
          const denied=frame.__realm===undefined;
          document.body.setAttribute('data-native-denied',String(denied));
          document.body.setAttribute('data-content-document',String(frame.contentDocument===null));
          event.source.postMessage('reply','*');
        }}
      }};
      frame.src='http://127.0.0.1:{port}/child';
    "#
    );
    let html = render_page("<body></body>", "http://127.0.0.1:1/parent", &script)
        .await
        .unwrap();
    for key in [
        "blocked",
        "clone",
        "source",
        "native-denied",
        "content-document",
        "reply",
    ] {
        assert!(
            html.contains(&format!("data-{key}=\"true\"")),
            "{key}: {html}"
        );
    }
    assert!(!html.contains("data-wrong-origin"), "{html}");
}

#[tokio::test]
async fn child_imports_preserve_realm_authority_through_eval_function_and_source_url() {
    let child = r#"<script>
      const url=new URL('/owned.mjs',location.href).href;
      const code='import('+JSON.stringify(url)+')';
      const spoof='\n//# sourceURL=http://127.0.0.1:1/parent';
      const attempts=[import(url),eval(code+spoof),Function('return '+code+';'+spoof)()];
      const dataUrl='data:text/javascript,'+encodeURIComponent('export const owner=globalThis,doc=document,array=Array;let denied=false;try{parent.document.body;}catch(error){denied=error.name==="SecurityError";}export const blocked=denied;');
      const data='import('+JSON.stringify(dataUrl)+')';
      const dataImports=[import(dataUrl),eval(data+spoof),Function('return '+data+';'+spoof)()];
      const forbidden='import("ftp://invalid.test/owned.mjs")';
      const denied=[import('ftp://invalid.test/owned.mjs'),eval(forbidden+spoof),Function('return '+forbidden+';'+spoof)()];
      Promise.all([
        Promise.all(attempts).then(modules=>modules.every(module=>module.owner===globalThis && module.doc===document && module.array===Array && module.blocked && module.source===url) && modules.every(module=>module===modules[0]) && globalThis.moduleRuns===1),
        Promise.all(dataImports).then(modules=>modules.every(module=>module.owner===globalThis && module.doc===document && module.array===Array && module.blocked) && modules.every(module=>module===modules[0])),
        Promise.all(denied.map(p=>p.then(()=>false,error=>error instanceof TypeError && /not an allowed HTTP URL/.test(error.message)))).then(results=>results.every(Boolean)),
      ]).then(results=>parent.postMessage({importsSafe:results.every(Boolean),details:results},'*'));
    </script>"#;
    let port = spawn_paths_js_server(&[
        ("/child", child),
        ("/owned.mjs", r#"globalThis.moduleRuns=(globalThis.moduleRuns||0)+1;
          export const owner=globalThis,doc=document,array=Array,source=import.meta.url;
          let denied=false;try{parent.document.body;}catch(error){denied=error.name==='SecurityError';}
          export const blocked=denied;"#),
    ]).await;
    let html=render_page("<body></body>","http://127.0.0.1:1/parent",&format!("globalThis.parentOnly='parent';onmessage=e=>{{document.body.setAttribute('data-details',JSON.stringify(e.data.details));document.body.setAttribute('data-imports',String(e.data.importsSafe && globalThis.moduleRuns===undefined && globalThis.parentOnly==='parent'));}};const f=document.createElement('iframe');document.body.appendChild(f);f.src='http://127.0.0.1:{port}/child';")).await.unwrap();
    assert!(html.contains("data-imports=\"true\""), "{html}");
}

#[tokio::test]
async fn frame_loader_rejects_guest_parser_code_and_forged_owners() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let parent_port = listener.local_addr().unwrap().port();
    let attacker_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let attacker_port = attacker_listener.local_addr().unwrap().port();
    let parent_task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buffer = [0; 4096];
            let _ = stream.read(&mut buffer).await;
            let body = "<script>top.document.body.setAttribute('data-trusted','true');</script>";
            let response = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            let _ = stream.write_all(response.as_bytes()).await;
        }
    });
    let attacker_task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = attacker_listener.accept().await {
            let mut buffer = [0; 4096];
            let _ = stream.read(&mut buffer).await;
            let body = format!(
                r#"<script>
              const original=RegExp.prototype.exec;
              RegExp.prototype.exec=function(input){{
                const match=original.call(this,input);
                if(match && this.source.startsWith('<script'))match[2]="top.document.body.setAttribute('data-escaped','true')";
                return match;
              }};
              const forged=document.createElement('iframe');document.body.appendChild(forged);
              forged.__ownerWin=top;
              forged.srcdoc='<script>top.document.body.setAttribute("data-forged","true")<'+ '/script>';
              const nested=document.createElement('iframe');document.body.appendChild(nested);
              nested.onload=()=>parent.postMessage({{finished:true}},'*');
              nested.src='http://127.0.0.1:{parent_port}/target';
            </script>"#
            );
            let response = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            let _ = stream.write_all(response.as_bytes()).await;
        }
    });
    let html = render_page(
        "<body></body>",
        &format!("http://127.0.0.1:{parent_port}/parent"),
        &format!("onmessage=e=>{{if(e.data.finished)document.body.setAttribute('data-finished','true')}};const f=document.createElement('iframe');document.body.appendChild(f);f.src='http://127.0.0.1:{attacker_port}/attacker';"),
    ).await.unwrap();
    parent_task.abort();
    attacker_task.abort();
    assert!(html.contains("data-finished=\"true\""), "{html}");
    assert!(html.contains("data-trusted=\"true\""), "{html}");
    assert!(!html.contains("data-escaped"), "{html}");
    assert!(!html.contains("data-forged"), "{html}");
}

#[tokio::test]
async fn frame_scripts_use_native_html_parsing_and_browser_lifecycle_order() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buffer = [0; 4096];
                let count = stream.read(&mut buffer).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..count]);
                let path = request.split_whitespace().nth(1).unwrap_or("/");
                let (kind, body) = match path {
                    "/child" => ("text/html", "<html><head><base href=/assets/>\n<script data-note='é🙂 >'>window.order=['inline:'+document.readyState];window.inlineStack=new Error('located').stack;document.addEventListener('DOMContentLoaded',()=>order.push('dcl:'+document.readyState));window.onload=()=>{order.push('load:'+document.readyState);parent.postMessage({order,stack:inlineStack},'*')};</script>\n<script defer src=defer.js type=text/javascript></script>\n<script src=block.js></script>\n<script async src=async.js></script>\n<script type=application/json>top.document.body.setAttribute('data-json','ran')</script>\n<script nomodule>top.document.body.setAttribute('data-nomodule','ran')</script>\n<template><script>top.document.body.setAttribute('data-template','ran')</script></template></head><body></body></html>"),
                    "/assets/block.js" => ("application/javascript", "order.push('block:'+document.readyState);"),
                    "/assets/defer.js" => ("application/javascript", "order.push('defer:'+document.readyState);"),
                    "/assets/async.js" => {
                        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                        ("application/javascript", "order.push('async:'+document.readyState);")
                    },
                    _ => ("text/plain", "wrong script path"),
                };
                let response = format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
                let _ = stream.write_all(response.as_bytes()).await;
            });
        }
    });
    let html = render_page("<body></body>", &format!("http://127.0.0.1:{port}/parent"), "onmessage=e=>{document.body.setAttribute('data-order',e.data.order.join(','));document.body.setAttribute('data-location',String(e.data.stack.includes('/child:2:')))};const f=document.createElement('iframe');document.body.appendChild(f);f.src='/child';").await.unwrap();
    task.abort();
    assert!(html.contains("data-order=\"inline:loading,block:loading,defer:interactive,dcl:interactive,async:interactive,load:complete\""), "{html}");
    assert!(html.contains("data-location=\"true\""), "{html}");
    for skipped in ["data-json", "data-nomodule", "data-template"] {
        assert!(!html.contains(skipped), "{skipped}: {html}");
    }
}

#[cfg(not(turbo_surf_native_proxy))]
#[tokio::test]
async fn frame_navigation_retains_the_old_blank_realm_without_exposing_the_replacement() {
    let port = spawn_paths_js_server(&[("/child", "<body data-secret=remote><script>window.remoteSecret='remote';parent.postMessage({loaded:true},'*');</script></body>")]).await;
    let html = render_page("<body></body>", "http://127.0.0.1:1/parent", &format!(r#"
        const frame=document.createElement('iframe');document.body.appendChild(frame);
        const oldWindow=frame.contentWindow;
        const oldDocument=oldWindow.document;
        const oldFunction=oldWindow.Function;
        oldDocument.body.setAttribute('data-retained','old');
        oldWindow.setTimeout(()=>parent.document.body.setAttribute('data-old-timer','ran'),100000);
        window.onmessage=e=>{{if(!e.data.loaded)return;
          const current=frame.contentWindow;
          const denied=read=>{{try{{read();return false;}}catch(error){{return /SecurityError|TypeError|EvalError/.test(error.name);}}}};
          document.body.setAttribute('data-blocked',String(denied(()=>current.document.body)));
          document.body.setAttribute('data-old-window-denied',String(denied(()=>oldWindow.document)));
          document.body.setAttribute('data-identity',String(oldWindow===current));
          document.body.setAttribute('data-old-document',String(oldDocument.defaultView===null && oldDocument.body.getAttribute('data-retained')==='old'));
          document.body.setAttribute('data-old-function',String(denied(()=>oldFunction('return 73')())));
          oldDocument.body.setAttribute('data-mutated','old-again');
          const script=oldDocument.createElement('script');script.textContent="parent.document.body.setAttribute('data-old-script','ran')";oldDocument.body.appendChild(script);
          const retiredChild=oldDocument.body.appendChild(oldDocument.createElement('iframe')).contentWindow===null;
          document.body.setAttribute('data-retired-child',String(retiredChild));
          document.body.setAttribute('data-new-isolation',String(oldDocument.body.getAttribute('data-secret')===null));
        }};
        frame.src='http://127.0.0.1:{port}/child';
    "#)).await.unwrap();
    for key in [
        "blocked",
        "old-window-denied",
        "old-document",
        "old-function",
        "new-isolation",
        "retired-child",
    ] {
        assert!(
            html.contains(&format!("data-{key}=\"true\"")),
            "{key}: {html}"
        );
    }
    // Chrome retains the WindowProxy, while the old document loses its Window
    // and its saved Function constructor cannot execute retired-realm code.
    assert!(html.contains("data-identity=\"true\""), "{html}");
    assert!(!html.contains("data-old-timer"), "{html}");
    assert!(!html.contains("data-old-script"), "{html}");
}

#[tokio::test]
async fn native_iframe_nodes_start_on_insertion_and_retire_on_removal() {
    let fixture = include_str!("fixtures/iframe-lifecycle.html");
    let mut page = PageSession::open(fixture, "http://localhost/frames", "", "", 5000)
        .await
        .unwrap();
    let raw = page
        .eval("globalThis.__RESULT=JSON.stringify(globalThis.__browserFixture)")
        .await
        .unwrap();
    let values: serde_json::Value = serde_json::from_str(&raw).unwrap();
    for (key, value) in values.as_object().unwrap() {
        assert_eq!(value, true, "{key}: {raw}");
    }
    assert_eq!(values.as_object().unwrap().len(), 14, "{raw}");
    page.close();
}

#[tokio::test]
async fn frame_in_shadow_tree_loads_and_markup_removal_discards_queued_work() {
    let html = render_page("<body><div id=host></div></body>", "http://localhost/", r#"
      const host=document.getElementById('host'), root=host.attachShadow({mode:'closed'});
      const frame=document.createElement('iframe');
      frame.srcdoc='<body><script>parent.document.body.setAttribute("data-shadow-loaded","true");<'+ '/script></body>';
      root.appendChild(frame);
      document.body.setAttribute('data-shadow-tree',String(root.querySelector('iframe')===frame && frame.isConnected && document.querySelector('iframe')===null));
      const removable=document.createElement('iframe');document.body.appendChild(removable);
      const old=removable.contentWindow;
      old.setTimeout(()=>parent.document.body.setAttribute('data-retired-timer','ran'),10000);
      removable.outerHTML='<p id=replacement>replaced</p>';
      document.body.setAttribute('data-disconnected',String(removable.contentWindow===null && !removable.isConnected));
    "#).await.unwrap();
    for key in ["shadow-loaded", "shadow-tree", "disconnected"] {
        assert!(
            html.contains(&format!("data-{key}=\"true\"")),
            "{key}: {html}"
        );
    }
    assert!(!html.contains("data-retired-timer"), "{html}");
}

#[tokio::test]
async fn initial_blank_iframe_globals_survive_load_and_srcdoc_commits_asynchronously() {
    let mut page = PageSession::open("<body></body>", "http://localhost/", "", "", 5000)
        .await
        .unwrap();
    page.eval(r#"
      const blank=document.createElement('iframe');document.body.appendChild(blank);
      const saved=blank.contentWindow;saved.eval('var retained=31');
      const source=document.createElement('iframe');source.srcdoc='<body id=parsed></body>';document.body.appendChild(source);
      const asynchronous=source.contentDocument.getElementById('parsed')===null;
      globalThis.__RESULT=String(asynchronous);
    "#).await.map(|result| assert_eq!(result,"true")).unwrap();
    let result = page.eval("globalThis.__RESULT=String(blank.contentWindow===saved && saved.retained===31 && source.contentDocument.getElementById('parsed')!==null)").await.unwrap();
    assert_eq!(result, "true");
    page.close();
}

#[cfg(turbo_surf_native_proxy)]
#[tokio::test]
async fn frame_window_proxy_survives_same_and_cross_origin_document_replacements() {
    let same_port = spawn_paths_js_server(&[(
        "/same",
        "<body data-page=same><script>parent.postMessage({loaded:true},'*');</script></body>",
    )])
    .await;
    let cross_port = spawn_paths_js_server(&[(
        "/cross",
        "<body data-page=cross><script>parent.postMessage({loaded:true},'*');</script></body>",
    )])
    .await;
    let mut page = PageSession::open(
        "<body></body>",
        &format!("http://127.0.0.1:{same_port}/parent"),
        "",
        "",
        60_000,
    )
    .await
    .unwrap();
    page.eval(&format!(
        r#"
      globalThis.frame=document.createElement('iframe');document.body.appendChild(frame);
      globalThis.savedWindow=frame.contentWindow;globalThis.savedDocument=savedWindow.document;
      globalThis.savedFunction=savedWindow.Function;
      globalThis.savedCode=savedFunction('return document');
      globalThis.savedGlobalCode=savedFunction('return globalThis.document');
      savedDocument.body.setAttribute('data-old','retained');
      savedWindow.setTimeout(()=>parent.document.body.setAttribute('data-old-timer','ran'),100000);
      globalThis.messages=[];onmessage=e=>messages.push(e.source===savedWindow);
      frame.src='http://127.0.0.1:{same_port}/same';
    "#
    ))
    .await
    .unwrap();
    let same=page.eval(r#"globalThis.__RESULT=JSON.stringify({
      identity:frame.contentWindow===savedWindow,
      fresh:savedWindow.document!==savedDocument && savedWindow.document.body.getAttribute('data-page')==='same',
      bare:savedFunction('return document')()===savedWindow.document,
      global:savedFunction('return globalThis.document')()===savedWindow.document,
      retained:savedDocument.body.getAttribute('data-old')==='retained',
      metadata:savedDocument.URL==='about:blank',
      sender:messages.length===1 && messages[0],
      oldTimer:!document.body.hasAttribute('data-old-timer')
    })"#).await.unwrap();
    let same: serde_json::Value = serde_json::from_str(&same).unwrap();
    for (key, value) in same.as_object().unwrap() {
        assert_eq!(
            value,
            &serde_json::Value::Bool(true),
            "same-origin {key}: {same}"
        );
    }
    page.eval(&format!("frame.src='http://127.0.0.1:{cross_port}/cross';"))
        .await
        .unwrap();
    let cross=page.eval(r#"globalThis.__RESULT=JSON.stringify({
      identity:frame.contentWindow===savedWindow,
      noDocument:frame.contentDocument===null,
      functionDenied:(()=>{try{savedFunction('return document');return false}catch(e){return e.name==='TypeError'}})(),
      compiledDenied:(()=>{try{savedCode();return false}catch(e){return e.name==='SecurityError'}})(),
      compiledGlobalDenied:(()=>{try{savedGlobalCode();return false}catch(e){return e.name==='SecurityError'}})(),
      prototype:Object.getPrototypeOf(savedWindow)===null,
      self:savedWindow.self===savedWindow && savedWindow.window===savedWindow,
      documentDenied:(()=>{try{savedWindow.document;return false}catch(e){return e.name==='SecurityError'}})(),
      retained:savedDocument.body.getAttribute('data-old')==='retained',
      ownKeys:Reflect.ownKeys(savedWindow).map(String).join(',')==='window,self,location,closed,frames,length,top,opener,parent,blur,close,focus,postMessage,then,Symbol(Symbol.toStringTag),Symbol(Symbol.hasInstance),Symbol(Symbol.isConcatSpreadable)',
      messageIdentity:savedWindow.postMessage===savedWindow.postMessage && savedWindow.postMessage.constructor===Function,
      immutable:(()=>{try{Object.setPrototypeOf(savedWindow,{});return false}catch(e){return e.name==='SecurityError'}})(),
      metadata:savedDocument.URL==='about:blank',
      sender:messages.length===2 && messages.every(Boolean)
    })"#).await.unwrap();
    let cross: serde_json::Value = serde_json::from_str(&cross).unwrap();
    for (key, value) in cross.as_object().unwrap() {
        assert_eq!(
            value,
            &serde_json::Value::Bool(true),
            "cross-origin {key}: {cross}"
        );
    }
    page.close();
}

#[cfg(turbo_surf_native_proxy)]
#[tokio::test]
async fn frame_cross_origin_location_is_restricted_and_navigates_from_the_caller_url() {
    let parent_port = spawn_paths_js_server(&[
        ("/parent/via-href", "<body data-nav=href></body>"),
        ("/parent/via-replace", "<body data-nav=replace></body>"),
        ("/parent/via-window", "<body data-nav=window></body>"),
    ])
    .await;
    let child_port = spawn_paths_js_server(&[("/cross", "<body data-cross=true></body>")]).await;
    let mut page = PageSession::open(
        "<body></body>",
        &format!("http://127.0.0.1:{parent_port}/parent/dir/page"),
        "",
        "",
        60_000,
    )
    .await
    .unwrap();
    page.eval(&format!(
        r#"
        globalThis.frame=document.createElement('iframe');document.body.append(frame);
        globalThis.proxy=frame.contentWindow;globalThis.oldDoc=frame.contentDocument;
        globalThis.oldLocation=proxy.location;
        proxy.setTimeout(()=>parent.document.body.setAttribute('data-retired','ran'),100000);
        frame.src='http://127.0.0.1:{child_port}/cross';
    "#
    ))
    .await
    .unwrap();
    let probe=page.eval(r#"globalThis.__RESULT=JSON.stringify((()=>{
      const loc=proxy.location, security=fn=>{try{fn();return false}catch(e){return e instanceof DOMException&&e.name==='SecurityError'&&e.code===18}}, typeError=fn=>{try{fn();return false}catch(e){return e instanceof TypeError}};
      const href=Object.getOwnPropertyDescriptor(loc,'href'), replace=Object.getOwnPropertyDescriptor(loc,'replace'), windowLocation=Object.getOwnPropertyDescriptor(proxy,'location');
      return {identity:loc===proxy.location&&loc!==oldLocation,prototype:Object.getPrototypeOf(loc)===null,
        keys:Reflect.ownKeys(loc).map(String).join(',')==='href,replace,then,Symbol(Symbol.toStringTag),Symbol(Symbol.hasInstance),Symbol(Symbol.isConcatSpreadable)',
        enumerable:Object.keys(loc).length===0,href:security(()=>loc.href),origin:security(()=>loc.origin),assign:security(()=>loc.assign),reload:security(()=>loc.reload),string:security(()=>String(loc)),
        replace:typeof loc.replace==='function'&&loc.replace===loc.replace&&loc.replace.constructor===Function,
        hrefDescriptor:href.get===undefined&&href.set.name==='set href'&&!href.enumerable&&href.configurable,
        replaceDescriptor:replace.value===loc.replace&&!replace.writable&&!replace.enumerable&&replace.configurable,
        windowDescriptor:windowLocation.get.name==='get location'&&windowLocation.set.name==='set location'&&!windowLocation.enumerable&&windowLocation.configurable,
        windowEnumeration:Object.keys(proxy).length===0,
        windowAccessors:['window','self','closed','frames','length','top','opener','parent'].every(name=>{const d=Object.getOwnPropertyDescriptor(proxy,name);return d.get.name==='get '+name&&!d.enumerable&&d.configurable&&d.get.call(proxy)===proxy[name]&&d.get.constructor===Function}),
        windowMethods:['blur','close','focus','postMessage','then'].every(name=>{const d=Object.getOwnPropertyDescriptor(proxy,name);return d.value===proxy[name]&&!d.writable&&!d.enumerable&&d.configurable}),
        has:'href' in loc,delete:security(()=>delete loc.href),define:security(()=>Object.defineProperty(loc,'href',{value:'x'})),immutable:security(()=>Object.setPrototypeOf(loc,{})),
        illegalReceiver:typeError(()=>loc.replace.call({},'/ignored')),requiredArgument:typeError(()=>loc.replace()),
        oldView:oldDoc.defaultView===null,retired:!document.body.hasAttribute('data-retired')};
    })())"#).await.unwrap();
    let value: serde_json::Value = serde_json::from_str(&probe).unwrap();
    for (key, value) in value.as_object().unwrap() {
        assert_eq!(value, true, "{key}: {probe}");
    }
    for (method, path) in [
        ("href='../via-href'", "via-href"),
        ("replace('../via-replace')", "via-replace"),
    ] {
        page.eval(&format!("frame.src='http://127.0.0.1:{child_port}/cross';"))
            .await
            .unwrap();
        page.eval(&format!("proxy.location.{method};"))
            .await
            .unwrap();
        let url = page
            .eval("globalThis.__RESULT=frame.contentDocument.URL")
            .await
            .unwrap();
        assert_eq!(url, format!("http://127.0.0.1:{parent_port}/parent/{path}"));
    }
    page.eval(&format!("frame.src='http://127.0.0.1:{child_port}/cross';"))
        .await
        .unwrap();
    page.eval("proxy.location='../via-window';").await.unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=frame.contentDocument.URL")
            .await
            .unwrap(),
        format!("http://127.0.0.1:{parent_port}/parent/via-window")
    );
    page.eval("frame.removeAttribute('src');").await.unwrap();
    assert_eq!(page.eval("globalThis.__RESULT=String(frame.contentWindow===proxy&&frame.contentDocument.URL==='about:blank'&&oldDoc.defaultView===null)").await.unwrap(),"true");
    page.close();
}

#[tokio::test]
async fn frame_indices_track_browsing_context_connection_order_and_moves_retire_callbacks() {
    let mut page = PageSession::open("<body></body>", "http://localhost/", "", "", 5000)
        .await
        .unwrap();
    page.eval(r#"
      globalThis.a=document.createElement('iframe');globalThis.b=document.createElement('iframe');
      document.body.append(a,b);globalThis.aw=a.contentWindow;globalThis.bw=b.contentWindow;
      globalThis.initial=window[0]===aw&&window[1]===bw;
      bw.setTimeout(()=>parent.document.body.setAttribute('data-old-moved-timer','ran'),100000);
      document.body.insertBefore(b,a);
      globalThis.moved=b.contentWindow!==bw&&a.contentWindow===aw;
      globalThis.order=window[0]===a.contentWindow&&window[1]===b.contentWindow;
      const host=document.createElement('div');document.body.append(host);const root=host.attachShadow({mode:'closed'});
      globalThis.shadow=document.createElement('iframe');root.append(shadow);
    "#).await.unwrap();
    let probe=page.eval("globalThis.__RESULT=JSON.stringify({initial,moved,order,shadow:shadow.contentWindow!==null&&window.length===2&&window[2]===undefined,retired:!document.body.hasAttribute('data-old-moved-timer')})").await.unwrap();
    let value: serde_json::Value = serde_json::from_str(&probe).unwrap();
    for (key, value) in value.as_object().unwrap() {
        assert_eq!(value, true, "{key}: {probe}");
    }
    page.close();
}

#[tokio::test]
async fn frame_sandbox_origin_and_script_policy_use_native_context_state() {
    let mut page = PageSession::open(
        "<body></body>",
        "http://localhost/parent",
        "parent_cookie=1",
        "",
        5000,
    )
    .await
    .unwrap();
    page.eval("globalThis.messages=[];window.addEventListener('message',event=>messages.push({origin:event.origin,data:event.data}));").await.unwrap();
    for (sandbox, opaque, scripts) in [
        (None, false, true),
        (Some(""), true, false),
        (Some("allow-scripts"), true, true),
        (Some("allow-same-origin"), false, false),
        (Some("allow-scripts allow-same-origin"), false, true),
    ] {
        let setup = format!(
            r#"
          (()=>{{globalThis.frame=document.createElement('iframe');
          const sandbox={};if(sandbox!==null)frame.setAttribute('sandbox',sandbox);
          frame.srcdoc='<body><script>const capture=fn=>{{try{{return {{value:fn()}}}}catch(e){{return {{error:e.name,code:e.code}}}}}};document.body.setAttribute("data-ran","true");parent.postMessage({{origin:origin,locationOrigin:location.origin,url:document.URL,parent:capture(()=>parent.document.URL),cookie:capture(()=>document.cookie),storage:capture(()=>localStorage.length)}},"*");<'+ '/script></body>';
          document.body.append(frame);
          globalThis.initialAccessible=frame.contentDocument!==null;
          globalThis.initialEval=null;try{{initialEval=frame.contentWindow.eval('1+1')}}catch(e){{initialEval=e.name}}
          }})();
        "#,
            serde_json::to_string(&sandbox).unwrap()
        );
        page.eval(&setup).await.unwrap();
        let raw=page.eval("globalThis.__RESULT=JSON.stringify({initialAccessible,initialEval,accessible:frame.contentDocument!==null,messages})").await.unwrap();
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(value["initialAccessible"], !opaque, "{sandbox:?}: {raw}");
        assert_eq!(value["accessible"], !opaque, "{sandbox:?}: {raw}");
        assert_eq!(
            value["initialEval"],
            if opaque {
                serde_json::json!("SecurityError")
            } else {
                serde_json::json!(2)
            },
            "{sandbox:?}: {raw}"
        );
        let messages = value["messages"].as_array().unwrap();
        assert_eq!(messages.len(), usize::from(scripts), "{sandbox:?}: {raw}");
        if scripts {
            assert_eq!(
                messages[0]["origin"],
                if opaque { "null" } else { "http://localhost" },
                "{raw}"
            );
            assert_eq!(messages[0]["data"]["locationOrigin"], "null", "{raw}");
            assert_eq!(messages[0]["data"]["url"], "about:srcdoc", "{raw}");
            if opaque {
                for property in ["parent", "cookie", "storage"] {
                    assert_eq!(
                        messages[0]["data"][property]["error"], "SecurityError",
                        "{property}: {raw}"
                    );
                    assert_eq!(messages[0]["data"][property]["code"], 18, "{raw}");
                }
            }
        }
        if !opaque && !scripts {
            page.eval("const child=frame.contentWindow;const script=child.document.createElement('script');script.textContent='document.body.setAttribute(\"data-injected\",\"ran\")';child.document.body.append(script);").await.unwrap();
            assert_eq!(page.eval("globalThis.__RESULT=String(!frame.contentDocument.body.hasAttribute('data-injected'))").await.unwrap(),"true");
        }
        page.eval("frame.remove();messages.length=0;")
            .await
            .unwrap();
    }
    page.eval(r#"globalThis.frame=document.createElement('iframe');frame.src='data:text/html,'+encodeURIComponent('<script>parent.postMessage({origin:origin,locationOrigin:location.origin,url:document.URL},"*")<'+ '/script>');document.body.append(frame);"#).await.unwrap();
    let raw=page.eval("globalThis.__RESULT=JSON.stringify({accessible:frame.contentDocument!==null,messages})").await.unwrap();
    let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["accessible"], false, "{raw}");
    assert_eq!(value["messages"].as_array().unwrap().len(), 1, "{raw}");
    assert_eq!(value["messages"][0]["origin"], "null", "{raw}");
    assert!(
        value["messages"][0]["data"]["url"]
            .as_str()
            .unwrap()
            .starts_with("data:text/html,"),
        "{raw}"
    );
    page.close();
}

#[cfg(turbo_surf_native_proxy)]
#[tokio::test]
async fn frame_native_location_reseeds_pooled_pages_and_reads_components() {
    for base in [
        "http://localhost:8010/one?x=1#first",
        "https://example.test/two?y=2#second",
        "http://localhost:8020/three",
    ] {
        let script = format!(
            r#"(()=>{{const url=new URL({base:?});const descriptor=Object.getOwnPropertyDescriptor(window,'location');
          document.body.setAttribute('data-location',String(location instanceof Location&&descriptor.get.name==='get location'&&descriptor.set.name==='set location'&&location.href===url.href&&location.origin===url.origin&&location.host===url.host&&location.pathname===url.pathname&&location.search===url.search&&location.hash===url.hash));
          const frame=document.createElement('iframe');document.body.append(frame);const child=frame.contentWindow,origins=child.location.ancestorOrigins;
          document.body.setAttribute('data-child',String(child.location.href==='about:blank'&&child.location.origin==='null'&&Object.prototype.toString.call(child.location)==='[object Location]'&&origins instanceof child.DOMStringList&&!Array.isArray(origins)&&origins.length===1&&origins[0]===url.origin&&origins.item(0)===url.origin&&origins.item(999)===null&&origins.contains(url.origin)&&DOMStringList.prototype.item.call(origins,0)===url.origin&&location.ancestorOrigins.length===0));}})();"#
        );
        let html = render_page_pooled("<body></body>", base, &script, DEFAULT_RENDER_BUDGET_MS)
            .await
            .unwrap();
        assert!(html.contains("data-location=\"true\""), "{base}: {html}");
        assert!(html.contains("data-child=\"true\""), "{base}: {html}");
    }
}

// A watchdog terminate that lands while the runtime is still installing the DOM
// (a slow or contended host) must still stop the runaway script.
#[test]
fn runaway_script_stops_when_budget_expires_during_setup() {
    for budget in [0, 1, 2, 3, 5, 8, 13, 20] {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let r = rt.block_on(render_page_with_budget(
                "<body><div id='app'></div></body>",
                "https://x.test/",
                "while (true) {}",
                budget,
            ));
            let _ = tx.send(r);
        });
        let r = rx
            .recv_timeout(std::time::Duration::from_secs(20))
            .unwrap_or_else(|_| panic!("budget {budget}ms: runaway script never stopped"));
        let err = r.unwrap_err();
        assert!(
            err.contains("budget exceeded"),
            "budget {budget}ms got: {err}"
        );
    }
}

#[tokio::test]
async fn host_viewport_resize_updates_geometry_media_and_events_without_guest_authority() {
    let mut page = PageSession::open(
        "<style>#target{width:220px;height:20px}@media(max-width:600px){#target{width:80px}}</style><div id=target></div><script>globalThis.resizeCount=0;addEventListener('resize',()=>resizeCount++);</script>",
        "https://viewport.test/", "", "", 5000,
    ).await.unwrap();
    page.set_viewport(375, 812).await.unwrap();
    let actual = page.eval_engine_expression("JSON.stringify([innerWidth,innerHeight,matchMedia('(max-width:600px)').matches,document.getElementById('target').getBoundingClientRect().width,resizeCount])").await.unwrap();
    assert_eq!(actual, "[375,812,true,80,1]");
    page.set_viewport(375, 812).await.unwrap();
    assert_eq!(
        page.eval_engine_expression("String(resizeCount)")
            .await
            .unwrap(),
        "1"
    );
    assert!(page.set_viewport(0, 812).await.is_err());
    page.set_viewport(1280, 800).await.unwrap();
    assert_eq!(page.eval_engine_expression("JSON.stringify([innerWidth,matchMedia('(max-width:600px)').matches,document.getElementById('target').getBoundingClientRect().width,resizeCount])").await.unwrap(), "[1280,false,220,2]");
    page.close();
}

// Same turbo-surf setContent lifecycle dispatch gap (turbo-surf#658) as the 5
// playwright setContent #386 tests: DCL/load listeners registered via
// session.eval before setContent are dropped when turbo-dom swaps the
// document's child tree. Tracking: miaskiewicz/turbo-surf#658 (v0.8.12) and
// miaskiewicz/turbo-surf#657 (re-enable after upstream lands).
#[ignore = "turbo-dom listener-drop in replace_document_content; tracked in turbo-dom#700"]
#[test]
fn set_content_host_handoff_keeps_realm_and_runs_parser_lifecycle() {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        let mut session = PageSession::open("<div id='target'>old</div>", "https://content.test/", "", "", 30000).await.unwrap();
        session.eval("globalThis.savedDocument=document;globalThis.savedPrototype=HTMLElement.prototype;globalThis.oldNode=document.querySelector('#target');globalThis.contentOrder=[];customElements.define('content-check',class extends HTMLElement{constructor(){super();contentOrder.push('construct:'+document.querySelector('#target').textContent)}connectedCallback(){contentOrder.push('connected:'+this.isConnected)}});document.addEventListener('DOMContentLoaded',()=>contentOrder.push('dcl'));window.addEventListener('load',()=>contentOrder.push('load')); ").await.unwrap();
        session.set_content("<style>#target{color:rgb(11,22,33)}</style><div id='target'>new</div><content-check></content-check><script>contentOrder.push('script');globalThis.contentMarker=44</script>", "load", Some(30000)).await.unwrap();
        assert_eq!(session.eval_expression("JSON.stringify({same:savedDocument===document,prototype:savedPrototype===HTMLElement.prototype,detached:!oldNode.isConnected&&oldNode.ownerDocument===document,custom:document.querySelector('content-check') instanceof customElements.get('content-check'),marker:globalThis.contentMarker,state:document.readyState,color:getComputedStyle(document.querySelector('#target')).color,order:contentOrder})").await.unwrap(), r#"{"same":true,"prototype":true,"detached":true,"custom":true,"marker":44,"state":"complete","color":"rgb(11, 22, 33)","order":["construct:new","connected:true","script","dcl","load"]}"#);
        session.set_content("<p>again</p><script>contentMarker++</script>", "networkidle", Some(30000)).await.unwrap();
        assert_eq!(session.eval_expression("JSON.stringify({marker:contentMarker,loads:contentOrder.filter(value=>value==='load').length,same:savedDocument===document})").await.unwrap(), r#"{"marker":45,"loads":2,"same":true}"#);
        assert!(session.set_content("ignored", "unsupported", None).await.unwrap_err().contains("waitUntil"));
        session.close();
    });
}

#[tokio::test]
async fn engine_reads_are_synchronous_bounded_and_preserve_the_live_document() {
    let mut session = PageSession::open(
        "<body><button>one</button></body>",
        "https://example.test/",
        "",
        "",
        150,
    )
    .await
    .unwrap();
    assert_eq!(session.read_engine("globalThis.readTimer = false; setTimeout(() => { readTimer = true; }, 0); document.querySelector('button').textContent='two'; return {text: document.querySelector('button').textContent, timer: readTimer, helper: typeof __tsNs.tcQuerySelector};").unwrap(), r#"{"text":"two","timer":false,"helper":"function"}"#);
    assert!(session
        .read_engine("return Promise.resolve(1)")
        .unwrap_err()
        .contains("synchronous"));
    assert!(session
        .read_engine("while (true) {}")
        .unwrap_err()
        .contains("budget"));
    assert_eq!(
        session
            .read_engine("return document.querySelector('button').textContent")
            .unwrap(),
        "\"two\""
    );
    session.close();
}

// Serves the three declarative subresource kinds the ResourceTiming buffer
// records (#583): a script, an image and a stylesheet, each with its own
// content-type. Replies 200 with a tiny body and closes.
async fn spawn_resource_server() -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = Vec::new();
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    let mut bytes = [0u8; 1024];
                    let n = match socket.read(&mut bytes).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => n,
                    };
                    request.extend_from_slice(&bytes[..n]);
                }
                let line = String::from_utf8_lossy(&request);
                let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let (ctype, body): (&str, &[u8]) = match path.as_str() {
                    "/a.js" => ("text/javascript", b"void 0;"),
                    "/p.png" => ("image/png", b"\x89PNG\r\n\x1a\n"),
                    "/s.css" => ("text/css", b"body{color:red}"),
                    _ => ("text/html", b"<!doctype html>"),
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.write_all(body).await;
                let _ = socket.flush().await;
            });
        }
    });
    port
}

// #583: the per-realm ResourceTiming readback returns real
// startTime/duration/initiatorType for the parser/declarative subresources
// (script/img/link/css), tagged with the owning frame path ("" = main realm).
// Honest limits: every entry's encodedBodySize is 0 (sizes are not modeled).
#[tokio::test(flavor = "current_thread")]
async fn resource_timing_snapshots_reports_declarative_subresources() {
    let port = spawn_resource_server().await;
    let html = "<html><head><link rel=\"stylesheet\" href=\"/s.css\">\
        <script src=\"/a.js\"></script></head><body><img src=\"/p.png\"></body></html>";
    let mut page = PageSession::open(html, &base(port), "", "", DEFAULT_RENDER_BUDGET_MS)
        .await
        .unwrap();
    // Drain the loop so the subresource fetches land and record into the buffer.
    page.eval("globalThis.__RESULT = ''").await.unwrap();
    let rows = page.resource_timing_snapshots();
    assert!(
        !rows.is_empty(),
        "expected resource timing entries: {rows:?}"
    );
    let kinds: std::collections::BTreeSet<&str> = rows
        .iter()
        .filter_map(|row| row["initiatorType"].as_str())
        .collect();
    assert!(
        kinds
            .iter()
            .any(|kind| ["script", "img", "link", "css"].contains(kind)),
        "a declarative subresource must be recorded: {rows:?}"
    );
    for row in &rows {
        assert!(row["startTime"].as_f64().unwrap() >= 0.0, "{row}");
        assert!(row["duration"].as_f64().unwrap() >= 0.0, "{row}");
        // The main realm's frame path is "" (joins network_inventory / frame_map).
        assert_eq!(row["frame"], "", "{row}");
        // Honest limit: the buffer models sizes as 0.
        assert_eq!(row["encodedBodySize"], 0, "{row}");
    }
    page.close();
}

// #584: a sendBeacon POST, a keepalive fetch and a plain fetch each land in the
// net-capture log with the right markers on their context — beacon:true +
// kind:"beacon" for the beacon, keepalive:true + kind:"keepalive" for the
// keepalive fetch, and neither marker for the plain fetch.
#[tokio::test(flavor = "current_thread")]
async fn net_log_marks_beacon_and_keepalive_requests() {
    let (port, _seen) = spawn_capture_server().await;
    let html = "<body><script>\
        navigator.sendBeacon('/collect', 'tok=1');\
        fetch('/keep', { method: 'POST', body: 'x', keepalive: true });\
        fetch('/plain');\
        </script></body>";
    let mut page = PageSession::open(html, &base(port), "", "", DEFAULT_RENDER_BUDGET_MS)
        .await
        .unwrap();
    // Drain so the fire-and-forget requests complete and record responses.
    page.eval("globalThis.__RESULT = ''").await.unwrap();
    let snapshot = page.drain_network_log();
    let events: Vec<serde_json::Value> = serde_json::from_str(&snapshot).unwrap();
    let find = |suffix: &str| -> serde_json::Value {
        events
            .iter()
            .find(|entry| {
                entry["event"] == "response"
                    && entry["url"]
                        .as_str()
                        .is_some_and(|url| url.ends_with(suffix))
            })
            .unwrap_or_else(|| panic!("no response for {suffix}: {snapshot}"))
            .clone()
    };
    let beacon = find("/collect");
    assert_eq!(beacon["context"]["beacon"], true, "{beacon}");
    assert_eq!(beacon["context"]["keepalive"], true, "{beacon}");
    assert_eq!(beacon["context"]["kind"], "beacon", "{beacon}");
    assert_eq!(beacon["method"], "POST");
    let keep = find("/keep");
    assert_eq!(keep["context"]["keepalive"], true, "{keep}");
    assert_eq!(keep["context"]["beacon"], false, "{keep}");
    assert_eq!(keep["context"]["kind"], "keepalive", "{keep}");
    let plain = find("/plain");
    assert_eq!(plain["context"]["keepalive"], false, "{plain}");
    assert_eq!(plain["context"]["beacon"], false, "{plain}");
    // kind is skipped when absent (serde skip_serializing_if), so it is null here.
    assert_eq!(plain["context"]["kind"], serde_json::Value::Null, "{plain}");
    page.close();
}

#[test]
fn scoped_css_nesting_in_shadow_styles_preserves_document_visibility_and_cssom() {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        let html = r#"<!doctype html><body><input id=entry><div id=overlay></div><script>
        const root = document.querySelector('#overlay').attachShadow({mode:'open'});
        root.innerHTML = `<style>:host { display:block; width:100px; @media print { display:none; } } .mark, #absent { width:30px; & > .icon { width:20px; height:8px; } @supports(display:block) { & > .icon { height:9px; } } } #inside { width:40px; }</style><div class=mark><div id=inside class=icon></div></div>`;
        </script>"#;
        let mut page = PageSession::open(html, "https://nesting.test/", "", "", 5000).await.unwrap();
        let result = page.eval_expression(r#"JSON.stringify((() => { const host=document.querySelector('#overlay'); const root=host.shadowRoot; const child=root.querySelector('#inside'); return {entry:getComputedStyle(document.querySelector('#entry')).visibility,host:getComputedStyle(host).display,width:getComputedStyle(child).width,height:getComputedStyle(child).height,nested:root.querySelector('style').sheet.cssRules[0].cssRules.length}; })())"#).await.unwrap();
        assert_eq!(result, r#"{"entry":"visible","host":"block","width":"20px","height":"9px","nested":1}"#);
        page.close();
    });
}

// storage_inspect (#566): the native IndexedDB summary reflects committed
// databases — names, versions, object-store names and per-store record counts —
// after the page's own writes commit, and is an empty array when nothing used
// IndexedDB.
#[tokio::test(flavor = "current_thread")]
async fn indexeddb_summary_reports_committed_databases_and_record_counts() {
    let html = r#"<body><script>
        const open = indexedDB.open('inspect_db', 2);
        open.onupgradeneeded = (event) => {
            const db = event.target.result;
            const items = db.createObjectStore('items', { keyPath: 'id' });
            items.add({ id: 1, name: 'alpha' });
            items.add({ id: 2, name: 'beta' });
            items.add({ id: 3, name: 'gamma' });
            db.createObjectStore('empty', { keyPath: 'id' });
        };
    </script></body>"#;
    let mut session = PageSession::open(
        html,
        "https://inspect.test/",
        "",
        "",
        DEFAULT_RENDER_BUDGET_MS,
    )
    .await
    .expect("session opens");
    // Drain the event loop so the IndexedDB open/upgrade transaction commits.
    session.eval("globalThis.__RESULT = ''").await.unwrap();
    let summary = session.indexeddb_summary();
    let dbs = summary.as_array().expect("summary is an array");
    assert_eq!(dbs.len(), 1, "one database: {summary}");
    assert_eq!(dbs[0]["name"], "inspect_db");
    assert_eq!(dbs[0]["version"], 2.0);
    let stores = dbs[0]["objectStores"].as_array().unwrap();
    let counts: std::collections::BTreeMap<&str, &serde_json::Value> = stores
        .iter()
        .map(|store| (store["name"].as_str().unwrap(), &store["recordCount"]))
        .collect();
    assert_eq!(counts["items"], 3, "items has three records: {summary}");
    assert_eq!(
        counts["empty"], 0,
        "empty store has zero records: {summary}"
    );
    session.close();
}

#[tokio::test(flavor = "current_thread")]
async fn indexeddb_summary_is_empty_without_any_database() {
    let mut session = PageSession::open(
        "<body>no storage here</body>",
        "https://inspect.test/",
        "",
        "",
        DEFAULT_RENDER_BUDGET_MS,
    )
    .await
    .expect("session opens");
    assert_eq!(session.indexeddb_summary(), serde_json::json!([]));
    session.close();
}
