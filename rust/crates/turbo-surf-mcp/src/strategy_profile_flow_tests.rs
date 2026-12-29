use super::*;
use std::future::Future;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

const APP: &str = "<body><div id=app></div><script src=/app.js></script></body>";
const CONTENT: &str = "<main>Actual ordinary content with enough text to read without any script. This is a useful page already and needs no compatibility retry.</main>";
fn loaded() -> Session {
    let mut session = Session::default();
    session.load("https://ordinary.test/app", APP);
    session.strategy.probe = false;
    session
}

#[test]
fn explicit_user_agent_including_empty_and_identity_headers_are_preserved() {
    let mut session = loaded();
    assert_eq!(profile_apply::identity_lock(&session).unwrap(), None);
    for value in ["", "Caller/1"] {
        session.ua = Some(value.into());
        assert_eq!(
            profile_apply::identity_lock(&session).unwrap(),
            Some("explicit-user-agent")
        );
    }
    session.ua = None;
    for name in [
        "User-Agent",
        "Accept",
        "Accept-Language",
        "SEC-CH-UA-Platform",
        "device-memory",
        "DPR",
        "width",
        "viewport-width",
    ] {
        session.headers.insert(name.into(), "caller".into());
        assert_eq!(
            profile_apply::identity_lock(&session).unwrap(),
            Some("explicit-identity-header")
        );
        session.headers.clear();
    }
    session.headers.insert("x-app".into(), "unchanged".into());
    assert_eq!(profile_apply::identity_lock(&session).unwrap(), None);
    assert_eq!(session.headers["x-app"], "unchanged");
}

#[test]
fn fingerprint_reset_locale_and_invalid_state_have_atomic_precedence() {
    let mut session = loaded();
    session.fingerprint = "{}".into();
    assert_eq!(profile_apply::identity_lock(&session).unwrap(), None);
    session.fingerprint = r#"{"platform":"Win32"}"#.into();
    assert_eq!(
        profile_apply::identity_lock(&session).unwrap(),
        Some("explicit-fingerprint")
    );
    for value in ["not-json", "[]"] {
        session.fingerprint = value.into();
        assert_eq!(
            profile_apply::identity_lock(&session).unwrap_err(),
            "Invalid stored compatibility fingerprint"
        );
        assert!(session.strategy.profiles.snapshot().is_empty());
    }
    session.fingerprint.clear();
    session
        .browsing_storage
        .configure_emulation(r#"{"locale":"fr-FR"}"#)
        .unwrap();
    assert_eq!(
        profile_apply::identity_lock(&session).unwrap(),
        Some("explicit-context-locale")
    );
}

#[test]
fn retry_after_is_conservative_without_sleeping_or_authorizing_retries() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1700000000);
    assert!(!profile_apply::rate_limited(&[], now));
    assert!(!profile_apply::rate_limited(
        &[("x-retry-after".into(), "2".into())],
        now
    ));
    assert!(!profile_apply::rate_limited(
        &[("Retry-After".into(), "0".into())],
        now
    ));
    for value in ["1", "garbage", "18446744073709551616", ""] {
        assert!(profile_apply::rate_limited(
            &[("retry-after".into(), value.into())],
            now
        ));
    }
    assert!(profile_apply::rate_limited(
        &[
            ("Retry-After".into(), "0".into()),
            ("retry-after".into(), "1".into())
        ],
        now
    ));
}

#[test]
fn candidate_keeps_original_profile_cache_and_cookie_writes_isolated() {
    let mut session = loaded();
    session
        .strategy
        .profiles
        .select_baseline("https://retained.test/a")
        .unwrap();
    let original = session.render_identity().unwrap();
    let before = session.jar.storage_state();
    {
        let mut staged =
            profile_apply::Candidate::new(&session, "https://ordinary.test/app").unwrap();
        assert!(staged
            .strategy
            .profiles
            .contains("https://ordinary.test/other"));
        assert!(!staged
            .strategy
            .profiles
            .contains("https://ordinary.test:444/"));
        staged.jar.set_from_response(
            "https://ordinary.test/app",
            &["candidate=only; Path=/".into()],
            0.0,
        );
        assert!(staged
            .jar
            .cookie_header("https://ordinary.test/app", 0.0)
            .contains("candidate=only"));
        assert!(!session.strategy.profiles.contains("https://ordinary.test/"));
        assert_eq!(session.jar.storage_state(), before);
    }
    assert!(session.strategy.profiles.contains("https://retained.test/"));
    assert!(Arc::ptr_eq(
        session.render_identity_cache.borrow().as_ref().unwrap(),
        &original
    ));
    assert!(profile_apply::Candidate::new(&session, "file:secret").is_err());
}

#[test]
fn unfinished_source_and_full_origin_table_cannot_commit_or_touch_other_sessions() {
    let mut session = loaded();
    let staged = profile_apply::Candidate::new(&session, "https://ordinary.test/app").unwrap();
    assert!(staged
        .commit(
            &mut session,
            tokio::time::Instant::now() + Duration::from_secs(1)
        )
        .is_err());
    assert!(session.strategy.profiles.snapshot().is_empty());
    assert!(loaded().strategy.profiles.snapshot().is_empty());
    for i in 0..128 {
        session
            .strategy
            .profiles
            .select_baseline(&format!("https://limit-{i}.test/"))
            .unwrap();
    }
    assert!(profile_apply::Candidate::new(&session, "https://too-many.test/").is_err());
    assert_eq!(session.strategy.profiles.snapshot().len(), 128);
}

