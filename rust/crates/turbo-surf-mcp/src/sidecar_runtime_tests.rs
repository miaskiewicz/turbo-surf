use super::*;
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::sync::Mutex;

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        let path = stage_path(&std::env::temp_dir(), "surf-runtime-unit");
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// These replies test orchestration; they are not actual Node/browser proof.
enum Reply {
    Node,
    Npm,
    Ready,
    Error(&'static str),
    Tamper,
    PublishConflict(PathBuf),
    Pending,
}

struct FakeRunner {
    replies: Mutex<VecDeque<Reply>>,
    calls: Mutex<Vec<CommandSpec>>,
}

impl FakeRunner {
    fn new(replies: impl IntoIterator<Item = Reply>) -> Self {
        Self {
            replies: Mutex::new(replies.into_iter().collect()),
            calls: Mutex::new(Vec::new()),
        }
    }
}

fn node_info(version: &str, path: &Path) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({"version":version,"path":path})).unwrap()
}

#[async_trait::async_trait]
impl Runner for FakeRunner {
    async fn run(&self, command: CommandSpec) -> Result<Vec<u8>, String> {
        self.calls.lock().unwrap().push(command.clone());
        let reply = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected runtime command");
        match reply {
            Reply::Node => Ok(node_info("20.1.2", &std::env::current_exe().unwrap())),
            Reply::Npm => Ok(Vec::new()),
            Reply::Ready => Ok(br#"{"version":"1.59.4","packageVersion":"v1.59.4"}"#.to_vec()),
            Reply::Error(message) => Err(message.into()),
            Reply::Tamper => {
                fs::write(
                    command.cwd.unwrap().join("managed.mjs"),
                    "changed during install",
                )
                .unwrap();
                Ok(Vec::new())
            }
            Reply::PublishConflict(path) => {
                fs::create_dir(&path).unwrap();
                fs::write(path.join("occupied"), "occupied").unwrap();
                Ok(br#"{"version":"1.59.4","packageVersion":"v1.59.4"}"#.to_vec())
            }
            Reply::Pending => std::future::pending().await,
        }
    }
}

fn cache_path(root: &Path) -> PathBuf {
    root.join(format!("runtime-{}", runtime_key()))
}

#[test]
fn runtime_future_can_run_as_an_owned_background_task() {
    fn assert_send<T: Send>(_: T) {}
    let temp = Temp::new();
    assert_send(ensure(&temp.0, |_| {}));
}

fn seed_cache(root: &Path) -> PathBuf {
    let stage = create_stage(root).unwrap();
    let target = cache_path(root);
    fs::rename(&stage.0, &target).unwrap();
    target
}

fn no_stage_left(root: &Path) {
    for entry in fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().into_owned();
        assert!(
            !name.starts_with(".runtime-"),
            "left staging or retired data: {name}"
        );
    }
}

#[tokio::test]
async fn bootstrap_publishes_only_after_driver_readiness() {
    let temp = Temp::new();
    let runner = FakeRunner::new([Reply::Node, Reply::Npm, Reply::Ready]);
    let progress = Mutex::new(Vec::new());
    let runtime = ensure_inner(
        &temp.0,
        |message| progress.lock().unwrap().push(message.to_owned()),
        &runner,
    )
    .await
    .unwrap();
    assert!(!runtime.cached);
    assert_eq!(runtime.driver_version, "1.59.4");
    assert_eq!(runtime.package_version, "v1.59.4");
    assert_eq!(
        runtime.node,
        fs::canonicalize(std::env::current_exe().unwrap()).unwrap()
    );
    assert_eq!(runtime.script, cache_path(&temp.0).join("managed.mjs"));
    assert_eq!(
        runtime.legacy_script,
        cache_path(&temp.0).join("legacy.mjs")
    );
    assert_eq!(fs::read(&runtime.legacy_script).unwrap(), LEGACY.as_bytes());
    assert!(valid_files(runtime.script.parent().unwrap()));
    assert_eq!(progress.lock().unwrap().len(), 4);
    let calls = runner.calls.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0].program, PathBuf::from("node"));
    assert_eq!(calls[0].args, ["-e", NODE_INFO]);
    assert!(calls[2].args.iter().any(|arg| arg == OsStr::new(READY)));
    assert!(calls[1]
        .cwd
        .as_ref()
        .unwrap()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with(".runtime-stage-"));
    assert_eq!(calls[1].cwd, calls[2].cwd);
    assert!(!calls[1].cwd.as_ref().unwrap().exists());
    no_stage_left(&temp.0);
}

