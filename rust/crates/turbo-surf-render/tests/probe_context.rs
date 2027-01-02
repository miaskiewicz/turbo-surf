//! Fresh native diagnostic contexts: real origin, cookie/storage isolation and retirement.
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use turbo_surf_core::{cookies::CookieJar, request_context::ClientHints};
use turbo_surf_render::{
    probe_globals_with_context, BrowserStorage, DocumentResponseMetadata, NetworkEventLog,
    PageSession, PageSessionOptions, ProbeContext, RenderIdentity,
};

fn options(ua: &str) -> PageSessionOptions {
    PageSessionOptions {
        identity: Some(Arc::new(RenderIdentity::new(Some(ua), None).unwrap())),
        ..Default::default()
    }
}
fn context(storage: BrowserStorage, cookies: String, url: &str, program: String) -> ProbeContext {
    ProbeContext {
        html: "<body><script>throw new Error('HTML must stay inert')</script></body>".into(),
        url: url.into(),
        cookies,
        ua: "Selected diagnostic UA".into(),
        program,
        client_hints: ClientHints::default(),
        response_headers: Vec::new(),
        storage,
        response_metadata: DocumentResponseMetadata::default(),
        options: options("Selected diagnostic UA"),
        deadline: Instant::now() + Duration::from_secs(10),
        event_log: None,
    }
}
async fn normal(storage: BrowserStorage, cookies: &str, url: &str) -> PageSession {
    turbo_surf_render::ensure_platform();
    PageSession::open_with_document_response_and_options(
        "<body></body>",
        url,
        cookies,
        "Selected diagnostic UA",
        10_000,
        "",
        ClientHints::default(),
        &[],
        storage,
        DocumentResponseMetadata::default(),
        None,
        options("Selected diagnostic UA"),
    )
    .await
    .unwrap()
}
async fn reads(page: &mut PageSession) -> String {
    page.eval(&format!("globalThis.__RESULT={READ};"))
        .await
        .unwrap()
}
const READ: &str = r#"JSON.stringify({href:location.href,origin:location.origin,cookie:document.cookie.split(';').map(s=>s.trim()).filter(Boolean).sort(),local:localStorage.getItem('chosen'),session:sessionStorage.getItem('chosen'),ua:navigator.userAgent})"#;

fn cookies() -> String {
    let mut jar = CookieJar::new();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
        * 1000.0;
    jar.set_from_response(
        "https://origin.test/path/page",
        &[
            "visible=yes; Path=/path".into(),
            "secret=hidden; HttpOnly; Path=/".into(),
            "wrongpath=hidden; Path=/else".into(),
            "secure=yes; Secure; Path=/".into(),
        ],
        now,
    );
    jar.set_from_response(
        "https://other.test/",
        &["foreign=hidden; Path=/".into()],
        now,
    );
    jar.add(
        "expired",
        "hidden",
        "origin.test",
        "/",
        Some((now - 1000.0) / 1000.0),
    );
    jar.storage_state()
}

