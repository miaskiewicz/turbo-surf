//! Optional, immutable Node driver runtime for the managed browser sidecar.

use ring::digest::{digest, SHA256};
use serde::Deserialize;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use turbo_surf_core::browser_sidecar::{run_raw, Captured, CommandSpec, RunLimits};

const DRIVER: &str = include_str!("sidecar_assets/managed.mjs");
const OBSERVATIONS: &str = include_str!("sidecar_assets/profile-observations.mjs");
const LEGACY: &str = include_str!("sidecar_assets/legacy.mjs");
const PACKAGE: &str = include_str!("sidecar_assets/package.json");
const LOCKFILE: &str = include_str!("sidecar_assets/package-lock.json");
const DRIVER_VERSION: &str = "1.59.4";
const MAX_SETUP: Duration = Duration::from_secs(180);
const LOCK_WAIT: Duration = Duration::from_secs(30);
const FILES: &[(&str, &str)] = &[
    ("managed.mjs", DRIVER),
    ("profile-observations.mjs", OBSERVATIONS),
    ("legacy.mjs", LEGACY),
    ("package.json", PACKAGE),
    ("package-lock.json", LOCKFILE),
];
const NODE_INFO: &str =
    "process.stdout.write(JSON.stringify({version:process.versions.node,path:process.execPath}))";
const READY: &str = r#"
import { readFile, realpath } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { sep } from 'node:path';
const pkg=JSON.parse(await readFile('node_modules/patchright/package.json','utf8'));
const {chromium}=await import('patchright');
const root=await realpath('node_modules');
const modulePath=await realpath(createRequire(import.meta.url).resolve('patchright'));
if(!new Set(['1.59.4','v1.59.4']).has(pkg.version)||typeof chromium?.launchPersistentContext!=='function'||!modulePath.startsWith(root+sep))throw new Error('managed Patchright runtime is not ready');
process.stdout.write(JSON.stringify({version:'1.59.4',packageVersion:pkg.version}));
"#;

static NEXT_STAGE: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
pub(crate) struct Runtime {
    pub node: PathBuf,
    pub script: PathBuf,
    pub legacy_script: PathBuf,
    pub cached: bool,
    pub driver_version: String,
    pub package_version: String,
}

#[async_trait::async_trait]
trait Runner: Sync {
    async fn run(&self, command: CommandSpec) -> Result<Vec<u8>, String>;
}

struct HostRunner;

#[async_trait::async_trait]
impl Runner for HostRunner {
    async fn run(&self, command: CommandSpec) -> Result<Vec<u8>, String> {
        let output = run_raw(
            &command,
            &[],
            RunLimits {
                timeout: MAX_SETUP,
                max_stdout: 1024 * 1024,
                max_stderr: 64 * 1024,
            },
        )
        .await?;
        checked_output(output)
    }
}

fn checked_output(output: Captured) -> Result<Vec<u8>, String> {
    if !output.status.success() {
        // npm diagnostics can contain proxy credentials. Never echo them here.
        return Err(format!(
            "browser runtime command failed with exit {:?}",
            output.status.code()
        ));
    }
    Ok(output.stdout)
}

fn runtime_key() -> String {
    let mut input = Vec::new();
    for (name, contents) in FILES {
        input.extend_from_slice(name.as_bytes());
        input.push(0);
        input.extend_from_slice(contents.as_bytes());
        input.push(0);
    }
    let hash = digest(&SHA256, &input);
    hash.as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn real_directory(path: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|_| "browser runtime directory is not readable".to_string())?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err("browser runtime requires a real directory".into());
    }
    Ok(())
}

fn create_root(root: &Path) -> Result<(), String> {
    fs::create_dir_all(root).map_err(|_| "cannot create browser runtime cache".to_string())?;
    real_directory(root)
}

fn lock_file(root: &Path) -> Result<File, String> {
    let path = root.join("runtime.lock");
    if fs::symlink_metadata(&path)
        .is_ok_and(|metadata| !metadata.is_file() || metadata.file_type().is_symlink())
    {
        return Err("browser runtime lock must be a regular file".into());
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|_| "cannot open browser runtime lock".into())
}

