use super::*;
use std::sync::Arc;
fn context() -> RequestContext {
    RequestContext::navigation(Some("https://source.test/".into()), false)
}
#[test]
fn empty_journal_is_not_source_proof_and_recorded_data_is_owned() {
    let journal = Journal::default();
    assert_eq!(
        journal.snapshot().err().unwrap(),
        "Compatibility replay has no actual HTTP response source"
    );
    let mut headers = vec![("accept-ch".into(), "Sec-CH-UA-Full-Version".into())];
    journal.record(&context(), "https://target.test/", &headers);
    headers[0].1.clear();
    let rows = journal.snapshot().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].url, "https://target.test/");
    assert_eq!(rows[0].headers[0].1, "Sec-CH-UA-Full-Version");
    assert_eq!(
        rows[0].context.source.as_deref(),
        Some("https://source.test/")
    );
}
#[test]
fn hop_overflow_is_sticky_and_does_not_publish_a_truncated_success() {
    let journal = Journal::default();
    for _ in 0..MAX_HOPS {
        journal.record(&context(), "https://target.test/", &[]);
    }
    assert_eq!(journal.snapshot().unwrap().len(), MAX_HOPS);
    journal.record(&context(), "https://target.test/", &[]);
    assert!(journal.snapshot().is_err());
    journal.record(&context(), "https://target.test/", &[]);
    assert!(journal.snapshot().is_err());
}
#[test]
fn total_bytes_header_shapes_and_context_bounds_fail_explicitly() {
    let cases = [
        vec![("x-data".into(), "x".repeat(16385))],
        vec![("x".repeat(129), "value".into())],
        vec![("x".into(), "v".into()); 257],
        vec![("x-data".into(), "x".repeat(16384)); 16],
    ];
    for headers in cases {
        let journal = Journal::default();
        journal.record(&context(), "https://target.test/", &headers);
        assert_eq!(
            journal.snapshot().err().unwrap(),
            "Compatibility response journal exceeds bounds"
        );
    }
    for source in ["x".repeat(16385), "https://source.test/\n".into()] {
        let mut context = context();
        context.source = Some(source);
        let journal = Journal::default();
        journal.record(&context, "https://target.test/", &[]);
        assert!(journal.snapshot().is_err());
    }
    let journal = Journal::default();
    journal.record(&context(), "file:secret", &[]);
    assert!(journal.snapshot().is_err());
}
#[test]
fn poisoned_recorder_stays_failed_instead_of_losing_effects() {
    let journal = Arc::new(Journal::default());
    let worker = journal.clone();
    assert!(std::thread::spawn(move || {
        let _lock = worker.0.lock().unwrap();
        panic!("owned poison control");
    })
    .join()
    .is_err());
    journal.record(&context(), "https://target.test/", &[]);
    assert_eq!(
        journal.snapshot().err().unwrap(),
        "Compatibility response journal unavailable"
    );
}
