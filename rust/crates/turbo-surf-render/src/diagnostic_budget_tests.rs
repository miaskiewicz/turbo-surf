use super::*;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, Wake, Waker};

fn poll<F: Future + ?Sized>(future: Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

fn ready<F: Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    match poll(future.as_mut()) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("expected a ready pure budget future"),
    }
}

#[test]
fn module_cycles_share_one_admission_and_source_charge() {
    let budget = DiagnosticBudget::new();
    let first = budget
        .admit(SourceKind::Module, "https://a.test/a.mjs")
        .unwrap();
    let cycle = budget
        .admit(SourceKind::Module, "https://a.test/a.mjs")
        .unwrap();
    assert_eq!(first.source_ref(), cycle.source_ref());
    assert_eq!(first.source_ref().identity_sha256.len(), 64);
    first.charge_decoded(123).unwrap();
    cycle.charge_decoded(123).unwrap();
    let before = budget.snapshot().unwrap();
    assert_eq!(before.sources.len(), 1);
    assert_eq!(before.decoded_source_bytes, 123);
    assert!(!before.sources[0].compiled);
    first.mark_compiled(17).unwrap();
    cycle.mark_compiled(17).unwrap();
    assert_eq!(budget.source_ref(17), Some(first.source_ref()));
    assert!(budget.source_ref(18).is_none());
    let compiled = budget.snapshot().unwrap();
    assert!(!compiled.sources[0].evaluated);
    first.mark_evaluated().unwrap();
    let evaluated = budget.snapshot().unwrap();
    assert!(evaluated.sources[0].evaluated);
    assert_eq!(evaluated.sources[0].script_id, Some(17));
}

#[test]
fn classics_are_distinct_and_module_duplicates_still_fit_at_count_limit() {
    let budget = DiagnosticBudget::new();
    let module = budget.admit(SourceKind::Module, "same").unwrap();
    for _ in 1..MAX_SOURCES {
        budget.admit(SourceKind::Classic, "same").unwrap();
    }
    let duplicate = budget.admit(SourceKind::Module, "same").unwrap();
    assert_eq!(duplicate.source_ref(), module.source_ref());
    let before = budget.snapshot().unwrap();
    assert_eq!(before.sources.len(), MAX_SOURCES);
    assert_eq!(before.sources[1].source.kind, SourceKind::Classic);
    assert_ne!(before.sources[1].source.id, before.sources[2].source.id);
    assert!(budget
        .admit(SourceKind::Classic, "same")
        .err()
        .unwrap()
        .contains("count"));
    assert_eq!(budget.snapshot().unwrap().sources.len(), MAX_SOURCES);
    assert!(budget.is_cancelled());
    assert!(budget.admit(SourceKind::Module, "same").is_err());
}

#[test]
fn decoded_limit_is_aggregate_and_checks_before_accounting_growth() {
    let budget = DiagnosticBudget::new();
    let a = budget.admit(SourceKind::Classic, "inline:1").unwrap();
    let b = budget
        .admit(SourceKind::Module, "data:text/javascript,export{}")
        .unwrap();
    a.charge_decoded(MAX_SOURCE_BYTES - 1).unwrap();
    b.charge_decoded(1).unwrap();
    assert_eq!(
        budget.snapshot().unwrap().decoded_source_bytes,
        MAX_SOURCE_BYTES
    );
    let c = budget
        .admit(SourceKind::Module, "blob:https://a.test/new")
        .unwrap();
    assert!(c
        .charge_decoded(usize::MAX)
        .unwrap_err()
        .contains("decoded"));
    let snapshot = budget.snapshot().unwrap();
    assert_eq!(snapshot.decoded_source_bytes, MAX_SOURCE_BYTES);
    assert_eq!(snapshot.sources[2].decoded_bytes, None);
}

#[test]
fn empty_sources_are_valid_but_changed_module_source_is_fatal() {
    let budget = DiagnosticBudget::new();
    let ticket = budget.admit(SourceKind::Module, "empty").unwrap();
    ticket.charge_decoded(0).unwrap();
    ticket.mark_compiled(0).unwrap();
    ticket.mark_evaluated().unwrap();
    assert!(ticket.charge_decoded(1).unwrap_err().contains("changed"));
    assert_eq!(budget.snapshot().unwrap().decoded_source_bytes, 0);
}

