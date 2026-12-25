//! Opt-in Chrome for Testing installs from the official release manifest.
//!
//! The archive digest protects the local cache. The upstream manifest has no
//! signed digest; provenance is HTTPS to the fixed official manifest and bucket.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncReadExt;

const MANIFEST: &str = "https://googlechromelabs.github.io/chrome-for-testing/last-known-good-versions-with-downloads.json";
const MAX_MANIFEST: usize = 2 * 1024 * 1024;
const MAX_ARCHIVE: usize = 512 * 1024 * 1024;
const MAX_EXPANDED: u64 = 2 * 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 30_000;
const MAX_RECEIPT: u64 = 16 * 1024 * 1024;
const PROVENANCE: &str = "official-https-manifest-and-bucket; sha256-is-local-cache-integrity-not-an-upstream-signed-digest";
static SERIAL: AtomicU64 = AtomicU64::new(0);

/// The caller must explicitly opt into downloading and running Chrome.
#[derive(Clone, Debug)]
pub struct InstallOptions {
    pub cache_dir: PathBuf,
    pub channel: String,
    pub force_refresh: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct InstalledBrowser {
    pub version: String,
    pub path: PathBuf,
    pub archive_sha256: String,
    pub cached: bool,
    pub provenance: String,
    pub platform: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct Asset {
    version: String,
    platform: String,
    url: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Entry {
    Directory,
    File {
        sha256: String,
        size: u64,
        mode: u32,
    },
    Link {
        target: String,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    schema: u8,
    asset: Asset,
    archive_sha256: String,
    entries: BTreeMap<String, Entry>,
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = remove_owned(&self.0);
    }
}

struct Cancel(Arc<AtomicBool>);

impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        Err("browser install cancelled".into())
    } else {
        Ok(())
    }
}

fn error(context: &str, error: impl std::fmt::Display) -> String {
    format!("browser install {context}: {error}")
}

fn platform_for(os: &str, arch: &str) -> Result<&'static str, String> {
    match (os, arch) {
        ("linux", "x86_64") => Ok("linux64"),
        ("linux", "aarch64") => Ok("linux-arm64"),
        ("macos", "aarch64") => Ok("mac-arm64"),
        ("macos", "x86_64") => Ok("mac-x64"),
        ("windows", "x86_64") => Ok("win64"),
        _ => Err(format!("browser install unsupported host {os}/{arch}")),
    }
}

fn channel_name(channel: &str) -> Result<&'static str, String> {
    match channel {
        "stable" => Ok("Stable"),
        "beta" => Ok("Beta"),
        "dev" => Ok("Dev"),
        "canary" => Ok("Canary"),
        _ => Err("browser install channel must be stable, beta, dev or canary".into()),
    }
}

fn valid_version(version: &str) -> bool {
    let parts: Vec<_> = version.split('.').collect();
    version.len() <= 40
        && parts.len() == 4
        && parts.iter().all(|part| {
            part.parse::<u32>()
                .is_ok_and(|number| number.to_string() == *part)
        })
}

fn archive_url(version: &str, platform: &str) -> String {
    format!("https://storage.googleapis.com/chrome-for-testing-public/{version}/{platform}/chrome-{platform}.zip")
}

fn select_asset(bytes: &[u8], channel: &str, platform: &str) -> Result<Asset, String> {
    let manifest: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|e| error("manifest JSON", e))?;
    let release = &manifest["channels"][channel_name(channel)?];
    let version = release["version"]
        .as_str()
        .filter(|version| valid_version(version))
        .ok_or("browser install manifest has no valid release version")?;
    let downloads = release["downloads"]["chrome"]
        .as_array()
        .ok_or("browser install manifest has no Chrome downloads")?;
    let matches: Vec<_> = downloads
        .iter()
        .filter(|entry| entry["platform"] == platform)
        .collect();
    if matches.len() != 1 {
        return Err("browser install manifest needs exactly one host download".into());
    }
    let expected = archive_url(version, platform);
    if matches[0]["url"].as_str() != Some(expected.as_str()) {
        return Err(
            "browser install download is not the exact official version/platform URL".into(),
        );
    }
    Ok(Asset {
        version: version.into(),
        platform: platform.into(),
        url: expected,
    })
}

