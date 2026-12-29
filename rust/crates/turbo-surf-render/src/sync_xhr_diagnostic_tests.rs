use super::*;
use crate::diagnostic_request::{DiagnosticProfileSelection, DiagnosticRequestSnapshot};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
fn seed(deadline: Instant) -> diagnostic::Seed {
    diagnostic::Seed::with_deadline(
        DiagnosticRequestSnapshot::new(
            BTreeMap::new(),
            BTreeMap::new(),
            DiagnosticProfileSelection::RegistryDefault,
            0.0,
        )
        .unwrap(),
        deadline,
    )
}
fn fence(deadline: Instant) -> DiagnosticFence {
    DiagnosticFence {
        deadline,
        canceled: Arc::new(AtomicBool::new(false)),
    }
}
#[tokio::test]
async fn document_fence_keeps_ready_result_and_original_absolute_deadline() {
    let deadline = Instant::now() + Duration::from_secs(1);
    let owner = seed(deadline);
    assert_eq!(owner.deadline(), deadline);
    assert_eq!(document_load(&owner, Box::pin(async { 7 })).await, Some(7));
    owner.budget().fail("first source failure");
    assert_eq!(document_load(&owner, Box::pin(async { 7 })).await, None);
    assert_eq!(owner.budget().check().unwrap_err(), "first source failure");
}
#[tokio::test]
async fn document_fence_rejects_expired_work_before_poll_and_pending_io_times_out() {
    let owner = seed(Instant::now());
    let polled = Arc::new(AtomicBool::new(false));
    let marker = polled.clone();
    assert_eq!(
        document_load(
            &owner,
            Box::pin(async move {
                marker.store(true, Ordering::Release);
                7
            })
        )
        .await,
        None
    );
    assert!(!polled.load(Ordering::Acquire));
    assert!(owner.budget().check().unwrap_err().contains("deadline"));
    let owner = seed(Instant::now() + Duration::from_millis(1));
    assert_eq!(
        document_load(&owner, Box::pin(std::future::pending::<usize>())).await,
        None
    );
    assert!(owner.budget().check().unwrap_err().contains("deadline"));
}
#[tokio::test]
async fn document_cancel_wakes_pending_io_and_ready_failure_wins_same_poll() {
    let owner = seed(Instant::now() + Duration::from_secs(1));
    let cancel = owner.clone();
    tokio::spawn(async move {
        tokio::task::yield_now().await;
        cancel.budget().cancel("owner canceled");
    });
    assert_eq!(
        document_load(&owner, Box::pin(std::future::pending::<usize>())).await,
        None
    );
    assert_eq!(owner.budget().check().unwrap_err(), "owner canceled");
    let owner = seed(Instant::now() + Duration::from_secs(1));
    let failure = owner.clone();
    assert_eq!(
        document_load(
            &owner,
            Box::pin(async move {
                failure.budget().fail("ready poll failure");
                7
            })
        )
        .await,
        None
    );
    assert_eq!(owner.budget().check().unwrap_err(), "ready poll failure");
}
#[tokio::test]
async fn classic_fence_keeps_ready_result_and_rejects_expired_work_before_poll() {
    let owner = fence(Instant::now() + Duration::from_secs(1));
    assert_eq!(classic_load(&owner, Box::pin(async { 7 })).await, Some(7));
    let owner = fence(Instant::now());
    let polled = Arc::new(AtomicBool::new(false));
    let marker = polled.clone();
    assert_eq!(
        classic_load(
            &owner,
            Box::pin(async move {
                marker.store(true, Ordering::Release);
                7
            })
        )
        .await,
        None
    );
    assert!(!polled.load(Ordering::Acquire));
}
#[tokio::test]
async fn classic_fence_polls_owned_flag_and_rejects_same_poll_cancel() {
    let owner = fence(Instant::now() + Duration::from_secs(1));
    let flag = owner.canceled.clone();
    tokio::spawn(async move {
        tokio::task::yield_now().await;
        flag.store(true, Ordering::Release);
    });
    assert_eq!(
        classic_load(&owner, Box::pin(std::future::pending::<usize>())).await,
        None
    );
    let owner = fence(Instant::now() + Duration::from_secs(1));
    let flag = owner.canceled.clone();
    assert_eq!(
        classic_load(
            &owner,
            Box::pin(async move {
                flag.store(true, Ordering::Release);
                7
            })
        )
        .await,
        None
    );
}
#[tokio::test]
async fn classic_fence_times_out_pending_io_without_waiting_normal_sixty_seconds() {
    let owner = fence(Instant::now() + Duration::from_millis(1));
    assert_eq!(
        classic_load(&owner, Box::pin(std::future::pending::<usize>())).await,
        None
    );
    assert!(owner.stopped());
}

#[tokio::test]
async fn production_guard_progresses_with_exhausted_outer_budget_and_restores_it() {
    use std::future::Future;
    use std::task::Poll;
    let mut timer = Box::pin(tokio::time::sleep_until(
        tokio::time::Instant::now() - Duration::from_secs(1),
    ));
    std::future::poll_fn(|cx| {
        assert!(timer.as_mut().poll(cx).is_ready());
        for _ in 0..1024 {
            match tokio::task::coop::poll_proceed(cx) {
                Poll::Ready(progress) => progress.made_progress(),
                Poll::Pending => break,
            }
        }
        assert!(
            !tokio::task::coop::has_budget_remaining(),
            "test needs an exhausted outer Tokio poll"
        );
        let owner = seed(Instant::now() + Duration::from_secs(60));
        let legacy = fence(owner.deadline());
        for document in [true, false] {
            let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
            sender.try_send(7u8).unwrap();
            let load = Box::pin(async move { receiver.recv().await.unwrap() });
            let mut plain: std::pin::Pin<Box<dyn Future<Output = Option<u8>> + '_>> = if document {
                Box::pin(document_load(&owner, load))
            } else {
                Box::pin(classic_load(&legacy, load))
            };
            assert!(
                plain.as_mut().poll(cx).is_pending(),
                "unwrapped guard must show the real cooperative stall"
            );
            drop(plain);
            let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
            sender.try_send(7u8).unwrap();
            let load = Box::pin(async move { receiver.recv().await.unwrap() });
            let guarded: std::pin::Pin<Box<dyn Future<Output = Option<u8>> + '_>> = if document {
                Box::pin(document_load(&owner, load))
            } else {
                Box::pin(classic_load(&legacy, load))
            };
            let mut production = Box::pin(diagnostic_future(guarded));
            assert_eq!(production.as_mut().poll(cx), Poll::Ready(Some(7)));
            assert!(
                !tokio::task::coop::has_budget_remaining(),
                "production wrapper must restore the depleted outer budget"
            );
        }
        assert!(
            timer.as_mut().poll(cx).is_pending(),
            "even an elapsed timer stalls without credit"
        );
        let mut production_timer = Box::pin(diagnostic_future(timer.as_mut()));
        assert_eq!(production_timer.as_mut().poll(cx), Poll::Ready(()));
        assert!(!tokio::task::coop::has_budget_remaining());
        Poll::Ready(())
    })
    .await;
}