#[test]
fn source_names_are_digest_only_and_bound_before_retention() {
    let budget = DiagnosticBudget::new();
    let identity = "x".repeat(MAX_SOURCE_BYTES * 4);
    let ticket = budget.admit(SourceKind::Module, &identity).unwrap();
    let serialized = serde_json::to_string(&ticket.source_ref()).unwrap();
    assert!(serialized.len() < 200);
    assert!(!serialized.contains(&"x".repeat(128)));
    assert!(budget.admit(SourceKind::Module, &(identity + "x")).is_err());
    assert_eq!(budget.snapshot().unwrap().sources.len(), 1);
}

#[test]
fn compile_ids_do_not_accept_source_aliases_or_cross_entry_rebinding() {
    let budget = DiagnosticBudget::new();
    let a = budget
        .admit(SourceKind::Classic, "//# sourceURL=pretend.mjs")
        .unwrap();
    let b = budget.admit(SourceKind::Module, "pretend.mjs").unwrap();
    a.charge_decoded(1).unwrap();
    b.charge_decoded(1).unwrap();
    a.mark_compiled(21).unwrap();
    assert!(b
        .mark_compiled(21)
        .unwrap_err()
        .contains("identity changed"));
    assert_eq!(budget.source_ref(21), Some(a.source_ref()));
    assert_eq!(budget.snapshot().unwrap().sources[1].script_id, None);
    let fresh = DiagnosticBudget::new();
    let ticket = fresh.admit(SourceKind::Classic, "new").unwrap();
    ticket.charge_decoded(0).unwrap();
    ticket.mark_compiled(1).unwrap();
    assert!(ticket.mark_compiled(2).is_err());
    assert_eq!(fresh.source_ref(1), Some(ticket.source_ref()));
    assert!(fresh.source_ref(2).is_none());
}

#[test]
fn stages_require_source_and_invalid_compile_ids_fail_closed() {
    for mode in ["no-source", "negative-id", "evaluation"] {
        let budget = DiagnosticBudget::new();
        let ticket = budget.admit(SourceKind::Module, mode).unwrap();
        let result = match mode {
            "negative-id" => {
                ticket.charge_decoded(0).unwrap();
                ticket.mark_compiled(-1)
            }
            "evaluation" => ticket.mark_evaluated(),
            _ => ticket.mark_compiled(1),
        };
        assert!(result.is_err());
        let snapshot = budget.snapshot().unwrap();
        assert!(!snapshot.sources[0].compiled);
        assert!(!snapshot.sources[0].evaluated);
        assert!(snapshot.cancelled);
    }
}

#[test]
fn first_failure_and_utf8_reason_are_bounded_and_stable() {
    let budget = DiagnosticBudget::new();
    let ticket = budget.admit(SourceKind::Classic, "before-cancel").unwrap();
    let reason = "é".repeat(200);
    let first = budget.fail(&reason);
    assert_eq!(first.len(), MAX_REASON_BYTES);
    assert!(first.chars().all(|c| c == 'é'));
    budget.cancel("later error");
    assert_eq!(budget.check().unwrap_err(), first);
    assert_eq!(budget.snapshot().unwrap().fatal_reason, Some(first));
    assert!(budget.is_cancelled());
    assert!(ticket.charge_decoded(1).is_err());
    assert!(ticket.mark_compiled(1).is_err());
    assert!(ticket.mark_evaluated().is_err());
    assert_eq!(budget.snapshot().unwrap().decoded_source_bytes, 0);
    let empty = DiagnosticBudget::new();
    assert!(!empty.fail("").is_empty());
}

#[test]
fn concurrent_module_admission_and_decoded_charges_do_not_duplicate_work() {
    let budget = DiagnosticBudget::new();
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let budget = budget.clone();
            std::thread::spawn(move || {
                let ticket = budget.admit(SourceKind::Module, "shared-cycle").unwrap();
                ticket.charge_decoded(MAX_SOURCE_BYTES).unwrap();
                ticket.source_ref().id
            })
        })
        .collect();
    for thread in threads {
        assert_eq!(thread.join().unwrap(), 0);
    }
    let snapshot = budget.snapshot().unwrap();
    assert_eq!(snapshot.sources.len(), 1);
    assert_eq!(snapshot.decoded_source_bytes, MAX_SOURCE_BYTES);
}

