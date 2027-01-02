use super::*;
use std::io::Cursor;
use std::sync::Mutex;
use zip::write::SimpleFileOptions;

const VERSION: &str = "159.0.8154.112";

fn temp() -> Scratch {
    new_scratch(&std::env::temp_dir().canonicalize().unwrap()).unwrap()
}

fn asset() -> Asset {
    Asset {
        version: VERSION.into(),
        platform: "linux64".into(),
        url: archive_url(VERSION, "linux64"),
    }
}

fn manifest(platform: &str) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "channels":{"Stable":{"version":VERSION,"downloads":{"chrome":[{
            "platform":platform,"url":archive_url(VERSION,platform)
        }]}}}
    }))
    .unwrap()
}

fn zip(files: &[(&str, &[u8], u32)], links: &[(&str, &str)]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data, mode) in files {
        let options = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .unix_permissions(*mode);
        writer.start_file(*name, options).unwrap();
        writer.write_all(data).unwrap();
    }
    for (name, target) in links {
        writer
            .add_symlink(*name, *target, SimpleFileOptions::default())
            .unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn clear() -> AtomicBool {
    AtomicBool::new(false)
}

#[test]
fn platform_channels_versions_and_executable_paths_are_exact() {
    for (os, arch, expected) in [
        ("linux", "x86_64", "linux64"),
        ("linux", "aarch64", "linux-arm64"),
        ("macos", "aarch64", "mac-arm64"),
        ("macos", "x86_64", "mac-x64"),
        ("windows", "x86_64", "win64"),
    ] {
        assert_eq!(platform_for(os, arch).unwrap(), expected);
    }
    assert!(platform_for("windows", "aarch64").is_err());
    for (input, output) in [
        ("stable", "Stable"),
        ("beta", "Beta"),
        ("dev", "Dev"),
        ("canary", "Canary"),
    ] {
        assert_eq!(channel_name(input).unwrap(), output);
    }
    assert!(channel_name("Stable").is_err());
    assert!(valid_version(VERSION));
    for input in [
        "",
        "159.1.2",
        "159.1.2.3.4",
        "159.00.2.3",
        "159.-1.2.3",
        "a.1.2.3",
        "4294967296.1.2.3",
        "159/../../tmp",
    ] {
        assert!(!valid_version(input), "{input}");
    }
    let mut input = asset();
    assert_eq!(executable(&input), PathBuf::from("chrome-linux64/chrome"));
    input.platform = "win64".into();
    assert_eq!(executable(&input), PathBuf::from("chrome-win64/chrome.exe"));
    for platform in ["mac-arm64", "mac-x64"] {
        input.platform = platform.into();
        assert!(executable(&input)
            .ends_with("Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing"));
    }
}

#[test]
fn manifest_rejects_missing_duplicate_and_nonofficial_downloads() {
    assert_eq!(
        select_asset(&manifest("linux64"), "stable", "linux64").unwrap(),
        asset()
    );
    assert!(select_asset(b"broken", "stable", "linux64")
        .unwrap_err()
        .contains("JSON"));
    assert!(select_asset(b"{}", "stable", "linux64").is_err());
    assert!(select_asset(&manifest("linux64"), "unknown", "linux64").is_err());
    assert!(select_asset(&manifest("linux64"), "stable", "linux-arm64").is_err());
    let mut input: serde_json::Value = serde_json::from_slice(&manifest("linux64")).unwrap();
    input["channels"]["Stable"]["downloads"] = serde_json::Value::Null;
    assert!(select_asset(&serde_json::to_vec(&input).unwrap(), "stable", "linux64").is_err());
    let mut input: serde_json::Value = serde_json::from_slice(&manifest("linux64")).unwrap();
    let first = input["channels"]["Stable"]["downloads"]["chrome"][0].clone();
    input["channels"]["Stable"]["downloads"]["chrome"]
        .as_array_mut()
        .unwrap()
        .push(first);
    assert!(select_asset(&serde_json::to_vec(&input).unwrap(), "stable", "linux64").is_err());
    for url in ["http://storage.googleapis.com/untrusted.zip", "https://evil.test/chrome.zip", "https://storage.googleapis.com/chrome-for-testing-public/159.0.8154.112/linux64/chrome-linux64.zip?x=1"] {
        let mut input: serde_json::Value = serde_json::from_slice(&manifest("linux64")).unwrap();
        input["channels"]["Stable"]["downloads"]["chrome"][0]["url"] = url.into();
        assert!(select_asset(&serde_json::to_vec(&input).unwrap(), "stable", "linux64").unwrap_err().contains("official"));
    }
}

#[test]
fn archive_paths_reject_escape_windows_devices_and_depth() {
    assert_eq!(
        relative_path("chrome-linux64/dir/file/").unwrap(),
        PathBuf::from("chrome-linux64/dir/file")
    );
    for path in [
        "",
        "/root",
        "../x",
        "a/../x",
        "a/./x",
        "a//x",
        "C:/x",
        "a\\x",
        "a/CON",
        "a/nul.txt",
        "a/COM1",
        "a/lpt9.txt",
        "a/trailing.",
        "a/trailing ",
        "a/\nfile",
    ] {
        assert!(relative_path(path).is_err(), "{path:?}");
    }
    assert!(relative_path(&"a/".repeat(65)).is_err());
    assert!(relative_path(&"a".repeat(1025)).is_err());
    assert!(relative_path(&"a".repeat(256)).is_err());
    assert!(entry_path("chrome-win64/chrome.exe", "linux64").is_err());
    assert!(entry_path("chrome-linux64-suffix/chrome", "linux64").is_err());
    assert!(valid_component("lpt0"));
    assert!(valid_component("COM10"));
    assert!(!windows_reserved("example.txt"));
}

#[test]
fn link_target_validation_keeps_relative_framework_links() {
    let path = Path::new("chrome-mac-arm64/App/Framework/Versions/Current");
    for target in [
        "159.0.8154.112",
        "../Versions/159.0.8154.112",
        "./159.0.8154.112",
    ] {
        validate_link(path, target).unwrap();
    }
    for target in [
        "",
        "/tmp",
        "C:/tmp",
        "..\\..\\tmp",
        "../../../../../outside",
        "a//b",
        "a/CON",
        "a/\0b",
    ] {
        assert!(validate_link(path, target).is_err(), "{target:?}");
    }
    assert!(validate_link(path, &"a".repeat(1025)).is_err());
}

#[test]
fn extraction_writes_bounded_regular_files_and_audits_every_entry() {
    let root = temp();
    let bytes = zip(
        &[
            ("chrome-linux64/chrome", b"binary", 0o755),
            ("chrome-linux64/resources/data", b"data", 0o644),
        ],
        &[],
    );
    extract(bytes, &root.0, &asset(), &clear()).unwrap();
    let entries = directory_entries(&root.0, &clear()).unwrap();
    assert_eq!(entries.len(), 4);
    assert_eq!(entries["chrome-linux64"], Entry::Directory);
    let Entry::File { sha256, size, .. } = &entries["chrome-linux64/chrome"] else {
        panic!("file record")
    };
    assert_eq!(*size, 6);
    assert_eq!(*sha256, format!("{:x}", Sha256::digest(b"binary")));
    assert_eq!(
        fs::read(root.0.join("chrome-linux64/resources/data")).unwrap(),
        b"data"
    );
    assert!(directory_entries(&root.0, &AtomicBool::new(true)).is_err());
    fs::write(
        root.0.join("chrome-linux64/resources/injected"),
        "unexpected",
    )
    .unwrap();
    assert_ne!(directory_entries(&root.0, &clear()).unwrap(), entries);
}

#[test]
fn extraction_rejects_bad_zip_escape_aliases_and_cancel() {
    let root = temp();
    assert!(extract(b"not a zip".to_vec(), &root.0, &asset(), &clear()).is_err());
    assert!(extract(zip(&[], &[]), &root.0, &asset(), &clear()).is_err());
    assert!(extract(
        zip(&[("../outside", b"x", 0o644)], &[]),
        &root.0,
        &asset(),
        &clear()
    )
    .is_err());
    assert!(extract(
        zip(&[("chrome-win64/chrome", b"x", 0o644)], &[]),
        &root.0,
        &asset(),
        &clear()
    )
    .is_err());
    let bytes = zip(
        &[
            ("chrome-linux64/A", b"one", 0o644),
            ("chrome-linux64/a", b"two", 0o644),
        ],
        &[],
    );
    assert!(extract(bytes, &root.0, &asset(), &clear())
        .unwrap_err()
        .contains("duplicate"));
    let bytes = zip(&[("chrome-linux64/chrome", b"x", 0o755)], &[]);
    assert!(extract(bytes, &root.0, &asset(), &AtomicBool::new(true)).is_err());
    let mut huge = zip(&[("chrome-linux64/huge", b"x", 0o644)], &[]);
    let central = huge
        .windows(4)
        .position(|bytes| bytes == b"PK\x01\x02")
        .unwrap();
    huge[central + 24..central + 28].copy_from_slice(&((MAX_EXPANDED + 1) as u32).to_le_bytes());
    assert!(extract(huge, &root.0, &asset(), &clear())
        .unwrap_err()
        .contains("expanded byte limit"));
}

#[cfg(unix)]
#[test]
fn extraction_accepts_internal_links_but_rejects_escape_cycles_and_parent_aliases() {
    let root = temp();
    let bytes = zip(
        &[("chrome-linux64/Versions/159/chrome", b"binary", 0o755)],
        &[
            ("chrome-linux64/Versions/Current", "159"),
            ("chrome-linux64/chrome", "Versions/Current/chrome"),
        ],
    );
    extract(bytes, &root.0, &asset(), &clear()).unwrap();
    assert_eq!(
        fs::read(root.0.join("chrome-linux64/chrome")).unwrap(),
        b"binary"
    );
    let entries = directory_entries(&root.0, &clear()).unwrap();
    assert_eq!(
        entries["chrome-linux64/chrome"],
        Entry::Link {
            target: "Versions/Current/chrome".into()
        }
    );
    for links in [
        vec![("chrome-linux64/link", "../../outside")],
        vec![("chrome-linux64/link", "/tmp")],
        vec![("chrome-linux64/a", "b"), ("chrome-linux64/b", "a")],
        vec![("chrome-linux64/broken", "absent")],
    ] {
        let target = temp();
        assert!(extract(zip(&[], &links), &target.0, &asset(), &clear()).is_err());
    }
    let target = temp();
    let bytes = zip(
        &[("chrome-linux64/alias/file", b"x", 0o644)],
        &[("chrome-linux64/alias", "real")],
    );
    assert!(extract(bytes, &target.0, &asset(), &clear()).is_err());
}

#[test]
fn copy_entry_rejects_size_mismatch_cancel_duplicate_and_missing_parent() {
    let root = temp();
    let path = root.0.join("file");
    copy_entry(&mut Cursor::new(b"abc"), &path, 3, &clear()).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"abc");
    assert!(copy_entry(&mut Cursor::new(b"abc"), &path, 3, &clear()).is_err());
    assert!(
        copy_entry(&mut Cursor::new(b"abc"), &root.0.join("long"), 2, &clear())
            .unwrap_err()
            .contains("size")
    );
    assert!(
        copy_entry(&mut Cursor::new(b"abc"), &root.0.join("short"), 4, &clear())
            .unwrap_err()
            .contains("truncated")
    );
    assert!(copy_entry(
        &mut Cursor::new(b"abc"),
        &root.0.join("cancel"),
        3,
        &AtomicBool::new(true)
    )
    .is_err());
    assert!(copy_entry(
        &mut Cursor::new(b"abc"),
        &root.0.join("missing/file"),
        3,
        &clear()
    )
    .is_err());
}

