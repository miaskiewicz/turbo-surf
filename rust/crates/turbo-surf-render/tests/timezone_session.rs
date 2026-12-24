//! Native timezone defaults, realm inheritance and host isolation.
use serde_json::{json, Value};
use turbo_surf_render::{PageSession, PageSessionOptions, TimezoneSource};

const SNAPSHOT: &str = r#"[
    new Date('2026-01-01T00:00:00Z').getTimezoneOffset(),
    new Date('2026-07-01T00:00:00Z').getTimezoneOffset(),
    Intl.DateTimeFormat().resolvedOptions().timeZone
]"#;

async fn open(timezone: Option<&str>, html: &str) -> Result<PageSession, String> {
    PageSession::open_with_document_response_and_options(
        html,
        "https://timezone.test/",
        "",
        "",
        5000,
        "",
        Default::default(),
        &[],
        Default::default(),
        Default::default(),
        None,
        PageSessionOptions {
            timezone: timezone.map(str::to_owned),
            ..Default::default()
        },
    )
    .await
}

async fn snapshot(page: &mut PageSession) -> Value {
    serde_json::from_str(&page.eval_json_expression(SNAPSHOT).await.unwrap()).unwrap()
}

async fn worker_snapshot(page: &mut PageSession) -> Value {
    serde_json::from_str(&page.eval_json_expression(
        "new Promise(resolve=>{tzWorker.onmessage=event=>resolve(event.data);tzWorker.postMessage(1)})",
    ).await.unwrap()).unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn native_timezone_changes_date_intl_frames_popups_and_existing_workers_together() {
    let host_tz = std::env::var_os("TZ");
    let mut host = open(None, "<body>host</body>").await.unwrap();
    let host_before = snapshot(&mut host).await;
    let mut page = open(
        Some("Asia/Kolkata"),
        "<body><iframe srcdoc='<body>child</body>'></iframe><script>globalThis.initialOffset=new Date(0).getTimezoneOffset()</script>",
    )
    .await
    .unwrap();
    assert_eq!(
        page.eval_json_expression("initialOffset").await.unwrap(),
        "-330"
    );
    assert_eq!(snapshot(&mut page).await[0], -330);
    let initial = page.timezone_status().unwrap();
    assert_eq!(initial.source, TimezoneSource::Explicit);
    assert_eq!(initial.configured_timezone.as_deref(), Some("Asia/Kolkata"));
    assert_eq!(initial.scope, "isolate");
    assert!(["Asia/Kolkata", "Asia/Calcutta"].contains(&initial.timezone.as_str()));
    page.eval(r#"
      globalThis.oldDate=new Date('2026-01-01T00:00:00Z');
      globalThis.oldFormatter=new Intl.DateTimeFormat('en-US',{hour:'numeric',hourCycle:'h23'});
      globalThis.oldFormatted=oldFormatter.format(oldDate);
      globalThis.tzPopup=window.open('about:blank','tz-popup');
      globalThis.tzWorkerURL=URL.createObjectURL(new Blob([
        "onmessage=()=>postMessage([new Date('2026-01-01T00:00:00Z').getTimezoneOffset(),Intl.DateTimeFormat().resolvedOptions().timeZone]);"
      ],{type:'text/javascript'}));
      globalThis.tzWorker=new Worker(tzWorkerURL);
    "#).await.unwrap();
    let worker = worker_snapshot(&mut page).await;
    assert_eq!(worker[0], -330);
    assert_eq!(worker[1], initial.timezone);
    let changed = page.set_timezone(Some("America/New_York")).unwrap();
    assert_eq!(changed.timezone, "America/New_York");
    assert_eq!(
        snapshot(&mut page).await,
        json!([300, 240, "America/New_York"])
    );
    let realms: Value = serde_json::from_str(&page.eval_json_expression(
        "[window,document.querySelector('iframe').contentWindow,tzPopup].map(win=>[new win.Date('2026-01-01T00:00:00Z').getTimezoneOffset(),win.Intl.DateTimeFormat().resolvedOptions().timeZone])",
    ).await.unwrap()).unwrap();
    assert_eq!(
        realms,
        json!([
            [300, "America/New_York"],
            [300, "America/New_York"],
            [300, "America/New_York"]
        ])
    );
    assert_eq!(
        worker_snapshot(&mut page).await,
        json!([300, "America/New_York"])
    );
    assert_eq!(
        page.eval_json_expression(
            "[oldDate.getTimezoneOffset(),oldFormatter.format(oldDate)===oldFormatted]"
        )
        .await
        .unwrap(),
        "[300,true]"
    );
    assert_eq!(snapshot(&mut host).await, host_before);
    assert_eq!(std::env::var_os("TZ"), host_tz);
    page.eval("tzWorker.terminate();URL.revokeObjectURL(tzWorkerURL);tzPopup.close()")
        .await
        .unwrap();
    page.close();
    host.close();
}

#[tokio::test(flavor = "current_thread")]
async fn invalid_timezone_is_atomic_reset_is_real_and_guest_intrinsics_cannot_spoof_status() {
    let mut page = open(Some("Pacific/Auckland"), "<body>usable</body>")
        .await
        .unwrap();
    let original = page.timezone_status().unwrap();
    let before = snapshot(&mut page).await;
    assert_eq!(before, json!([-780, -720, "Pacific/Auckland"]));
    for bad in ["", "Invalid/DefinitelyNotAZone", "UTC\0bad"] {
        assert!(page.set_timezone(Some(bad)).is_err(), "{bad:?}");
        assert_eq!(page.timezone_status().unwrap(), original);
        assert_eq!(snapshot(&mut page).await, before);
    }
    let mut default = open(None, "<body>default</body>").await.unwrap();
    let expected = default.timezone_status().unwrap();
    let reset = page.set_timezone(None).unwrap();
    assert_eq!(reset, expected);
    assert_eq!(snapshot(&mut page).await, snapshot(&mut default).await);
    page.eval(
        r#"
        globalThis.timezonePoisonCalls=0;
        Intl.DateTimeFormat=()=>{timezonePoisonCalls++;throw Error('guest Intl')};
        Reflect.apply=()=>{timezonePoisonCalls++;throw Error('guest Reflect')};
        JSON.stringify=()=>{timezonePoisonCalls++;throw Error('guest JSON')};
    "#,
    )
    .await
    .unwrap();
    assert_eq!(page.set_timezone(Some("UTC")).unwrap().timezone, "UTC");
    assert_eq!(page.timezone_status().unwrap().timezone, "UTC");
    assert_eq!(
        page.eval_json_expression("timezonePoisonCalls")
            .await
            .unwrap(),
        "0"
    );
    page.close();
    default.close();
}

#[tokio::test(flavor = "current_thread")]
async fn invalid_initial_timezone_stops_before_authored_work() {
    let error = open(
        Some("Invalid/DefinitelyNotAZone"),
        "<script>throw Error('authored script must not run')</script>",
    )
    .await
    .err()
    .unwrap();
    assert!(error.contains("Invalid timezone identifier"), "{error}");
    assert!(!error.contains("authored script"), "{error}");
}

#[test]
fn static_eval_options_change_native_zone_without_running_authored_scripts() {
    use turbo_surf_render::{run_with_dom_and_options, validate_timezone};
    let html = "<script>globalThis.authoredRan=true</script><p>static</p>";
    let kolkata = PageSessionOptions {
        timezone: Some("Asia/Kolkata".into()),
        ..Default::default()
    };
    let first: Value = serde_json::from_str(
        &run_with_dom_and_options(
            html,
            "globalThis.manualCount=1;JSON.stringify([new Date(0).getTimezoneOffset(),Intl.DateTimeFormat().resolvedOptions().timeZone,typeof authoredRan])",
            kolkata.clone(),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(first[0], -330);
    assert!(["Asia/Kolkata", "Asia/Calcutta"].contains(&first[1].as_str().unwrap()));
    assert_eq!(first[2], "undefined");
    assert_eq!(
        run_with_dom_and_options(html, "String(++manualCount)", kolkata).unwrap(),
        "2"
    );
    assert_eq!(
        run_with_dom_and_options(
            html,
            "JSON.stringify([new Date(0).getTimezoneOffset(),Intl.DateTimeFormat().resolvedOptions().timeZone,typeof manualCount,typeof authoredRan])",
            PageSessionOptions {
                timezone: Some("America/New_York".into()),
                ..Default::default()
            },
        )
        .unwrap(),
        "[300,\"America/New_York\",\"undefined\",\"undefined\"]"
    );
    assert!(run_with_dom_and_options(
        html,
        "throw Error('provided script must not run')",
        PageSessionOptions {
            timezone: Some("Invalid/DefinitelyNotAZone".into()),
            ..Default::default()
        },
    )
    .unwrap_err()
    .contains("Invalid timezone identifier"));
    let baseline = validate_timezone(None).unwrap();
    assert_eq!(validate_timezone(Some("UTC")).unwrap().timezone, "UTC");
    assert!(validate_timezone(Some("Invalid/DefinitelyNotAZone")).is_err());
    assert_eq!(validate_timezone(None).unwrap(), baseline);
    assert_eq!(
        run_with_dom_and_options(
            html,
            "String(new Date(0).getTimezoneOffset())",
            PageSessionOptions {
                timezone: Some("UTC".into()),
                ..Default::default()
            }
        )
        .unwrap(),
        "0"
    );
}

async fn scoped_static(
    access: &turbo_surf_core::network_access::NetworkAccess,
    script: &str,
) -> String {
    turbo_surf_core::network_policy::scope(access.clone(), async {
        turbo_surf_render::run_with_dom_and_options(
            "<p>authority cache</p>",
            script,
            PageSessionOptions {
                timezone: Some("UTC".into()),
                ..Default::default()
            },
        )
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn static_cache_keeps_only_same_authority_and_sync_xhr_keeps_owned_policy() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use turbo_surf_core::network_access::NetworkAccess;

    let first = NetworkAccess::default();
    first.set_allowed_hosts(&["127.0.0.1".into()]).unwrap();
    let second = NetworkAccess::default();
    second.set_allowed_hosts(&["127.0.0.1".into()]).unwrap();
    let anonymous = || PageSessionOptions {
        timezone: Some("UTC".into()),
        ..Default::default()
    };
    turbo_surf_render::run_with_dom_and_options(
        "<p>authority cache</p>",
        "globalThis.anonymousMarker=1",
        anonymous(),
    )
    .unwrap();
    assert_eq!(
        scoped_static(&first, "typeof anonymousMarker").await,
        "undefined"
    );
    assert_eq!(
        scoped_static(&first, "globalThis.scopeMarker=1;String(scopeMarker)").await,
        "1"
    );
    assert_eq!(
        scoped_static(&first.clone(), "String(++scopeMarker)").await,
        "2"
    );
    assert_eq!(
        scoped_static(&second, "typeof scopeMarker").await,
        "undefined"
    );
    assert_eq!(
        scoped_static(&second, "globalThis.scopeMarker=9;String(scopeMarker)").await,
        "9"
    );
    assert_eq!(
        scoped_static(&first, "typeof scopeMarker").await,
        "undefined"
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let foreign_hits = Arc::new(AtomicUsize::new(0));
    let captured = foreign_hits.clone();
    let server = tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                let mut chunk = [0; 4096];
                let size = tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    socket.read(&mut chunk),
                )
                .await
                .unwrap()
                .unwrap();
                assert_ne!(size, 0);
                request.extend_from_slice(&chunk[..size]);
                assert!(request.len() < 65536);
            }
            if String::from_utf8_lossy(&request).lines().any(|line| {
                line.split_once(':').is_some_and(|(name, value)| {
                    name.eq_ignore_ascii_case("host") && value.trim().starts_with("localhost:")
                })
            }) {
                captured.fetch_add(1, Ordering::Relaxed);
            }
            socket.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\nAccess-Control-Allow-Origin: *\r\n\r\nwire"
            ).await.unwrap();
        }
    });
    let xhr = |host| {
        format!(
        "(()=>{{const xhr=new XMLHttpRequest();xhr.open('GET','http://{host}:{port}/authority',false);try{{xhr.send();return JSON.stringify({{status:xhr.status,body:xhr.responseText}})}}catch(error){{return JSON.stringify({{status:xhr.status,error:error.name}})}}}})()"
    )
    };
    assert_eq!(
        scoped_static(&first, &xhr("127.0.0.1")).await,
        "{\"status\":200,\"body\":\"wire\"}"
    );
    assert_eq!(
        scoped_static(&first, &xhr("localhost")).await,
        "{\"status\":0,\"error\":\"NetworkError\"}"
    );
    assert_eq!(foreign_hits.load(Ordering::Relaxed), 0);
    server.abort();

    assert_eq!(
        turbo_surf_render::run_with_dom_and_options(
            "<p>authority cache</p>",
            "typeof scopeMarker",
            anonymous()
        )
        .unwrap(),
        "undefined"
    );
    assert_eq!(
        turbo_surf_render::run_with_dom_and_options(
            "<p>authority cache</p>",
            "globalThis.afterScope=3;String(afterScope)",
            anonymous()
        )
        .unwrap(),
        "3"
    );
    assert_eq!(
        turbo_surf_render::run_with_dom_and_options(
            "<p>authority cache</p>",
            "String(++afterScope)",
            anonymous()
        )
        .unwrap(),
        "4"
    );
    assert!(server.await.unwrap_err().is_cancelled());
}

#[tokio::test(flavor = "current_thread")]
async fn legacy_render_factories_keep_host_defaults_and_closed_logs_reject_guest_work() {
    let host_tz = std::env::var_os("TZ");
    let expected_zone = turbo_surf_render::validate_timezone(None).unwrap().timezone;
    let expected_offset =
        turbo_surf_render::run_with_dom("<body>", "String(new Date(0).getTimezoneOffset())")
            .unwrap();
    let mut configured = open(Some("Asia/Kolkata"), "<body>configured</body>")
        .await
        .unwrap();
    assert_eq!(
        turbo_surf_render::run_engine_with_dom(
            "<body>",
            "return Intl.DateTimeFormat().resolvedOptions().timeZone;"
        )
        .unwrap(),
        expected_zone
    );
    let script = "document.body.setAttribute('data-zone',Intl.DateTimeFormat().resolvedOptions().timeZone);document.body.setAttribute('data-offset',String(new Date(0).getTimezoneOffset()));";
    let own_scripts = format!("<body><script>{script}</script></body>");
    let captured = turbo_surf_render::render_capture_cookies_with_request_state(
        "<body>",
        "https://timezone.test/",
        "",
        "",
        script,
        5000,
        Default::default(),
    )
    .await
    .unwrap();
    let results = [
        turbo_surf_render::render_html("<body>", script).unwrap(),
        turbo_surf_render::render_html_async("<body>", script)
            .await
            .unwrap(),
        turbo_surf_render::render_page("<body>", "https://timezone.test/", script)
            .await
            .unwrap(),
        turbo_surf_render::render_hydrate(&own_scripts, "https://timezone.test/")
            .await
            .unwrap(),
        captured.0,
    ];
    for html in results {
        assert!(
            html.contains(&format!("data-zone=\"{expected_zone}\"")),
            "{html}"
        );
        assert!(
            html.contains(&format!("data-offset=\"{expected_offset}\"")),
            "{html}"
        );
    }
    assert_eq!(
        turbo_surf_render::eval_async(
            "<body>",
            "https://timezone.test/",
            "globalThis.__RESULT=Intl.DateTimeFormat().resolvedOptions().timeZone"
        )
        .await
        .unwrap(),
        expected_zone
    );
    assert!(matches!(
        configured.timezone_status().unwrap().source,
        TimezoneSource::Explicit
    ));
    configured.close();
    let closed_log = turbo_surf_render::NetworkEventLog::default();
    closed_log.close();
    let refused = PageSession::open_with_document_response_and_auxiliary_services(
        "<script>throw Error('guest must not run')</script>",
        "https://timezone.test/",
        "",
        "",
        5000,
        "",
        Default::default(),
        &[],
        Default::default(),
        Default::default(),
        None,
        PageSessionOptions::default(),
        "",
        Some(closed_log),
        Default::default(),
    )
    .await
    .err()
    .unwrap();
    assert!(
        refused.contains("closed") && !refused.contains("guest"),
        "{refused}"
    );
    assert_eq!(std::env::var_os("TZ"), host_tz);
}