#[tokio::test]
async fn cached_embedded_files_still_need_an_actual_import_check() {
    let temp = Temp::new();
    let target = seed_cache(&temp.0);
    let runner = FakeRunner::new([Reply::Node, Reply::Ready]);
    let runtime = ensure_inner(&temp.0, |_| {}, &runner).await.unwrap();
    assert!(runtime.cached);
    assert_eq!(runtime.script, target.join("managed.mjs"));
    assert_eq!(runner.calls.lock().unwrap().len(), 2);
    assert_eq!(
        runner.calls.lock().unwrap()[1].cwd.as_deref(),
        Some(target.as_path())
    );
    no_stage_left(&temp.0);
}

#[tokio::test]
async fn tampered_embedded_cache_is_replaced_through_staging() {
    let temp = Temp::new();
    let target = seed_cache(&temp.0);
    fs::write(target.join("managed.mjs"), "tampered").unwrap();
    let runner = FakeRunner::new([Reply::Node, Reply::Npm, Reply::Ready]);
    let runtime = ensure_inner(&temp.0, |_| {}, &runner).await.unwrap();
    assert!(!runtime.cached);
    assert!(valid_files(&target));
    assert_eq!(runner.calls.lock().unwrap().len(), 3);
    no_stage_left(&temp.0);
}

#[tokio::test]
async fn legacy_adapter_tamper_cannot_reuse_a_cached_runtime() {
    let temp = Temp::new();
    let target = seed_cache(&temp.0);
    fs::write(target.join("legacy.mjs"), "changed adapter").unwrap();
    let runner = FakeRunner::new([Reply::Node, Reply::Npm, Reply::Ready]);
    let runtime = ensure_inner(&temp.0, |_| {}, &runner).await.unwrap();
    assert!(!runtime.cached);
    assert_eq!(fs::read(runtime.legacy_script).unwrap(), LEGACY.as_bytes());
    no_stage_left(&temp.0);
}

#[tokio::test]
async fn unready_cache_is_reinstalled_instead_of_claiming_success() {
    let temp = Temp::new();
    seed_cache(&temp.0);
    let runner = FakeRunner::new([
        Reply::Node,
        Reply::Error("import failed"),
        Reply::Npm,
        Reply::Ready,
    ]);
    let runtime = ensure_inner(&temp.0, |_| {}, &runner).await.unwrap();
    assert!(!runtime.cached);
    assert_eq!(runner.calls.lock().unwrap().len(), 4);
    no_stage_left(&temp.0);
}

#[tokio::test]
async fn node_failure_never_runs_npm_or_creates_a_runtime() {
    let temp = Temp::new();
    let runner = FakeRunner::new([Reply::Error("Node unavailable")]);
    let error = ensure_inner(&temp.0, |_| {}, &runner).await.unwrap_err();
    assert!(error.contains("Node unavailable"));
    assert_eq!(runner.calls.lock().unwrap().len(), 1);
    assert!(!cache_path(&temp.0).exists());
    no_stage_left(&temp.0);
}

#[tokio::test]
async fn npm_failure_cleans_staging_and_releases_lock() {
    let temp = Temp::new();
    let runner = FakeRunner::new([Reply::Node, Reply::Error("npm failed")]);
    let error = ensure_inner(&temp.0, |_| {}, &runner).await.unwrap_err();
    assert!(error.contains("npm failed"));
    assert!(!cache_path(&temp.0).exists());
    no_stage_left(&temp.0);
    let _lock = acquire_lock(&temp.0, Duration::ZERO).await.unwrap();
}

#[tokio::test]
async fn post_install_import_failure_is_not_a_ready_runtime() {
    let temp = Temp::new();
    let runner = FakeRunner::new([
        Reply::Node,
        Reply::Npm,
        Reply::Error("driver import failed"),
    ]);
    let error = ensure_inner(&temp.0, |_| {}, &runner).await.unwrap_err();
    assert!(error.contains("driver import failed"));
    assert!(!cache_path(&temp.0).exists());
    no_stage_left(&temp.0);
}

