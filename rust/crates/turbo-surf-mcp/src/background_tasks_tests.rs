use super::*;
use std::sync::atomic::{AtomicBool, AtomicU64};
use tokio::sync::oneshot;

struct TestClock {
    base: Instant,
    elapsed_ms: AtomicU64,
    wall_ms: AtomicU64,
}

impl TestClock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            base: Instant::now(),
            elapsed_ms: AtomicU64::new(0),
            wall_ms: AtomicU64::new(1_700_000_000_000),
        })
    }

    fn advance(&self, milliseconds: u64) {
        self.elapsed_ms.fetch_add(milliseconds, Ordering::SeqCst);
        self.wall_ms.fetch_add(milliseconds, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn now(&self) -> Now {
        Now {
            steady: self.base + Duration::from_millis(self.elapsed_ms.load(Ordering::SeqCst)),
            wall_ms: self.wall_ms.load(Ordering::SeqCst),
        }
    }
}

struct Dropped(Arc<AtomicBool>);

impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

fn task_id_from(created: &Value) -> String {
    created["task"]["taskId"].as_str().unwrap().into()
}

fn pending(registry: &Registry) -> String {
    let created = registry
        .start(None, Duration::from_secs(60), |_| async {
            std::future::pending().await
        })
        .unwrap();
    task_id_from(&created)
}

async fn observed_drop(flag: &AtomicBool) {
    for _ in 0..100 {
        if flag.load(Ordering::SeqCst) {
            return;
        }
        tokio::task::yield_now().await;
    }
    assert!(flag.load(Ordering::SeqCst), "cancel must drop owned future");
}

#[test]
fn iso_timestamps_include_leap_day_and_bound_large_clocks() {
    assert_eq!(timestamp(0), "1970-01-01T00:00:00.000Z");
    assert_eq!(timestamp(951_827_696_789), "2000-02-29T12:34:56.789Z");
    assert_eq!(timestamp(1_700_000_000_000), "2023-11-14T22:13:20.000Z");
    assert_eq!(timestamp(u64::MAX), "9999-12-31T23:59:59.999Z");
    let now = SystemClock.now();
    assert!(now.wall_ms > 0);
}

#[test]
fn messages_are_utf8_safe_bounded_and_strip_controls() {
    assert_eq!(bounded_message(""), "");
    assert_eq!(bounded_message("Download\nready\r\t\0"), "Downloadready");
    assert_eq!(bounded_message(&"a".repeat(256)).len(), 256);
    assert_eq!(bounded_message(&"b".repeat(257)).len(), 256);
    assert_eq!(bounded_message(&"🌏".repeat(100)).len(), 256);
    assert_eq!(
        bounded_message(&format!("{}🌏", "c".repeat(255))).len(),
        255
    );
}

#[test]
fn outcomes_bound_errors_and_success_payloads() {
    assert_eq!(
        bounded_outcome(Ok(json!({"ok":true}))),
        Ok(json!({"ok":true}))
    );
    assert_eq!(bounded_outcome(Err("x".repeat(257))), Err("x".repeat(256)));
    let oversized = json!("x".repeat(MAX_RESULT_BYTES));
    assert_eq!(
        bounded_outcome(Ok(oversized)),
        Err("Task result exceeds 1 MiB".into())
    );
}

#[test]
fn task_parameters_reject_invalid_ids_and_cursors() {
    for value in [
        Value::Null,
        json!({}),
        json!({"taskId":1}),
        json!({"taskId":""}),
    ] {
        assert!(task_id(&value).is_err());
    }
    assert_eq!(task_id(&json!({"taskId":"own"})).unwrap(), "own");
    assert_eq!(task_cursor(&Value::Null).unwrap(), None);
    assert_eq!(task_cursor(&json!({})).unwrap(), None);
    assert_eq!(
        task_cursor(&json!({"cursor":"opaque"})).unwrap(),
        Some("opaque")
    );
    assert!(task_cursor(&json!({"cursor":null})).is_err());
    assert!(task_cursor(&json!({"cursor":1})).is_err());
    assert!(task_cursor(&json!(1)).is_err());
}

#[test]
fn no_runtime_rejects_start_without_polling_work() {
    let registry = Registry::default();
    let result = registry.start(None, Duration::from_secs(1), |_| async { Ok(Value::Null) });
    assert!(result.unwrap_err().contains("Tokio"));
    assert!(registry.access().list(None).unwrap()["tasks"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn new_task_returns_working_before_real_result_and_uses_clock() {
    let clock = TestClock::new();
    let registry = Registry::with_clock(clock.clone());
    let (send, receive) = oneshot::channel();
    let created = registry
        .start(
            Some(20_000),
            Duration::from_secs(10),
            move |progress| async move {
                progress.update("Fetching manifest");
                receive.await.unwrap();
                Ok(json!({"version":"159.0.1.2"}))
            },
        )
        .unwrap();
    let id = task_id_from(&created);
    assert_eq!(created["task"]["status"], "working");
    assert_eq!(created["task"]["ttl"], 20_000);
    assert_eq!(created["task"]["pollInterval"], 500);
    assert_eq!(created["task"]["createdAt"], "2023-11-14T22:13:20.000Z");
    assert!(registry.access().owns(&id));
    tokio::task::yield_now().await;
    assert_eq!(
        registry.access().get(&id).unwrap()["statusMessage"],
        "Fetching manifest"
    );
    clock.advance(2_000);
    send.send(()).unwrap();
    assert_eq!(
        registry.access().result(&id).await.unwrap().unwrap(),
        json!({"version":"159.0.1.2"})
    );
    let done = registry.access().get(&id).unwrap();
    assert_eq!(done["status"], "completed");
    assert_eq!(done["lastUpdatedAt"], "2023-11-14T22:13:22.000Z");
    assert_eq!(
        registry.access().get(&id).unwrap(),
        done,
        "reads do not change state"
    );
    assert!(registry
        .access()
        .cancel(&id)
        .unwrap_err()
        .contains("completed"));
}

#[tokio::test]
async fn result_waits_without_lost_completion_and_repeat_reads_match() {
    let registry = Registry::default();
    let (send, receive) = oneshot::channel();
    let id = task_id_from(
        &registry
            .start(None, Duration::from_secs(10), move |_| async move {
                receive.await.unwrap();
                Ok(json!({"cached":true}))
            })
            .unwrap(),
    );
    let access = registry.access();
    assert!(access.is_open());
    let waiting = access.result(&id);
    tokio::pin!(waiting);
    assert!(futures_util::poll!(&mut waiting).is_pending());
    send.send(()).unwrap();
    assert_eq!(waiting.await.unwrap().unwrap(), json!({"cached":true}));
    assert_eq!(
        registry.access().result(&id).await.unwrap().unwrap(),
        json!({"cached":true})
    );
}

#[tokio::test]
async fn closed_change_channel_returns_missing_task_without_spinning() {
    let registry = Registry::default();
    let id = pending(&registry);
    let access = registry.access();
    let waiting = access.result(&id);
    tokio::pin!(waiting);
    assert!(futures_util::poll!(&mut waiting).is_pending());
    let mut entry = registry.shared.lock().tasks.remove(&id).unwrap();
    entry.abort.take().unwrap().abort();
    drop(entry);
    assert!(waiting.await.unwrap_err().contains("not found"));
}

#[tokio::test]
async fn result_waiter_survives_progress_and_still_reads_final_outcome() {
    let registry = Registry::default();
    let (send, receive) = oneshot::channel();
    let (finish, finished) = oneshot::channel();
    let id = task_id_from(
        &registry
            .start(None, Duration::from_secs(10), move |progress| async move {
                let _ = send.send(progress);
                finished.await.unwrap();
                Ok(json!({"ready":true}))
            })
            .unwrap(),
    );
    let progress = receive.await.unwrap();
    let access = registry.access();
    let waiting = access.result(&id);
    tokio::pin!(waiting);
    assert!(futures_util::poll!(&mut waiting).is_pending());
    progress.update("Checking executable");
    assert!(futures_util::poll!(&mut waiting).is_pending());
    finish.send(()).unwrap();
    assert_eq!(waiting.await.unwrap().unwrap(), json!({"ready":true}));
}

#[tokio::test]
async fn failure_is_terminal_and_retains_exact_bounded_outcome() {
    let registry = Registry::default();
    let id = task_id_from(
        &registry
            .start(None, Duration::from_secs(1), |_| async {
                Err("download checksum mismatch".into())
            })
            .unwrap(),
    );
    assert_eq!(
        registry.access().result(&id).await.unwrap(),
        Err("download checksum mismatch".into())
    );
    assert_eq!(registry.access().get(&id).unwrap()["status"], "failed");
    assert!(registry
        .access()
        .cancel(&id)
        .unwrap_err()
        .contains("failed"));
    registry.shared.finish(&id, Ok(json!({"late":true})));
    assert_eq!(
        registry.access().result(&id).await.unwrap(),
        Err("download checksum mismatch".into())
    );
}

#[tokio::test]
async fn explicit_tool_error_outcome_is_failed_but_unmodified() {
    let registry = Registry::default();
    let failure = json!({"isError":true,"content":[{"type":"text","text":"not ready"}]});
    let copy = failure.clone();
    let id = task_id_from(
        &registry
            .start(
                None,
                Duration::from_secs(1),
                move |_| async move { Ok(copy) },
            )
            .unwrap(),
    );
    assert_eq!(
        registry.access().result(&id).await.unwrap().unwrap(),
        failure
    );
    assert_eq!(registry.access().get(&id).unwrap()["status"], "failed");
}

#[tokio::test]
async fn oversized_outcome_changes_task_to_failure() {
    let registry = Registry::default();
    let id = task_id_from(
        &registry
            .start(None, Duration::from_secs(1), |_| async {
                Ok(json!("x".repeat(MAX_RESULT_BYTES)))
            })
            .unwrap(),
    );
    assert_eq!(
        registry.access().result(&id).await.unwrap(),
        Err("Task result exceeds 1 MiB".into())
    );
    assert_eq!(registry.access().get(&id).unwrap()["status"], "failed");
}

#[tokio::test]
async fn panic_is_captured_as_failure_and_not_a_stuck_task() {
    let registry = Registry::default();
    let id = task_id_from(
        &registry
            .start(None, Duration::from_secs(1), |_| async {
                panic!("fixture panic");
            })
            .unwrap(),
    );
    assert_eq!(
        registry.access().result(&id).await.unwrap(),
        Err("Task panicked".into())
    );
    assert_eq!(registry.access().get(&id).unwrap()["status"], "failed");
}

#[tokio::test]
async fn execution_deadline_drops_owned_future_and_leaves_failure() {
    let registry = Registry::default();
    let flag = Arc::new(AtomicBool::new(false));
    let guard = Dropped(Arc::clone(&flag));
    let id = task_id_from(
        &registry
            .start(None, Duration::from_millis(1), move |_| async move {
                let _guard = guard;
                std::future::pending().await
            })
            .unwrap(),
    );
    assert_eq!(
        registry.access().result(&id).await.unwrap(),
        Err("Task execution deadline elapsed".into())
    );
    assert!(flag.load(Ordering::SeqCst));
    assert_eq!(registry.access().get(&id).unwrap()["status"], "failed");
}

#[tokio::test]
async fn bad_deadlines_reject_without_polling_user_future() {
    let registry = Registry::default();
    for timeout in [
        Duration::ZERO,
        Duration::from_nanos(999_999),
        Duration::from_millis(MAX_RUN_MS + 1),
    ] {
        assert!(registry
            .start(None, timeout, |_| async { Ok(Value::Null) })
            .unwrap_err()
            .contains("deadline"));
    }
    assert!(registry.access().list(None).unwrap()["tasks"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn cancel_before_first_poll_is_terminal_and_drops_captured_resources() {
    let registry = Registry::default();
    let flag = Arc::new(AtomicBool::new(false));
    let guard = Dropped(Arc::clone(&flag));
    let created = registry
        .start(None, Duration::from_secs(30), move |_| async move {
            let _guard = guard;
            std::future::pending().await
        })
        .unwrap();
    let id = task_id_from(&created);
    assert_eq!(
        registry.access().cancel(&id).unwrap()["status"],
        "cancelled"
    );
    observed_drop(&flag).await;
    assert_eq!(
        registry.access().result(&id).await.unwrap(),
        Err("Task cancelled".into())
    );
    assert!(registry
        .access()
        .cancel(&id)
        .unwrap_err()
        .contains("cancelled"));
    registry.shared.finish(&id, Ok(json!({"late":true})));
    assert_eq!(registry.access().get(&id).unwrap()["status"], "cancelled");
}

#[tokio::test]
async fn cancellation_wakes_waiter_and_late_progress_cannot_change_terminal_state() {
    let clock = TestClock::new();
    let registry = Registry::with_clock(clock.clone());
    let (send, receive) = oneshot::channel();
    let id = task_id_from(
        &registry
            .start(None, Duration::from_secs(30), move |progress| async move {
                let _ = send.send(progress);
                std::future::pending().await
            })
            .unwrap(),
    );
    let progress = receive.await.unwrap();
    let access = registry.access();
    let waiting = access.result(&id);
    tokio::pin!(waiting);
    assert!(futures_util::poll!(&mut waiting).is_pending());
    clock.advance(500);
    let canceled = access.cancel(&id).unwrap();
    progress.update("late stage");
    assert_eq!(access.get(&id).unwrap(), canceled);
    assert_eq!(waiting.await.unwrap(), Err("Task cancelled".into()));
}

#[tokio::test]
async fn drop_owner_aborts_work_and_invalidates_cloned_access_and_progress() {
    let registry = Registry::default();
    let access = registry.access();
    let flag = Arc::new(AtomicBool::new(false));
    let guard = Dropped(Arc::clone(&flag));
    let (send, receive) = oneshot::channel();
    let id = task_id_from(
        &registry
            .start(None, Duration::from_secs(30), move |progress| async move {
                let _guard = guard;
                let _ = send.send(progress);
                std::future::pending().await
            })
            .unwrap(),
    );
    let progress = receive.await.unwrap();
    drop(registry);
    assert!(!access.is_open());
    observed_drop(&flag).await;
    progress.update("ignored");
    assert!(!access.owns(&id));
    assert!(access.get(&id).unwrap_err().contains("closed"));
    assert!(access.list(None).unwrap_err().contains("closed"));
    assert!(access.cancel(&id).unwrap_err().contains("closed"));
    assert!(access.result(&id).await.unwrap_err().contains("closed"));
    drop(access);
    progress.update("no shared owner");
}

#[tokio::test]
async fn ttl_is_creation_relative_and_expiry_frees_capacity() {
    let clock = TestClock::new();
    let registry = Registry::with_clock(clock.clone());
    let flag = Arc::new(AtomicBool::new(false));
    let guard = Dropped(Arc::clone(&flag));
    let id = task_id_from(
        &registry
            .start(Some(1), Duration::from_secs(10), move |_| async move {
                let _guard = guard;
                std::future::pending().await
            })
            .unwrap(),
    );
    assert_eq!(registry.access().get(&id).unwrap()["ttl"], 1_000);
    clock.advance(999);
    assert!(registry.access().get(&id).is_ok());
    clock.advance(1);
    assert!(registry.access().get(&id).unwrap_err().contains("expired"));
    observed_drop(&flag).await;
    assert!(!registry.access().owns(&id));
    assert!(registry.access().list(None).unwrap()["tasks"]
        .as_array()
        .unwrap()
        .is_empty());
    registry.shared.finish(&id, Ok(Value::Null));
    let another = pending(&registry);
    assert_ne!(id, another);
    assert_eq!(
        registry.access().get(&another).unwrap()["ttl"],
        DEFAULT_TTL_MS
    );
}

#[tokio::test]
async fn ttl_clamps_and_clock_rollback_does_not_reduce_last_updated() {
    let clock = TestClock::new();
    let registry = Registry::with_clock(clock.clone());
    let (send, receive) = oneshot::channel();
    let id = task_id_from(
        &registry
            .start(
                Some(u64::MAX),
                Duration::from_secs(30),
                move |progress| async move {
                    let _ = send.send(progress);
                    std::future::pending().await
                },
            )
            .unwrap(),
    );
    let progress = receive.await.unwrap();
    assert_eq!(registry.access().get(&id).unwrap()["ttl"], MAX_TTL_MS);
    clock.wall_ms.store(0, Ordering::SeqCst);
    progress.update("clock rolled back");
    let before = registry.access().get(&id).unwrap();
    assert_eq!(before["lastUpdatedAt"], before["createdAt"]);
    registry.access().cancel(&id).unwrap();
}

#[tokio::test]
async fn each_owner_isolated_and_task_ids_never_recycle() {
    let left = Registry::default();
    let right = Registry::default();
    let a = pending(&left);
    let b = pending(&left);
    let c = pending(&right);
    assert_ne!(a, b);
    assert_ne!(a, c);
    assert!(!right.access().owns(&a));
    assert!(right.access().get(&a).is_err());
    assert!(right.access().result(&a).await.is_err());
    assert!(right.access().cancel(&a).is_err());
    assert!(left.access().get("unknown").is_err());
    assert!(left.access().cancel("unknown").is_err());
    assert!(left.access().list(Some("bogus")).is_err());
    assert_eq!(
        left.access().list(None).unwrap()["tasks"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        right.access().list(None).unwrap()["tasks"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn concurrency_and_retention_caps_are_separate_and_do_not_evict_results() {
    let registry = Registry::default();
    let ids = (0..MAX_ACTIVE)
        .map(|_| pending(&registry))
        .collect::<Vec<_>>();
    assert!(registry
        .start(None, Duration::from_secs(1), |_| async { Ok(Value::Null) })
        .unwrap_err()
        .contains("concurrency"));
    for id in ids {
        registry.access().cancel(&id).unwrap();
    }
    for _ in MAX_ACTIVE..MAX_TASKS {
        let id = pending(&registry);
        registry.access().cancel(&id).unwrap();
    }
    assert_eq!(
        registry.access().list(None).unwrap()["tasks"]
            .as_array()
            .unwrap()
            .len(),
        MAX_TASKS
    );
    assert!(registry
        .start(None, Duration::from_secs(1), |_| async { Ok(Value::Null) })
        .unwrap_err()
        .contains("retention"));
}

#[tokio::test]
async fn progress_bounds_text_and_ignores_removed_task() {
    let registry = Registry::default();
    let (send, receive) = oneshot::channel();
    let id = task_id_from(
        &registry
            .start(None, Duration::from_secs(30), move |progress| async move {
                let _ = send.send(progress);
                std::future::pending().await
            })
            .unwrap(),
    );
    let progress = receive.await.unwrap();
    progress.update(&"x".repeat(500));
    assert_eq!(
        registry.access().get(&id).unwrap()["statusMessage"]
            .as_str()
            .unwrap()
            .len(),
        MAX_MESSAGE_BYTES
    );
    registry.access().remove(&id);
    progress.update("removed");
    assert!(registry.access().get(&id).is_err());
    registry.access().remove(&id);
}

#[tokio::test]
async fn sequence_exhaustion_is_error_and_makes_no_entry() {
    let registry = Registry::default();
    registry.shared.lock().sequence = u64::MAX;
    assert!(registry
        .start(None, Duration::from_secs(1), |_| async { Ok(Value::Null) })
        .unwrap_err()
        .contains("sequence"));
    assert!(registry.access().list(None).unwrap()["tasks"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn start_rejects_closed_owner_and_handles_late_abort_registration() {
    let registry = Registry::default();
    registry.shared.lock().closed = true;
    assert!(registry
        .start(None, Duration::from_secs(1), |_| async { Ok(Value::Null) })
        .unwrap_err()
        .contains("closed"));
    registry.shared.lock().closed = false;
    let id = pending(&registry);
    registry.access().cancel(&id).unwrap();
    let handle = tokio::spawn(std::future::pending::<()>());
    registry.set_abort(&json!(id), handle.abort_handle());
    assert!(handle.await.unwrap_err().is_cancelled());
    let handle = tokio::spawn(std::future::pending::<()>());
    registry.set_abort(&Value::Null, handle.abort_handle());
    assert!(handle.await.unwrap_err().is_cancelled());
}

fn format_tool(outcome: Result<Value, String>) -> Result<Value, String> {
    Ok(match outcome {
        Ok(value) => {
            json!({"content":[{"type":"text","text":value.to_string()}],"isError":false,"_meta":{"kept":1}})
        }
        Err(error) => json!({"content":[{"type":"text","text":error}],"isError":true}),
    })
}

async fn held_progress(registry: &Registry) -> (String, Progress) {
    let (send, receive) = oneshot::channel();
    let id = task_id_from(
        &registry
            .start(None, Duration::from_secs(30), move |progress| async move {
                let _ = send.send(progress);
                std::future::pending().await
            })
            .unwrap(),
    );
    (id, receive.await.unwrap())
}

async fn staged_progress(registry: &Registry) -> (String, Progress, oneshot::Sender<Outcome>) {
    let (progress_send, progress_receive) = oneshot::channel();
    let (finish_send, finish_receive) = oneshot::channel();
    let id = task_id_from(
        &registry
            .start(None, Duration::from_secs(30), move |progress| async move {
                let _ = progress_send.send(progress);
                finish_receive.await.unwrap()
            })
            .unwrap(),
    );
    (id, progress_receive.await.unwrap(), finish_send)
}

#[tokio::test]
async fn cancelled_task_never_runs_commit_action() {
    let registry = Registry::default();
    let (id, progress) = held_progress(&registry).await;
    registry.access().cancel(&id).unwrap();
    let called = AtomicBool::new(false);
    let error = progress
        .commit_success(json!({"installed":true}), || {
            called.store(true, Ordering::SeqCst);
            Ok(())
        })
        .unwrap_err();
    assert!(error.contains("no longer working"));
    assert!(!called.load(Ordering::SeqCst));
    assert_eq!(registry.access().get(&id).unwrap()["status"], "cancelled");
}

#[tokio::test]
async fn committed_success_is_terminal_and_wakes_waiter_before_worker_returns() {
    let registry = Registry::default();
    let (id, progress, finish) = staged_progress(&registry).await;
    let access = registry.access();
    let waiting = access.result(&id);
    tokio::pin!(waiting);
    assert!(futures_util::poll!(&mut waiting).is_pending());
    let installed = AtomicBool::new(false);
    let value = json!({"path":"/managed/chrome"});
    let committed = progress
        .commit_success(value.clone(), || {
            installed.store(true, Ordering::SeqCst);
            Ok(())
        })
        .unwrap();
    assert_eq!(committed, value);
    assert!(installed.load(Ordering::SeqCst));
    assert_eq!(waiting.await.unwrap().unwrap(), value);
    assert!(access.cancel(&id).unwrap_err().contains("completed"));
    progress.update("late stage");
    assert_eq!(access.get(&id).unwrap()["status"], "completed");
    finish.send(Err("late worker error".into())).unwrap();
    tokio::task::yield_now().await;
    assert_eq!(access.result(&id).await.unwrap().unwrap(), value);
}

#[tokio::test]
async fn committing_twice_cannot_repeat_host_side_effect() {
    let registry = Registry::default();
    let (id, progress) = held_progress(&registry).await;
    let called = AtomicU64::new(0);
    progress
        .commit_success(json!({"ok":true}), || {
            called.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .unwrap();
    assert!(progress
        .commit_success(json!({"ok":true}), || {
            called.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .is_err());
    assert_eq!(called.load(Ordering::SeqCst), 1);
    assert_eq!(registry.access().get(&id).unwrap()["status"], "completed");
}

#[tokio::test]
async fn failed_commit_callback_commits_failure_once() {
    let registry = Registry::default();
    let (id, progress, finish) = staged_progress(&registry).await;
    let result = progress.commit_success(json!({"ok":true}), || {
        Err("managed state unavailable".into())
    });
    assert_eq!(result, Err("managed state unavailable".into()));
    assert_eq!(registry.access().result(&id).await.unwrap(), result);
    assert_eq!(registry.access().get(&id).unwrap()["status"], "failed");
    assert!(registry
        .access()
        .cancel(&id)
        .unwrap_err()
        .contains("failed"));
    assert!(progress
        .commit_success(Value::Null, || panic!("must not run twice"))
        .is_err());
    finish.send(Ok(json!({"late":true}))).unwrap();
    tokio::task::yield_now().await;
    assert_eq!(
        registry.access().result(&id).await.unwrap(),
        Err("managed state unavailable".into())
    );
}

#[tokio::test]
async fn expired_and_closed_owners_never_run_commit_action() {
    let clock = TestClock::new();
    let registry = Registry::with_clock(clock.clone());
    let (id, progress) = held_progress(&registry).await;
    clock.advance(DEFAULT_TTL_MS);
    assert!(progress
        .commit_success(Value::Null, || panic!("expired action must not run"))
        .is_err());
    assert!(registry.access().get(&id).is_err());
    let registry = Registry::default();
    let (_, progress) = held_progress(&registry).await;
    let access = registry.access();
    drop(registry);
    assert!(progress
        .commit_success(Value::Null, || panic!("closed action must not run"))
        .unwrap_err()
        .contains("closed"));
    drop(access);
    assert!(progress
        .commit_success(Value::Null, || panic!("gone action must not run"))
        .unwrap_err()
        .contains("closed"));
}

#[tokio::test]
async fn oversize_success_is_rejected_before_commit_action() {
    let registry = Registry::default();
    let (id, progress) = held_progress(&registry).await;
    let result = progress.commit_success(json!("x".repeat(MAX_RESULT_BYTES)), || {
        panic!("oversize action must not run")
    });
    assert!(result.unwrap_err().contains("1 MiB"));
    assert_eq!(registry.access().get(&id).unwrap()["status"], "working");
    registry.access().cancel(&id).unwrap();
}

#[tokio::test]
async fn owner_drop_still_aborts_worker_after_early_commit() {
    let registry = Registry::default();
    let flag = Arc::new(AtomicBool::new(false));
    let guard = Dropped(Arc::clone(&flag));
    let (send, receive) = oneshot::channel();
    let id = task_id_from(
        &registry
            .start(None, Duration::from_secs(30), move |progress| async move {
                let _guard = guard;
                let _ = send.send(progress);
                std::future::pending().await
            })
            .unwrap(),
    );
    let progress = receive.await.unwrap();
    progress
        .commit_success(json!({"ready":true}), || Ok(()))
        .unwrap();
    assert_eq!(registry.access().get(&id).unwrap()["status"], "completed");
    assert!(!flag.load(Ordering::SeqCst));
    drop(registry);
    observed_drop(&flag).await;
}

#[tokio::test]
async fn cancel_racing_commit_waits_for_same_lock_and_observes_completed() {
    let registry = Registry::default();
    let (id, progress) = held_progress(&registry).await;
    let access = registry.access();
    let (entered, observing) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel();
    let committing = std::thread::spawn(move || {
        progress.commit_success(json!({"registered":true}), || {
            entered.send(()).unwrap();
            released.recv().unwrap();
            Ok(())
        })
    });
    observing.recv().unwrap();
    let (started, cancel_started) = std::sync::mpsc::channel();
    let canceling = std::thread::spawn(move || {
        started.send(()).unwrap();
        access.cancel(&id)
    });
    cancel_started.recv().unwrap();
    release.send(()).unwrap();
    assert_eq!(
        committing.join().unwrap().unwrap(),
        json!({"registered":true})
    );
    assert!(canceling.join().unwrap().unwrap_err().contains("completed"));
}

#[tokio::test]
async fn rpc_get_list_cancel_and_invalid_calls_use_protocol_shapes() {
    let registry = Registry::default();
    let id = pending(&registry);
    let access = registry.access();
    assert!(access
        .rpc(&json!({"id":1,"method":"ping"}), format_tool)
        .await
        .is_none());
    assert!(access
        .rpc(
            &json!({"method":"tasks/get","params":{"taskId":id}}),
            format_tool
        )
        .await
        .is_none());
    assert!(access.rpc(&json!({"id":1}), format_tool).await.is_none());
    let get = access.rpc(&json!({"id":2,"method":"tasks/get","params":{"taskId":id,"_meta":{RELATED_TASK:{"taskId":"wrong"}}}}), format_tool).await.unwrap();
    assert_eq!(get["result"]["taskId"], id);
    assert!(get["result"].get("_meta").is_none());
    let list = access
        .rpc(&json!({"id":3,"method":"tasks/list"}), format_tool)
        .await
        .unwrap();
    assert_eq!(list["result"]["tasks"].as_array().unwrap().len(), 1);
    let bad = access
        .rpc(
            &json!({"id":4,"method":"tasks/list","params":{"cursor":false}}),
            format_tool,
        )
        .await
        .unwrap();
    assert_eq!(bad["error"]["code"], -32602);
    let bad = access
        .rpc(
            &json!({"id":5,"method":"tasks/get","params":{"taskId":42}}),
            format_tool,
        )
        .await
        .unwrap();
    assert_eq!(bad["error"]["code"], -32602);
    let cancel = access
        .rpc(
            &json!({"id":6,"method":"tasks/cancel","params":{"taskId":id}}),
            format_tool,
        )
        .await
        .unwrap();
    assert_eq!(cancel["result"]["status"], "cancelled");
    let again = access
        .rpc(
            &json!({"id":7,"method":"tasks/cancel","params":{"taskId":id}}),
            format_tool,
        )
        .await
        .unwrap();
    assert_eq!(again["error"]["code"], -32602);
}

#[tokio::test]
async fn rpc_result_uses_policy_formatter_and_related_task_metadata() {
    let registry = Registry::default();
    let id = task_id_from(
        &registry
            .start(None, Duration::from_secs(1), |_| async {
                Ok(json!({"secret":"private"}))
            })
            .unwrap(),
    );
    let access = registry.access();
    let request = json!({"id":8,"method":"tasks/result","params":{"taskId":id}});
    let called = AtomicBool::new(false);
    let result = access
        .rpc(&request, |outcome| {
            called.store(true, Ordering::SeqCst);
            assert_eq!(outcome.unwrap(), json!({"secret":"private"}));
            Ok(json!({"content":[{"type":"text","text":"redacted"}],"_meta":{"kept":true}}))
        })
        .await
        .unwrap();
    assert!(called.load(Ordering::SeqCst));
    assert_eq!(result["result"]["_meta"][RELATED_TASK]["taskId"], id);
    assert_eq!(result["result"]["_meta"]["kept"], true);
    assert!(!result.to_string().contains("private"));
    let rejected = access
        .rpc(&request, |_| Err("policy rejected result".into()))
        .await
        .unwrap();
    assert_eq!(rejected["error"]["message"], "policy rejected result");
    assert_eq!(rejected["error"]["code"], -32603);
    let wrong_shape = access.rpc(&request, |_| Ok(Value::Null)).await.unwrap();
    assert!(wrong_shape["error"]["message"]
        .as_str()
        .unwrap()
        .contains("object"));
    assert_eq!(wrong_shape["error"]["code"], -32603);
    let wrong_meta = access
        .rpc(&request, |_| Ok(json!({"_meta":false})))
        .await
        .unwrap();
    assert!(wrong_meta["error"]["message"]
        .as_str()
        .unwrap()
        .contains("metadata"));
    assert_eq!(wrong_meta["error"]["code"], -32603);
    let missing = access
        .rpc(&json!({"id":9,"method":"tasks/result"}), format_tool)
        .await
        .unwrap();
    assert_eq!(missing["error"]["code"], -32602);
}

#[tokio::test]
async fn rpc_failed_result_creates_metadata_and_preserves_tool_failure() {
    let registry = Registry::default();
    let id = task_id_from(
        &registry
            .start(None, Duration::from_secs(1), |_| async {
                Err("download failed".into())
            })
            .unwrap(),
    );
    let response = registry
        .access()
        .rpc(
            &json!({"id":10,"method":"tasks/result","params":{"taskId":id}}),
            format_tool,
        )
        .await
        .unwrap();
    assert_eq!(response["result"]["isError"], true);
    assert_eq!(response["result"]["content"][0]["text"], "download failed");
    assert_eq!(response["result"]["_meta"][RELATED_TASK]["taskId"], id);
}

#[test]
fn poisoned_store_recovers_without_losing_owner_cleanup() {
    let registry = Registry::default();
    let shared = Arc::clone(&registry.shared);
    let joined = std::thread::spawn(move || {
        let _guard = shared.store.lock().unwrap();
        panic!("poison fixture");
    })
    .join();
    assert!(joined.is_err());
    assert!(registry.access().list(None).unwrap()["tasks"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn result_ttl_includes_queued_time_and_expires_without_another_control_call() {
    let registry = Registry::default();
    let dropped = Arc::new(AtomicBool::new(false));
    let owned = Dropped(Arc::clone(&dropped));
    let id = task_id_from(
        &registry
            .start(Some(1_000), Duration::from_secs(30), move |_| async move {
                let _owned = owned;
                std::future::pending().await
            })
            .unwrap(),
    );
    // Queue time counts toward TTL, before the worker starts its execution timer.
    std::thread::sleep(Duration::from_millis(40));
    let error = registry.access().result(&id).await.unwrap_err();
    assert!(error.contains("expired"), "{error}");
    observed_drop(&dropped).await;
    assert!(!registry.access().owns(&id));
    assert!(registry.access().list(None).unwrap()["tasks"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn a_finishing_worker_can_retire_its_last_owner_without_reviving_task_state() {
    let registry = Arc::new(Registry::default());
    let weak_state = Arc::downgrade(&registry.shared);
    let worker_owner = Arc::clone(&registry);
    let dropped = Arc::new(AtomicBool::new(false));
    let owned = Dropped(Arc::clone(&dropped));
    let (finished, observed) = oneshot::channel();
    let created = registry
        .start(None, Duration::from_secs(1), move |_| async move {
            let _owned = owned;
            drop(worker_owner);
            let _ = finished.send(());
            Ok(json!({"work":"finished"}))
        })
        .unwrap();
    assert_eq!(created["task"]["status"], "working");
    drop(registry);
    observed.await.unwrap();
    assert!(dropped.load(Ordering::SeqCst));
    assert!(
        weak_state.upgrade().is_none(),
        "terminal work must not retain a closed owner"
    );
}
