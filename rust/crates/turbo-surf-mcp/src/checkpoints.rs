//! Opt-in encrypted, origin-authorized session checkpoints.
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::PathBuf,
};

const LIMIT: u64 = 8 * 1024 * 1024;
const AAD: &[u8] = b"turbo-surf checkpoint v1";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct OriginState {
    pub cookies: Vec<serde_json::Value>,
    pub native_local_storage: serde_json::Value,
    pub local_storage: BTreeMap<String, String>,
    pub session_storage: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    pub name: String,
    pub origins: BTreeMap<String, OriginState>,
}

impl Checkpoint {
    pub fn validate(&self, allowed: &[String]) -> Result<(), String> {
        if self.name.is_empty() || self.name.len() > 128 || self.origins.is_empty() {
            return Err("checkpoint requires a bounded name and explicit origins".into());
        }
        for (origin, state) in &self.origins {
            let url = url::Url::parse(origin).map_err(|_| "invalid checkpoint origin")?;
            if !matches!(url.scheme(), "http" | "https")
                || url.origin().ascii_serialization() != *origin
                || !allowed.contains(origin)
            {
                return Err("unauthorized checkpoint origin".into());
            }
            validate_storage(state)?;
            for cookie in &state.cookies {
                validate_cookie(cookie)?;
                // Domain cookies are not portable across an exact-origin authorization.
                if cookie.get("domain").and_then(|v| v.as_str()) != url.host_str()
                    || cookie.get("host_only").and_then(|v| v.as_bool()) != Some(true)
                {
                    return Err("checkpoint cookie exceeds origin authorization".into());
                }
            }
        }
        Ok(())
    }
}

fn validate_cookie_fields(cookie: &serde_json::Value) -> Result<(), String> {
    for key in ["name", "value", "domain", "path", "same_site"] {
        if cookie.get(key).and_then(|v| v.as_str()).is_none() {
            return Err("invalid checkpoint cookie field".into());
        }
    }
    for key in ["secure", "http_only", "host_only"] {
        if cookie.get(key).and_then(|v| v.as_bool()).is_none() {
            return Err("invalid checkpoint cookie flag".into());
        }
    }
    let allowed = [
        "name",
        "value",
        "domain",
        "path",
        "same_site",
        "secure",
        "http_only",
        "host_only",
        "expires_at",
    ];
    if cookie
        .as_object()
        .unwrap()
        .keys()
        .any(|key| !allowed.contains(&key.as_str()))
    {
        return Err("unknown checkpoint cookie field".into());
    }
    Ok(())
}

fn validate_cookie(cookie: &serde_json::Value) -> Result<(), String> {
    validate_cookie_fields(cookie)?;
    let name = cookie["name"].as_str().unwrap();
    let path = cookie["path"].as_str().unwrap();
    let site = cookie["same_site"].as_str().unwrap().to_ascii_lowercase();
    if name.is_empty()
        || name
            .bytes()
            .any(|c| c <= 32 || b"()<>@,;:\"/[]?={}\\".contains(&c))
    {
        return Err("invalid checkpoint cookie name".into());
    }
    if !path.starts_with('/') || path.bytes().any(|c| c < 32 || c == 127) {
        return Err("invalid checkpoint cookie path".into());
    }
    if !["lax", "strict", "none"].contains(&site.as_str()) {
        return Err("invalid checkpoint same-site policy".into());
    }
    if site == "none" && cookie["secure"] != true {
        return Err("SameSite=None checkpoint cookie requires Secure".into());
    }
    if cookie["value"]
        .as_str()
        .unwrap()
        .bytes()
        .any(|c| c < 32 || c == 127 || c == b';')
    {
        return Err("invalid checkpoint cookie value".into());
    }
    validate_prefix(cookie)?;
    match cookie.get("expires_at") {
        Some(serde_json::Value::Null) => Ok(()),
        Some(value) if value.as_f64().is_some() => Ok(()),
        _ => Err("invalid checkpoint cookie expiry".into()),
    }
}

