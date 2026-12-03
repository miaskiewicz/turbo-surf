use crate::Session;
use serde_json::{json, Value};

/// A bounded session artifact (#525). Byte payload is kept in memory; agents
/// read it back via `artifact_read`. Opaque IDs never recycle inside a session.
#[derive(Clone, Debug)]
pub struct SessionArtifact {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub bytes: Vec<u8>,
    /// Seconds-since-epoch of registration.
    pub created_at_secs: u64,
}

/// A byte-less view of a `SessionArtifact` for `artifact_create` + listings.
/// Lets the store keep the one copy of the payload the caller handed over
/// without round-tripping the whole Vec<u8> back through the result.
#[derive(Clone, Debug)]
pub struct ArtifactDescriptor {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub size: usize,
    pub created_at_secs: u64,
}

/// Per-artifact and aggregate caps for the session's artifact store. A caller
/// that supplies more is rejected explicitly instead of silently truncating.
pub const MAX_ARTIFACT_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_ARTIFACT_TOTAL_BYTES: u64 = 128 * 1024 * 1024;

/// Sanitize a caller-supplied filename down to a bare basename with no path
/// components, matching the issue's hard constraint that a download's suggested
/// `../../name` cannot choose a host write path. Also drops embedded control
/// bytes (NUL, newline, `\r`, DEL, …) so a downstream consumer that saves the
/// name verbatim cannot be fooled by POSIX NUL truncation. Collapses empty
/// results to a safe placeholder.
pub fn sanitize_artifact_name(name: &str) -> String {
    let basename = name.rsplit(['/', '\\']).next().unwrap_or("");
    let stripped: String = basename.chars().filter(|c| !c.is_control()).collect();
    let trimmed = stripped
        .trim_matches(|c: char| c == '.' || c.is_whitespace())
        .to_string();
    if trimmed.is_empty() {
        "artifact".to_string()
    } else {
        trimmed
    }
}

impl Session {
    pub(crate) fn file_namespace(&mut self) -> Result<&str, String> {
        if self.file_namespace.is_none() {
            let mut random = [0u8; 16];
            getrandom::fill(&mut random)
                .map_err(|error| format!("Cannot mint file artifact namespace: {error}"))?;
            self.file_namespace = Some(random.iter().map(|byte| format!("{byte:02x}")).collect());
        }
        Ok(self.file_namespace.as_deref().unwrap())
    }

    /// Register bytes as a bounded artifact (#525). Rejects anything that would push the per-artifact or aggregate cap past its
    /// limit. Opaque IDs never recycle inside a session. Returns a lightweight
    /// descriptor (bytes stay owned by the store — no double-buffering of
    /// the payload past the one copy the caller already made).
    pub fn artifact_create(
        &mut self,
        bytes: Vec<u8>,
        name: &str,
        mime: &str,
    ) -> Result<ArtifactDescriptor, String> {
        self.artifact_create_retaining(bytes, name, mime)
            .map_err(|(error, _)| error)
    }

    pub(crate) fn artifact_create_retaining(
        &mut self,
        bytes: Vec<u8>,
        name: &str,
        mime: &str,
    ) -> Result<ArtifactDescriptor, (String, Vec<u8>)> {
        let descriptor = match self.prepare_artifact(bytes.len(), name, mime) {
            Ok(descriptor) => descriptor,
            Err(error) => return Err((error, bytes)),
        };
        self.artifact_total_bytes += bytes.len() as u64;
        self.artifacts.insert(
            descriptor.id.clone(),
            SessionArtifact {
                id: descriptor.id.clone(),
                name: descriptor.name.clone(),
                mime: descriptor.mime.clone(),
                bytes,
                created_at_secs: descriptor.created_at_secs,
            },
        );
        Ok(descriptor)
    }

    fn prepare_artifact(
        &mut self,
        size: usize,
        name: &str,
        mime: &str,
    ) -> Result<ArtifactDescriptor, String> {
        if self.artifacts.len() >= 256 {
            return Err("artifact count cap reached; delete an artifact first".into());
        }
        if name.len() > 4096 || mime.len() > 256 {
            return Err("artifact name or MIME metadata exceeds its limit".into());
        }
        if size > MAX_ARTIFACT_BYTES {
            return Err(format!(
                "artifact_create: {} bytes exceeds the per-artifact cap ({MAX_ARTIFACT_BYTES})",
                size
            ));
        }
        let new_total = self.artifact_total_bytes.saturating_add(size as u64);
        if new_total.saturating_add(self.download_captures.bytes()) > MAX_ARTIFACT_TOTAL_BYTES {
            return Err(format!(
                "artifact_create: would exceed the session aggregate cap ({MAX_ARTIFACT_TOTAL_BYTES})"
            ));
        }
        static NEXT_ARTIFACT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let serial = NEXT_ARTIFACT
            .fetch_update(
                std::sync::atomic::Ordering::Relaxed,
                std::sync::atomic::Ordering::Relaxed,
                |value| value.checked_add(1),
            )
            .map_err(|_| "artifact ID space exhausted")?;
        let id = format!("artifact-{}-{serial:016x}", self.file_namespace()?);
        let created_at_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let safe_name = sanitize_artifact_name(name);
        let safe_mime = if mime.trim().is_empty() {
            "application/octet-stream".to_string()
        } else {
            mime.to_string()
        };
        Ok(ArtifactDescriptor {
            id,
            name: safe_name,
            mime: safe_mime,
            size,
            created_at_secs,
        })
    }

