use super::*;
use std::time::Duration;

fn loaded() -> Session {
    let mut session = Session::new();
    session.load(
        "https://selected.test/account/page",
        "<script src='/app.js'></script>",
    );
    session
}

fn take(session: &Session) -> Result<Snapshot, String> {
    let html = crate::serialize_doc(session.tree()?);
    let plan = super::super::plan(session.tree()?, &session.url)?;
    capture(
        session,
        html,
        &plan,
        Instant::now() + Duration::from_secs(5),
    )
}

#[test]
fn snapshot_freezes_selected_url_identity_headers_and_cookie_state_without_global_mutation() {
    let mut session = loaded();
    session.ua = Some("SelectedRequestAgent".into());
    session.fingerprint =
        r#"{"userAgent":"SelectedNavigatorAgent","platform":"SnapshotOS"}"#.into();
    session.headers.insert("x-selected".into(), "first".into());
    session
        .jar
        .add("seed", "live-value", "selected.test", "/account", None);
    let mut snapshot = take(&session).unwrap();
    assert_eq!(snapshot.url, session.url);
    assert_eq!(snapshot.identity.user_agent(), "SelectedNavigatorAgent");
    assert_eq!(
        snapshot.identity.request_user_agent(),
        Some("SelectedRequestAgent")
    );
    let seed = snapshot.seeds.get("https://selected.test/app.js").unwrap();
    assert_eq!(
        seed.headers.get("x-selected").map(String::as_str),
        Some("first")
    );
    assert_eq!(
        seed.headers.get("user-agent").map(String::as_str),
        Some("SelectedRequestAgent")
    );
    session.ua = Some("ChangedAgent".into());
    session.headers.insert("x-selected".into(), "later".into());
    snapshot.jar.set_from_response(
        "https://selected.test/account/page",
        &["seed=isolated; Path=/account".into()],
        crate::sidecar_tools::now_ms(),
    );
    assert_eq!(snapshot.identity.user_agent(), "SelectedNavigatorAgent");
    assert_eq!(
        snapshot.seeds["https://selected.test/app.js"].headers["x-selected"],
        "first"
    );
    assert!(session
        .jar
        .cookie_header(&session.url, crate::sidecar_tools::now_ms())
        .contains("seed=live-value"));
    assert_eq!(
        snapshot.provenance["documentGeneration"],
        session.snapshot_document_generation
    );
    assert_eq!(snapshot.provenance["cookieEffects"], "isolated-discarded");
    assert!(!snapshot.provenance.to_string().contains("live-value"));
}

#[test]
fn snapshot_copies_storage_and_hint_state_but_retains_owner_network_revocation() {
    let session = loaded();
    session
        .browsing_storage
        .import_local_storage_state(
            r#"[{"origin":"https://selected.test","localStorage":[{"name":[107],"value":[49]}]}]"#,
        )
        .unwrap();
    session
        .client_hints
        .observe(&session.url, Some("sec-ch-ua-arch"), false);
    let snapshot = take(&session).unwrap();
    snapshot
        .storage
        .import_local_storage_state(
            r#"[{"origin":"https://selected.test","localStorage":[{"name":[107],"value":[50]}]}]"#,
        )
        .unwrap();
    assert_ne!(
        snapshot.storage.local_storage_state().unwrap(),
        session.browsing_storage.local_storage_state().unwrap()
    );
    let context = turbo_surf_core::request_context::RequestContext::navigation(None, false);
    let profile = session.profile_for(&session.url);
    assert!(snapshot
        .hints
        .headers(&session.url, &context, &profile)
        .contains_key("sec-ch-ua-arch"));
    snapshot.hints.observe(&session.url, None, true);
    assert!(session
        .client_hints
        .headers(&session.url, &context, &profile)
        .contains_key("sec-ch-ua-arch"));
    session.client_hints.set_offline(true);
    assert!(snapshot.hints.is_offline());
    session
        .client_hints
        .network_conditions()
        .access()
        .set_allowed_hosts(&["other.test".into()])
        .unwrap();
    assert!(snapshot
        .hints
        .network_conditions()
        .access()
        .check(&session.url)
        .is_err());
}

#[test]
fn snapshot_rejects_invalid_identity_deadline_and_context_before_state_copy_or_execution() {
    let mut session = loaded();
    for value in ["[]", "{", r#"{"userAgent":123}"#] {
        session.fingerprint = value.into();
        assert!(take(&session).is_err(), "{value}");
    }
    session.fingerprint.clear();
    let plan = super::super::plan(session.tree().unwrap(), &session.url).unwrap();
    assert!(capture(&session, String::new(), &plan, Instant::now())
        .err()
        .unwrap()
        .contains("deadline"));
    for url in [
        "about:blank",
        "invalid",
        "file:///tmp/a",
        "https://name:secret@selected.test/",
        "http:///",
        "https://selected.test/",
    ] {
        session.url = url.into();
        assert_eq!(
            take(&session).is_ok(),
            url == "https://selected.test/",
            "{url}"
        );
    }
}

#[test]
fn snapshot_caps_private_cookie_and_header_copies_without_truncation() {
    let mut session = loaded();
    session.jar.add(
        "large",
        &"x".repeat(MAX_COOKIES),
        "selected.test",
        "/",
        None,
    );
    assert!(take(&session).err().unwrap().contains("8 MiB"));
    session.jar = CookieJar::new();
    session
        .response_headers
        .push(("x-large".into(), "x".repeat(MAX_HEADERS)));
    assert!(take(&session).err().unwrap().contains("64 KiB"));
    session.response_headers.clear();
    session
        .headers
        .insert("x-large".into(), "x".repeat(MAX_HEADERS));
    assert!(take(&session).err().unwrap().contains("64 KiB"));
    assert_eq!(header_bytes(std::iter::empty()).unwrap(), 0);
    assert_eq!(session.jar.size(), 0);
}
