use super::*;
use serde_json::json;

fn known(origin: Origin) -> String {
    match origin {
        Origin::Known(origin) => origin,
        _ => panic!("Expected a known host origin"),
    }
}
fn unavailable(origin: Origin) {
    assert!(matches!(origin, Origin::Unavailable(_)));
}
fn loaded(url: &str) -> Session {
    Session {
        url: url.into(),
        tree: Some(crate::Tree::parse("<p>Page text</p>")),
        ..Default::default()
    }
}
#[test]
fn native_source_collection_is_bounded_deduplicated_and_reset_per_call() {
    let sources = Sources::default();
    unavailable(sources.origin());
    sources.note(sources.epoch(), Some("https://one.test"));
    sources.note(sources.epoch(), Some("https://one.test"));
    assert_eq!(known(sources.origin()), "https://one.test");
    sources.note(sources.epoch(), Some("https://two.test"));
    let Origin::Multiple(origins) = sources.origin() else {
        panic!("Expected multiple sources")
    };
    assert_eq!(origins, ["https://one.test", "https://two.test"]);
    for index in 0..9 {
        sources.note(sources.epoch(), Some(&format!("https://host{index}.test")));
    }
    unavailable(sources.origin());
    sources.clear();
    sources.note(sources.epoch(), Some("https://fresh.test"));
    assert_eq!(known(sources.origin()), "https://fresh.test");
    sources.note(sources.epoch(), None);
    unavailable(sources.origin());
    sources.clear();
    sources.note(sources.epoch(), Some(&"x".repeat(1025)));
    unavailable(sources.origin());
}
#[test]
fn unavailable_collection_never_falls_back_to_a_previous_host() {
    let sources = Sources::default();
    let worker = sources.clone();
    assert!(std::thread::spawn(move || {
        let _guard = worker.0.lock().unwrap();
        panic!("Poison native metadata only");
    })
    .join()
    .is_err());
    sources.clear();
    sources.note(sources.epoch(), Some("https://must-not-claim.test"));
    unavailable(sources.origin());
}
#[test]
fn static_origin_uses_selected_host_document_and_never_page_output() {
    let mut session = loaded("https://root.test/path?private=query");
    session
        .named_sessions
        .insert("child".into(), loaded("https://named.test/path"));
    assert_eq!(
        known(finish(&session, "text", &json!({}))),
        "https://root.test"
    );
    assert_eq!(
        known(finish(
            &session,
            "html",
            &json!({"session_name":"child","url":"https://forged.test"})
        )),
        "https://named.test"
    );
    for args in [
        json!({"session_name":"missing"}),
        json!({"session_name":null}),
        json!({"target":"foreign"}),
        json!({"frame":"foreign"}),
    ] {
        begin(&session, &args);
        unavailable(finish(&session, "text", &args));
    }
    begin(&session, &json!({}));
    for tool in [
        "events_read",
        "crawl",
        "url_diff",
        "unknown_future_page_tool",
    ] {
        unavailable(finish(&session, tool, &json!({})));
    }
    assert_eq!(
        known(finish(&session, "screenshot", &json!({}))),
        "https://root.test"
    );
    session.dom_history.push("<p>Old origin text</p>".into());
    unavailable(finish(&session, "latest_dom", &json!({})));
    unavailable(finish(&session, "screenshot", &json!({"snapshot":0})));
    for url in ["about:blank", "not a URL"] {
        session.url = url.into();
        unavailable(finish(&session, "text", &json!({})));
    }
    session.tree = None;
    unavailable(finish(&session, "text", &json!({})));
}

#[test]
fn canceled_old_jobs_cannot_label_the_next_call_and_exhaustion_is_explicit() {
    let sources = Sources::default();
    let previous = sources.epoch();
    sources.note(previous, Some("https://old.test"));
    sources.clear();
    sources.note(previous, Some("https://late-old.test"));
    unavailable(sources.origin());
    sources.note(sources.epoch(), Some("https://current.test"));
    assert_eq!(known(sources.origin()), "https://current.test");
    sources.0.lock().unwrap().epoch = u64::MAX;
    sources.clear();
    assert_eq!(sources.epoch(), None);
    sources.note(None, Some("https://unprovable.test"));
    unavailable(sources.origin());
    sources.clear();
    unavailable(sources.origin());
}
