use super::*;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
type Shared = Arc<Mutex<Inbox>>;
fn member(inbox: &Shared, area: u32) -> Arc<Membership> {
    let member = Arc::new(Membership {
        local: area,
        session: area + 100,
        active: AtomicBool::new(true),
    });
    let mut queue = inbox.lock().unwrap();
    queue.register().unwrap();
    queue.memberships.push(Arc::downgrade(&member));
    member
}
fn mutation(key: u16) -> Arc<Mutation> {
    Arc::new(Mutation {
        key: Some(vec![key]),
        old: None,
        new: Some(vec![key + 1]),
        url: "source".into(),
    })
}
fn contents(inbox: &Shared) -> (Vec<Notice>, usize) {
    let queue = inbox.lock().unwrap();
    (queue.areas.iter().cloned().collect(), queue.bytes)
}
#[test]
fn batch_delivery_deduplicates_peers_keeps_order_and_filters_owner_and_retired() {
    let peer = Shared::default();
    let own = Shared::default();
    let unrelated = Shared::default();
    let retired = Shared::default();
    let _members = [
        member(&peer, 7),
        member(&peer, 7),
        member(&own, 7),
        member(&unrelated, 8),
    ];
    let retired_member = member(&retired, 7);
    retired_member.active.store(false, Ordering::Release);
    let dead = {
        let queue = Shared::default();
        Arc::downgrade(&queue)
    };
    let subscribers = [
        Arc::downgrade(&peer),
        Arc::downgrade(&peer),
        Arc::downgrade(&own),
        Arc::downgrade(&unrelated),
        Arc::downgrade(&retired),
        dead,
    ];
    let mutations = [mutation(10), mutation(20)];
    let backing = Cell::new(0);
    let wake =
        broadcast_batch_commit::<InboxError>(&subscribers, Some(&own), 7, &mutations, || {
            backing.set(2);
            Ok(())
        })
        .unwrap();
    assert_eq!(backing.get(), 2);
    assert!(wake.is_empty());
    let (notices, bytes) = contents(&peer);
    assert_eq!(notices.len(), 2);
    assert_eq!(
        bytes,
        mutations.iter().map(|m| payload_bytes(m)).sum::<usize>()
    );
    for (notice, payload) in notices.iter().zip(&mutations) {
        assert_eq!((notice.area, notice.registration), (7, 2));
        assert!(Arc::ptr_eq(notice.mutation.as_ref().unwrap(), payload));
    }
    for queue in [&own, &unrelated, &retired] {
        assert_eq!(contents(queue), (vec![], 0));
    }
    peer.lock().unwrap().pop();
    peer.lock().unwrap().pop();
    assert_eq!(contents(&peer), (vec![], 0));
}
#[test]
fn batch_event_overflow_preserves_all_peers_and_backing_then_exact_fit_succeeds() {
    let first = Shared::default();
    let full = Shared::default();
    let _members = [member(&first, 7), member(&full, 7)];
    for index in 0..8191 {
        full.lock().unwrap().push(index);
    }
    let subscribers = [Arc::downgrade(&first), Arc::downgrade(&full)];
    let mutations = [mutation(1), mutation(2)];
    let before = contents(&full);
    let backing = Cell::new(17);
    let result = broadcast_batch_commit::<InboxError>(&subscribers, None, 7, &mutations, || {
        backing.set(18);
        Ok(())
    });
    assert!(matches!(result, Err(InboxError::Budget)));
    assert_eq!(backing.get(), 17);
    assert_eq!(contents(&full), before);
    assert_eq!(contents(&first), (vec![], 0));
    full.lock().unwrap().pop();
    broadcast_batch_commit::<InboxError>(&subscribers, None, 7, &mutations, || {
        backing.set(18);
        Ok(())
    })
    .unwrap();
    assert_eq!(backing.get(), 18);
    assert_eq!(full.lock().unwrap().areas.len(), 8192);
    assert_eq!(first.lock().unwrap().areas.len(), 2);
}
#[test]
fn batch_bytes_are_aggregated_before_publish() {
    let peer = Shared::default();
    let _member = member(&peer, 7);
    let mutations = [mutation(1), mutation(2)];
    let payload = mutations.iter().map(|m| payload_bytes(m)).sum::<usize>();
    let seed = Arc::new(Mutation {
        key: None,
        old: None,
        new: None,
        url: "x".repeat(64 * 1024 * 1024 - payload + 1),
    });
    peer.lock().unwrap().push_mutation(7, seed);
    let before = contents(&peer);
    let backing = Cell::new(false);
    let result =
        broadcast_batch_commit::<InboxError>(&[Arc::downgrade(&peer)], None, 7, &mutations, || {
            backing.set(true);
            Ok(())
        });
    assert!(matches!(result, Err(InboxError::Budget)));
    assert!(!backing.get());
    assert_eq!(contents(&peer), before);
    drop(before);
    peer.lock().unwrap().pop();
    let exact = Arc::new(Mutation {
        key: None,
        old: None,
        new: None,
        url: "x".repeat(64 * 1024 * 1024 - payload),
    });
    peer.lock().unwrap().push_mutation(7, exact);
    broadcast_batch_commit::<InboxError>(&[Arc::downgrade(&peer)], None, 7, &mutations, || {
        backing.set(true);
        Ok(())
    })
    .unwrap();
    assert!(backing.get());
    assert_eq!(peer.lock().unwrap().bytes, 64 * 1024 * 1024);
}
#[test]
fn batch_recipient_budget_rejects_before_apply_and_empty_batch_can_commit() {
    let peer = Shared::default();
    let members = (0..8193).map(|_| member(&peer, 7)).collect::<Vec<_>>();
    let backing = Cell::new(false);
    let result = broadcast_batch_commit::<InboxError>(
        &[Arc::downgrade(&peer)],
        None,
        7,
        &[mutation(1)],
        || {
            backing.set(true);
            Ok(())
        },
    );
    assert!(matches!(result, Err(InboxError::Budget)));
    assert!(!backing.get());
    assert_eq!(contents(&peer), (vec![], 0));
    drop(members);
    broadcast_batch_commit::<InboxError>(&[Arc::downgrade(&peer)], None, 7, &[], || {
        backing.set(true);
        Ok(())
    })
    .unwrap();
    assert!(backing.get());
    assert_eq!(contents(&peer), (vec![], 0));
}
#[test]
fn batch_poisoned_peer_never_commits_and_releases_other_peer_locks() {
    let peer = Shared::default();
    let poisoned = Shared::default();
    let _member = member(&peer, 7);
    let poisoned_copy = poisoned.clone();
    assert!(std::thread::spawn(move || {
        let _guard = poisoned_copy.lock().unwrap();
        panic!("poison storage inbox");
    })
    .join()
    .is_err());
    let backing = Cell::new(false);
    let result = broadcast_batch_commit::<InboxError>(
        &[Arc::downgrade(&peer), Arc::downgrade(&poisoned)],
        None,
        7,
        &[mutation(1)],
        || {
            backing.set(true);
            Ok(())
        },
    );
    assert!(matches!(result, Err(InboxError::Unavailable)));
    assert!(!backing.get());
    assert!(peer.try_lock().is_ok());
    assert_eq!(contents(&peer), (vec![], 0));
}
struct Wake(AtomicUsize);
impl std::task::Wake for Wake {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}
#[test]
fn canceled_apply_preserves_waiter_and_backing_then_success_returns_one_wake() {
    let peer = Shared::default();
    let _member = member(&peer, 7);
    let waiter = Waiter::new(peer.clone());
    let wake = Arc::new(Wake(AtomicUsize::new(0)));
    let waker = std::task::Waker::from(wake.clone());
    waiter.register(&std::task::Context::from_waker(&waker));
    let backing = Cell::new(3);
    let canceled = AtomicBool::new(true);
    let subscribers = [Arc::downgrade(&peer)];
    let mutations = [mutation(1)];
    let result = broadcast_batch_commit::<InboxError>(&subscribers, None, 7, &mutations, || {
        if canceled.load(Ordering::Acquire) {
            return Err(InboxError::Unavailable);
        }
        backing.set(4);
        Ok(())
    });
    assert!(matches!(result, Err(InboxError::Unavailable)));
    assert_eq!(backing.get(), 3);
    assert_eq!(contents(&peer), (vec![], 0));
    assert!(peer.lock().unwrap().waiter.is_some());
    canceled.store(false, Ordering::Release);
    let wakes = broadcast_batch_commit::<InboxError>(&subscribers, None, 7, &mutations, || {
        backing.set(4);
        Ok(())
    })
    .unwrap();
    assert_eq!(backing.get(), 4);
    assert_eq!(wakes.len(), 1);
    assert_eq!(wake.0.load(Ordering::SeqCst), 0);
    assert!(peer.lock().unwrap().waiter.is_none());
    for waker in wakes {
        waker.wake();
    }
    assert_eq!(wake.0.load(Ordering::SeqCst), 1);
}
