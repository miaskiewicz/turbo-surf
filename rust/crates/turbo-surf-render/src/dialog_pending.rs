//! Pending request metadata is host-owned and never enters a V8 actor queue.
use super::*;

impl DialogBroker {
    pub fn pending_requests(&self) -> Result<Vec<DialogRequest>, String> {
        let state = self.state()?;
        let units = state.pending.values().fold(0usize, |total, pending| {
            total.saturating_add(pending.text_units)
        });
        if units > 65536 {
            return Err("Pending dialog metadata exceeds 65536 UTF-16 units; cancel a dialog channel to release it".into());
        }
        Ok(state
            .pending
            .values()
            .map(|pending| {
                pending
                    .request
                    .as_ref()
                    .expect("metadata is admitted below the text limit")
                    .clone()
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn pending_metadata_is_nonconsuming_and_disappears_after_reply() {
        let broker = DialogBroker::default();
        broker.configure_context(true).unwrap();
        assert!(broker.pending_requests().unwrap().is_empty());
        let worker = broker.clone();
        let (sent, received) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            worker.request(
                DialogRequest {
                    id: 0,
                    owner: "owner".into(),
                    primary: false,
                    kind: DialogKind::Confirm,
                    message: vec![0xd800],
                    default_value: vec![],
                },
                Instant::now() + Duration::from_secs(2),
                || false,
                |request| sent.send(request).unwrap(),
            )
        });
        let request = received.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(broker.pending_requests().unwrap(), vec![request.clone()]);
        assert_eq!(broker.pending_requests().unwrap(), vec![request.clone()]);
        broker
            .respond("owner", request.id, DialogReply::dismissed())
            .unwrap();
        assert_eq!(thread.join().unwrap().unwrap(), DialogReply::dismissed());
        assert!(broker.pending_requests().unwrap().is_empty());
    }

    #[test]
    fn large_pending_metadata_rejects_before_copy_and_still_cancels() {
        let broker = DialogBroker::default();
        broker.configure_context(true).unwrap();
        for (message, defaults, accepted) in [(65535, 1, true), (65536, 1, false)] {
            let worker = broker.clone();
            let (sent, received) = std::sync::mpsc::channel();
            let thread = std::thread::spawn(move || {
                worker.request(
                    DialogRequest {
                        id: 0,
                        owner: "owner".into(),
                        primary: false,
                        kind: DialogKind::Prompt,
                        message: vec![0x61; message],
                        default_value: vec![0x62; defaults],
                    },
                    Instant::now() + Duration::from_secs(2),
                    || false,
                    |request| sent.send(request.id).unwrap(),
                )
            });
            let id = received.recv_timeout(Duration::from_secs(1)).unwrap();
            assert_eq!(broker.pending_requests().is_ok(), accepted);
            assert_eq!(
                broker.state().unwrap().pending[&id].request.is_some(),
                accepted
            );
            broker
                .respond("owner", id, DialogReply::dismissed())
                .unwrap();
            assert_eq!(thread.join().unwrap().unwrap(), DialogReply::dismissed());
        }
    }

    #[test]
    fn pending_metadata_reports_poisoned_broker() {
        let broker = DialogBroker::default();
        let poisoned = broker.clone();
        let _ = std::panic::catch_unwind(move || {
            let _guard = poisoned.0.lock().unwrap();
            panic!("poison test");
        });
        assert_eq!(
            broker.pending_requests().unwrap_err(),
            "Dialog broker poisoned"
        );
    }
}