#[test]
fn version_output_requires_exact_chrome_for_testing_version() {
    validate_version_output(
        true,
        format!("Google Chrome for Testing {VERSION}\n").as_bytes(),
        b"",
        VERSION,
    )
    .unwrap();
    for output in [
        "Google Chrome 159.0.8154.112",
        "Google Chrome for Testing 159.0.1.1",
        "prefix Google Chrome for Testing 159.0.8154.112",
        "Google Chrome for Testing 159.0.8154.112 extra",
    ] {
        assert!(validate_version_output(true, output.as_bytes(), b"", VERSION).is_err());
    }
    assert!(validate_version_output(false, b"", b"", VERSION).is_err());
    assert!(validate_version_output(true, &[b'x'; 4097], b"", VERSION).is_err());
    assert!(validate_version_output(true, b"", &[b'x'; 4097], VERSION).is_err());
    assert!(validate_version_output(true, &[255], b"", VERSION).is_err());
}

fn receipt_for(root: &Path) -> Receipt {
    Receipt {
        schema: 1,
        asset: asset(),
        archive_sha256: "a".repeat(64),
        entries: directory_entries(root, &clear()).unwrap(),
    }
}

#[test]
fn cache_receipt_is_atomic_and_full_tree_integrity_is_required() {
    let root = temp();
    fs::create_dir(root.0.join("versions")).unwrap();
    let staged = new_scratch(&root.0).unwrap();
    extract(
        zip(&[("chrome-linux64/chrome", b"binary", 0o755)], &[]),
        &staged.0,
        &asset(),
        &clear(),
    )
    .unwrap();
    let receipt = receipt_for(&staged.0);
    let installed = commit_install(&root.0, staged, receipt, "stable", &clear()).unwrap();
    assert!(!installed.cached);
    assert!(installed.path.exists());
    let cached = cached_install(&root.0, "stable", &asset(), &clear()).unwrap();
    assert!(cached.cached);
    assert_eq!(cached.version, VERSION);
    assert_eq!(cached.provenance, PROVENANCE);
    fs::write(&cached.path, "corrupt").unwrap();
    assert!(cached_install(&root.0, "stable", &asset(), &clear())
        .unwrap_err()
        .contains("integrity"));
    let replacement = new_scratch(&root.0).unwrap();
    extract(
        zip(&[("chrome-linux64/chrome", b"new", 0o755)], &[]),
        &replacement.0,
        &asset(),
        &clear(),
    )
    .unwrap();
    let receipt = receipt_for(&replacement.0);
    commit_install(&root.0, replacement, receipt, "stable", &clear()).unwrap();
    assert_eq!(fs::read(&cached.path).unwrap(), b"new");
    cached_install(&root.0, "stable", &asset(), &clear()).unwrap();
    let mut different = asset();
    different.version = "160.0.1.1".into();
    assert!(cached_install(&root.0, "stable", &different, &clear()).is_err());
}