#[tokio::test]
async fn install_cannot_rewrite_embedded_driver_files() {
    let temp = Temp::new();
    let runner = FakeRunner::new([Reply::Node, Reply::Tamper]);
    let error = ensure_inner(&temp.0, |_| {}, &runner).await.unwrap_err();
    assert!(error.contains("files changed"));
    assert_eq!(runner.calls.lock().unwrap().len(), 2);
    assert!(!cache_path(&temp.0).exists());
    no_stage_left(&temp.0);
}

#[tokio::test]
async fn failed_atomic_publish_keeps_a_concurrent_entry_and_drops_stage() {
    let temp = Temp::new();
    let target = cache_path(&temp.0);
    let runner = FakeRunner::new([
        Reply::Node,
        Reply::Npm,
        Reply::PublishConflict(target.clone()),
    ]);
    let error = ensure_inner(&temp.0, |_| {}, &runner).await.unwrap_err();
    assert!(error.contains("publish"));
    assert_eq!(fs::read(target.join("occupied")).unwrap(), b"occupied");
    no_stage_left(&temp.0);
}

#[tokio::test]
async fn cancelling_bootstrap_future_cleans_owned_staging_and_lock() {
    let temp = Temp::new();
    let runner = FakeRunner::new([Reply::Node, Reply::Pending]);
    // A generous timeout avoids a `-j2` scheduler stall racing the cancel
    // path; the pending second reply still parks the future long enough for
    // the outer timeout to fire well before the inner call ever resolves.
    let result = tokio::time::timeout(
        Duration::from_millis(500),
        ensure_inner(&temp.0, |_| {}, &runner),
    )
    .await;
    assert!(result.is_err());
    // Poll the filesystem until the cancelled future's Drop has actually
    // retired its staging — a loaded `-j2` run can still be running the
    // drop cleanup when the timeout returns.
    for _ in 0..50 {
        let done = !cache_path(&temp.0).exists()
            && fs::read_dir(&temp.0)
                .unwrap()
                .filter_map(|entry| entry.ok())
                .all(|entry| !entry.file_name().to_string_lossy().starts_with(".runtime-"));
        if done {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!cache_path(&temp.0).exists());
    no_stage_left(&temp.0);
    let _lock = acquire_lock(&temp.0, Duration::ZERO).await.unwrap();
}

#[tokio::test]
async fn lock_contention_is_bounded_and_waiter_can_recover() {
    let temp = Temp::new();
    let held = acquire_lock(&temp.0, Duration::ZERO).await.unwrap();
    // 200 ms is short enough to keep the test quick but comfortably above
    // the scheduling jitter a loaded `-j2` run adds to lock polling.
    let error = acquire_lock(&temp.0, Duration::from_millis(200))
        .await
        .unwrap_err();
    assert!(error.contains("deadline"));
    drop(held);
    let _next = acquire_lock(&temp.0, Duration::ZERO).await.unwrap();
}

#[tokio::test]
async fn policy_denies_before_creating_cache_or_spawning_node() {
    let temp = Temp::new();
    let root = temp.0.join("not-created");
    let access = turbo_surf_core::network_access::NetworkAccess::default();
    access.set_allowed_hosts(&["allowed.test".into()]).unwrap();
    let error = turbo_surf_core::network_policy::scope(access, ensure(&root, |_| {}))
        .await
        .unwrap_err();
    assert!(error.contains("host network policy"));
    assert!(!root.exists());
}

#[test]
fn host_node_info_requires_supported_version_and_actual_absolute_file() {
    let executable = std::env::current_exe().unwrap();
    assert_eq!(
        parse_node_info(&node_info("26.11.0", &executable)).unwrap(),
        fs::canonicalize(&executable).unwrap()
    );
    for version in [
        "18.20.0", "x.0.0", "20", "20.0", "20..0", "20.bad.0", "20.0.0.1",
    ] {
        assert!(
            parse_node_info(&node_info(version, &executable))
                .unwrap_err()
                .contains("Node 20"),
            "{version}"
        );
    }
    for bytes in [
        b"not-json".as_slice(),
        b"{}",
        br#"{"version":20,"path":"/node"}"#,
    ] {
        assert!(parse_node_info(bytes)
            .unwrap_err()
            .contains("read host Node"));
    }
    for path in [
        Path::new("relative-node"),
        Path::new("/missing-surf-node-executable"),
    ] {
        assert!(parse_node_info(&node_info("20.0.0", path))
            .unwrap_err()
            .contains("absolute executable"));
    }
}

#[test]
fn readiness_must_report_only_the_two_exact_pinned_version_forms() {
    for version in ["1.59.4", "v1.59.4"] {
        for package_version in ["1.59.4", "v1.59.4"] {
            let bytes = serde_json::to_vec(&serde_json::json!({
                "version":version,"packageVersion":package_version
            }))
            .unwrap();
            assert_eq!(ready_version(&bytes).unwrap(), package_version);
        }
    }
    for invalid in [
        "1.59.3",
        "1.59.40",
        "vv1.59.4",
        "V1.59.4",
        "1.59.4-beta",
        "v1.59.4-beta",
        "1.59.4+build",
        " 1.59.4",
        "1.59.4 ",
        "",
    ] {
        for property in ["version", "packageVersion"] {
            let mut result = serde_json::json!({"version":"1.59.4","packageVersion":"v1.59.4"});
            result[property] = serde_json::json!(invalid);
            assert!(
                ready_version(&serde_json::to_vec(&result).unwrap())
                    .unwrap_err()
                    .contains("version mismatch"),
                "{property}:{invalid}"
            );
        }
    }
    assert!(ready_version(b"garbage").unwrap_err().contains("readiness"));
}

#[test]
fn readiness_requires_both_version_properties_to_be_bound_strings() {
    for property in ["version", "packageVersion"] {
        for invalid in [
            serde_json::Value::Null,
            serde_json::json!(1),
            serde_json::json!(false),
            serde_json::json!([]),
            serde_json::json!({}),
        ] {
            let mut result = serde_json::json!({"version":"1.59.4","packageVersion":"v1.59.4"});
            result[property] = invalid;
            assert!(ready_version(&serde_json::to_vec(&result).unwrap())
                .unwrap_err()
                .contains("version mismatch"));
        }
        let mut result = serde_json::json!({"version":"1.59.4","packageVersion":"v1.59.4"});
        result.as_object_mut().unwrap().remove(property);
        assert!(ready_version(&serde_json::to_vec(&result).unwrap())
            .unwrap_err()
            .contains("version mismatch"));
    }
    assert!(ready_version(b"{}")
        .unwrap_err()
        .contains("version mismatch"));
}

#[test]
fn npm_bootstrap_has_fixed_argv_and_preserves_proxy_as_environment_only() {
    let path = Path::new("path with spaces;not shell input");
    let proxy = OsStr::new("http://user:secret@proxy.test:8080/path?value=$text");
    let command = npm_command_with_proxy(path, Some(proxy), None);
    assert_eq!(command.cwd.as_deref(), Some(path));
    assert_eq!(
        command
            .env
            .get(OsStr::new("HTTP_PROXY"))
            .map(|v| v.as_os_str()),
        Some(proxy)
    );
    assert_eq!(
        command
            .env
            .get(OsStr::new("HTTPS_PROXY"))
            .map(|v| v.as_os_str()),
        Some(proxy)
    );
    assert_eq!(
        command
            .env
            .get(OsStr::new("npm_config_proxy"))
            .map(|v| v.as_os_str()),
        Some(proxy)
    );
    assert_eq!(
        command
            .env
            .get(OsStr::new("npm_config_https_proxy"))
            .map(|v| v.as_os_str()),
        Some(proxy)
    );
    assert_eq!(
        command
            .env
            .get(OsStr::new("PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD"))
            .unwrap(),
        "1"
    );
    assert_eq!(
        command
            .env
            .get(OsStr::new("PATCHRIGHT_SKIP_BROWSER_DOWNLOAD"))
            .unwrap(),
        "1"
    );
    #[cfg(not(windows))]
    {
        assert_eq!(command.program, PathBuf::from("npm"));
        assert_eq!(
            command.args,
            [
                "ci",
                "--ignore-scripts",
                "--no-audit",
                "--no-fund",
                "--noproxy="
            ]
        );
    }
    #[cfg(windows)]
    {
        assert_eq!(command.program, PathBuf::from("cmd.exe"));
        assert_eq!(
            command.args,
            [
                "/d",
                "/s",
                "/c",
                "npm.cmd ci --ignore-scripts --no-audit --no-fund --noproxy="
            ]
        );
    }
    assert!(!npm_command_with_proxy(path, None, None)
        .env
        .contains_key(OsStr::new("HTTP_PROXY")));
    assert!(!npm_command_with_proxy(path, Some(OsStr::new("")), None)
        .env
        .contains_key(OsStr::new("HTTP_PROXY")));
}

#[test]
fn explicit_proxy_neutralizes_all_no_proxy_inputs_without_weakening_host_trust() {
    use std::ffi::OsStr;
    let root = Path::new("cache with spaces;literal");
    for proxy in [
        "http://proxy.test:8080/",
        "https://proxy.test:8443/",
        "socks4://127.0.0.1:1080/",
        "socks4a://proxy.test:1080/",
        "socks5://user:p%2Bss@proxy.test:1080/",
        "socks5h://proxy.test:1080/",
    ] {
        let command = npm_command_with_proxy(root, Some(OsStr::new(proxy)), None);
        let expected = npm_effective_proxy(OsStr::new(proxy));
        for key in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "http_proxy",
            "https_proxy",
            "npm_config_proxy",
            "npm_config_https_proxy",
            "NPM_CONFIG_PROXY",
            "NPM_CONFIG_HTTPS_PROXY",
        ] {
            assert_eq!(
                command.env.get(OsStr::new(key)).map(|v| v.as_os_str()),
                Some(expected.as_os_str()),
                "{key}"
            );
        }
        for key in [
            "NO_PROXY",
            "no_proxy",
            "npm_config_noproxy",
            "NPM_CONFIG_NOPROXY",
        ] {
            assert_eq!(
                command.env.get(OsStr::new(key)).map(|v| v.as_os_str()),
                Some(OsStr::new("")),
                "{key}"
            );
        }
        for key in [
            "NODE_EXTRA_CA_CERTS",
            "SSL_CERT_FILE",
            "NODE_TLS_REJECT_UNAUTHORIZED",
            "npm_config_strict_ssl",
            "NPM_CONFIG_STRICT_SSL",
            "ALL_PROXY",
            "all_proxy",
        ] {
            assert!(
                !command.env.contains_key(OsStr::new(key)),
                "host setting {key} must be inherited"
            );
        }
        #[cfg(not(windows))]
        assert_eq!(command.args.last().unwrap(), OsStr::new("--noproxy="));
        #[cfg(windows)]
        assert_eq!(
            command.args.last().unwrap(),
            OsStr::new("npm.cmd ci --ignore-scripts --no-audit --no-fund --noproxy=")
        );
    }
}

