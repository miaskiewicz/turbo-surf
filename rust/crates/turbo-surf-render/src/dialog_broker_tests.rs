use super::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use std::time::Duration;

fn request(owner: &str) -> DialogRequest {
    DialogRequest {
        id: 0,
        owner: owner.into(),
        primary: owner == "root",
        kind: DialogKind::Prompt,
        message: "message".encode_utf16().collect(),
        default_value: "initial".encode_utf16().collect(),
    }
}
#[test]
fn primary_listener_is_available_before_first_script_but_does_not_leak_to_children() {
    let broker = DialogBroker::default();
    broker.configure_primary(true).unwrap();
    let (event, done) = waiting(&broker, "root");
    broker
        .respond("root", event.id, DialogReply::dismissed())
        .unwrap();
    assert!(done.recv_timeout(Duration::from_secs(1)).unwrap().is_ok());
    let child = broker
        .request(
            request("child"),
            Instant::now(),
            || false,
            |_| panic!("opener Page listener must not enable child dialogs"),
        )
        .unwrap();
    assert_eq!(child, DialogReply::dismissed());
}
#[test]
fn context_listener_is_inherited_by_future_child_targets() {
    let broker = DialogBroker::default();
    broker.configure_context(true).unwrap();
    let (event, done) = waiting(&broker, "child");
    broker
        .respond("child", event.id, DialogReply::dismissed())
        .unwrap();
    assert!(done.recv_timeout(Duration::from_secs(1)).unwrap().is_ok());
    broker.configure_context(false).unwrap();
    assert_eq!(
        broker
            .request(
                request("later-child"),
                Instant::now(),
                || false,
                |_| panic!("removed context listener must not enable a later child")
            )
            .unwrap(),
        DialogReply::dismissed()
    );
}
#[test]
fn a_prepublication_primary_reply_cannot_answer_a_child_request() {
    let broker = DialogBroker::default();
    broker.configure_context(true).unwrap();
    let (event, done) = waiting(&broker, "child");
    assert!(broker
        .respond_primary(event.id, DialogReply::dismissed())
        .is_err());
    assert_eq!(done.try_recv(), Err(mpsc::TryRecvError::Empty));
    broker
        .respond("child", event.id, DialogReply::dismissed())
        .unwrap();
    assert!(done.recv_timeout(Duration::from_secs(1)).unwrap().is_ok());
}
#[test]
fn cancelling_initial_root_releases_its_dialog_and_preserves_child_policy() {
    let broker = DialogBroker::default();
    broker.configure_context(true).unwrap();
    let (_, done) = waiting(&broker, "root");
    broker.cancel_primary();
    assert!(done.recv_timeout(Duration::from_secs(1)).unwrap().is_err());
    assert!(broker
        .request(request("root"), Instant::now(), || false, |_| {})
        .is_err());
    let (event, child) = waiting(&broker, "child");
    broker
        .respond("child", event.id, DialogReply::dismissed())
        .unwrap();
    assert!(child.recv_timeout(Duration::from_secs(1)).unwrap().is_ok());
}
fn waiting(
    broker: &DialogBroker,
    owner: &str,
) -> (DialogRequest, mpsc::Receiver<Result<DialogReply, String>>) {
    let broker = broker.clone();
    let request = request(owner);
    let (events, event_rx) = mpsc::channel();
    let (done, done_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = broker.request(
            request,
            Instant::now() + Duration::from_secs(1),
            || false,
            |event| events.send(event).unwrap(),
        );
        done.send(result).unwrap();
    });
    (
        event_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("native dialog must reach host"),
        done_rx,
    )
}
#[test]
fn no_listener_dismisses_without_publishing_or_blocking() {
    let broker = DialogBroker::default();
    let reply = broker
        .request(
            request("root"),
            Instant::now(),
            || false,
            |_| panic!("no-listener dialog must auto-dismiss"),
        )
        .unwrap();
    assert_eq!(reply, DialogReply::dismissed());
}
#[test]
fn host_reply_resumes_exact_pending_dialog_once() {
    let broker = DialogBroker::default();
    broker.configure("root", true).unwrap();
    let (event, done) = waiting(&broker, "root");
    assert_eq!(event.kind, DialogKind::Prompt);
    assert_eq!(event.message, "message".encode_utf16().collect::<Vec<_>>());
    assert_eq!(
        event.default_value,
        "initial".encode_utf16().collect::<Vec<_>>()
    );
    assert_eq!(done.try_recv(), Err(mpsc::TryRecvError::Empty));
    let reply = DialogReply {
        accepted: true,
        prompt_text: Some("accepted-value".encode_utf16().collect()),
    };
    broker.respond("root", event.id, reply.clone()).unwrap();
    assert_eq!(
        done.recv_timeout(Duration::from_secs(1)).unwrap().unwrap(),
        reply
    );
    assert!(broker
        .respond("root", event.id, DialogReply::dismissed())
        .is_err());
}
#[test]
fn another_target_cannot_answer_the_dialog() {
    let broker = DialogBroker::default();
    broker.configure("child", true).unwrap();
    let (event, done) = waiting(&broker, "child");
    assert!(broker
        .respond("root", event.id, DialogReply::dismissed())
        .is_err());
    assert_eq!(done.try_recv(), Err(mpsc::TryRecvError::Empty));
    broker
        .respond("child", event.id, DialogReply::dismissed())
        .unwrap();
    assert_eq!(
        done.recv_timeout(Duration::from_secs(1)).unwrap().unwrap(),
        DialogReply::dismissed()
    );
}
#[test]
fn retiring_one_target_wakes_only_its_dialog() {
    let broker = DialogBroker::default();
    broker.configure("child", true).unwrap();
    broker.configure("other", true).unwrap();
    let (_, child) = waiting(&broker, "child");
    let (other_event, other) = waiting(&broker, "other");
    broker.cancel_owner("child");
    assert!(child
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
        .unwrap_err()
        .contains("closed"));
    assert_eq!(other.try_recv(), Err(mpsc::TryRecvError::Empty));
    broker
        .respond("other", other_event.id, DialogReply::dismissed())
        .unwrap();
    assert!(other.recv_timeout(Duration::from_secs(1)).unwrap().is_ok());
}
#[test]
fn closing_the_actor_wakes_every_dialog_and_rejects_new_ones() {
    let broker = DialogBroker::default();
    broker.configure("root", true).unwrap();
    let (_, done) = waiting(&broker, "root");
    broker.close();
    assert!(done.recv_timeout(Duration::from_secs(1)).unwrap().is_err());
    assert!(broker
        .request(request("root"), Instant::now(), || false, |_| {})
        .is_err());
}
#[test]
fn deadline_and_execution_cancellation_remove_pending_replies() {
    let broker = DialogBroker::default();
    broker.configure("root", true).unwrap();
    let mut event = None;
    let result = broker.request(
        request("root"),
        Instant::now() + Duration::from_millis(5),
        || false,
        |request| event = Some(request),
    );
    assert!(result.unwrap_err().contains("timeout"));
    assert!(broker
        .respond("root", event.unwrap().id, DialogReply::dismissed())
        .is_err());
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancel = cancelled.clone();
    let result = broker.request(
        request("root"),
        Instant::now() + Duration::from_secs(1),
        || cancelled.load(Ordering::Acquire),
        |_| {
            cancel.store(true, Ordering::Release);
        },
    );
    assert!(result.unwrap_err().contains("cancelled"));
}