#[test]
fn receipt_rejects_oversize_malformed_and_wrong_schema_or_digest() {
    let root = temp();
    let path = root.0.join("receipt.json");
    assert!(read_receipt(&path).is_err());
    assert!(read_receipt(&root.0).is_err());
    fs::write(&path, "notjson").unwrap();
    assert!(read_receipt(&path).is_err());
    let mut receipt = receipt_for(&root.0);
    for (schema, digest) in [
        (2, "a".repeat(64)),
        (1, "short".into()),
        (1, "z".repeat(64)),
    ] {
        receipt.schema = schema;
        receipt.archive_sha256 = digest;
        fs::write(&path, serde_json::to_vec(&receipt).unwrap()).unwrap();
        assert!(read_receipt(&path).is_err());
    }
    let large = File::create(&path).unwrap();
    large.set_len(MAX_RECEIPT + 1).unwrap();
    assert!(read_receipt(&path).is_err());
}

#[cfg(unix)]
#[test]
fn cache_rejects_symlink_roots_receipts_and_extra_entries() {
    use std::os::unix::fs::symlink;
    let root = temp();
    fs::create_dir(root.0.join("versions")).unwrap();
    let staged = new_scratch(&root.0).unwrap();
    extract(
        zip(&[("chrome-linux64/chrome", b"binary", 0o755)], &[]),
        &staged.0,
        &asset(),
        &clear(),
    )
    .unwrap();
    let receipt = receipt_for(&staged.0);
    let installed = commit_install(&root.0, staged, receipt, "stable", &clear()).unwrap();
    let directory = root
        .0
        .join("versions")
        .join(install_name(&asset(), &"a".repeat(64)));
    let other = temp();
    fs::write(directory.join("extra"), "extra").unwrap();
    assert!(cached_install(&root.0, "stable", &asset(), &clear()).is_err());
    fs::remove_file(directory.join("extra")).unwrap();
    let moved = other.0.join("moved");
    fs::rename(&directory, &moved).unwrap();
    symlink(&moved, &directory).unwrap();
    assert!(cached_install(&root.0, "stable", &asset(), &clear()).is_err());
    let pointer = receipt_path(&root.0, "stable", "linux64");
    let copy = other.0.join("receipt-copy");
    fs::rename(&pointer, &copy).unwrap();
    symlink(&copy, &pointer).unwrap();
    assert!(read_receipt(&pointer).is_err());
    assert!(installed.path.exists());
}