#[test]
fn absent_or_empty_explicit_proxy_keeps_host_route_and_node_options_untouched() {
    use std::ffi::OsStr;
    for proxy in [None, Some(OsStr::new(""))] {
        let command = npm_command_with_proxy(
            Path::new("cache"),
            proxy,
            Some(OsStr::new("--trace-warnings")),
        );
        for key in [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "http_proxy",
            "https_proxy",
            "npm_config_proxy",
            "npm_config_https_proxy",
            "NPM_CONFIG_PROXY",
            "NPM_CONFIG_HTTPS_PROXY",
            "NO_PROXY",
            "no_proxy",
            "npm_config_noproxy",
            "NPM_CONFIG_NOPROXY",
            "NODE_OPTIONS",
        ] {
            assert!(!command.env.contains_key(OsStr::new(key)), "{key}");
        }
        #[cfg(not(windows))]
        assert_eq!(
            command.args,
            ["ci", "--ignore-scripts", "--no-audit", "--no-fund"]
        );
        #[cfg(windows)]
        assert_eq!(
            command.args.last().unwrap(),
            OsStr::new("npm.cmd ci --ignore-scripts --no-audit --no-fund")
        );
    }
}

#[test]
fn only_local_dns_socks4_appends_ipv4_first_to_child_node_options() {
    use std::ffi::OsStr;
    let proxy = OsStr::new("socks4://proxy.test:1080/");
    for (inherited,expected) in [
        (None,"--dns-result-order=ipv4first"),
        (Some(OsStr::new("")),"--dns-result-order=ipv4first"),
        (Some(OsStr::new("--trace-warnings")),"--trace-warnings --dns-result-order=ipv4first"),
        (Some(OsStr::new("--require=\"/path with spaces/trace.cjs\" --dns-result-order=verbatim")),"--require=\"/path with spaces/trace.cjs\" --dns-result-order=verbatim --dns-result-order=ipv4first"),
    ] {
        assert_eq!(socks4_node_options(proxy,inherited).unwrap(),OsStr::new(expected));
        let command=npm_command_with_proxy(Path::new("cache"),Some(proxy),inherited);
        assert_eq!(command.env.get(OsStr::new("NODE_OPTIONS")).map(|v|v.as_os_str()),Some(OsStr::new(expected)));
    }
    for proxy in [
        "http://proxy.test/",
        "https://proxy.test/",
        "socks4a://proxy.test/",
        "socks5://proxy.test/",
        "socks5h://proxy.test/",
        "invalid URL",
    ] {
        assert!(
            socks4_node_options(OsStr::new(proxy), Some(OsStr::new("--trace-warnings"))).is_none()
        );
        assert!(!npm_command_with_proxy(
            Path::new("cache"),
            Some(OsStr::new(proxy)),
            Some(OsStr::new("--trace-warnings"))
        )
        .env
        .contains_key(OsStr::new("NODE_OPTIONS")));
    }
}