async fn acquire_lock(root: &Path, wait: Duration) -> Result<File, String> {
    let file = lock_file(root)?;
    let deadline = Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::Error(_)) => return Err("cannot lock browser runtime cache".into()),
            Err(TryLockError::WouldBlock) => {}
        }
        if Instant::now() >= deadline {
            return Err("browser runtime cache lock deadline exceeded".into());
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[derive(Debug)]
struct Staging(PathBuf);

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn stage_path(root: &Path, prefix: &str) -> PathBuf {
    root.join(format!(
        ".{prefix}-{}-{}",
        std::process::id(),
        NEXT_STAGE.fetch_add(1, Ordering::Relaxed)
    ))
}

fn create_stage(root: &Path) -> Result<Staging, String> {
    let path = stage_path(root, "runtime-stage");
    fs::create_dir(&path)
        .map_err(|_| "cannot create browser runtime staging directory".to_string())?;
    let stage = Staging(path);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&stage.0, fs::Permissions::from_mode(0o700))
            .map_err(|_| "cannot protect browser runtime staging directory".to_string())?;
    }
    for (name, contents) in FILES {
        fs::write(stage.0.join(name), contents)
            .map_err(|_| "cannot write embedded browser runtime files".to_string())?;
    }
    Ok(stage)
}

fn valid_files(root: &Path) -> bool {
    real_directory(root).is_ok()
        && FILES.iter().all(|(name, contents)| {
            let path = root.join(name);
            fs::symlink_metadata(&path)
                .is_ok_and(|metadata| metadata.is_file() && !metadata.file_type().is_symlink())
                && fs::read(path).is_ok_and(|bytes| bytes == contents.as_bytes())
        })
}

#[derive(Deserialize)]
struct NodeInfo {
    version: String,
    path: PathBuf,
}

fn parse_node_info(bytes: &[u8]) -> Result<PathBuf, String> {
    let info: NodeInfo =
        serde_json::from_slice(bytes).map_err(|_| "cannot read host Node version".to_string())?;
    let parts: Vec<_> = info.version.split('.').collect();
    let major = parts.first().and_then(|part| part.parse::<u64>().ok());
    if parts.len() != 3
        || parts.iter().any(|part| part.parse::<u32>().is_err())
        || major.is_none_or(|major| major < 20)
    {
        return Err("managed browser runtime requires Node 20 or newer".into());
    }
    if !info.path.is_absolute() || !info.path.is_file() {
        return Err("host Node did not report an absolute executable file".into());
    }
    fs::canonicalize(info.path).map_err(|_| "cannot resolve host Node executable".into())
}

async fn locate_node(runner: &impl Runner) -> Result<PathBuf, String> {
    let stdout = runner
        .run(CommandSpec::new("node").arg("-e").arg(NODE_INFO))
        .await?;
    parse_node_info(&stdout)
}

fn ready_version(bytes: &[u8]) -> Result<String, String> {
    let result: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|_| "cannot read managed browser driver readiness".to_string())?;
    match (
        result.get("version").and_then(serde_json::Value::as_str),
        result
            .get("packageVersion")
            .and_then(serde_json::Value::as_str),
    ) {
        (Some("1.59.4" | "v1.59.4"), Some(raw @ ("1.59.4" | "v1.59.4"))) => Ok(raw.into()),
        _ => Err("managed browser driver version mismatch".into()),
    }
}

async fn ready(root: &Path, node: &Path, runner: &impl Runner) -> Result<String, String> {
    let stdout = runner
        .run(
            CommandSpec::new(node)
                .arg("--input-type=module")
                .arg("-e")
                .arg(READY)
                .current_dir(root),
        )
        .await?;
    ready_version(&stdout)
}

fn npm_command(root: &Path) -> CommandSpec {
    let proxy = std::env::var_os("TURBO_SURF_PROXY");
    let node_options = std::env::var_os("NODE_OPTIONS");
    npm_command_with_proxy(root, proxy.as_deref(), node_options.as_deref())
}

fn socks4_node_options(
    proxy: &std::ffi::OsStr,
    inherited: Option<&std::ffi::OsStr>,
) -> Option<std::ffi::OsString> {
    let scheme = proxy
        .to_str()
        .and_then(|value| url::Url::parse(value).ok())?;
    if scheme.scheme() != "socks4" {
        return None;
    }
    let mut options = inherited.unwrap_or_default().to_owned();
    if !options.is_empty() {
        options.push(" ");
    }
    // npm's SOCKS4 agent uses dns.lookup without a family hint. The first
    // localhost result must be IPv4; keep every existing host Node option.
    options.push("--dns-result-order=ipv4first");
    Some(options)
}

fn npm_effective_proxy(proxy: &std::ffi::OsStr) -> std::ffi::OsString {
    let remote_dns = proxy
        .to_str()
        .and_then(|value| value.split_once(':'))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("socks5"));
    match remote_dns {
        // Shared SOCKS5 means proxy DNS. npm's raw socks5 spelling means local
        // DNS, so alter only the child scheme and keep the rest byte-for-byte.
        Some((_, remainder)) => format!("socks5h:{remainder}").into(),
        None => proxy.to_owned(),
    }
}