#[test]
fn guards_clean_scratch_and_set_cancel_flags() {
    let root = temp();
    let scratch = new_scratch(&root.0).unwrap();
    let path = scratch.0.clone();
    fs::write(path.join("file"), "data").unwrap();
    drop(scratch);
    assert!(!path.exists());
    let flag = Arc::new(clear());
    drop(Cancel(flag.clone()));
    assert!(flag.load(Ordering::Acquire));
    assert!(check_cancel(&flag).is_err());
    assert!(private_directory(&root.0).is_err());
    let file = root.0.join("plain");
    fs::write(&file, "data").unwrap();
    remove_owned(&file).unwrap();
    assert!(!file.exists());
    assert!(remove_owned(&file).is_err());
    assert_eq!(
        hash_bytes(b"abc", &clear()).unwrap(),
        format!("{:x}", Sha256::digest(b"abc"))
    );
    assert!(hash_bytes(b"abc", &AtomicBool::new(true)).is_err());
}

#[tokio::test]
async fn file_lock_waits_and_drop_releases_it() {
    let root = temp();
    let first = acquire_lock(&root.0).await.unwrap();
    let next_root = root.0.clone();
    let mut next = tokio::spawn(async move { acquire_lock(&next_root).await });
    assert!(tokio::time::timeout(Duration::from_millis(100), &mut next)
        .await
        .is_err());
    drop(first);
    let second = tokio::time::timeout(Duration::from_secs(1), &mut next)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    drop(second);
    fs::remove_file(root.0.join("install.lock")).unwrap();
    fs::create_dir(root.0.join("install.lock")).unwrap();
    assert!(acquire_lock(&root.0).await.is_err());
}