#[test]
fn concurrent_distinct_admission_stops_at_exact_count() {
    let budget = DiagnosticBudget::new();
    let threads: Vec<_> = (0..40)
        .map(|i| {
            let budget = budget.clone();
            std::thread::spawn(move || {
                budget
                    .admit(SourceKind::Module, &format!("module:{i}"))
                    .is_ok()
            })
        })
        .collect();
    let admitted = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .filter(|admitted| *admitted)
        .count();
    assert_eq!(admitted, MAX_SOURCES);
    let snapshot = budget.snapshot().unwrap();
    assert_eq!(snapshot.sources.len(), MAX_SOURCES);
    assert!(snapshot.cancelled);
    assert!(serde_json::to_vec(&snapshot).unwrap().len() < 16 * 1024);
}

#[test]
fn network_reservation_remains_owned_through_decode_and_uses_remaining_budget() {
    let budget = DiagnosticBudget::new();
    let mut first = ready(budget.network_permit()).unwrap();
    assert_eq!(first.max_bytes(), MAX_NETWORK_BYTES);
    assert_eq!(
        budget.snapshot().unwrap().network_reserved_bytes,
        MAX_NETWORK_BYTES
    );
    first.complete(MAX_NETWORK_BYTES - 1).unwrap();
    let mut waiting = Box::pin(budget.network_permit());
    assert!(poll(waiting.as_mut()).is_pending());
    drop(waiting); // A cancelled queue waiter owns no body reservation.
    let mut waiting = Box::pin(budget.network_permit());
    assert!(poll(waiting.as_mut()).is_pending());
    assert_eq!(
        budget.snapshot().unwrap().network_reserved_bytes,
        MAX_NETWORK_BYTES - 1
    );
    drop(first);
    let mut last = match poll(waiting.as_mut()) {
        Poll::Ready(result) => result.unwrap(),
        Poll::Pending => panic!("released source reservation must admit the next fetch"),
    };
    assert_eq!(last.max_bytes(), 1);
    last.complete(1).unwrap();
    drop(last);
    let snapshot = budget.snapshot().unwrap();
    assert_eq!(snapshot.network_charged_bytes, MAX_NETWORK_BYTES);
    assert_eq!(snapshot.network_reserved_bytes, 0);
    assert!(ready(budget.network_permit())
        .err()
        .unwrap()
        .contains("network bytes"));
}

#[test]
fn empty_body_consumes_no_bytes_but_receipts_are_one_time() {
    let budget = DiagnosticBudget::new();
    let mut permit = ready(budget.network_permit()).unwrap();
    permit.complete(0).unwrap();
    drop(permit);
    assert_eq!(budget.snapshot().unwrap().network_charged_bytes, 0);
    let mut duplicate = ready(budget.network_permit()).unwrap();
    duplicate.complete(3).unwrap();
    assert!(duplicate
        .complete(3)
        .unwrap_err()
        .contains("already recorded"));
    drop(duplicate);
    assert_eq!(budget.snapshot().unwrap().network_charged_bytes, 3);
}

#[test]
fn network_drop_and_oversized_receipt_conservatively_exhaust_allowance() {
    for received in [None, Some(MAX_NETWORK_BYTES + 1)] {
        let budget = DiagnosticBudget::new();
        let mut permit = ready(budget.network_permit()).unwrap();
        if let Some(bytes) = received {
            assert!(permit.complete(bytes).is_err());
        }
        drop(permit);
        let snapshot = budget.snapshot().unwrap();
        assert_eq!(snapshot.network_charged_bytes, MAX_NETWORK_BYTES);
        assert_eq!(snapshot.network_reserved_bytes, 0);
        assert!(snapshot.cancelled);
        assert!(ready(budget.network_permit()).is_err());
    }
}