#[cfg(unix)]
#[test]
fn node_option_append_preserves_non_unicode_host_bytes_as_literal_child_environment() {
    use std::ffi::{OsStr, OsString};
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let host = OsString::from_vec(vec![b'-', b'-', b'x', b'=', 0xff]);
    let options = socks4_node_options(OsStr::new("socks4://proxy.test/"), Some(&host)).unwrap();
    let mut expected = host.as_bytes().to_vec();
    expected.extend_from_slice(b" --dns-result-order=ipv4first");
    assert_eq!(options.as_bytes(), expected);
    assert!(socks4_node_options(&OsString::from_vec(vec![0xff]), None).is_none());
    assert_eq!(
        npm_effective_proxy(&OsString::from_vec(vec![0xff])).as_bytes(),
        [0xff]
    );
}

#[test]
fn npm_socks5_scheme_uses_proxy_dns_without_changing_endpoint_or_escaped_bytes() {
    use std::ffi::OsStr;
    // This private helper preserves bytes; public host admission independently
    // rejects SOCKS userinfo. No SOCKS authentication support is claimed here.
    for (input, expected) in [
        ("socks5://proxy.test:1080/", "socks5h://proxy.test:1080/"),
        ("SOCKS5://[::1]:1080/", "socks5h://[::1]:1080/"),
        (
            "socks5://user:p%2Bss%25@proxy.test:1080/",
            "socks5h://user:p%2Bss%25@proxy.test:1080/",
        ),
        ("socks5h://proxy.test/", "socks5h://proxy.test/"),
        ("socks4://proxy.test/", "socks4://proxy.test/"),
        ("socks4a://proxy.test/", "socks4a://proxy.test/"),
        ("http://proxy.test/", "http://proxy.test/"),
        ("https://proxy.test/", "https://proxy.test/"),
        ("invalid URL", "invalid URL"),
    ] {
        assert_eq!(npm_effective_proxy(OsStr::new(input)), OsStr::new(expected));
    }
}

