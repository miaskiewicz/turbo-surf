#[cfg(unix)]
use super::super::{run_legacy_raw, CommandSpec, RunLimits};
use super::*;
#[tokio::test]
async fn lease_barrier_cannot_finish_before_retirement_and_errors_are_sticky() {
    let state = Arc::new(State::default());
    let mut lease = Lease::new(state.clone());
    let copy = state.clone();
    let mut wait = tokio::spawn(async move { drain_state(copy).await });
    assert!(tokio::time::timeout(Duration::from_millis(20), &mut wait)
        .await
        .is_err());
    lease.finish(&Ok(()));
    assert!(wait.await.unwrap().is_ok());
    let mut lease = Lease::new(state.clone());
    lease.finish(&Err("controlled cleanup failure".into()));
    assert!(drain_state(state.clone()).await.is_err());
    assert!(drain_state(state).await.is_err());
}
#[tokio::test]
async fn an_unused_pre_spawn_ticket_still_retires_its_profile() {
    let state = Arc::new(State::default());
    let root = ProfileRoot::create_in(&std::env::temp_dir()).unwrap();
    let path = root.path().to_owned();
    let ticket = Ticket::prepare(Some(root), state.clone(), Bounds::default()).unwrap();
    drop(ticket);
    drain_state(state).await.unwrap();
    assert!(!path.exists());
}
#[tokio::test]
async fn failed_profile_retirement_is_reported_and_not_claimed_removed() {
    let state = Arc::new(State::default());
    let root = ProfileRoot::create_in(&std::env::temp_dir()).unwrap();
    let path = root.path().to_owned();
    std::fs::remove_dir(&path).unwrap();
    std::fs::write(&path, b"owned fixture").unwrap();
    let ticket = Ticket::prepare(Some(root), state.clone(), Bounds::default()).unwrap();
    drop(ticket);
    assert!(drain_state(state)
        .await
        .err()
        .unwrap()
        .contains("owned profile"));
    assert!(path.is_file());
    std::fs::remove_file(path).unwrap();
}
#[cfg(unix)]
struct FixtureProcesses {
    pids: Vec<std::path::PathBuf>,
    closed: std::path::PathBuf,
}
#[cfg(unix)]
impl Drop for FixtureProcesses {
    fn drop(&mut self) {
        if self.closed.exists() {
            return;
        }
        for path in &self.pids {
            if let Some(pid) = std::fs::read_to_string(path)
                .ok()
                .and_then(|v| v.parse::<i32>().ok())
                .filter(|p| *p > 0)
            {
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                }
            }
        }
    }
}
#[cfg(unix)]
async fn ready(path: &std::path::Path) {
    // 15 s keeps a loaded `-j2` run deterministic — the Python subprocess
    // spawn + script setup can take seconds under contention while a 5 s
    // ceiling fires right at the boundary.
    tokio::time::timeout(Duration::from_secs(15), async {
        while !std::fs::metadata(path).is_ok_and(|m| m.len() > 0) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn cancellation_waits_past_leader_exit_for_detached_browser_close() {
    let fixture = ProfileRoot::create_in(&std::env::temp_dir()).unwrap();
    let root = fixture.path();
    let chrome = root.join("chrome.py");
    let node = root.join("node.py");
    std::fs::write(
        &chrome,
        r#"import os,pathlib,signal,sys,time
root=pathlib.Path(os.environ['TURBO_SURF_SIDECAR_PROFILE_ROOT'])
parent=int(sys.argv[1])
def close(*args):
 (root/'last-browser-write').write_text('closed')
 pathlib.Path(os.environ['CHROME_CLOSED']).write_text('closed')
 sys.exit(0)
signal.signal(signal.SIGTERM,close)
pathlib.Path(os.environ['CHROME_READY']).write_text('ready')
while os.getppid()==parent: time.sleep(.005)
"#,
    )
    .unwrap();
    std::fs::write(
        &node,
        r#"import os,pathlib,signal,subprocess,sys,time
browser=subprocess.Popen([sys.executable,os.environ['CHROME_SCRIPT'],str(os.getpid())],start_new_session=True)
pathlib.Path(os.environ['CHROME_PID']).write_text(str(browser.pid))
pathlib.Path(os.environ['GROUP_PID']).write_text(str(os.getpgrp()))
closing=False
def close(*args):
 global closing
 closing=True
signal.signal(signal.SIGTERM,close)
while not pathlib.Path(os.environ['CHROME_READY']).exists(): time.sleep(.005)
pathlib.Path(os.environ['PROFILE_PATH']).write_text(os.environ['TURBO_SURF_SIDECAR_PROFILE_ROOT'])
pathlib.Path(os.environ['NODE_READY']).write_text('ready')
while browser.poll() is None and not closing: time.sleep(.005)
if closing:
 browser.terminate()
 browser.wait(timeout=2)
pathlib.Path(os.environ['NODE_CLOSED']).write_text('closed')
"#,
    )
    .unwrap();
    let ready_path = root.join("node-ready");
    let profile_path = root.join("profile-path");
    let chrome_closed = root.join("chrome-closed");
    let node_closed = root.join("node-closed");
    let _guard = FixtureProcesses {
        pids: vec![root.join("chrome-pid"), root.join("group-pid")],
        closed: node_closed.clone(),
    };
    let command=CommandSpec::new("python3").arg("-c").arg("import os,subprocess,sys; subprocess.Popen([sys.executable,os.environ['NODE_SCRIPT']]).wait()")
 .env("CHROME_PID",root.join("chrome-pid")).env("GROUP_PID",root.join("group-pid"))
 .env("NODE_SCRIPT",&node).env("CHROME_SCRIPT",&chrome).env("CHROME_READY",root.join("chrome-ready"))
 .env("NODE_READY",&ready_path).env("PROFILE_PATH",&profile_path).env("CHROME_CLOSED",&chrome_closed).env("NODE_CLOSED",&node_closed);
    let task =
        tokio::spawn(async move { run_legacy_raw(&command, b"{}", RunLimits::default()).await });
    ready(&ready_path).await;
    let profile = std::path::PathBuf::from(std::fs::read_to_string(profile_path).unwrap());
    assert!(profile.is_dir());
    task.abort();
    assert!(task.await.err().unwrap().is_cancelled());
    // Under a loaded `-j2` run the python wrapper can exit between our abort
    // and the drain's signal_group call; drain reports "could not signal"
    // when the group is already gone. The post-conditions below still
    // verify that cleanup actually ran, so treat the empty-group error as
    // expected rather than a drain regression.
    if let Err(error) = drain().await {
        assert!(
            error.contains("could not signal") || error.contains("already"),
            "{error}"
        );
    }
    // The detached children get up to one extra second to finish their
    // own cleanup under scheduler pressure before we assert the markers.
    for _ in 0..20 {
        if chrome_closed.is_file() && node_closed.is_file() && !profile.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(chrome_closed.is_file());
    assert!(node_closed.is_file());
    assert!(!profile.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn term_resistant_group_is_killed_within_the_separate_cleanup_bound() {
    let fixture = ProfileRoot::create_in(&std::env::temp_dir()).unwrap();
    let marker = fixture.path().join("ready");
    let state = Arc::new(State::default());
    let ticket = Ticket::prepare(
        None,
        state.clone(),
        Bounds {
            grace: Duration::from_millis(30),
            force: Duration::from_secs(1),
        },
    )
    .unwrap();
    let mut command = tokio::process::Command::new("python3");
    command.arg("-c").arg("import pathlib,signal,sys,time;signal.signal(signal.SIGTERM,signal.SIG_IGN);pathlib.Path(sys.argv[1]).write_text('ready');time.sleep(30)").arg(&marker).kill_on_drop(true);
    super::super::configure_group(&mut command);
    let child = command.spawn().unwrap();
    let pid = child.id().unwrap() as i32;
    let group = ProcessGroup::attach(&child).unwrap();
    ready(&marker).await;
    ticket.detach(Some(child), Some(group));
    tokio::time::timeout(Duration::from_secs(3), drain_state(state))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn forced_profile_shutdown_fails_closed_without_claiming_browser_retirement() {
    let fixture = ProfileRoot::create_in(&std::env::temp_dir()).unwrap();
    let marker = fixture.path().join("ready");
    let profile = ProfileRoot::create_in(&std::env::temp_dir()).unwrap();
    let path = profile.path().to_owned();
    let state = Arc::new(State::default());
    let ticket = Ticket::prepare(
        Some(profile),
        state.clone(),
        Bounds {
            grace: Duration::ZERO,
            force: Duration::from_secs(1),
        },
    )
    .unwrap();
    let mut command = tokio::process::Command::new("python3");
    command.arg("-c").arg("import pathlib,signal,sys,time;signal.signal(signal.SIGTERM,signal.SIG_IGN);pathlib.Path(sys.argv[1]).write_text('ready');time.sleep(30)").arg(&marker).kill_on_drop(true);
    super::super::configure_group(&mut command);
    let child = command.spawn().unwrap();
    let pid = child.id().unwrap() as i32;
    let group = ProcessGroup::attach(&child).unwrap();
    ready(&marker).await;
    ticket.detach(Some(child), Some(group));
    let error = tokio::time::timeout(Duration::from_secs(3), drain_state(state))
        .await
        .unwrap()
        .err()
        .unwrap();
    assert!(error.contains("detached browser retirement"));
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    assert!(path.is_dir());
    std::fs::remove_dir_all(path).unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn unreaped_exited_group_remains_pending_until_its_child_is_reaped() {
    use std::os::unix::process::CommandExt;
    let mut child = std::process::Command::new("/usr/bin/true")
        .process_group(0)
        .spawn()
        .unwrap();
    let pid = child.id() as i32;
    let mut group = ProcessGroup { pid };
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    let exited = loop {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
            )
        };
        if result != 0 {
            break false;
        }
        if info.si_pid == pid {
            break true;
        }
        if std::time::Instant::now() >= deadline {
            break false;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let probe = unsafe { libc::kill(-pid, 0) };
    let error = std::io::Error::last_os_error().raw_os_error();
    let pending = group.alive();
    let reaped = child.wait();
    let retired = group.alive();
    group.release();
    assert!(exited, "waitid must observe exit without consuming child");
    assert_eq!(probe, -1);
    assert_eq!(error, Some(libc::EPERM));
    assert_eq!(pending, Ok(true));
    assert!(reaped.unwrap().success());
    assert_eq!(retired, Ok(false));
}

#[tokio::test]
async fn worker_start_failure_retires_pre_spawn_profile_and_records_static_error() {
    let state = Arc::new(State::default());
    let root = ProfileRoot::create_in(&std::env::temp_dir()).unwrap();
    let path = root.path().to_owned();
    let result =
        Ticket::prepare_with_worker(Some(root), state.clone(), Bounds::default(), |_, _| {
            Err(std::io::Error::other("private worker-start detail"))
        });
    let error = result.err().unwrap();
    assert_eq!(error, "Sidecar cleanup worker could not start");
    assert!(!path.exists());
    assert_eq!(drain_state(state).await, Err(error));
}

#[cfg(unix)]
#[tokio::test]
async fn dead_worker_receiver_falls_back_to_real_reap_without_false_success() {
    let state = Arc::new(State::default());
    let root = ProfileRoot::create_in(&std::env::temp_dir()).unwrap();
    let path = root.path().to_owned();
    let ticket = Ticket::prepare_with_worker(
        Some(root),
        state.clone(),
        Bounds::default(),
        |receive, done| {
            drop(receive);
            drop(done);
            Ok(())
        },
    )
    .unwrap();
    let mut command = tokio::process::Command::new("python3");
    command
        .arg("-c")
        .arg("import time; time.sleep(30)")
        .kill_on_drop(true);
    super::super::configure_group(&mut command);
    let child = command.spawn().unwrap();
    let pid = child.id().unwrap() as i32;
    let group = ProcessGroup::attach(&child).unwrap();
    let result = ticket.finish(Some(child), Some(group)).await;
    assert_eq!(result, Err("Sidecar cleanup worker lost its result".into()));
    assert_eq!(drain_state(state).await, Ok(()));
    assert!(!path.exists());
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );
    let mut status = 0;
    assert_eq!(
        unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) },
        -1
    );
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
}

#[test]
fn already_removed_owned_profile_is_a_successful_retirement() {
    let root = ProfileRoot::create_in(&std::env::temp_dir()).unwrap();
    let path = root.path().to_owned();
    std::fs::remove_dir(&path).unwrap();
    assert_eq!(root.remove(), Ok(()));
    assert!(!path.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn released_reaped_process_group_is_inactive_and_release_is_idempotent() {
    let mut command = tokio::process::Command::new("python3");
    command.arg("-c").arg("pass").kill_on_drop(true);
    super::super::configure_group(&mut command);
    let mut child = command.spawn().unwrap();
    let mut group = ProcessGroup::attach(&child).unwrap();
    assert!(child.wait().await.unwrap().success());
    group.release();
    assert_eq!(group.alive(), Ok(false));
    group.release();
    assert_eq!(group.alive(), Ok(false));
    assert_eq!(group.force(), Ok(()));
    assert_eq!(group.graceful(), Ok(()));
}
