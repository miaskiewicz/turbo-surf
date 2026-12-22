//! One host atomic shared by entry watchdogs; no V8 value leaves the owner.
use super::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
pub(super) struct Signal(pub(super) Arc<AtomicBool>);
pub(super) fn install_initial(rt: &mut JsRuntime, flag: Option<Arc<AtomicBool>>) {
    if let Some(flag) = flag {
        input_runs::install_cancel_flag(rt, flag);
    }
}

pub(super) fn signal(isolate: &v8::Isolate) -> Option<Arc<AtomicBool>> {
    isolate.get_slot::<Signal>().map(|signal| signal.0.clone())
}
pub(super) fn canceled(flag: &Option<Arc<AtomicBool>>) -> bool {
    flag.as_ref()
        .is_some_and(|flag| flag.load(Ordering::Acquire))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancellation_is_optional_and_monotonic_for_each_command() {
        assert!(!canceled(&None));
        let flag = Arc::new(AtomicBool::new(false));
        assert!(!canceled(&Some(flag.clone())));
        flag.store(true, Ordering::Release);
        assert!(canceled(&Some(flag)));
    }

    #[test]
    fn initial_cancel_stops_authored_runaway_in_fresh_process() {
        const NAME: &str =
            "runtime::host_cancel::tests::initial_cancel_stops_authored_runaway_in_fresh_process";
        const CHILD: &str = "TURBO_SURF_INITIAL_CANCEL_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", NAME, "--nocapture"])
                .env(CHILD, "1")
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                if child.try_wait().unwrap().is_some() {
                    let output = child.wait_with_output().unwrap();
                    assert!(
                        output.status.success(),
                        "native cancellation child: {}\nstdout:\n{}\nstderr:\n{}",
                        output.status,
                        String::from_utf8_lossy(&output.stdout),
                        String::from_utf8_lossy(&output.stderr)
                    );
                    return;
                }
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let output = child.wait_with_output().unwrap();
                    panic!("initial cancellation did not stop authored execution\nstdout:\n{}\nstderr:\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let flag = Arc::new(AtomicBool::new(false));
            let observed = flag.clone();
            let log = crate::NetworkEventLog::default();
            log.set_observer(Some(Arc::new(move |event| {
                if event["event"] == "console" {
                    observed.store(true, Ordering::Release);
                }
            })));
            let result = PageSession::open_with_document_response_and_auxiliary_services(
                "<script>console.log('cancel entered');while(true){}</script>",
                "https://cancel.test/",
                "",
                "",
                30000,
                "",
                ClientHints::default(),
                &[],
                BrowserStorage::default(),
                crate::DocumentResponseMetadata::default(),
                None,
                PageSessionOptions::default(),
                "",
                Some(log),
                AuxiliaryHostServices {
                    initial_cancel: Some(flag.clone()),
                    ..Default::default()
                },
            )
            .await;
            assert!(
                flag.load(Ordering::Acquire),
                "authored console callback must really enter"
            );
            if let Ok(mut page) = result {
                assert!(
                    page.hydration_diagnostics().budget_exceeded,
                    "cancellation must interrupt hydration"
                );
                assert!(Arc::ptr_eq(&signal(page.rt.v8_isolate()).unwrap(), &flag));
                let replacement = Arc::new(AtomicBool::new(false));
                page.set_command_cancel_flag(replacement.clone());
                assert!(Arc::ptr_eq(
                    &signal(page.rt.v8_isolate()).unwrap(),
                    &replacement
                ));
                page.close();
            }
        });
    }
}