fn executable(asset: &Asset) -> PathBuf {
    let suffix = match asset.platform.as_str() {
        "mac-arm64" | "mac-x64" => {
            "Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing"
        }
        "win64" => "chrome.exe",
        _ => "chrome",
    };
    PathBuf::from(format!("chrome-{}/{}", asset.platform, suffix))
}

async fn download(url: &str, limit: usize) -> Result<Vec<u8>, String> {
    let options = crate::net::FetchOptions {
        max_bytes: Some(limit),
        max_redirects: Some(0),
        allow_non_html: true,
        ..Default::default()
    };
    let (final_url, bytes, status) = tokio::time::timeout(
        Duration::from_secs(300),
        crate::net::fetch_bytes(url, options),
    )
    .await
    .map_err(|_| "browser install download deadline exceeded".to_string())?
    .map_err(|e| error("download", e))?;
    if final_url != url || status != 200 {
        return Err(format!(
            "browser install rejected response status {status} or redirect"
        ));
    }
    Ok(bytes)
}

#[async_trait::async_trait]
trait DownloadSource: Send + Sync {
    async fn fetch(&self, url: &str, limit: usize) -> Result<Vec<u8>, String>;
}

struct OfficialSource;

#[async_trait::async_trait]
impl DownloadSource for OfficialSource {
    async fn fetch(&self, url: &str, limit: usize) -> Result<Vec<u8>, String> {
        download(url, limit).await
    }
}

fn open_lock(root: &Path) -> Result<File, String> {
    let path = root.join("install.lock");
    if let Ok(metadata) = fs::symlink_metadata(&path) {
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err("browser install lock must be a regular file".into());
        }
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|e| error("open lock", e))
}

async fn acquire_lock(root: &Path) -> Result<File, String> {
    let file = open_lock(root)?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(360);
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) => {}
            Err(std::fs::TryLockError::Error(e)) => return Err(error("lock", e)),
        }
        if tokio::time::Instant::now() >= deadline {
            return Err("browser install cache lock deadline exceeded".into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn locked_worker<T: Send + 'static>(
    lock: &Arc<File>,
    context: &'static str,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let lease = Arc::clone(lock);
    tokio::task::spawn_blocking(move || {
        let outcome = work();
        // Cancellation may drop the awaiting future. The worker must retain
        // the OS lock until its last cache read/write and cleanup have ended.
        drop(lease);
        outcome
    })
    .await
    .map_err(|e| error(context, e))?
}

fn private_directory(path: &Path) -> Result<(), String> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path).map_err(|e| error("create scratch", e))
}

fn new_scratch(root: &Path) -> Result<Scratch, String> {
    let clock = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| error("clock", e))?
        .as_nanos();
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
    let path = root.join(format!(".install-{}-{clock}-{serial}", std::process::id()));
    private_directory(&path)?;
    Ok(Scratch(path))
}

fn remove_owned(path: &Path) -> std::io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() && !metadata.file_type().is_symlink() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

fn relative_path(raw: &str) -> Result<PathBuf, String> {
    let value = raw.trim_end_matches('/');
    let valid = !value.is_empty()
        && value.len() <= 1024
        && !value.contains(['\\', ':'])
        && value.split('/').count() <= 64
        && value.split('/').all(valid_component);
    if !valid {
        return Err("browser install archive has an unsafe path".into());
    }
    Ok(PathBuf::from(value))
}

fn valid_component(component: &str) -> bool {
    !component.is_empty()
        && component != "."
        && component != ".."
        && component.len() <= 255
        && !component.ends_with(['.', ' '])
        && !component.chars().any(char::is_control)
        && !windows_reserved(component)
}

fn windows_reserved(component: &str) -> bool {
    let stem = component
        .split('.')
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}

fn entry_path(raw: &str, platform: &str) -> Result<PathBuf, String> {
    let path = relative_path(raw)?;
    if path.components().next().map(|part| part.as_os_str())
        != Some(std::ffi::OsStr::new(&format!("chrome-{platform}")))
    {
        return Err("browser install archive has the wrong platform root".into());
    }
    Ok(path)
}