async fn serve_once(
    status: &str,
    headers: &str,
    body: &'static [u8],
) -> (String, tokio::task::JoinHandle<()>) {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
        body.len()
    );
    let task = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0; 4096];
        assert!(stream.read(&mut request).await.unwrap() > 0);
        stream.write_all(response.as_bytes()).await.unwrap();
        let _ = stream.write_all(body).await;
    });
    (format!("http://{address}/archive"), task)
}

#[tokio::test]
async fn download_checks_status_redirect_byte_cap_and_transport_error() {
    let (url, server) = serve_once("200 OK", "", b"archive").await;
    assert_eq!(download(&url, 7).await.unwrap(), b"archive");
    server.await.unwrap();
    let (url, server) = serve_once("404 Not Found", "", b"missing").await;
    assert!(download(&url, 100).await.is_err());
    server.await.unwrap();
    let (url, server) = serve_once(
        "302 Found",
        "Location: http://127.0.0.1:1/forbidden\r\n",
        b"",
    )
    .await;
    assert!(download(&url, 100).await.is_err());
    server.await.unwrap();
    let (url, server) = serve_once("200 OK", "", b"oversize").await;
    assert!(download(&url, 2).await.is_err());
    server.await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    assert!(download(&format!("http://{address}/missing"), 100)
        .await
        .is_err());
}

#[tokio::test(start_paused = true)]
async fn cache_lock_has_a_real_deadline() {
    let root = temp();
    let first = acquire_lock(&root.0).await.unwrap();
    assert!(acquire_lock(&root.0)
        .await
        .unwrap_err()
        .contains("deadline"));
    drop(first);
}