struct WakeCount(std::sync::atomic::AtomicUsize);
impl Wake for WakeCount {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn cancellation_wakes_pending_network_and_inflight_wait_without_lost_notification() {
    let budget = DiagnosticBudget::new();
    let mut active = ready(budget.network_permit()).unwrap();
    let mut queued = Box::pin(budget.network_permit());
    let mut cancellation = Box::pin(budget.cancelled());
    let count = Arc::new(WakeCount(std::sync::atomic::AtomicUsize::new(0)));
    let waker = Waker::from(count.clone());
    let mut context = Context::from_waker(&waker);
    assert!(queued.as_mut().poll(&mut context).is_pending());
    assert!(cancellation.as_mut().poll(&mut context).is_pending());
    budget.cancel("deadline");
    assert!(count.0.load(Ordering::SeqCst) >= 2);
    assert!(poll(cancellation.as_mut()).is_ready());
    assert!(matches!(poll(queued.as_mut()), Poll::Ready(Err(_))));
    assert_eq!(active.complete(7).unwrap_err(), "deadline");
    drop(active);
    assert_eq!(budget.snapshot().unwrap().network_charged_bytes, 7);
    assert_eq!(
        budget.snapshot().unwrap().fatal_reason.as_deref(),
        Some("deadline")
    );
    ready(budget.cancelled());
}

#[test]
fn poisoned_state_errors_do_not_panic_or_keep_network_waiters_alive() {
    let budget = DiagnosticBudget::new();
    let ticket = budget.admit(SourceKind::Classic, "before-panic").unwrap();
    let mut permit = ready(budget.network_permit()).unwrap();
    let mut cancellation = Box::pin(budget.cancelled());
    let mut queued = Box::pin(budget.network_permit());
    let count = Arc::new(WakeCount(std::sync::atomic::AtomicUsize::new(0)));
    let waker = Waker::from(count.clone());
    let mut context = Context::from_waker(&waker);
    assert!(cancellation.as_mut().poll(&mut context).is_pending());
    assert!(queued.as_mut().poll(&mut context).is_pending());
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = budget.0.state.lock().unwrap();
        panic!("simulated host unwind");
    }));
    assert!(budget.check().is_err()); // Ordinary access must wake both waiters.
    assert!(budget.is_cancelled());
    assert!(count.0.load(Ordering::SeqCst) >= 2);
    assert!(poll(cancellation.as_mut()).is_ready());
    assert!(matches!(poll(queued.as_mut()), Poll::Ready(Err(_))));
    assert!(budget.snapshot().is_err());
    assert!(budget.source_ref(1).is_none());
    assert!(budget.admit(SourceKind::Module, "after").is_err());
    assert!(ticket.charge_decoded(1).is_err());
    assert!(permit.complete(1).is_err());
    drop(permit);
    assert_eq!(budget.fail("later"), "Diagnostic budget state unavailable");
    assert!(budget.is_cancelled());
    ready(budget.cancelled());
}

#[test]
fn native_watchdog_signal_shares_the_owned_budget_flag_without_cross_run_leakage() {
    for fatal in [false, true] {
        let budget = DiagnosticBudget::new();
        let clone = budget.clone();
        let signal = budget.cancel_signal();
        let observed = clone.cancel_signal();
        let other = DiagnosticBudget::new();
        let independent = other.cancel_signal();
        assert!(Arc::ptr_eq(&signal, &observed));
        assert!(!Arc::ptr_eq(&signal, &independent));
        assert!(!signal.load(Ordering::Acquire));
        assert!(!observed.load(Ordering::Acquire));
        if fatal {
            budget.fail("quota exhausted");
        } else {
            budget.cancel("document retired");
        }
        assert!(signal.load(Ordering::Acquire));
        assert!(observed.load(Ordering::Acquire));
        assert!(!independent.load(Ordering::Acquire));
        assert!(!other.is_cancelled());
        assert!(other.check().is_ok());
        assert_eq!(
            budget.check().unwrap_err(),
            if fatal {
                "quota exhausted"
            } else {
                "document retired"
            }
        );
        budget.cancel("later cleanup");
        assert_eq!(
            budget.snapshot().unwrap().fatal_reason.as_deref(),
            Some(if fatal {
                "quota exhausted"
            } else {
                "document retired"
            })
        );
    }
}

#[test]
fn host_owned_cancel_signal_is_honored_without_inventing_a_fatal_reason() {
    let budget = DiagnosticBudget::new();
    let signal = budget.cancel_signal();
    signal.store(true, Ordering::Release);
    assert!(budget.is_cancelled());
    assert_eq!(
        budget.check().unwrap_err(),
        "Diagnostic budget state unavailable"
    );
    assert!(budget
        .admit(SourceKind::Classic, "after-host-cancel")
        .is_err());
    ready(budget.cancelled());
    let snapshot = budget.snapshot().unwrap();
    assert!(snapshot.cancelled);
    assert!(snapshot.fatal_reason.is_none());
    assert!(snapshot.sources.is_empty());
    assert!(!DiagnosticBudget::new().is_cancelled());
}