fn npm_command_with_proxy(
    root: &Path,
    proxy: Option<&std::ffi::OsStr>,
    node_options: Option<&std::ffi::OsStr>,
) -> CommandSpec {
    let proxy = proxy.filter(|proxy| !proxy.is_empty());
    #[cfg(not(windows))]
    let command = CommandSpec::new("npm")
        .arg("ci")
        .arg("--ignore-scripts")
        .arg("--no-audit")
        .arg("--no-fund");
    #[cfg(windows)]
    let command = CommandSpec::new("cmd.exe")
        .arg("/d")
        .arg("/s")
        .arg("/c")
        .arg(if proxy.is_some() {
            "npm.cmd ci --ignore-scripts --no-audit --no-fund --noproxy="
        } else {
            "npm.cmd ci --ignore-scripts --no-audit --no-fund"
        });
    let mut command = command
        .current_dir(root)
        .env("PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD", "1")
        .env("PATCHRIGHT_SKIP_BROWSER_DOWNLOAD", "1")
        .env("npm_config_update_notifier", "false");
    if let Some(proxy) = proxy {
        let effective_proxy = npm_effective_proxy(proxy);
        #[cfg(not(windows))]
        {
            command = command.arg("--noproxy=");
        }
        command = command
            .env("HTTP_PROXY", &effective_proxy)
            .env("HTTPS_PROXY", &effective_proxy)
            .env("http_proxy", &effective_proxy)
            .env("https_proxy", &effective_proxy)
            .env("npm_config_proxy", &effective_proxy)
            .env("npm_config_https_proxy", &effective_proxy)
            .env("NPM_CONFIG_PROXY", &effective_proxy)
            .env("NPM_CONFIG_HTTPS_PROXY", &effective_proxy)
            .env("NO_PROXY", "")
            .env("no_proxy", "")
            .env("npm_config_noproxy", "")
            .env("NPM_CONFIG_NOPROXY", "");
        if let Some(options) = socks4_node_options(proxy, node_options) {
            command = command.env("NODE_OPTIONS", options);
        }
    }
    command
}

fn retire_invalid(path: &Path, root: &Path) -> Result<Option<Staging>, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                return Err("browser runtime cache entry must be a real directory".into());
            }
            let retired = Staging(stage_path(root, "runtime-invalid"));
            fs::rename(path, &retired.0)
                .map_err(|_| "cannot retire invalid browser runtime cache".to_string())?;
            Ok(Some(retired))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("cannot inspect browser runtime cache entry".into()),
    }
}

fn runtime(node: PathBuf, root: &Path, cached: bool, package_version: String) -> Runtime {
    Runtime {
        node,
        script: root.join("managed.mjs"),
        legacy_script: root.join("legacy.mjs"),
        cached,
        driver_version: DRIVER_VERSION.into(),
        package_version,
    }
}

async fn ensure_inner(
    root: &Path,
    progress: impl Fn(&str),
    runner: &impl Runner,
) -> Result<Runtime, String> {
    create_root(root)?;
    progress("waiting for browser runtime cache");
    let _lock = acquire_lock(root, LOCK_WAIT).await?;
    progress("checking host Node");
    let node = locate_node(runner).await?;
    let target = root.join(format!("runtime-{}", runtime_key()));
    if valid_files(&target) {
        if let Ok(package_version) = ready(&target, &node, runner).await {
            return Ok(runtime(node, &target, true, package_version));
        }
    }
    let _retired = retire_invalid(&target, root)?;
    let stage = create_stage(root)?;
    progress("installing pinned browser driver");
    runner.run(npm_command(&stage.0)).await?;
    if !valid_files(&stage.0) {
        return Err("browser runtime embedded files changed during install".into());
    }
    progress("checking installed browser driver");
    let package_version = ready(&stage.0, &node, runner).await?;
    fs::rename(&stage.0, &target)
        .map_err(|_| "cannot publish browser runtime cache".to_string())?;
    Ok(runtime(node, &target, false, package_version))
}

/// Provisioning is host-opted-in. No browser or guest page runs here.
pub(crate) async fn ensure(root: &Path, progress: impl Fn(&str)) -> Result<Runtime, String> {
    if turbo_surf_core::network_policy::configured() {
        return Err("External browser sidecars are disabled by host network policy".into());
    }
    tokio::time::timeout(MAX_SETUP, ensure_inner(root, progress, &HostRunner))
        .await
        .map_err(|_| "browser runtime setup deadline exceeded".to_string())?
}

#[cfg(test)]
#[path = "sidecar_runtime_tests.rs"]
mod tests;
