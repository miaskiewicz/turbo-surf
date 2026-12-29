//! Narrow offline controls for the selected diagnostic's normal API seams.
use super::*;

#[test]
fn malformed_persisted_identity_never_falls_back_to_an_existing_eval_realm() {
    let mut session = Session::new();
    session.load("https://cached-identity.test/page", "<body>Selected</body>");
    assert_eq!(
        session
            .eval_js("globalThis.__previousOwnerState='kept';'written'")
            .unwrap(),
        json!("written")
    );
    session.fingerprint = r#"{"userAgent":42}"#.into();
    assert!(session.eval_js("globalThis.__previousOwnerState").is_err());
    session.fingerprint.clear();
    assert_eq!(
        session.eval_js("globalThis.__previousOwnerState").unwrap(),
        json!("kept")
    );
}

#[tokio::test(flavor = "current_thread")]
async fn diagnostic_url_admission_checks_validly_parsed_length_scheme_and_each_credential_component(
) {
    for url in [
        format!("https://program.test/{}", "x".repeat(16_384)),
        "ftp://program.test/page".into(),
        "https://user@program.test/page".into(),
        "https://:secret@program.test/page".into(),
    ] {
        let mut session = Session::new();
        // No external sources: these URLs reach snapshot admission, not plan resolution.
        session.load(&url, "<body>Selected</body>");
        let error = strategy_probe::probe_until(
            &session,
            std::time::Instant::now() + std::time::Duration::from_secs(5),
        )
        .await
        .unwrap_err();
        assert!(
            error.contains("HTTP(S) document without URL credentials"),
            "{error}"
        );
        assert!(session.requests.is_empty());
        assert_eq!(session.jar.size(), 0);
        assert_eq!(session.url, url);
    }
}