fn validate_prefix(cookie: &serde_json::Value) -> Result<(), String> {
    let name = cookie["name"].as_str().unwrap();
    let rules = [
        ("__Secure-", cookie["secure"] == true),
        (
            "__Host-",
            cookie["secure"] == true && cookie["path"] == "/" && cookie["host_only"] == true,
        ),
        (
            "__Http-",
            cookie["secure"] == true && cookie["http_only"] == true,
        ),
        (
            "__Host-Http-",
            cookie["secure"] == true && cookie["http_only"] == true,
        ),
    ];
    if rules
        .iter()
        .any(|(prefix, valid)| name.starts_with(prefix) && !valid)
    {
        return Err("checkpoint cookie violates name-prefix policy".into());
    }
    Ok(())
}

fn validate_storage(state: &OriginState) -> Result<(), String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Item {
        name: Vec<u16>,
        value: Vec<u16>,
    }
    let items: Vec<Item> = serde_json::from_value(state.native_local_storage.clone())
        .map_err(|_| "invalid checkpoint storage")?;
    if items
        .iter()
        .map(|i| i.name.len() + i.value.len())
        .sum::<usize>()
        > 5 * 1024 * 1024
    {
        return Err("checkpoint storage quota exceeded".into());
    }
    if !state.local_storage.is_empty() || !state.session_storage.is_empty() {
        return Err(
            "checkpoint requires native UTF-16 local storage; session storage is not persisted"
                .into(),
        );
    }
    Ok(())
}

fn persist(
    file: &mut fs::File,
    path: &std::path::Path,
    nonce: &[u8],
    bytes: &[u8],
) -> Result<(), String> {
    let result = file
        .write_all(nonce)
        .and_then(|_| file.write_all(bytes))
        .and_then(|_| file.sync_all());
    if let Err(error) = result {
        let _ = fs::remove_file(path);
        return Err(error.to_string());
    }
    Ok(())
}

pub struct CheckpointStore {
    directory: PathBuf,
    key: aead::LessSafeKey,
    key_source: KeySource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeySource {
    /// Caller supplied the key (env var set).
    Supplied,
    /// The store generated a key on first use and wrote it 0o600 next to the checkpoints.
    AutoGenerated,
}

const AUTO_KEY_FILE: &str = ".surf-checkpoint-key";

impl CheckpointStore {
    /// Key is supplied by the host; never saved alongside checkpoints.
    pub fn new(directory: PathBuf, key: &[u8; 32]) -> Result<Self, String> {
        fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
        let key =
            aead::UnboundKey::new(&aead::AES_256_GCM, key).map_err(|_| "invalid checkpoint key")?;
        Ok(Self {
            directory,
            key: aead::LessSafeKey::new(key),
            key_source: KeySource::Supplied,
        })
    }

    /// Open a store whose key is read from `{directory}/.surf-checkpoint-key`
    /// (0o600 raw 32 bytes). Generates and persists one on first use so the
    /// host does not have to carry a secret itself; a caller who wants key
    /// custody passes `CheckpointStore::new` with their own bytes.
    pub fn open_with_auto_key(directory: PathBuf) -> Result<Self, String> {
        fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
        let key_path = directory.join(AUTO_KEY_FILE);
        let (key_bytes, generated) = match fs::read(&key_path) {
            Ok(bytes) => {
                let bytes: [u8; 32] = bytes
                    .try_into()
                    .map_err(|_| "stored checkpoint key must contain 32 bytes")?;
                (bytes, false)
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let mut bytes = [0; 32];
                SystemRandom::new()
                    .fill(&mut bytes)
                    .map_err(|_| "checkpoint entropy unavailable")?;
                let mut options = OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                let mut file = options.open(&key_path).map_err(|e| e.to_string())?;
                file.write_all(&bytes).map_err(|e| e.to_string())?;
                file.sync_all().map_err(|e| e.to_string())?;
                (bytes, true)
            }
            Err(err) => return Err(err.to_string()),
        };
        let key = aead::UnboundKey::new(&aead::AES_256_GCM, &key_bytes)
            .map_err(|_| "invalid checkpoint key")?;
        Ok(Self {
            directory,
            key: aead::LessSafeKey::new(key),
            key_source: if generated {
                KeySource::AutoGenerated
            } else {
                KeySource::Supplied
            },
        })
    }

