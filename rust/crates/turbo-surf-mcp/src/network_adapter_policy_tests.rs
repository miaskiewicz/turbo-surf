//! Real adapter guards reject before child spawn; tracker flags stay independent.
#![cfg(unix)]
use crate::Session;
use serde_json::json;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use turbo_surf_core::{
    network_access::NetworkAccess, network_policy, tracker_policy::TrackerConfig,
};

struct Script {
    directory: PathBuf,
}
impl Script {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let directory = PathBuf::from("/tmp").join(format!(
            "turbo-surf-adapter-policy-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&directory).unwrap();
        let fixture = Self { directory };
        std::fs::write(
            fixture.path(),
            "#!/bin/sh\nprintf started > \"$0.started\"\nexit 37\n",
        )
        .unwrap();
        fixture
    }
    fn path(&self) -> PathBuf {
        self.directory.join("setup.sh")
    }
    fn command(&self) -> String {
        format!("/bin/sh {}", self.path().display())
    }
    fn marker(&self) -> PathBuf {
        self.directory.join("setup.sh.started")
    }
}
impl Drop for Script {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}
fn tracker_access() -> NetworkAccess {
    let access = NetworkAccess::default();
    access
        .set_trackers(TrackerConfig {
            enabled: true,
            ..Default::default()
        })
        .unwrap();
    assert!(!access.domain_restricted());
    access
}
async fn bounded<F: std::future::Future>(future: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(3), future)
        .await
        .expect("local adapter control exceeded its deadline")
}
#[tokio::test(flavor = "current_thread")]
async fn restricted_browser_fetch_and_mint_do_not_start_real_marker_script() {
    let fixture = Script::new();
    let access = NetworkAccess::default();
    access.set_allowed_hosts(&["owned.test".into()]).unwrap();
    bounded(network_policy::scope(access, async {
        let command = fixture.command();
        let fetch = crate::browser_fetch_serp_cmd("https://owned.test/", &command, Some(true))
            .await
            .unwrap_err();
        assert!(fetch.contains("disabled by host network policy"), "{fetch}");
        assert!(!fixture.marker().exists());
        let mint = crate::enid::mint_enid_cmd(&command, Some(true))
            .await
            .expect_err("restricted mint must reject");
        assert!(mint.contains("disabled by host network policy"), "{mint}");
        assert!(!fixture.marker().exists());
    }))
    .await;
}
#[tokio::test(flavor = "current_thread")]
async fn tracker_only_helpers_reach_their_normal_empty_command_error() {
    bounded(network_policy::scope(tracker_access(), async {
        assert!(!network_policy::configured());
        let fetch = crate::browser_fetch_serp_cmd("https://owned.test/", "", None)
            .await
            .unwrap_err();
        assert_eq!(fetch, "TURBO_SURF_BROWSER_FETCH_CMD is empty");
        let mint = crate::enid::mint_enid_cmd("", None)
            .await
            .expect_err("empty mint command must reject");
        assert_eq!(mint, "TURBO_SURF_BROWSER_FETCH_CMD is empty");
    }))
    .await;
}
#[tokio::test(flavor = "current_thread")]
async fn tracker_only_mcp_setup_runs_local_script_and_reports_real_failure() {
    let fixture = Script::new();
    let mut session = Session::default();
    session.client_hints = session.client_hints.with_network_access(tracker_access());
    let args = json!({"dir":fixture.directory.to_str().unwrap()});
    let response = bounded(crate::call_tool(
        &mut session,
        "web_search_setup_browser",
        &args,
    ))
    .await
    .unwrap();
    assert_eq!(response["ok"], false, "{response}");
    assert_eq!(
        std::fs::read_to_string(fixture.marker()).unwrap(),
        "started"
    );
    let access = session.client_hints.network_conditions().access();
    assert!(!access.domain_restricted());
    assert!(access.tracker_config().enabled);
    assert_eq!(access.blocked_tracker_count(), 0);
}
#[tokio::test(flavor = "current_thread")]
async fn failed_restore_policy_arguments_never_configure_root() {
    let mut session = Session::default();
    let access = session.client_hints.network_conditions().access();
    for reference in [None, Some("not-a-valid-checkpoint-reference")] {
        let mut args = json!({"name":"restored","origins":[],"allowedHosts":["owned.test"],"blockTrackers":true});
        if let Some(reference) = reference {
            args["reference"] = json!(reference);
        }
        assert!(
            bounded(crate::call_tool(&mut session, "session_restore", &args))
                .await
                .is_err()
        );
        assert!(session.named_sessions.is_empty());
        assert!(!access.domain_restricted());
        assert!(!access.tracker_config().enabled);
        assert_eq!(access.blocked_tracker_count(), 0);
    }
    // A rejected restore must not freeze or configure the root's domain authority.
    access.set_allowed_hosts(&["root.test".into()]).unwrap();
    assert!(access.check("https://root.test/").is_ok());
}