fn hash_file(path: &Path, cancel: &AtomicBool) -> Result<(String, u64), String> {
    let mut file = File::open(path).map_err(|e| error("read cached file", e))?;
    let mut digest = Sha256::new();
    let mut size = 0;
    let mut buffer = [0; 65_536];
    loop {
        check_cancel(cancel)?;
        let count = file.read(&mut buffer).map_err(|e| error("hash file", e))?;
        if count == 0 {
            return Ok((format!("{:x}", digest.finalize()), size));
        }
        size += count as u64;
        if size > MAX_EXPANDED {
            return Err("browser install cached file exceeds limit".into());
        }
        digest.update(&buffer[..count]);
    }
}

fn hash_bytes(bytes: &[u8], cancel: &AtomicBool) -> Result<String, String> {
    let mut digest = Sha256::new();
    for chunk in bytes.chunks(65_536) {
        check_cancel(cancel)?;
        digest.update(chunk);
    }
    Ok(format!("{:x}", digest.finalize()))
}

#[cfg(unix)]
fn mode_of(metadata: &fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o777
}

#[cfg(not(unix))]
fn mode_of(_: &fs::Metadata) -> u32 {
    0
}

fn file_record(path: &Path, cancel: &AtomicBool) -> Result<Entry, String> {
    let metadata = fs::symlink_metadata(path).map_err(|e| error("cached metadata", e))?;
    if metadata.file_type().is_symlink() {
        let target = fs::read_link(path).map_err(|e| error("cached symlink", e))?;
        return Ok(Entry::Link {
            target: target
                .to_str()
                .ok_or("browser install non-UTF8 symlink")?
                .into(),
        });
    }
    if metadata.is_dir() {
        return Ok(Entry::Directory);
    }
    if !metadata.is_file() {
        return Err("browser install cache has a special file".into());
    }
    let (sha256, size) = hash_file(path, cancel)?;
    Ok(Entry::File {
        sha256,
        size,
        mode: mode_of(&metadata),
    })
}

fn collect_entries(
    root: &Path,
    directory: &Path,
    entries: &mut BTreeMap<String, Entry>,
    total_bytes: &mut u64,
    cancel: &AtomicBool,
) -> Result<(), String> {
    check_cancel(cancel)?;
    for item in fs::read_dir(directory).map_err(|e| error("scan cache", e))? {
        let path = item.map_err(|e| error("scan entry", e))?.path();
        let relative = path
            .strip_prefix(root)
            .map_err(|e| error("cache path", e))?;
        let name = relative
            .to_str()
            .ok_or("browser install non-UTF8 cache path")?
            .replace('\\', "/");
        let metadata = fs::symlink_metadata(&path).map_err(|e| error("scan metadata", e))?;
        if metadata.is_file() {
            *total_bytes = total_bytes
                .checked_add(metadata.len())
                .filter(|size| *size <= MAX_EXPANDED)
                .ok_or("browser install cached total byte limit exceeded")?;
        }
        let record = file_record(&path, cancel)?;
        let recurse = matches!(record, Entry::Directory);
        entries.insert(name, record);
        if entries.len() > MAX_ENTRIES {
            return Err("browser install cache entry limit exceeded".into());
        }
        if recurse {
            collect_entries(root, &path, entries, total_bytes, cancel)?;
        }
    }
    Ok(())
}

fn directory_entries(root: &Path, cancel: &AtomicBool) -> Result<BTreeMap<String, Entry>, String> {
    let mut entries = BTreeMap::new();
    collect_entries(root, root, &mut entries, &mut 0, cancel)?;
    Ok(entries)
}

fn copy_entry<R: Read>(
    source: &mut R,
    path: &Path,
    expected: u64,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| error("create extracted file", e))?;
    let mut copied = 0;
    let mut buffer = [0; 65_536];
    loop {
        check_cancel(cancel)?;
        let count = source.read(&mut buffer).map_err(|e| error("unzip", e))?;
        if count == 0 {
            break;
        }
        copied += count as u64;
        if copied > expected {
            return Err("browser install archive size disagrees with its directory".into());
        }
        output
            .write_all(&buffer[..count])
            .map_err(|e| error("write extracted file", e))?;
    }
    if copied != expected {
        return Err("browser install truncated archive entry".into());
    }
    output
        .sync_all()
        .map_err(|e| error("sync extracted file", e))
}