#[test]
fn embedded_cache_files_are_exact_and_never_symlink_followed() {
    let temp = Temp::new();
    assert!(!valid_files(&temp.0.join("missing")));
    let target = seed_cache(&temp.0);
    assert!(valid_files(&target));
    fs::remove_file(target.join("package-lock.json")).unwrap();
    assert!(!valid_files(&target));
    fs::create_dir(target.join("package-lock.json")).unwrap();
    assert!(!valid_files(&target));
}

#[test]
fn both_driver_protocols_and_locked_packages_are_cache_owned() {
    let temp = Temp::new();
    let target = seed_cache(&temp.0);
    assert_eq!(FILES.len(), 5);
    for (name, contents) in FILES {
        fs::write(target.join(name), "tampered").unwrap();
        assert!(
            !valid_files(&target),
            "tampering {name} must invalidate the runtime"
        );
        fs::write(target.join(name), contents).unwrap();
        assert!(valid_files(&target));
    }
}

#[cfg(unix)]
#[test]
fn cache_root_lock_and_embedded_symlinks_are_rejected() {
    use std::os::unix::fs::symlink;
    let temp = Temp::new();
    let link = temp.0.join("linked-root");
    symlink(&temp.0, &link).unwrap();
    assert!(create_root(&link).unwrap_err().contains("real directory"));
    let locked = temp.0.join("runtime.lock");
    symlink(temp.0.join("target"), &locked).unwrap();
    assert!(lock_file(&temp.0).unwrap_err().contains("regular file"));
    let target = seed_cache(&temp.0);
    fs::remove_file(target.join("managed.mjs")).unwrap();
    symlink(temp.0.join("untrusted.mjs"), target.join("managed.mjs")).unwrap();
    assert!(!valid_files(&target));
    let entry = temp.0.join("linked-entry");
    symlink(&target, &entry).unwrap();
    assert!(retire_invalid(&entry, &temp.0)
        .unwrap_err()
        .contains("real directory"));
}