    pub fn key_source(&self) -> KeySource {
        self.key_source
    }

    /// Delete every checkpoint file whose modification time is older than
    /// `older_than_secs` ago. The auto-key file is kept so a clean does not
    /// orphan the keying material.
    pub fn clean(&self, older_than_secs: u64) -> Result<CleanReport, String> {
        let threshold = std::time::SystemTime::now()
            .checked_sub(std::time::Duration::from_secs(older_than_secs))
            .ok_or("invalid clean threshold")?;
        let mut deleted = 0usize;
        let mut kept = 0usize;
        for entry in fs::read_dir(&self.directory).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let name = entry.file_name().to_string_lossy().into_owned();
            // Keep the auto-key file and anything that is not a checkpoint.
            if name == AUTO_KEY_FILE || !is_checkpoint_name(&name) {
                continue;
            }
            let metadata = entry.metadata().map_err(|e| e.to_string())?;
            let modified = metadata.modified().map_err(|e| e.to_string())?;
            if modified < threshold {
                fs::remove_file(entry.path()).map_err(|e| e.to_string())?;
                deleted += 1;
            } else {
                kept += 1;
            }
        }
        Ok(CleanReport { deleted, kept })
    }

    fn path(&self, reference: &str) -> Result<PathBuf, String> {
        if reference.len() != 64 || !reference.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err("invalid checkpoint reference".into());
        }
        Ok(self.directory.join(reference))
    }

    pub fn save(&self, state: &Checkpoint, allowed: &[String]) -> Result<String, String> {
        state.validate(allowed)?;
        let mut bytes = serde_json::to_vec(state).map_err(|e| e.to_string())?;
        if bytes.len() as u64 > LIMIT - 28 {
            return Err("checkpoint exceeds byte limit".into());
        }
        let mut nonce = [0; 12];
        let mut id = [0; 32];
        let rng = SystemRandom::new();
        rng.fill(&mut nonce)
            .map_err(|_| "checkpoint entropy unavailable")?;
        rng.fill(&mut id)
            .map_err(|_| "checkpoint entropy unavailable")?;
        self.key
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(AAD),
                &mut bytes,
            )
            .map_err(|_| "checkpoint encryption failed")?;
        let reference: String = id.iter().map(|b| format!("{b:02x}")).collect();
        let path = self.path(&reference)?;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path).map_err(|e| e.to_string())?;
        persist(&mut file, &path, &nonce, &bytes)?;
        Ok(reference)
    }

    /// Returns fully authenticated and authorized state; caller swaps only on success.
    pub fn load(&self, reference: &str, allowed: &[String]) -> Result<Checkpoint, String> {
        let mut bytes = Vec::new();
        fs::File::open(self.path(reference)?)
            .map_err(|e| e.to_string())?
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() < 28 || bytes.len() as u64 > LIMIT {
            return Err("invalid checkpoint length".into());
        }
        let nonce: [u8; 12] = bytes[..12].try_into().unwrap();
        let plain = self
            .key
            .open_in_place(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(AAD),
                &mut bytes[12..],
            )
            .map_err(|_| "checkpoint authentication failed")?;
        let state: Checkpoint =
            serde_json::from_slice(plain).map_err(|_| "invalid checkpoint state")?;
        state.validate(allowed)?;
        Ok(state)
    }

    pub fn delete(&self, reference: &str) -> Result<(), String> {
        fs::remove_file(self.path(reference)?).map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CleanReport {
    pub deleted: usize,
    pub kept: usize,
}

fn is_checkpoint_name(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|c| c.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (CheckpointStore, Checkpoint, Vec<String>) {
        let mut id = [0; 16];
        SystemRandom::new().fill(&mut id).unwrap();
        let dir = std::env::temp_dir().join(format!("surf-checkpoint-{id:x?}"));
        let state = Checkpoint {
            name: "signed-in".into(),
            origins: BTreeMap::from([(
                "https://example.test".into(),
                OriginState {
                    native_local_storage: serde_json::json!([]),
                    cookies: vec![
                        serde_json::json!({"domain":"example.test","host_only":true,"value":"secret","name":"token","path":"/","same_site":"Lax","secure":true,"http_only":true,"expires_at":null}),
                    ],
                    local_storage: BTreeMap::new(),
                    session_storage: BTreeMap::new(),
                },
            )]),
        };
        (
            CheckpointStore::new(dir, &[3; 32]).unwrap(),
            state,
            vec!["https://example.test".into()],
        )
    }
    #[test]
    fn restart_roundtrip_encryption_and_deletion() {
        let (store, state, origins) = fixture();
        let id = store.save(&state, &origins).unwrap();
        let bytes = fs::read(store.path(&id).unwrap()).unwrap();
        assert!(!bytes.windows(6).any(|s| s == b"secret"));
        let restarted = CheckpointStore::new(store.directory.clone(), &[3; 32]).unwrap();
        assert_eq!(restarted.load(&id, &origins).unwrap(), state);
        assert!(restarted.load(&id, &["https://other.test".into()]).is_err());
        assert!(CheckpointStore::new(store.directory.clone(), &[4; 32])
            .unwrap()
            .load(&id, &origins)
            .is_err());
        restarted.delete(&id).unwrap();
        assert!(restarted.load(&id, &origins).is_err());
        assert!(restarted.delete(&id).is_err());
        fs::remove_dir_all(store.directory).unwrap();
    }
    #[test]
    fn corrupt_state_never_replaces_good_state() {
        let (store, state, origins) = fixture();
        let id = store.save(&state, &origins).unwrap();
        let good = state.clone();
        let path = store.path(&id).unwrap();
        let mut bytes = fs::read(&path).unwrap();
        bytes[20] ^= 1;
        fs::write(&path, bytes).unwrap();
        assert!(store.load(&id, &origins).is_err());
        assert_eq!(good, state);
        fs::write(&path, []).unwrap();
        assert!(store.load(&id, &origins).is_err());
        for invalid in ["../escape", "", &"z".repeat(64)] {
            assert!(store.load(invalid, &origins).is_err());
            assert!(store.delete(invalid).is_err());
        }
        fs::remove_dir_all(store.directory).unwrap();
    }
    #[test]
    fn rejects_scope_and_size() {
        let (store, mut state, origins) = fixture();
        assert!(store.save(&state, &[]).is_err());
        state.name.clear();
        assert!(store.save(&state, &origins).is_err());
        state.name = "ok".into();
        state.origins.get_mut(&origins[0]).unwrap().cookies[0]["host_only"] = false.into();
        assert!(store.save(&state, &origins).is_err());
        state.origins.get_mut(&origins[0]).unwrap().cookies.clear();
        state
            .origins
            .get_mut(&origins[0])
            .unwrap()
            .local_storage
            .insert("large".into(), "x".repeat(LIMIT as usize));
        assert!(store.save(&state, &origins).is_err());
        fs::remove_dir_all(store.directory).unwrap();
    }
    #[test]
    fn validates_all_scope_and_payload_boundaries() {
        let (store, original, allowed) = fixture();
        for name in ["".to_string(), "n".repeat(129)] {
            let mut s = original.clone();
            s.name = name;
            assert!(s.validate(&allowed).is_err());
        }
        let mut s = original.clone();
        s.origins.clear();
        assert!(s.validate(&allowed).is_err());
        for origin in [
            "garbage",
            "file:///tmp",
            "https://example.test/path",
            "https://other.test",
        ] {
            let mut s = original.clone();
            let value = s.origins.pop_first().unwrap().1;
            s.origins.insert(origin.into(), value);
            assert!(s.validate(&allowed).is_err());
        }
        let base = &original.origins[&allowed[0]];
        for key in ["name", "secure", "expires_at"] {
            let mut c = base.cookies[0].clone();
            c.as_object_mut().unwrap().remove(key);
            assert!(validate_cookie(&c).is_err());
        }
        let mut c = base.cookies[0].clone();
        c["expires_at"] = 42.into();
        validate_cookie(&c).unwrap();
        let mut s = original.clone();
        s.origins.get_mut(&allowed[0]).unwrap().cookies[0]["domain"] = "other.test".into();
        assert!(s.validate(&allowed).is_err());
        let mut state = base.clone();
        state.session_storage.insert("a".into(), "b".into());
        assert!(validate_storage(&state).is_err());
        state.session_storage.clear();
        state.native_local_storage =
            serde_json::json!([{"name":[],"value":vec![0u16;5*1024*1024+1]}]);
        assert!(validate_storage(&state).is_err());
        state.native_local_storage = serde_json::json!(42);
        assert!(validate_storage(&state).is_err());
        let mut s = original.clone();
        s.origins.get_mut(&allowed[0]).unwrap().cookies[0]["value"] =
            "x".repeat(LIMIT as usize).into();
        assert!(store.save(&s, &allowed).is_err());
        let id = store.save(&original, &allowed).unwrap();
        fs::write(store.path(&id).unwrap(), vec![0; LIMIT as usize + 1]).unwrap();
        assert!(store.load(&id, &allowed).is_err());
        fs::remove_dir_all(store.directory).unwrap();
    }
    #[test]
    fn failed_write_removes_partial_checkpoint() {
        let (store, _, _) = fixture();
        let path = store.directory.join("partial");
        fs::write(&path, b"partial").unwrap();
        let mut read_only = fs::File::open(&path).unwrap();
        assert!(persist(&mut read_only, &path, b"nonce", b"secret").is_err());
        assert!(!path.exists());
        let bad = serde_json::json!({"name":"x","value":"y","domain":"host","path":"/","same_site":"Lax","host_only":true,"secure":true,"http_only":true,"expires_at":"bad"});
        assert!(validate_cookie(&bad).is_err());
        fs::remove_dir_all(store.directory).unwrap();
    }
    #[test]
    fn rejects_malformed_cookie_semantics() {
        let (store, state, allowed) = fixture();
        let base = &state.origins[&allowed[0]].cookies[0];
        for (key, value) in [
            ("name", ""),
            ("name", "bad name"),
            ("name", "bad;name"),
            ("path", "relative"),
            ("path", "/bad\n"),
            ("path", "/bad\u{7f}"),
            ("same_site", "bogus"),
            ("value", "bad\r\n"),
            ("value", "bad\u{7f}"),
            ("value", "bad;value"),
        ] {
            let mut cookie = base.clone();
            cookie[key] = value.into();
            assert!(validate_cookie(&cookie).is_err());
        }
        let mut cookie = base.clone();
        cookie["extra"] = true.into();
        assert!(validate_cookie(&cookie).is_err());
        let mut cookie = base.clone();
        cookie["same_site"] = "none".into();
        validate_cookie(&cookie).unwrap();
        cookie["secure"] = false.into();
        assert!(validate_cookie(&cookie).is_err());
        fs::remove_dir_all(store.directory).unwrap();
    }
    #[test]
    fn prefix_policies_keep_cookie_flags() {
        let (store, state, allowed) = fixture();
        let base = &state.origins[&allowed[0]].cookies[0];
        for prefix in ["__Secure-", "__Host-", "__Http-", "__Host-Http-"] {
            let mut c = base.clone();
            c["name"] = format!("{prefix}token").into();
            validate_cookie(&c).unwrap();
            c["secure"] = false.into();
            assert!(validate_cookie(&c).is_err());
        }
        for (field, value) in [
            ("path", serde_json::json!("/other")),
            ("host_only", serde_json::json!(false)),
            ("http_only", serde_json::json!(false)),
        ] {
            let mut c = base.clone();
            c["name"] = "__Host-Http-token".into();
            c[field] = value;
            assert!(validate_cookie(&c).is_err());
        }
        fs::remove_dir_all(store.directory).unwrap();
    }
    #[test]
    fn checkpoint_survives_a_new_process() {
        let (store, state, allowed) = fixture();
        let reference = store.save(&state, &allowed).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "checkpoints::tests::checkpoint_child_read"])
            .env("SURF_TEST_CHECKPOINT_DIRECTORY", &store.directory)
            .env("SURF_TEST_CHECKPOINT_REFERENCE", reference)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        fs::remove_dir_all(store.directory).unwrap();
    }

    #[test]
    fn checkpoint_child_read() {
        let Ok(directory) = std::env::var("SURF_TEST_CHECKPOINT_DIRECTORY") else {
            return;
        };
        let reference = std::env::var("SURF_TEST_CHECKPOINT_REFERENCE").unwrap();
        let store = CheckpointStore::new(directory.into(), &[3; 32]).unwrap();
        let restored = store
            .load(&reference, &["https://example.test".into()])
            .unwrap();
        assert_eq!(restored.name, "signed-in");
        assert_eq!(
            restored.origins["https://example.test"].cookies[0]["value"],
            "secret"
        );
    }

    #[test]
    fn auto_key_is_generated_once_and_reused() {
        let mut id = [0; 16];
        SystemRandom::new().fill(&mut id).unwrap();
        let dir = std::env::temp_dir().join(format!("surf-autokey-{id:x?}"));
        let store = CheckpointStore::open_with_auto_key(dir.clone()).unwrap();
        assert_eq!(store.key_source(), KeySource::AutoGenerated);
        let key_path = dir.join(AUTO_KEY_FILE);
        assert!(key_path.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&key_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        // Reopening uses the persisted key without regenerating.
        let saved_bytes = fs::read(&key_path).unwrap();
        let reopened = CheckpointStore::open_with_auto_key(dir.clone()).unwrap();
        assert_eq!(reopened.key_source(), KeySource::Supplied);
        assert_eq!(fs::read(&key_path).unwrap(), saved_bytes);
        // A corrupted (wrong length) key fails fast rather than silently generating a new one.
        fs::write(&key_path, b"too short").unwrap();
        assert!(CheckpointStore::open_with_auto_key(dir.clone()).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn clean_removes_expired_checkpoints_and_keeps_the_key_and_strays() {
        let (store, state, origins) = fixture();
        let a = store.save(&state, &origins).unwrap();
        let b = store.save(&state, &origins).unwrap();
        // A stray non-checkpoint file is left alone.
        let stray = store.directory.join("not-a-checkpoint");
        fs::write(&stray, b"keep me").unwrap();
        // A threshold far in the future keeps every current checkpoint.
        let kept_report = store.clean(10 * 86_400).unwrap();
        assert_eq!(kept_report.deleted, 0);
        assert_eq!(kept_report.kept, 2);
        assert!(store.path(&a).unwrap().exists());
        assert!(store.path(&b).unwrap().exists());
        // Sleep to ensure the mtime is now in the past of the threshold we
        // check against — clean(0) treats "older than this instant" literally.
        std::thread::sleep(std::time::Duration::from_millis(50));
        let drop_report = store.clean(0).unwrap();
        assert_eq!(drop_report.deleted, 2);
        assert_eq!(drop_report.kept, 0);
        assert!(!store.path(&a).unwrap().exists());
        assert!(!store.path(&b).unwrap().exists());
        assert!(stray.exists());
        fs::remove_dir_all(&store.directory).unwrap();
    }
}
