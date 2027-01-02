use super::*;
use crate::diagnostic_request::DiagnosticProfileSelection;
fn seed() -> Seed {
    Seed::new(
        DiagnosticRequestSnapshot::new(
            BTreeMap::new(),
            BTreeMap::new(),
            DiagnosticProfileSelection::RegistryDefault,
            0.0,
        )
        .unwrap(),
    )
}
#[test]
fn exact_classic_source_binding_is_consumed_and_empty_keys_are_removed() {
    let seed = seed();
    let first = seed
        .budget()
        .admit(SourceKind::Classic, "https://site.test/a")
        .unwrap();
    let second = seed
        .budget()
        .admit(SourceKind::Classic, "https://site.test/a")
        .unwrap();
    let first_id = first.source_ref().id;
    let second_id = second.source_ref().id;
    seed.remember_classic("https://site.test/a", "navigator.x", first)
        .unwrap();
    seed.remember_classic("https://site.test/a", "navigator.x", second)
        .unwrap();
    assert_eq!(
        seed.take_classic("https://site.test/a", "navigator.x")
            .unwrap()
            .source_ref()
            .id,
        second_id
    );
    assert_eq!(seed.0.classics.lock().unwrap().len(), 1);
    assert_eq!(
        seed.take_classic("https://site.test/a", "navigator.x")
            .unwrap()
            .source_ref()
            .id,
        first_id
    );
    assert!(seed.0.classics.lock().unwrap().is_empty());
}
#[test]
fn different_body_or_url_never_claims_an_admitted_compilation() {
    for (url, body) in [
        ("https://site.test/a", "changed"),
        ("https://other.test/a", "original"),
    ] {
        let seed = seed();
        let ticket = seed
            .budget()
            .admit(SourceKind::Classic, "https://site.test/a")
            .unwrap();
        seed.remember_classic("https://site.test/a", "original", ticket)
            .unwrap();
        assert!(seed
            .take_classic(url, body)
            .err()
            .unwrap()
            .contains("no matching admitted source"));
        assert!(seed.budget().is_cancelled());
        assert_eq!(seed.0.classics.lock().unwrap().len(), 1);
    }
}
#[test]
fn preparation_work_is_cumulative_and_does_not_replace_decoded_source_budget() {
    let seed = seed();
    seed.charge_preparation(2 * 1024 * 1024).unwrap();
    seed.charge_preparation(2 * 1024 * 1024).unwrap();
    assert_eq!(seed.budget().snapshot().unwrap().decoded_source_bytes, 0);
    assert!(seed
        .charge_preparation(1)
        .unwrap_err()
        .contains("preparation work"));
    assert!(seed.budget().is_cancelled());
    assert!(seed.charge_preparation(0).is_err());
    let other = super::tests::seed();
    assert!(other.charge_preparation(usize::MAX).is_err());
    assert_eq!(other.0.preparation_bytes.load(Ordering::Acquire), 0);
}
#[test]
fn bounded_error_ledger_and_request_descriptor_keep_owned_run_state() {
    let seed = seed();
    let request = seed.request(SourceKind::Module, "https://site.test/module".into());
    assert_eq!(request.kind, SourceKind::Module);
    assert_eq!(request.identity, "https://site.test/module");
    for _ in 0..40 {
        seed.note_error(&"é".repeat(300));
    }
    let errors = seed.errors().unwrap();
    assert_eq!(errors.len(), 32);
    assert_eq!(errors[0].chars().count(), 256);
    request.seed.budget().fail("owned stop");
    assert_eq!(seed.budget().check().unwrap_err(), "owned stop");
}
#[test]
fn poisoned_host_ledgers_do_not_turn_into_empty_success() {
    let seed = seed();
    let poisoned = seed.clone();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _lock = poisoned.0.classics.lock().unwrap();
        panic!("poison test");
    }));
    let ticket = seed
        .budget()
        .admit(SourceKind::Classic, "https://site.test/a")
        .unwrap();
    assert!(seed.remember_classic("a", "x", ticket).is_err());
    assert!(seed.take_classic("a", "x").is_err());
    let seed = super::tests::seed();
    let poisoned = seed.clone();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _lock = poisoned.0.errors.lock().unwrap();
        panic!("poison test");
    }));
    assert!(seed.errors().is_err());
    seed.note_error("must not hide");
    assert!(seed.budget().is_cancelled());
}

#[test]
fn source_identity_guard_accepts_exact_limit_and_rejects_before_parsing() {
    let seed = seed();
    let exact = "x".repeat(4 * 1024 * 1024 + 64 * 1024);
    seed.check_source_identity(&exact).unwrap();
    assert!(seed
        .check_source_identity(&(exact + "x"))
        .unwrap_err()
        .contains("source URL"));
    assert!(seed.check_source_identity("short").is_err());
    assert!(super::tests::seed()
        .check_source_identity("relative/module.js")
        .is_ok());
}
#[test]
fn preparation_node_budget_is_cumulative_exact_and_overflow_safe() {
    let seed = seed();
    seed.charge_preparation_nodes(65_535).unwrap();
    seed.charge_preparation_nodes(1).unwrap();
    assert_eq!(seed.preparation_remaining().1, 0);
    assert!(seed
        .charge_preparation_nodes(1)
        .unwrap_err()
        .contains("child visits"));
    assert!(seed.charge_preparation_nodes(0).is_err());
    let other = super::tests::seed();
    assert!(other.charge_preparation_nodes(usize::MAX).is_err());
    assert_eq!(other.preparation_remaining().1, 65_536);
}

#[test]
fn real_collector_initialization_failure_cancels_the_owning_seed_only() {
    let seed = seed();
    let independent = super::tests::seed();
    let signal = seed.budget().cancel_signal();
    // Native begin was never reached: do not report an empty successful inventory.
    let error = seed.reads().snapshot(|_| None).err().unwrap();
    assert!(error.contains("collector has not started"));
    assert!(signal.load(Ordering::Acquire));
    assert_eq!(seed.budget().check().unwrap_err(), error);
    assert_eq!(
        seed.budget().snapshot().unwrap().fatal_reason.as_deref(),
        Some(error.as_str())
    );
    seed.budget().cancel("later document cleanup");
    assert_eq!(seed.budget().check().unwrap_err(), error);
    assert!(!independent.budget().is_cancelled());
    assert!(independent.budget().check().is_ok());
}