fn validate_link(path: &Path, target: &str) -> Result<(), String> {
    if target.is_empty() || target.len() > 1024 || target.contains(['\\', ':']) {
        return Err("browser install unsafe symlink target".into());
    }
    let mut depth = path.components().count().saturating_sub(1);
    for part in target.split('/') {
        match part {
            "" => return Err("browser install absolute/empty symlink target".into()),
            "." => {}
            ".." => {
                depth = depth
                    .checked_sub(1)
                    .ok_or("browser install symlink escapes install root")?;
            }
            value if valid_component(value) => depth += 1,
            _ => return Err("browser install unsafe symlink component".into()),
        }
    }
    Ok(())
}

#[cfg(unix)]
fn make_link(path: &Path, target: &str) -> Result<(), String> {
    std::os::unix::fs::symlink(target, path).map_err(|e| error("create symlink", e))
}

#[cfg(not(unix))]
fn make_link(_: &Path, _: &str) -> Result<(), String> {
    Err("browser install archive symlinks are unsupported on this host".into())
}

fn finish_links(root: &Path, links: &[(PathBuf, String)]) -> Result<(), String> {
    let canonical_root = root.canonicalize().map_err(|e| error("symlink root", e))?;
    for (path, target) in links {
        validate_link(path, target)?;
        make_link(&root.join(path), target)?;
    }
    for (path, _) in links {
        let resolved = root
            .join(path)
            .canonicalize()
            .map_err(|e| error("resolve symlink (broken or cyclic)", e))?;
        if !resolved.starts_with(&canonical_root) {
            return Err("browser install symlink resolves outside install root".into());
        }
    }
    Ok(())
}

fn set_mode(path: &Path, mode: Option<u32>) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = mode.unwrap_or(0o644) & 0o755;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
            .map_err(|e| error("extracted permissions", e))?;
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
    Ok(())
}

fn extract(bytes: Vec<u8>, root: &Path, asset: &Asset, cancel: &AtomicBool) -> Result<(), String> {
    let mut archive =
        zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| error("ZIP directory", e))?;
    if archive.is_empty() || archive.len() > MAX_ENTRIES {
        return Err("browser install archive entry count out of range".into());
    }
    let mut names = BTreeSet::new();
    let mut links = Vec::new();
    let mut expanded = 0u64;
    for index in 0..archive.len() {
        check_cancel(cancel)?;
        let mut entry = archive.by_index(index).map_err(|e| error("ZIP entry", e))?;
        let path = entry_path(entry.name(), &asset.platform)?;
        let key = path.to_string_lossy().to_lowercase();
        if !names.insert(key) {
            return Err("browser install archive has duplicate/case-aliased paths".into());
        }
        expanded = expanded
            .checked_add(entry.size())
            .filter(|size| *size <= MAX_EXPANDED)
            .ok_or("browser install archive expanded byte limit exceeded")?;
        extract_entry(root, &path, &mut entry, &mut links, cancel)?;
    }
    finish_links(root, &links)
}

fn extract_entry(
    root: &Path,
    relative: &Path,
    entry: &mut zip::read::ZipFile<'_>,
    links: &mut Vec<(PathBuf, String)>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let path = root.join(relative);
    if entry.is_dir() {
        if !matches!(entry.unix_mode().unwrap_or(0) & 0o170000, 0 | 0o040000) {
            return Err("browser install directory has a conflicting file type".into());
        }
        return fs::create_dir_all(path).map_err(|e| error("create extracted directory", e));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| error("create extracted parent", e))?;
    }
    let mode = entry.unix_mode();
    match mode.unwrap_or(0o100644) & 0o170000 {
        0o120000 => {
            if entry.size() > 1024 {
                return Err("browser install symlink target exceeds limit".into());
            }
            let mut target = String::new();
            let expected = entry.size();
            entry
                .take(1025)
                .read_to_string(&mut target)
                .map_err(|e| error("read symlink", e))?;
            if target.len() > 1024 || target.len() as u64 != expected {
                return Err("browser install symlink size disagrees with directory".into());
            }
            links.push((relative.to_owned(), target));
            Ok(())
        }
        0 | 0o100000 => {
            let expected = entry.size();
            copy_entry(entry, &path, expected, cancel)?;
            set_mode(&path, mode)
        }
        _ => Err("browser install archive has a special file".into()),
    }
}

