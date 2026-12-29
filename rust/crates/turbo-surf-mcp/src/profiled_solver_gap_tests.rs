//! Managed legacy protocol fixtures only. Real Chrome proof is a separate receipt.
use super::*;

fn legacy_response(url: &str, with_application: bool) -> Value {
    let mut value = response(url);
    let records = value["cookies"].take();
    value["cookieRecords"] = records;
    value["cookies"] = json!({"earned":"server-issued"});
    value["protocol"] = json!("managed-legacy-v1");
    value["ttlMs"] = json!(30_000);
    if with_application {
        value["identity"]["profileApplication"] = json!({
            "version":1,"certified":false,"fixtureOnly":true,
        });
    }
    value
}

fn select_legacy_fixture(session: &mut Session, value: &Value) -> Fixture {
    let fixture = fixture(value, false);
    let source = format!("import json,sys\nrequest=json.load(sys.stdin)\nopen({},'w').write(json.dumps(request))\nprint({})\n",
        serde_json::to_string(&fixture.request.to_string_lossy()).unwrap(),
        serde_json::to_string(&value.to_string()).unwrap());
    std::fs::write(fixture.script.with_file_name("legacy.mjs"), source).unwrap();
    managed(session, &fixture);
    let command = {
        let managed = session.sidecar.managed.lock().unwrap();
        managed_browser_command(managed.as_ref().unwrap())
    };
    session.solver = Some(Box::new(turbo_surf_core::challenge::BrowserSolver::new(
        command,
    )));
    fixture
}

fn challenge(url: &str) -> turbo_surf_core::challenge::Challenge {
    turbo_surf_core::challenge::detect(
        url,
        403,
        &[],
        "<title>Just a moment</title><script src='/cdn-cgi/challenge-platform/check.js'></script>",
    )
    .unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn selected_managed_legacy_command_receives_profile_and_returns_scoped_records_with_identity_event(
) {
    let url = "https://owned-profile.test/account/page";
    let mut session = Session::new();
    session.load(url, "<body>Selected</body>");
    session.fingerprint = r#"{"platform":"Win32"}"#.into();
    let fixture = select_legacy_fixture(&mut session, &legacy_response(url, true));
    let cookies = session.jar.storage_state();
    let scoped = session
        .solve_challenge_token(
            url,
            &challenge(url),
            &turbo_surf_core::challenge::SolveContext::default(),
        )
        .await
        .unwrap();
    let records = scoped.cookie_records.unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].name, "earned");
    assert!(records[0].host_only && records[0].secure && records[0].http_only);
    assert_eq!(records[0].expires_at, 4_102_444_800_125.0);
    assert_eq!(
        session.jar.storage_state(),
        cookies,
        "solver reporting alone does not import cookies"
    );
    let sent: Value = serde_json::from_slice(&std::fs::read(&fixture.request).unwrap()).unwrap();
    assert_eq!(sent["profile"]["version"], 1);
    assert_eq!(sent["profile"]["platform"], "Win32");
    assert_eq!(sent["url"], url);
    let events = session.events_read(Some(0)).0;
    let event = events
        .iter()
        .find(|event| event.kind == "browser_profile")
        .expect("managed identity report event");
    assert_eq!(
        event.body.as_ref().unwrap()["identity"]["profileApplication"]["certified"],
        false
    );
    assert_eq!(
        event.body.as_ref().unwrap()["identity"]["profileApplication"]["fixtureOnly"],
        true
    );
}

#[tokio::test(flavor = "current_thread")]
async fn managed_legacy_missing_profile_application_is_an_error_without_identity_event_or_import() {
    let url = "https://owned-profile.test/account/page";
    let mut session = Session::new();
    session.load(url, "<body>Selected</body>");
    let fixture = select_legacy_fixture(&mut session, &legacy_response(url, false));
    let cookies = session.jar.storage_state();
    let error = session
        .solve_challenge_token(
            url,
            &challenge(url),
            &turbo_surf_core::challenge::SolveContext::default(),
        )
        .await
        .err()
        .unwrap();
    assert!(error.contains("profile application report"), "{error}");
    assert!(
        fixture.request.exists(),
        "real owned fixture command was invoked"
    );
    assert!(session
        .events_read(Some(0))
        .0
        .iter()
        .all(|event| event.kind != "browser_profile"));
    assert_eq!(session.jar.storage_state(), cookies);
}

#[tokio::test(flavor = "current_thread")]
async fn registered_managed_browser_does_not_replace_selected_byo_legacy_contract_or_require_its_identity_report(
) {
    let url = "https://owned-profile.test/account/page";
    let mut session = Session::new();
    session.load(url, "<body>Selected</body>");
    let registered = fixture(&response(url), false);
    managed(&mut session, &registered);
    let selected = fixture(
        &json!({"cookies":{"byo":"compat"},"headers":{},"ttlMs":30_000}),
        false,
    );
    let command = command_line(
        &[
            "python3".into(),
            selected.script.to_string_lossy().into_owned(),
        ],
        cfg!(windows),
    );
    session.solver = Some(Box::new(turbo_surf_core::challenge::BrowserSolver::new(
        command,
    )));
    let scoped = session
        .solve_challenge_token(
            url,
            &challenge(url),
            &turbo_surf_core::challenge::SolveContext::default(),
        )
        .await
        .unwrap();
    assert!(scoped.cookie_records.is_none());
    assert_eq!(
        scoped.token.cookies,
        vec![("byo".to_owned(), "compat".to_owned())]
    );
    let sent: Value = serde_json::from_slice(&std::fs::read(&selected.request).unwrap()).unwrap();
    assert!(sent.get("profile").is_none());
    assert!(
        !registered.request.exists(),
        "unselected managed command was invoked"
    );
    assert!(session
        .events_read(Some(0))
        .0
        .iter()
        .all(|event| event.kind != "browser_profile"));
    assert_eq!(session.jar.size(), 0);
}
