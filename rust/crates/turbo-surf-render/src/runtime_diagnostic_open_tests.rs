use super::*;
use crate::diagnostic_budget::DiagnosticBudget;
#[tokio::test]
async fn ready_open_error_preserves_first_fatal_in_the_same_poll() {
    let budget = DiagnosticBudget::new();
    let during_open = budget.clone();
    let opening = Box::pin(async move {
        during_open.fail("first native source failure");
        Err::<(), String>("generic opening interruption".into())
    });
    let error = await_open(
        &budget,
        std::time::Instant::now() + std::time::Duration::from_secs(1),
        opening,
    )
    .await
    .unwrap_err();
    assert_eq!(error, "first native source failure");
}
#[tokio::test]
async fn ordinary_ready_result_and_open_error_are_preserved() {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    assert_eq!(
        await_open(
            &DiagnosticBudget::new(),
            deadline,
            Box::pin(async { Ok(7) })
        )
        .await
        .unwrap(),
        7
    );
    assert_eq!(
        await_open(
            &DiagnosticBudget::new(),
            deadline,
            Box::pin(async { Err::<(), String>("open error".into()) })
        )
        .await
        .unwrap_err(),
        "open error"
    );
}
#[tokio::test]
async fn expired_open_never_polls_and_pending_deadline_sets_fatal() {
    let budget = DiagnosticBudget::new();
    let polled = Arc::new(AtomicBool::new(false));
    let marker = polled.clone();
    let opening = Box::pin(async move {
        marker.store(true, Ordering::Release);
        Ok(())
    });
    assert!(await_open(&budget, std::time::Instant::now(), opening)
        .await
        .unwrap_err()
        .contains("deadline"));
    assert!(!polled.load(Ordering::Acquire));
    let budget = DiagnosticBudget::new();
    assert!(await_open(
        &budget,
        std::time::Instant::now() + std::time::Duration::from_millis(1),
        Box::pin(std::future::pending::<Result<(), String>>())
    )
    .await
    .unwrap_err()
    .contains("deadline"));
    assert!(budget.is_cancelled());
}
#[tokio::test]
async fn owner_cancel_wakes_pending_open_and_existing_fatal_wins() {
    let budget = DiagnosticBudget::new();
    let signal = budget.clone();
    tokio::spawn(async move {
        tokio::task::yield_now().await;
        signal.cancel("owner gone");
    });
    assert_eq!(
        await_open(
            &budget,
            std::time::Instant::now() + std::time::Duration::from_secs(1),
            Box::pin(std::future::pending::<Result<(), String>>())
        )
        .await
        .unwrap_err(),
        "owner gone"
    );
    assert_eq!(
        await_open(
            &budget,
            std::time::Instant::now() + std::time::Duration::from_secs(1),
            Box::pin(async { Ok(()) })
        )
        .await
        .unwrap_err(),
        "owner gone"
    );
}