async fn verify_version(path: &Path, version: &str) -> Result<(), String> {
    let mut child = tokio::process::Command::new(path)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| error("launch version check", e))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or("browser install missing version stdout")?
        .take(4097);
    let mut stderr = child
        .stderr
        .take()
        .ok_or("browser install missing version stderr")?
        .take(4097);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let outcome = tokio::time::timeout(Duration::from_secs(10), async {
        let (status, _, _) = tokio::try_join!(
            child.wait(),
            stdout.read_to_end(&mut out),
            stderr.read_to_end(&mut err)
        )?;
        Ok::<_, std::io::Error>(status)
    })
    .await;
    let status = match outcome {
        Ok(result) => result.map_err(|e| error("version output", e))?,
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err("browser install version check deadline exceeded".into());
        }
    };
    validate_version_output(status.success(), &out, &err, version)
}

fn validate_version_output(
    success: bool,
    out: &[u8],
    err: &[u8],
    version: &str,
) -> Result<(), String> {
    if !success || out.len() > 4096 || err.len() > 4096 {
        return Err("browser install version check failed or exceeded output limit".into());
    }
    let output = std::str::from_utf8(out).map_err(|e| error("version UTF-8", e))?;
    let valid = output
        .trim()
        .strip_prefix("Google Chrome for Testing ")
        .is_some_and(|actual| actual == version);
    if !valid {
        return Err("browser install executable version does not match official manifest".into());
    }
    Ok(())
}

fn install_name(asset: &Asset, sha: &str) -> String {
    format!("{}-{}-{sha}", asset.version, asset.platform)
}

fn receipt_path(root: &Path, channel: &str, platform: &str) -> PathBuf {
    root.join(format!("{channel}-{platform}.json"))
}

fn read_receipt(path: &Path) -> Result<Receipt, String> {
    let metadata = fs::symlink_metadata(path).map_err(|e| error("receipt metadata", e))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > MAX_RECEIPT {
        return Err("browser install invalid receipt file".into());
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|e| error("open receipt", e))?
        .take(MAX_RECEIPT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| error("read receipt", e))?;
    if bytes.len() as u64 > MAX_RECEIPT {
        return Err("browser install receipt grew beyond limit".into());
    }
    let receipt: Receipt = serde_json::from_slice(&bytes).map_err(|e| error("receipt JSON", e))?;
    if receipt.schema != 1
        || receipt.archive_sha256.len() != 64
        || !receipt
            .archive_sha256
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
        || receipt.entries.len() > MAX_ENTRIES
    {
        return Err("browser install invalid receipt schema or digest".into());
    }
    Ok(receipt)
}

fn cached_install(
    root: &Path,
    channel: &str,
    asset: &Asset,
    cancel: &AtomicBool,
) -> Result<InstalledBrowser, String> {
    let receipt = read_receipt(&receipt_path(root, channel, &asset.platform))?;
    if receipt.asset != *asset {
        return Err("browser install cached release differs from manifest".into());
    }
    let directory = root
        .join("versions")
        .join(install_name(asset, &receipt.archive_sha256));
    let metadata = fs::symlink_metadata(&directory).map_err(|e| error("cached directory", e))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err("browser install cached root must be a real directory".into());
    }
    if directory_entries(&directory, cancel)? != receipt.entries {
        return Err("browser install cache integrity check failed".into());
    }
    Ok(installed(asset, &directory, &receipt.archive_sha256, true))
}

fn installed(asset: &Asset, root: &Path, sha: &str, cached: bool) -> InstalledBrowser {
    InstalledBrowser {
        version: asset.version.clone(),
        path: root.join(executable(asset)),
        archive_sha256: sha.into(),
        cached,
        provenance: PROVENANCE.into(),
        platform: asset.platform.clone(),
    }
}

fn atomic_receipt(path: &Path, receipt: &Receipt) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or("browser install receipt has no parent")?;
    let temp = new_scratch(parent)?;
    let file = temp.0.join("receipt.json");
    let bytes = serde_json::to_vec(receipt).map_err(|e| error("serialize receipt", e))?;
    let mut output = File::create(&file).map_err(|e| error("create receipt", e))?;
    output
        .write_all(&bytes)
        .map_err(|e| error("write receipt", e))?;
    output.sync_all().map_err(|e| error("sync receipt", e))?;
    drop(output);
    fs::rename(&file, path).map_err(|e| error("commit receipt", e))
}