#[tokio::test]
async fn cancelled_await_retains_worker_lock_until_cache_work_and_cleanup_exit() {
    let root = temp();
    let lock = Arc::new(acquire_lock(&root.0).await.unwrap());
    let worker_lock = Arc::clone(&lock);
    let cancel = Cancel(Arc::new(clear()));
    let flag = cancel.0.clone();
    let (started, ready) = tokio::sync::oneshot::channel();
    let (release, waiting) = std::sync::mpsc::channel();
    let (finished, exited) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        locked_worker(&worker_lock, "lock cancellation fixture", move || {
            started.send(()).unwrap();
            waiting.recv().unwrap();
            let result = check_cancel(&flag);
            let _ = finished.send(result.is_err());
            result
        })
        .await
    });
    ready.await.unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    drop(cancel);
    drop(lock);
    let competing = open_lock(&root.0).unwrap();
    assert!(matches!(
        competing.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    release.send(()).unwrap();
    assert!(exited.await.unwrap());
    tokio::time::timeout(Duration::from_secs(2), acquire_lock(&root.0))
        .await
        .unwrap()
        .unwrap();
    assert!(locked_worker(
        &Arc::new(acquire_lock(&root.0).await.unwrap()),
        "explicit worker error",
        || Err::<(), _>("fixture failed".into())
    )
    .await
    .is_err());
}

#[tokio::test]
async fn worker_panic_propagates_and_releases_its_lock_lease() {
    let root = temp();
    let lock = Arc::new(acquire_lock(&root.0).await.unwrap());
    let result = locked_worker(&lock, "panic fixture", || -> Result<(), String> {
        panic!("intentional blocking worker fixture")
    })
    .await;
    assert!(result.unwrap_err().contains("panic fixture"));
    drop(lock);
    tokio::time::timeout(Duration::from_secs(1), acquire_lock(&root.0))
        .await
        .unwrap()
        .unwrap();
}

#[cfg(unix)]
struct FixtureSource {
    platform: String,
    archive: Vec<u8>,
    calls: Mutex<Vec<String>>,
    fail_archive: bool,
}

#[cfg(unix)]
#[async_trait::async_trait]
impl DownloadSource for FixtureSource {
    async fn fetch(&self, url: &str, limit: usize) -> Result<Vec<u8>, String> {
        self.calls.lock().unwrap().push(url.into());
        if url == MANIFEST {
            assert_eq!(limit, MAX_MANIFEST);
            return Ok(manifest(&self.platform));
        }
        assert_eq!(url, archive_url(VERSION, &self.platform));
        assert_eq!(limit, MAX_ARCHIVE);
        if self.fail_archive {
            return Err("fixture interrupted download".into());
        }
        Ok(self.archive.clone())
    }
}

#[cfg(unix)]
fn source() -> FixtureSource {
    let platform = platform_for(std::env::consts::OS, std::env::consts::ARCH).unwrap();
    let input = Asset {
        version: VERSION.into(),
        platform: platform.into(),
        url: archive_url(VERSION, platform),
    };
    let script = format!("#!/bin/sh\nprintf 'Google Chrome for Testing {VERSION}\\n'\n");
    let name = executable(&input).to_string_lossy().into_owned();
    FixtureSource {
        platform: platform.into(),
        archive: zip(&[(&name, script.as_bytes(), 0o755)], &[]),
        calls: Mutex::new(Vec::new()),
        fail_archive: false,
    }
}

#[cfg(unix)]
#[tokio::test]
async fn fixture_install_cache_refresh_and_corruption_repair_are_real_host_operations() {
    // This executable proves process/protocol handling, not real Chrome readiness.
    // Parent acceptance must launch the actual official browser separately.
    let root = temp();
    let options = InstallOptions {
        cache_dir: root.0.join("managed"),
        channel: "stable".into(),
        force_refresh: false,
    };
    let source = source();
    let steps = Arc::new(Mutex::new(Vec::new()));
    let events = steps.clone();
    let first = ensure_with(
        options.clone(),
        move |step| events.lock().unwrap().push(step.to_owned()),
        &source,
        &source.platform,
    )
    .await
    .unwrap();
    assert!(!first.cached);
    assert_eq!(
        &*steps.lock().unwrap(),
        &[
            "resolving",
            "checking_cache",
            "downloading",
            "extracting",
            "verifying",
            "complete"
        ]
    );
    let second = ensure_with(options.clone(), |_| {}, &source, &source.platform)
        .await
        .unwrap();
    assert!(second.cached);
    assert_eq!(second.path, first.path);
    assert_eq!(source.calls.lock().unwrap().len(), 3);
    let mut refresh = options.clone();
    refresh.force_refresh = true;
    assert!(
        !ensure_with(refresh, |_| {}, &source, &source.platform)
            .await
            .unwrap()
            .cached
    );
    fs::write(&first.path, "corrupt").unwrap();
    assert!(
        !ensure_with(options.clone(), |_| {}, &source, &source.platform)
            .await
            .unwrap()
            .cached
    );
    let version_dirs: Vec<_> = fs::read_dir(options.cache_dir.join("versions"))
        .unwrap()
        .collect();
    assert_eq!(version_dirs.len(), 1);
    let names: Vec<_> = fs::read_dir(&options.cache_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(names
        .iter()
        .all(|name| !name.to_string_lossy().starts_with(".install-")));
}

#[cfg(unix)]
#[tokio::test]
async fn failed_download_extract_and_version_never_publish_readiness() {
    let root = temp();
    let options = InstallOptions {
        cache_dir: root.0.join("managed"),
        channel: "stable".into(),
        force_refresh: false,
    };
    let mut fixture = source();
    fixture.fail_archive = true;
    assert!(
        ensure_with(options.clone(), |_| {}, &fixture, &fixture.platform)
            .await
            .unwrap_err()
            .contains("interrupted")
    );
    fixture.fail_archive = false;
    fixture.archive = b"invalid zip".to_vec();
    assert!(
        ensure_with(options.clone(), |_| {}, &fixture, &fixture.platform)
            .await
            .unwrap_err()
            .contains("ZIP")
    );
    let other = format!("chrome-{}/other", fixture.platform);
    fixture.archive = zip(&[(&other, b"missing executable", 0o644)], &[]);
    assert!(
        ensure_with(options.clone(), |_| {}, &fixture, &fixture.platform)
            .await
            .unwrap_err()
            .contains("version")
    );
    assert!(!receipt_path(&options.cache_dir, "stable", &fixture.platform).exists());
    assert_eq!(
        fs::read_dir(options.cache_dir.join("versions"))
            .unwrap()
            .count(),
        0
    );
    assert!(fs::read_dir(&options.cache_dir).unwrap().all(|entry| !entry
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".install-")));
    let mut bad = options.clone();
    bad.channel = "../../escape".into();
    assert!(ensure_with(bad, |_| {}, &fixture, &fixture.platform)
        .await
        .is_err());
    let mut bad = options;
    bad.cache_dir = root.0.join("plain");
    fs::write(&bad.cache_dir, "not a directory").unwrap();
    assert!(ensure_with(bad, |_| {}, &fixture, &fixture.platform)
        .await
        .is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn concurrent_ensure_serializes_and_cancel_releases_lock() {
    let root = temp();
    let options = InstallOptions {
        cache_dir: root.0.join("managed"),
        channel: "stable".into(),
        force_refresh: false,
    };
    let first = source();
    let second = source();
    let (a, b) = tokio::join!(
        ensure_with(options.clone(), |_| {}, &first, &first.platform),
        ensure_with(options.clone(), |_| {}, &second, &second.platform)
    );
    let a = a.unwrap();
    let b = b.unwrap();
    assert_ne!(a.cached, b.cached);
    assert_eq!(a.path, b.path);
    let held = acquire_lock(&options.cache_dir).await.unwrap();
    let cloned = options.clone();
    let task = tokio::spawn(async move {
        let fixture = source();
        ensure_with(cloned, |_| {}, &fixture, &fixture.platform).await
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    drop(held);
    assert!(
        ensure_with(options, |_| {}, &first, &first.platform)
            .await
            .unwrap()
            .cached
    );
}

#[test]
fn cache_root_is_canonical_and_rejects_non_directory_versions() {
    let root = temp();
    let managed = root.0.join("managed");
    let actual = open_cache_root(&managed).unwrap();
    assert_eq!(actual, managed.canonicalize().unwrap());
    assert!(actual.join("versions").is_dir());
    let file = root.0.join("file");
    fs::write(&file, b"not a directory").unwrap();
    assert!(open_cache_root(&file).is_err());
    let blocked = root.0.join("blocked");
    fs::create_dir(&blocked).unwrap();
    fs::write(blocked.join("versions"), b"not a directory").unwrap();
    assert!(open_cache_root(&blocked).is_err());
    #[cfg(unix)]
    {
        let redirected = root.0.join("redirected");
        fs::create_dir(&redirected).unwrap();
        let outside = temp();
        std::os::unix::fs::symlink(&outside.0, redirected.join("versions")).unwrap();
        assert!(open_cache_root(&redirected)
            .unwrap_err()
            .contains("real directory"));
        assert_eq!(fs::read_dir(&outside.0).unwrap().count(), 0);
    }
}

#[test]
fn zip_explicit_directories_and_link_or_special_file_kinds_are_checked() {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .add_directory("chrome-linux64/empty/", SimpleFileOptions::default())
        .unwrap();
    let directory_zip = writer.finish().unwrap().into_inner();
    let root = temp();
    extract(directory_zip.clone(), &root.0, &asset(), &clear()).unwrap();
    assert!(root.0.join("chrome-linux64/empty").is_dir());

    // Only central-directory type metadata changes. This tests the claimed
    // entry type; the ZIP reader still checks the original bytes and CRC.
    let set_first_mode = |bytes: &mut [u8], mode: u32| {
        let central = bytes.windows(4).position(|b| b == b"PK\x01\x02").unwrap();
        bytes[central + 5] = 3; // Unix creator.
        bytes[central + 38..central + 42].copy_from_slice(&(mode << 16).to_le_bytes());
    };
    let mut conflicting = directory_zip;
    set_first_mode(&mut conflicting, 0o120777);
    let root = temp();
    assert!(extract(conflicting, &root.0, &asset(), &clear())
        .unwrap_err()
        .contains("conflicting file type"));

    let mut special = zip(&[("chrome-linux64/fifo", b"", 0o644)], &[]);
    set_first_mode(&mut special, 0o010644);
    let root = temp();
    assert!(extract(special, &root.0, &asset(), &clear())
        .unwrap_err()
        .contains("special file"));

    let long_target = "x".repeat(1025);
    let root = temp();
    assert!(extract(
        zip(&[], &[("chrome-linux64/link", &long_target)]),
        &root.0,
        &asset(),
        &clear()
    )
    .unwrap_err()
    .contains("symlink target exceeds limit"));

    let mut mismatched = zip(&[], &[("chrome-linux64/link", "..")]);
    let central = mismatched
        .windows(4)
        .position(|b| b == b"PK\x01\x02")
        .unwrap();
    mismatched[central + 24..central + 28].copy_from_slice(&1u32.to_le_bytes());
    let root = temp();
    assert!(extract(mismatched, &root.0, &asset(), &clear()).is_err());
}

#[test]
fn official_manifest_rejects_an_unbounded_release_version_before_url_selection() {
    let mut input: serde_json::Value = serde_json::from_slice(&manifest("linux64")).unwrap();
    input["channels"]["Stable"]["version"] = format!("{}.0.0.0", "9".repeat(41)).into();
    assert!(
        select_asset(&serde_json::to_vec(&input).unwrap(), "stable", "linux64")
            .unwrap_err()
            .contains("valid release version")
    );
}

#[cfg(unix)]
#[test]
fn cached_special_files_and_link_chains_cannot_escape_install_guards() {
    let root = temp();
    // Keep the UNIX socket name below macOS's small sockaddr_un path cap.
    let socket_root = new_scratch(Path::new("/tmp")).unwrap();
    let socket = socket_root.0.join("socket");
    let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    assert!(file_record(&socket, &clear())
        .unwrap_err()
        .contains("special file"));

    let outside = temp();
    fs::write(outside.0.join("kept"), b"outside data").unwrap();
    std::os::unix::fs::symlink(&outside.0, root.0.join("existing-parent")).unwrap();
    fs::create_dir(root.0.join("chrome-linux64")).unwrap();
    assert!(finish_links(
        &root.0,
        &[(
            PathBuf::from("chrome-linux64/link"),
            "../existing-parent/kept".into()
        )]
    )
    .unwrap_err()
    .contains("outside install root"));
    remove_owned(&root.0.join("existing-parent")).unwrap();
    assert_eq!(fs::read(outside.0.join("kept")).unwrap(), b"outside data");

    let target = root.0.join("lock-target");
    fs::write(&target, b"must remain unchanged").unwrap();
    std::os::unix::fs::symlink(&target, root.0.join("install.lock")).unwrap();
    assert!(open_lock(&root.0).is_err());
    assert_eq!(fs::read(&target).unwrap(), b"must remain unchanged");
}

#[cfg(unix)]
#[tokio::test]
async fn valid_cache_hashes_do_not_replace_the_executable_version_check() {
    // Process protocol fixture only. Real Chrome acceptance is parent-owned.
    let root = temp();
    let options = InstallOptions {
        cache_dir: root.0.join("managed"),
        channel: "stable".into(),
        force_refresh: false,
    };
    let source = source();
    let first = ensure_with(options.clone(), |_| {}, &source, &source.platform)
        .await
        .unwrap();
    fs::write(
        &first.path,
        "#!/bin/sh\nprintf 'Google Chrome for Testing 0.0.0.0\\n'\n",
    )
    .unwrap();
    let pointer = receipt_path(&options.cache_dir, "stable", &source.platform);
    let mut receipt = read_receipt(&pointer).unwrap();
    let installed_root = options
        .cache_dir
        .join("versions")
        .join(install_name(&receipt.asset, &receipt.archive_sha256));
    receipt.entries = directory_entries(&installed_root, &clear()).unwrap();
    atomic_receipt(&pointer, &receipt).unwrap();
    cached_install(&options.cache_dir, "stable", &receipt.asset, &clear()).unwrap();

    let repaired = ensure_with(options, |_| {}, &source, &source.platform)
        .await
        .unwrap();
    assert!(!repaired.cached);
    assert_eq!(source.calls.lock().unwrap().len(), 4);
    verify_version(&repaired.path, VERSION).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn executable_version_deadline_kills_and_reaps_the_actual_child() {
    let root = temp();
    let script = root.0.join("version-fixture.sh");
    let marker = root.0.join("version-fixture.sh.pid");
    fs::write(
        &script,
        "#!/bin/sh\nprintf '%s' \"$$\" > \"${0}.pid\"\nexec /bin/sleep 30\n",
    )
    .unwrap();
    set_mode(&script, Some(0o755)).unwrap();
    let mut work = Box::pin(verify_version(&script, VERSION));
    tokio::select! {
        result = &mut work => panic!("version fixture must remain active: {result:?}"),
        ready = tokio::time::timeout(Duration::from_secs(3), async {
            while !marker.exists() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }) => ready.expect("real version child must reach its marker")
    }
    let pid = fs::read_to_string(&marker).unwrap();
    // Advance only after the real child has started; no timing race with spawn.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(11)).await;
    assert!(work.await.unwrap_err().contains("deadline exceeded"));
    assert!(!std::process::Command::new("/bin/kill")
        .arg("-0")
        .arg(pid)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success());
}