#[test]
fn invalid_filesystem_layouts_fail_without_recursing_into_them() {
    let temp = Temp::new();
    let file = temp.0.join("file");
    fs::write(&file, "data").unwrap();
    assert!(create_root(&file).unwrap_err().contains("create"));
    assert!(real_directory(&file)
        .unwrap_err()
        .contains("real directory"));
    assert!(real_directory(&temp.0.join("missing"))
        .unwrap_err()
        .contains("readable"));
    assert!(create_stage(&file)
        .err()
        .unwrap()
        .contains("staging directory"));
    assert!(lock_file(&temp.0.join("missing"))
        .unwrap_err()
        .contains("open"));
    assert!(retire_invalid(&file, &temp.0)
        .err()
        .unwrap()
        .contains("real directory"));
    let target = temp.0.join("invalid");
    fs::create_dir(&target).unwrap();
    assert!(retire_invalid(&target, &file)
        .err()
        .unwrap()
        .contains("retire"));
}

#[test]
fn dropping_owned_stage_cleans_its_files_and_ids_are_unique() {
    let temp = Temp::new();
    let first = create_stage(&temp.0).unwrap();
    let second = create_stage(&temp.0).unwrap();
    assert_ne!(first.0, second.0);
    let first_path = first.0.clone();
    assert!(valid_files(&first_path));
    drop(first);
    assert!(!first_path.exists());
    drop(second);
    no_stage_left(&temp.0);
    let key = runtime_key();
    assert_eq!(key.len(), 64);
    assert!(key.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_eq!(key, runtime_key());
}

fn status(success: bool) -> std::process::ExitStatus {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        std::process::ExitStatus::from_raw(if success { 0 } else { 1 << 8 })
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::ExitStatusExt;
        std::process::ExitStatus::from_raw(u32::from(!success))
    }
}

#[test]
fn command_failures_do_not_echo_proxy_credentials_or_diagnostics() {
    let output = Captured {
        stdout: b"ok".to_vec(),
        stderr: b"unused".to_vec(),
        status: status(true),
    };
    assert_eq!(checked_output(output).unwrap(), b"ok");
    let output = Captured {
        stdout: b"secret output".to_vec(),
        stderr: b"http://user:password@proxy.test".to_vec(),
        status: status(false),
    };
    let error = checked_output(output).unwrap_err();
    assert!(error.contains("exit"));
    assert!(!error.contains("password"));
    assert!(!error.contains("secret"));
}

#[tokio::test]
async fn missing_observation_module_cannot_reuse_a_cached_runtime() {
    let temp = Temp::new();
    let target = seed_cache(&temp.0);
    fs::remove_file(target.join("profile-observations.mjs")).unwrap();
    let runner = FakeRunner::new([Reply::Node, Reply::Npm, Reply::Ready]);
    let runtime = ensure_inner(&temp.0, |_| {}, &runner).await.unwrap();
    assert!(!runtime.cached);
    assert_eq!(
        fs::read(target.join("profile-observations.mjs")).unwrap(),
        OBSERVATIONS.as_bytes()
    );
    assert_eq!(runner.calls.lock().unwrap().len(), 3);
    no_stage_left(&temp.0);
}