fn commit_install(
    root: &Path,
    scratch: Scratch,
    receipt: Receipt,
    channel: &str,
    cancel: &AtomicBool,
) -> Result<InstalledBrowser, String> {
    let directory = root
        .join("versions")
        .join(install_name(&receipt.asset, &receipt.archive_sha256));
    let existing = fs::symlink_metadata(&directory).ok();
    let intact = existing
        .as_ref()
        .is_some_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
        && directory_entries(&directory, cancel).is_ok_and(|entries| entries == receipt.entries);
    check_cancel(cancel)?;
    if !intact {
        // A complete replacement is ready before a corrupt old cache is retired.
        if existing.is_some() {
            remove_owned(&directory).map_err(|e| error("retire old cache", e))?;
        }
        fs::rename(&scratch.0, &directory).map_err(|e| error("commit browser", e))?;
    }
    atomic_receipt(
        &receipt_path(root, channel, &receipt.asset.platform),
        &receipt,
    )?;
    Ok(installed(
        &receipt.asset,
        &directory,
        &receipt.archive_sha256,
        false,
    ))
}

/// Fetch the selected release, validate its cache or install it, and launch
/// `--version` before returning readiness. Dropping this future cancels its work.
pub async fn ensure(
    options: InstallOptions,
    progress: impl Fn(&str) + Send + Sync + 'static,
) -> Result<InstalledBrowser, String> {
    if crate::network_policy::configured() {
        return Err("External browser sidecars are disabled by host network policy".into());
    }
    channel_name(&options.channel)?;
    let platform = platform_for(std::env::consts::OS, std::env::consts::ARCH)?;
    ensure_with(options, progress, &OfficialSource, platform).await
}

fn open_cache_root(cache_dir: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(cache_dir.join("versions")).map_err(|e| error("create cache", e))?;
    let root = cache_dir
        .canonicalize()
        .map_err(|e| error("cache root", e))?;
    let versions =
        fs::symlink_metadata(root.join("versions")).map_err(|e| error("versions directory", e))?;
    if !versions.is_dir() || versions.file_type().is_symlink() {
        return Err("browser install versions must be a real directory".into());
    }
    Ok(root)
}

async fn ensure_with(
    options: InstallOptions,
    progress: impl Fn(&str) + Send + Sync + 'static,
    source: &impl DownloadSource,
    platform: &str,
) -> Result<InstalledBrowser, String> {
    channel_name(&options.channel)?;
    let root = open_cache_root(&options.cache_dir)?;
    let lock = Arc::new(acquire_lock(&root).await?);
    let cancel = Cancel(Arc::new(AtomicBool::new(false)));
    progress("resolving");
    let bytes = source.fetch(MANIFEST, MAX_MANIFEST).await?;
    let asset = select_asset(&bytes, &options.channel, platform)?;
    if !options.force_refresh {
        progress("checking_cache");
        let cached_root = root.clone();
        let cached_asset = asset.clone();
        let channel = options.channel.clone();
        let flag = cancel.0.clone();
        let result = locked_worker(&lock, "cache worker", move || {
            cached_install(&cached_root, &channel, &cached_asset, &flag)
        })
        .await;
        if let Ok(cached) = result {
            if verify_version(&cached.path, &cached.version).await.is_ok() {
                progress("complete");
                return Ok(cached);
            }
        }
    }
    progress("downloading");
    let archive = source.fetch(&asset.url, MAX_ARCHIVE).await?;
    let scratch = new_scratch(&root)?;
    let extract_asset = asset.clone();
    let flag = cancel.0.clone();
    progress("extracting");
    let (scratch, entries, archive_sha256) = locked_worker(&lock, "extract worker", move || {
        let digest = hash_bytes(&archive, &flag)?;
        extract(archive, &scratch.0, &extract_asset, &flag)?;
        let entries = directory_entries(&scratch.0, &flag)?;
        Ok::<_, String>((scratch, entries, digest))
    })
    .await?;
    progress("verifying");
    verify_version(&scratch.0.join(executable(&asset)), &asset.version).await?;
    check_cancel(&cancel.0)?;
    let receipt = Receipt {
        schema: 1,
        asset,
        archive_sha256,
        entries,
    };
    let flag = cancel.0.clone();
    let installed = locked_worker(&lock, "commit worker", move || {
        commit_install(&root, scratch, receipt, &options.channel, &flag)
    })
    .await?;
    progress("complete");
    Ok(installed)
}

#[cfg(test)]
#[path = "browser_install_tests.rs"]
mod tests;
