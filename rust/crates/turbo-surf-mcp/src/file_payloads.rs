use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{sanitize_artifact_name, Session, MAX_ARTIFACT_BYTES, MAX_ARTIFACT_TOTAL_BYTES};

const MAX_FILES: usize = 64;

pub(crate) fn decode_base64(encoded: &str, limit: usize) -> Result<Vec<u8>, String> {
    if encoded.len() > limit.div_ceil(3) * 4 {
        return Err("file payload exceeds the per-artifact cap before decode".into());
    }
    let bytes = BASE64
        .decode(encoded)
        .map_err(|error| format!("invalid base64: {error}"))?;
    if bytes.len() > limit {
        return Err("file payload exceeds the per-artifact cap".into());
    }
    Ok(bytes)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InlineFile {
    name: String,
    bytes_base64: String,
    mime: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ArtifactFile {
    artifact_id: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum FileSource {
    Inline(InlineFile),
    Artifact(ArtifactFile),
}

fn file_record(session: &Session, source: FileSource) -> Result<(Value, u64), String> {
    let (name, mime, bytes) = match source {
        FileSource::Inline(file) => {
            let bytes = decode_base64(&file.bytes_base64, MAX_ARTIFACT_BYTES)?;
            let name = sanitize_artifact_name(&file.name);
            let mime = file.mime.unwrap_or_else(|| {
                mime_guess::from_path(&name)
                    .first_or_octet_stream()
                    .essence_str()
                    .to_owned()
            });
            (name, mime, bytes)
        }
        FileSource::Artifact(file) => {
            let artifact = session.artifact_read(&file.artifact_id)?;
            (
                artifact.name.clone(),
                artifact.mime.clone(),
                artifact.bytes.clone(),
            )
        }
    };
    if name.len() > 255 || mime.len() > 256 {
        return Err("file name or MIME metadata exceeds its limit".into());
    }
    let size = bytes.len() as u64;
    Ok((
        json!({"name":name,"type":mime,"base64":BASE64.encode(bytes)}),
        size,
    ))
}

pub(crate) fn input_steps(session: &Session, args: &Value) -> Result<Value, String> {
    let selector = args["selector"]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or("set_input_files requires a nonempty selector")?;
    let sources = args["files"]
        .as_array()
        .ok_or("set_input_files requires a files array; [] clears it")?;
    if sources.len() > MAX_FILES {
        return Err("set_input_files accepts at most 64 files".into());
    }
    let mut files = Vec::with_capacity(sources.len());
    let mut total = 0;
    for source in sources {
        let source = serde_json::from_value(source.clone())
            .map_err(|error| format!("invalid file source: {error}"))?;
        let (file, size) = file_record(session, source)?;
        total += size;
        if total > MAX_ARTIFACT_TOTAL_BYTES {
            return Err("set_input_files exceeds the aggregate byte cap".into());
        }
        files.push(file);
    }
    Ok(json!([{"files":{"selector":selector,"files":files}}]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_payload_caps_apply_before_and_after_decode() {
        assert_eq!(decode_base64("AP+A", 3).unwrap(), [0, 255, 128]);
        assert_eq!(decode_base64("", 0).unwrap(), Vec::<u8>::new());
        assert!(decode_base64("AAAAA", 1)
            .unwrap_err()
            .contains("before decode"));
        assert!(decode_base64("AAAA", 1)
            .unwrap_err()
            .contains("per-artifact cap"));
        assert!(decode_base64("?", 1)
            .unwrap_err()
            .contains("invalid base64"));
    }

    #[test]
    fn uploads_preserve_exact_bytes_and_infer_or_keep_mime() {
        let mut session = Session::default();
        let id = session
            .artifact_create(vec![0, 255, 128], "stored.bin", "application/x-custom")
            .unwrap()
            .id;
        let steps = input_steps(
            &session,
            &json!({"selector":"#file","files":[
                {"name":"../../doc.PDF","bytesBase64":"AP8="},
                {"name":"blank.txt","bytesBase64":"","mime":"text/custom"},
                {"artifactId":id}
            ]}),
        )
        .unwrap();
        assert_eq!(
            steps,
            json!([{"files":{"selector":"#file","files":[
                {"name":"doc.PDF","type":"application/pdf","base64":"AP8="},
                {"name":"blank.txt","type":"text/custom","base64":""},
                {"name":"stored.bin","type":"application/x-custom","base64":"AP+A"}
            ]}}])
        );
        assert_eq!(
            input_steps(&session, &json!({"selector":"#file","files":[]})).unwrap(),
            json!([{"files":{"selector":"#file","files":[]}}])
        );
        assert!(input_steps(
            &Session::default(),
            &json!({"selector":"#file","files":[{"artifactId":id}]})
        )
        .is_err());
    }

    #[test]
    fn repeated_artifact_references_cannot_bypass_upload_aggregate_budget() {
        let mut session = Session::default();
        let id = session
            .artifact_create(
                vec![255; MAX_ARTIFACT_BYTES],
                "full.bin",
                "application/octet-stream",
            )
            .unwrap()
            .id;
        let error = input_steps(
            &session,
            &json!({"selector":"#f","files":vec![json!({"artifactId":id});5]}),
        )
        .unwrap_err();
        assert!(error.contains("aggregate byte cap"), "{error}");
        assert_eq!(
            session.artifact_read(&id).unwrap().bytes.len(),
            MAX_ARTIFACT_BYTES
        );
        assert_eq!(session.artifact_read(&id).unwrap().bytes[0], 255);
        assert_eq!(session.artifact_list().len(), 1);
    }

    #[test]
    fn malformed_uploads_never_produce_input_steps() {
        let session = Session::default();
        for args in [
            json!({}),
            json!({"selector":"","files":[]}),
            json!({"selector":"#f"}),
            json!({"selector":"#f","files":[{}]}),
            json!({"selector":"#f","files":[{"name":"x","bytesBase64":"?"}]}),
            json!({"selector":"#f","files":[{"artifactId":"missing"}]}),
            json!({"selector":"#f","files":[{"name":"x","bytesBase64":"","path":"/etc/passwd"}]}),
            json!({"selector":"#f","files":[{"name":"x".repeat(256),"bytesBase64":""}]}),
            json!({"selector":"#f","files":[{"name":"x","mime":"m".repeat(257),"bytesBase64":""}]}),
            json!({"selector":"#f","files":vec![json!({"name":"x","bytesBase64":""});65]}),
        ] {
            assert!(input_steps(&session, &args).is_err(), "{args}");
        }
    }
}