#[test]
fn dropped_pending_work_discards_candidate_cookie_profile_and_preferences() {
    let session = loaded();
    let before = session.jar.storage_state();
    {
        let mut operation = Box::pin(async {
            let mut staged =
                profile_apply::Candidate::new(&session, "https://ordinary.test/app").unwrap();
            staged.jar.set_from_response(
                "https://ordinary.test/app",
                &["candidate=only; Path=/".into()],
                0.0,
            );
            staged
                .browsing_storage
                .configure_emulation(r#"{"locale":"fr-FR"}"#)
                .unwrap();
            std::future::pending::<()>().await;
            drop(staged);
        });
        assert_eq!(
            operation
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop())),
            Poll::Pending
        );
    }
    assert!(session.strategy.profiles.snapshot().is_empty());
    assert_eq!(session.jar.storage_state(), before);
    assert_eq!(session.browsing_storage.identity_locale(), None);
}

#[test]
fn new_denial_rate_limit_or_cross_origin_result_cannot_keep_profile_work_going() {
    let mut session = loaded();
    let mut signals = inspect(&session, 200).unwrap();
    assert!(ordinary_compatibility_result(&session, &signals, "https://ordinary.test").unwrap());
    signals.denied = true;
    assert!(!ordinary_compatibility_result(&session, &signals, "https://ordinary.test").unwrap());
    signals.denied = false;
    signals.challenge = true;
    assert!(!ordinary_compatibility_result(&session, &signals, "https://ordinary.test").unwrap());
    signals.challenge = false;
    signals.status = 302;
    assert!(!ordinary_compatibility_result(&session, &signals, "https://ordinary.test").unwrap());
    signals.status = 200;
    session.response_headers = vec![("Retry-After".into(), "1".into())];
    assert!(!ordinary_compatibility_result(&session, &signals, "https://ordinary.test").unwrap());
    session.response_headers.clear();
    assert!(!ordinary_compatibility_result(&session, &signals, "https://other.test").unwrap());
    session.url = "data:secret".into();
    assert!(ordinary_compatibility_result(&session, &signals, "https://ordinary.test").is_err());
}

#[test]
fn render_after_sparse_compatibility_replay_has_the_actual_render_decision() {
    let mut session = loaded();
    let fetched = inspect(&session, 200).unwrap();
    session.load("https://ordinary.test/app", CONTENT);
    let rendered = inspect(&session, 200).unwrap();
    let flow = Flow {
        fetched: fetched.clone(),
        rendered: Some(rendered),
        replayed: Some(fetched),
        steps: vec![json!({"via":"profile-compatibility-retry"})],
        env: None,
    };
    assert!(flow.usable());
    assert!(flow.compatibility_retry());
    assert_eq!(flow.decision().mode, Mode::Render);
}

#[tokio::test(flavor = "current_thread")]
async fn usable_markers_and_rate_denial_add_no_profile_retry_or_authority() {
    let mut session = loaded();
    session.load("https://ordinary.test/app", CONTENT);
    let result = run_after_fetch(
        &mut session,
        200,
        tokio::time::Instant::now() + Duration::from_secs(1),
    )
    .await
    .unwrap();
    assert_eq!(result.1["profileSelection"]["reason"], "usable-response");
    assert_eq!(
        result.1["profileSelection"]["attemptedCompatibilityRetry"],
        false
    );
    assert!(!session.strategy.allow_browser);
    session.load(
        "https://ordinary.test/app",
        "<title>Busy</title><p>Please wait</p>",
    );
    let result = run_after_fetch(
        &mut session,
        429,
        tokio::time::Instant::now() + Duration::from_secs(1),
    )
    .await
    .unwrap();
    assert_eq!(
        result.1["profileSelection"]["reason"],
        "retry-after-or-rate-limit"
    );
    assert_eq!(
        result.1["profileSelection"]["attemptedCompatibilityRetry"],
        false
    );
    assert!(session.requests.is_empty());
    assert!(session.strategy.profiles.snapshot().is_empty());
}

#[test]
fn usable_replay_with_positive_or_invalid_retry_after_does_not_authorize_commit() {
    let mut session = loaded();
    session.load("https://ordinary.test/app", CONTENT);
    assert!(profile_commit_eligible(&session, 200, "https://ordinary.test").unwrap());
    for value in ["1", "invalid"] {
        session.response_headers = vec![("Retry-After".into(), value.into())];
        assert!(inspect(&session, 200).unwrap().usable());
        assert!(!profile_commit_eligible(&session, 200, "https://ordinary.test").unwrap());
        assert!(session.strategy.profiles.snapshot().is_empty());
    }
}

#[test]
fn shared_contexts_retain_before_creating_a_candidate() {
    let mut session = loaded();
    session.strategy.profile_stage_allowed = false;
    assert_eq!(
        profile_apply::identity_lock(&session).unwrap(),
        Some("shared-or-retained-context")
    );
    assert!(profile_apply::Candidate::new(&session, "https://ordinary.test/app").is_err());
    assert!(session.strategy.profiles.snapshot().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn expired_candidate_cannot_be_given_a_fresh_second_attempt() {
    let source = loaded();
    let mut candidate = profile_apply::Candidate::new(&source, "https://ordinary.test/").unwrap();
    assert!(candidate
        .replay(tokio::time::Instant::now())
        .await
        .unwrap_err()
        .contains("deadline"));
    assert_eq!(
        candidate
            .replay(tokio::time::Instant::now() + Duration::from_secs(30))
            .await
            .unwrap_err(),
        "Compatibility candidate allows one HTTP attempt"
    );
    assert!(source.requests.is_empty());
    assert!(source.strategy.profiles.snapshot().is_empty());
}

#[path = "strategy_profile_storage_tests.rs"]
mod storage_transport_tests;

#[path = "strategy_profile_commit_tests.rs"]
mod commit_transport_tests;