#[test]
fn unhandled_beforeunload_auto_accepts_and_other_dialogs_still_dismiss() {
    let broker = DialogBroker::default();
    for kind in [
        DialogKind::Alert,
        DialogKind::Confirm,
        DialogKind::Prompt,
        DialogKind::BeforeUnload,
    ] {
        let accepted = kind == DialogKind::BeforeUnload;
        let mut current = request("root");
        current.kind = kind;
        let reply = broker
            .request(
                current,
                None,
                || false,
                |_| panic!("auto reply must not publish"),
            )
            .unwrap();
        assert_eq!(reply.accepted, accepted);
        assert_eq!(reply.prompt_text, None);
    }
}

#[test]
fn host_reply_racing_the_real_deadline_always_releases_one_pending_request() {
    for _ in 0..16 {
        let broker = DialogBroker::default();
        broker.configure("root", true).unwrap();
        let deadline = Instant::now() + Duration::from_millis(5);
        let waiting = broker.clone();
        let (published, event) = mpsc::channel();
        let (completed, result) = mpsc::channel();
        let waiter = std::thread::spawn(move || {
            let reply = waiting.request(
                request("root"),
                deadline,
                || false,
                |request| published.send(request.id).unwrap(),
            );
            completed.send(reply).unwrap();
        });
        let id = event.recv_timeout(Duration::from_secs(1)).unwrap();
        let answering = broker.clone();
        let responder = std::thread::spawn(move || {
            std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
            answering.respond(
                "root",
                id,
                DialogReply {
                    accepted: true,
                    prompt_text: Some(vec![0x61]),
                },
            )
        });
        let reply = result
            .recv_timeout(Duration::from_secs(1))
            .expect("reply/deadline race must wake the native waiter");
        let response = responder.join().unwrap();
        waiter.join().unwrap();
        match reply {
            Ok(reply) => {
                assert_eq!(
                    reply,
                    DialogReply {
                        accepted: true,
                        prompt_text: Some(vec![0x61])
                    }
                );
                assert!(response.is_ok());
            }
            Err(error) => assert!(error.contains("timeout"), "{error}"),
        }
        assert!(broker.pending_requests().unwrap().is_empty());
        assert!(broker
            .respond("root", id, DialogReply::dismissed())
            .is_err());
    }
}