#[tokio::test]
async fn selected_origin_and_native_storage_cookie_reads_match_normal_render_without_writeback() {
    let storage = BrowserStorage::default();
    storage.import_local_storage_state(r#"[{"origin":"https://origin.test","localStorage":[{"name":[99,104,111,115,101,110],"value":[65]}]},{"origin":"https://other.test","localStorage":[{"name":[99,104,111,115,101,110],"value":[66]}]}]"#).unwrap();
    let seed = cookies();
    let mut owner = normal(storage.clone(), &seed, "https://origin.test/path/page").await;
    owner
        .eval("sessionStorage.setItem('chosen','tab-A')")
        .await
        .unwrap();
    let expected = reads(&mut owner).await;
    let original_cookies = owner.cookies();
    let decoded: serde_json::Value = serde_json::from_str(&expected).unwrap();
    assert_eq!(decoded["origin"], "https://origin.test");
    assert_eq!(
        decoded["cookie"],
        serde_json::json!(["secure=yes", "visible=yes"])
    );
    assert_eq!(decoded["local"], "A");
    assert_eq!(decoded["session"], "tab-A");
    let program = format!(
        r#"const actual={READ};if(actual!=={expected:?})throw new Error('selected context mismatch: '+actual);document.cookie='discarded=yes; Path=/';localStorage.setItem('chosen','discarded');sessionStorage.setItem('chosen','discarded');navigator.userAgent;"#
    );
    let report = probe_globals_with_context(context(
        storage.isolated_snapshot().unwrap(),
        seed.clone(),
        "https://origin.test/path/page",
        program,
    ))
    .await
    .unwrap();
    assert!(report
        .accesses
        .iter()
        .any(|access| access.target == "navigator" && access.prop == "userAgent"));
    assert_eq!(
        reads(&mut owner).await,
        expected,
        "diagnostic cannot alter retained owner"
    );
    assert_eq!(
        owner.cookies(),
        original_cookies,
        "native input jar remains unchanged"
    );
    owner.close();
    let mut other = normal(storage.clone(), &seed, "https://other.test/").await;
    let expected = reads(&mut other).await;
    let decoded: serde_json::Value = serde_json::from_str(&expected).unwrap();
    assert_eq!(decoded["local"], "B");
    assert!(decoded["session"].is_null());
    assert_eq!(decoded["cookie"], serde_json::json!(["foreign=hidden"]));
    let program = format!(
        r#"if({READ}!=={expected:?})throw new Error('other origin mismatch');navigator.userAgent;"#
    );
    probe_globals_with_context(context(
        storage.isolated_snapshot().unwrap(),
        seed,
        "https://other.test/",
        program,
    ))
    .await
    .unwrap();
    other.close();
}

#[tokio::test]
async fn two_owned_snapshots_keep_named_identity_and_cookie_state_separate() {
    for (label, ua) in [("first", "UA one"), ("second", "UA two")] {
        let mut jar = CookieJar::new();
        jar.set_from_response(
            "http://named.test/",
            &[format!("name={label}; Path=/")],
            0.0,
        );
        let mut input=context(BrowserStorage::default(),jar.storage_state(),"http://named.test/",
            format!("if(navigator.userAgent!=={ua:?} || document.cookie!=={:?})throw new Error('named context mixed');navigator.userAgent;",format!("name={label}")));
        input.options = options(ua);
        probe_globals_with_context(input).await.unwrap();
    }
}

#[tokio::test]
async fn failed_program_discards_native_cookie_and_storage_changes() {
    let storage = BrowserStorage::default();
    let input=context(storage.isolated_snapshot().unwrap(),"[]".into(),"https://failed.test/",
        "document.cookie='discarded=yes';localStorage.setItem('discarded','yes');throw new Error('fixture failure')".into());
    assert!(probe_globals_with_context(input)
        .await
        .unwrap_err()
        .contains("fixture failure"));
    assert_eq!(storage.local_storage_state().unwrap(), "[]");
}

#[tokio::test]
async fn private_inventory_survives_guest_log_and_serialization_tampering_and_rejects_overflow() {
    let input=context(BrowserStorage::default(),"[]".into(),"https://private.test/",
        "globalThis.__probe=['fake'];Array.prototype.toJSON=()=>['fake'];Object.prototype.toJSON=()=>({fake:true});navigator.userAgent;".into());
    let report = probe_globals_with_context(input).await.unwrap();
    assert!(report
        .accesses
        .iter()
        .any(|access| access.target == "navigator" && access.prop == "userAgent"));
    let input = context(
        BrowserStorage::default(),
        "[]".into(),
        "https://private.test/",
        "for(let i=0;i<5000;i++)navigator.userAgent;".into(),
    );
    assert!(probe_globals_with_context(input)
        .await
        .unwrap_err()
        .contains("inventory exceeds"));
    let input = context(
        BrowserStorage::default(),
        "[]".into(),
        "https://private.test/",
        "const n=navigator;n['x'.repeat(513)];".into(),
    );
    assert!(probe_globals_with_context(input)
        .await
        .unwrap_err()
        .contains("inventory exceeds"));
    let input=context(BrowserStorage::default(),"[]".into(),"https://private.test/",
        "const reflection=Reflect;Object.defineProperty(globalThis,'Reflect',{value:reflection,writable:true,configurable:true});const n=navigator;const p='😀'.repeat(254);for(let i=0;i<4000;i++)n[p+String(i).padStart(4,'0')];".into());
    let actual_error = probe_globals_with_context(input).await.unwrap_err();
    assert!(
        actual_error.contains("output exceeds"),
        "actual native diagnostic error: {actual_error}"
    );
}

async fn entered(flag: &AtomicBool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !flag.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("native guest must actually enter its CPU loop");
}
#[tokio::test]
async fn caller_cancellation_interrupts_actual_native_cpu_and_releases_owned_storage_transport() {
    let flag = Arc::new(AtomicBool::new(false));
    let observed = flag.clone();
    let log = NetworkEventLog::default();
    log.set_observer(Some(Arc::new(move |event| {
        if event["event"] == "console" && event.to_string().contains("loop entered") {
            observed.store(true, Ordering::Release);
        }
    })));
    let marker = Arc::new(());
    let weak = Arc::downgrade(&marker);
    let hints = ClientHints::with_client_builder(move || {
        let _ = &marker;
        Ok(turbo_surf_core::net::client_builder())
    });
    let mut input = context(
        BrowserStorage::default(),
        "[]".into(),
        "https://cancel.test/",
        "console.log('diagnostic loop entered');while(true){}".into(),
    );
    input.client_hints = hints;
    input.event_log = Some(log);
    let task = tokio::spawn(probe_globals_with_context(input));
    entered(&flag).await;
    assert!(weak.upgrade().is_some());
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    tokio::time::timeout(Duration::from_secs(3), async {
        while weak.upgrade().is_some() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("canceled owner must release its native transport/profile references");
}

#[tokio::test]
async fn one_absolute_deadline_stops_actual_native_cpu() {
    let entered = Arc::new(AtomicBool::new(false));
    let observed = entered.clone();
    let log = NetworkEventLog::default();
    log.set_observer(Some(Arc::new(move |event| {
        if event["event"] == "console" && event.to_string().contains("loop entered") {
            observed.store(true, Ordering::Release);
        }
    })));
    let mut input = context(
        BrowserStorage::default(),
        "[]".into(),
        "https://deadline.test/",
        "console.log('deadline loop entered');while(true){}".into(),
    );
    input.deadline = Instant::now() + Duration::from_secs(1);
    input.event_log = Some(log);
    let error = probe_globals_with_context(input).await.unwrap_err();
    assert!(
        entered.load(Ordering::Acquire),
        "deadline case must actually reach authored CPU work"
    );
    assert!(error.contains("deadline"), "{error}");
}