    /// Return every retained artifact's metadata in registration order (byte
    /// payload omitted; agents fetch with `artifact_read`).
    pub fn artifact_list(&self) -> Vec<Value> {
        self.artifacts
            .values()
            .map(|a| {
                json!({
                    "id": a.id,
                    "name": a.name,
                    "mime": a.mime,
                    "size": a.bytes.len(),
                    "createdAtSecs": a.created_at_secs,
                })
            })
            .collect()
    }

    /// Fetch a retained artifact by opaque ID.
    pub fn artifact_read(&self, id: &str) -> Result<&SessionArtifact, String> {
        self.artifacts
            .get(id)
            .ok_or_else(|| format!("unknown artifact: {id}"))
    }

    /// Drop a retained artifact by opaque ID, releasing its bytes toward the
    /// aggregate cap. Returns the dropped metadata so callers can confirm.
    pub fn artifact_delete(&mut self, id: &str) -> Result<SessionArtifact, String> {
        let removed = self
            .artifacts
            .remove(id)
            .ok_or_else(|| format!("unknown artifact: {id}"))?;
        self.artifact_total_bytes = self
            .artifact_total_bytes
            .saturating_sub(removed.bytes.len() as u64);
        self.download_artifacts.remove(id);
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_artifact_creation_rejects_oversize_without_retaining_bytes() {
        let mut session = Session::default();
        let kept = session.artifact_create(vec![7], "kept", "").unwrap();
        let error = session
            .artifact_create(vec![0; MAX_ARTIFACT_BYTES + 1], "too-large", "")
            .unwrap_err();
        assert!(error.contains("per-artifact cap"), "{error}");
        assert_eq!(session.artifact_total_bytes, 1);
        assert_eq!(session.artifact_list().len(), 1);
        assert_eq!(session.artifacts[&kept.id].bytes, vec![7]);
    }

    #[test]
    fn artifact_listing_keeps_registration_order() {
        const CHILD: &str = "TURBO_SURF_ARTIFACT_ORDER_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "artifacts::tests::artifact_listing_keeps_registration_order",
                ])
                .env(CHILD, "1")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        // A fresh test process crosses the first serial-width boundary deterministically.
        let mut session = Session::default();
        let expected = (0..32)
            .map(|index| {
                session
                    .artifact_create(vec![], &format!("file-{index}.txt"), "text/plain")
                    .unwrap()
                    .id
            })
            .collect::<Vec<_>>();
        let listed = session
            .artifact_list()
            .into_iter()
            .map(|record| record["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(listed, expected);
    }

    #[test]
    fn deleting_download_artifact_releases_owner_metadata() {
        let mut session = Session::default();
        let file = session
            .artifact_create(vec![1], "file", "application/octet-stream")
            .unwrap();
        let id = file.id.clone();
        session.download_artifacts.insert(
            id.clone(),
            crate::downloads::Owner {
                target: "page".into(),
                document: 1,
                frame: None,
                request_context: 1,
            },
        );
        assert_eq!(session.artifact_delete(&id).unwrap().bytes, vec![1]);
        assert!(session.download_artifacts.is_empty());
        assert_eq!(session.artifact_total_bytes, 0);
    }

    #[test]
    fn zero_length_files_cannot_bypass_count_or_metadata_limits() {
        let mut session = Session::default();
        for _ in 0..256 {
            session.artifact_create(vec![], "empty", "").unwrap();
        }
        assert!(session
            .artifact_create(vec![], "empty", "")
            .unwrap_err()
            .contains("count cap"));
        let id = session.artifacts.keys().next().unwrap().clone();
        session.artifact_delete(&id).unwrap();
        assert!(session
            .artifact_create(vec![], &"x".repeat(4097), "")
            .unwrap_err()
            .contains("metadata"));
        assert!(session
            .artifact_create(vec![], "x", &"m".repeat(257))
            .unwrap_err()
            .contains("metadata"));
        session.artifact_create(vec![], "again", "").unwrap();
        assert_eq!(session.artifacts.len(), 256);
        assert_eq!(session.artifact_total_bytes, 0);
    }
}
