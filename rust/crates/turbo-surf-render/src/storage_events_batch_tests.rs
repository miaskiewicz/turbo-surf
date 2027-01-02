use super::*;
use std::cell::Cell;
fn mutation() -> Mutation {
    Mutation {
        key: Some(vec![1]),
        old: None,
        new: Some(vec![2]),
        url: "https://storage.test/".into(),
    }
}
#[test]
fn batch_without_local_queue_can_commit_and_failure_never_publishes_to_peers() {
    let mut state = OpState::new(None);
    let backing = Cell::new(7);
    let wakes = commit_batch(&mut state, vec![], &[], 1, vec![], || {
        backing.set(8);
        Ok(())
    })
    .unwrap();
    assert_eq!(backing.get(), 8);
    assert!(wakes.is_empty());
    assert!(!state.has::<Queue>());
    let peer = Arc::new(std::sync::Mutex::new(Inbox::default()));
    let member = Arc::new(Membership {
        local: 1,
        session: 2,
        active: std::sync::atomic::AtomicBool::new(true),
    });
    peer.lock()
        .unwrap()
        .memberships
        .push(Arc::downgrade(&member));
    let result = commit_batch(
        &mut state,
        vec![],
        &[Arc::downgrade(&peer)],
        1,
        vec![mutation()],
        || Err(JsErrorBox::generic("precommit canceled")),
    );
    assert!(result.is_err());
    assert_eq!(backing.get(), 8);
    assert!(peer.lock().unwrap().areas.is_empty());
    assert_eq!(peer.lock().unwrap().bytes, 0);
}
#[test]
fn batch_excludes_own_inbox_and_does_not_charge_absent_local_recipients() {
    let mut state = OpState::new(None);
    let queue = Queue::default();
    let own = queue.inbox.clone();
    let member = Arc::new(Membership {
        local: 1,
        session: 2,
        active: std::sync::atomic::AtomicBool::new(true),
    });
    own.lock()
        .unwrap()
        .memberships
        .push(Arc::downgrade(&member));
    for area in 0..8192 {
        own.lock().unwrap().push(area);
    }
    state.put(queue);
    let backing = Cell::new(false);
    let wakes = commit_batch(
        &mut state,
        vec![],
        &[Arc::downgrade(&own)],
        1,
        vec![mutation(), mutation()],
        || {
            backing.set(true);
            Ok(())
        },
    )
    .unwrap();
    assert!(backing.get());
    assert!(wakes.is_empty());
    assert_eq!(own.lock().unwrap().areas.len(), 8192);
    assert!(state.borrow::<Queue>().tasks.is_empty());
    assert_eq!(state.borrow::<Queue>().bytes, 0);
}
