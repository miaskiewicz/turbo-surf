use crate::{downloads::Owner, retained::LiveCommand, Session, MAX_ARTIFACT_TOTAL_BYTES};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub(super) async fn call(
    session: &mut Session,
    name: &str,
    args: &Value,
) -> Option<Result<Value, String>> {
    match name {
        "set_input_files" => Some(set_input_files(session, args).await),
        "download_arm" => Some(arm(session, args).await),
        "download_wait" => Some(read(session, args, true).await),
        "download_read" => Some(read(session, args, false).await),
        "download_delete" => Some(delete(session, args)),
        _ => None,
    }
}

async fn set_input_files(session: &mut Session, args: &Value) -> Result<Value, String> {
    let steps = crate::file_payloads::input_steps(session, args)?;
    session
        .live_command(args, LiveCommand::Input(steps))
        .await?;
    Ok(json!({"ok":true,"files":args["files"].as_array().unwrap().len()}))
}

async fn owner(session: &mut Session, args: &Value) -> Result<Owner, String> {
    let snapshot = session.live_command(args, LiveCommand::Snapshot).await?;
    Ok(Owner {
        target: snapshot["target"]
            .as_str()
            .ok_or("Native snapshot omitted target identity")?
            .into(),
        document: snapshot["document_generation"]
            .as_u64()
            .ok_or("Native snapshot omitted document identity")?,
        frame: snapshot
            .get("frame")
            .and_then(Value::as_str)
            .map(str::to_owned),
        request_context: snapshot["request_context_id"]
            .as_u64()
            .and_then(|id| u32::try_from(id).ok())
            .ok_or("Native snapshot omitted request context identity")?,
    })
}

async fn collect(session: &mut Session, args: &Value, owner: &Owner) -> Result<(), String> {
    session
        .download_captures
        .set_budget(MAX_ARTIFACT_TOTAL_BYTES.saturating_sub(session.artifact_total_bytes));
    let events = session
        .live_command(args, LiveCommand::NetworkEvents)
        .await?;
    for event in events
        .as_array()
        .ok_or("Native network log was not an array")?
    {
        session.download_captures.observe_network(event);
    }
    let blobs = session
        .live_command(args, LiveCommand::DownloadEvents)
        .await?;
    for blob in blobs
        .as_array()
        .ok_or("Native blob download log was not an array")?
    {
        session.download_captures.observe_blob(owner, blob);
    }
    Ok(())
}

async fn arm(session: &mut Session, args: &Value) -> Result<Value, String> {
    let snapshot = session.live_command(args, LiveCommand::Snapshot).await?;
    if snapshot["network"]["pendingNavigation"] != false {
        return Err(
            "Arm download capture before starting navigation; a navigation is already pending"
                .into(),
        );
    }
    let owner = owner(session, args).await?;
    // Drain old records before arming: a past export cannot satisfy this capture.
    collect(session, args, &owner).await?;
    let namespace = session.file_namespace()?.to_owned();
    let id = session.download_captures.arm(owner.clone())?;
    Ok(
        json!({"downloadId":format!("download-{namespace}-{id:x}"),"target":owner.target,"frame":owner.frame,"document_generation":owner.document,"status":"armed"}),
    )
}

fn capture_id(session: &Session, args: &Value) -> Result<u64, String> {
    let namespace = session
        .file_namespace
        .as_deref()
        .ok_or("unknown download capture")?;
    let prefix = format!("download-{namespace}-");
    args["downloadId"]
        .as_str()
        .and_then(|id| id.strip_prefix(&prefix))
        .and_then(|id| u64::from_str_radix(id, 16).ok())
        .ok_or("downloadId must be an opaque download capture ID".into())
}

fn wait_duration(args: &Value) -> Result<Duration, String> {
    let milliseconds = match args.get("timeout_ms") {
        None => 5_000,
        Some(value) => value
            .as_u64()
            .ok_or("timeout_ms must be an unsigned integer")?,
    };
    if !(1..=30_000).contains(&milliseconds) {
        return Err("timeout_ms must be between 1 and 30000".into());
    }
    Ok(Duration::from_millis(milliseconds))
}

async fn capture_owner(session: &mut Session, args: &Value, id: u64) -> Result<Owner, String> {
    match session.download_captures.owner(id) {
        Ok(owner) => Ok(owner),
        Err(error) => {
            owner(session, args).await?;
            Err(error)
        }
    }
}

async fn read(session: &mut Session, args: &Value, wait: bool) -> Result<Value, String> {
    let id = capture_id(session, args)?;
    let expected = capture_owner(session, args, id).await?;
    let deadline = Instant::now() + wait_duration(args)?;
    loop {
        let actual = match owner(session, args).await {
            Ok(actual) => actual,
            Err(error) => {
                session.prune_file_owners().await?;
                return Err(error);
            }
        };
        if actual != expected {
            // The snapshot can commit navigation after the initial cleanup.
            session.prune_file_owners().await?;
            return Err("download capture belongs to another target or document".into());
        }
        collect(session, args, &actual).await?;
        if let Some(download) = session.download_captures.take(id, &actual)? {
            let artifact = match session.artifact_create_retaining(
                download.bytes,
                &download.name,
                &download.mime,
            ) {
                Ok(artifact) => artifact,
                Err((error, bytes)) => {
                    session.download_captures.restore(
                        id,
                        actual,
                        crate::downloads::Download {
                            name: download.name,
                            mime: download.mime,
                            bytes,
                        },
                    );
                    return Err(error);
                }
            };
            session
                .download_artifacts
                .insert(artifact.id.clone(), actual);
            return Ok(
                json!({"downloadId":args["downloadId"],"artifactId":artifact.id,"name":artifact.name,"mime":artifact.mime,"size":artifact.size,"status":"complete"}),
            );
        }
        if !wait {
            return Ok(json!({"downloadId":args["downloadId"],"status":"pending"}));
        }
        if Instant::now() >= deadline {
            return Err("download wait timed out; capture remains armed or receiving".into());
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

fn delete(session: &mut Session, args: &Value) -> Result<Value, String> {
    let id = capture_id(session, args)?;
    session.download_captures.delete(id)?;
    Ok(json!({"deleted":args["downloadId"]}))
}

impl Session {
    pub(crate) async fn prepare_file_state(&mut self, name: &str) -> Result<(), String> {
        if name == "close_session" {
            self.clear_file_state();
            return Ok(());
        }
        self.prune_file_owners().await
    }

    async fn prune_file_owners(&mut self) -> Result<(), String> {
        let mut owners = self.download_captures.owners();
        owners.extend(self.download_artifacts.values().cloned());
        if owners.is_empty() {
            return Ok(());
        }
        let targets = self.live_command(&json!({}), LiveCommand::List).await?;
        let targets = targets["targets"]
            .as_array()
            .ok_or("Native target list is missing")?;
        for owner in owners {
            if !owner_is_live(&owner, targets) {
                self.clear_document_files(&owner);
            }
        }
        Ok(())
    }

    pub(crate) fn clear_file_state(&mut self) {
        self.file_namespace = None;
        self.download_captures = Default::default();
        self.download_artifacts.clear();
        self.artifacts.clear();
        self.artifact_total_bytes = 0;
    }

    pub(crate) fn clear_document_files(&mut self, owner: &Owner) {
        self.download_captures.close(owner);
        let ids: Vec<String> = self
            .download_artifacts
            .iter()
            .filter(|(_, value)| *value == owner)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.download_artifacts.remove(&id);
            let _ = self.artifact_delete(&id);
        }
    }
}

fn owner_is_live(owner: &Owner, targets: &[Value]) -> bool {
    targets
        .iter()
        .filter(|target| {
            target["id"].as_str() == Some(owner.target.as_str()) && target["closed"] == false
        })
        .any(|target| {
            target["frames"].as_array().is_some_and(|frames| {
                frames.iter().any(|frame| {
                    frame["id"].as_str() == owner.frame.as_deref()
                        && frame["document_generation"].as_u64() == Some(owner.document)
                })
            })
        })
}

pub(super) fn schemas(list: &mut Vec<Value>) {
    artifact_schemas(list);
    let address = json!({"target":{"type":"string"},"frame":{"type":"string"},"document_generation":{"type":"integer","minimum":1},"timeout_ms":{"type":"integer","minimum":1,"maximum":30000}});
    let inline = json!({"type":"object","required":["name","bytesBase64"],"additionalProperties":false,"properties":{"name":{"type":"string","maxLength":255},"mime":{"type":"string","maxLength":256},"bytesBase64":{"type":"string","maxLength":44739244}}});
    let artifact = json!({"type":"object","required":["artifactId"],"additionalProperties":false,"properties":{"artifactId":{"type":"string"}}});
    let mut upload = address.clone();
    upload["selector"] = json!({"type":"string","minLength":1});
    upload["files"] = json!({"type":"array","maxItems":64,"items":{"oneOf":[inline,artifact]}});
    list.push(tool("set_input_files","Set real files on the addressed live input; [] clears. Caller bytes or retained artifact IDs only; no host paths. 32 MiB/file and 128 MiB aggregate. Native input/change events run application handlers.",upload,json!(["selector","files"])));
    list.push(tool("download_arm","Arm the next application-triggered native blob or HTTP attachment before its trigger. Old exports cannot match. Target and document bound; at most 64 retained captures. No host paths.",address.clone(),json!([])));
    let mut read = address;
    read["downloadId"] = json!({"type":"string"});
    for name in ["download_read", "download_wait"] {
        list.push(tool(name,"Read or wait for an armed native download. Completion consumes capture and returns artifactId for exact bytes through artifact_read. Pending response bytes are never presented as complete. Wait timeout retains capture; explicit delete removes it.",read.clone(),json!(["downloadId"])));
    }
    list.push(tool("download_delete","Delete a pending, failed or completed unclaimed capture, releasing retained bytes. Does not cancel the application's HTTP request. Unknown IDs reject.",json!({"downloadId":{"type":"string"}}),json!(["downloadId"])));
}

fn artifact_schemas(list: &mut [Value]) {
    let schemas = [
        (
            "artifact_create",
            json!({"bytesBase64":{"type":"string","maxLength":44739244},"name":{"type":"string","maxLength":4096},"mime":{"type":"string","maxLength":256}}),
            json!(["bytesBase64"]),
        ),
        (
            "artifact_read",
            json!({"id":{"type":"string"}}),
            json!(["id"]),
        ),
        (
            "artifact_delete",
            json!({"id":{"type":"string"}}),
            json!(["id"]),
        ),
        ("artifact_list", json!({}), json!([])),
    ];
    for (name, mut properties, required) in schemas {
        properties["session_name"] = json!({"type":"string","minLength":1,"maxLength":128});
        if let Some(entry) = list.iter_mut().find(|entry| entry["name"] == name) {
            entry["inputSchema"] = json!({"type":"object","properties":properties,"required":required,"additionalProperties":false});
        }
    }
}

fn tool(name: &str, description: &str, mut properties: Value, required: Value) -> Value {
    properties["session_name"] = json!({"type":"string","minLength":1,"maxLength":128});
    json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn full_artifact_store_preserves_completed_download_for_retry() {
        let mut session = Session::default();
        let page = crate::call_tool(
            &mut session,
            "create_page",
            &json!({"url":"https://files.test/","html":"<title>Files</title>"}),
        )
        .await
        .unwrap();
        let target = page["target"].clone();
        let mut ids = Vec::new();
        for _ in 0..256 {
            ids.push(session.artifact_create(vec![], "empty", "").unwrap().id);
        }
        let capture = crate::call_tool(&mut session, "download_arm", &json!({"target":target}))
            .await
            .unwrap();
        let args = json!({"target":target,"downloadId":capture["downloadId"],"timeout_ms":1000});
        assert_eq!(
            crate::call_tool(&mut session, "download_read", &args)
                .await
                .unwrap()["status"],
            "pending"
        );
        crate::call_tool(&mut session, "evaluate", &json!({"target":target,"script":"(()=>{const a=document.createElement('a');a.href=URL.createObjectURL(new Blob([new Uint8Array([0,255,1])]));a.download='export.bin';a.click();return true})()"})).await.unwrap();
        for _ in 0..2 {
            let error = crate::call_tool(&mut session, "download_wait", &args)
                .await
                .unwrap_err();
            assert!(error.contains("artifact count cap"), "{error}");
        }
        session.artifact_delete(&ids[0]).unwrap();
        let result = crate::call_tool(&mut session, "download_wait", &args)
            .await
            .unwrap();
        assert_eq!(
            session
                .artifact_read(result["artifactId"].as_str().unwrap())
                .unwrap()
                .bytes,
            [0, 255, 1]
        );
    }
    #[tokio::test(flavor = "current_thread")]
    async fn frame_retirement_during_wait_releases_owned_state_immediately() {
        let mut session = Session::default();
        let upload = session
            .artifact_create(vec![9], "caller.bin", "application/octet-stream")
            .unwrap();
        let page = crate::call_tool(&mut session,"create_page",&json!({"url":"https://files.test/","html":"<iframe srcdoc='<title>Child</title>'></iframe>"})).await.unwrap();
        let target = page["target"].clone();
        let listed = crate::call_tool(&mut session, "list_targets", &json!({}))
            .await
            .unwrap();
        let frame = listed["targets"][0]["frames"]
            .as_array()
            .unwrap()
            .iter()
            .find(|frame| frame["main"] == false)
            .unwrap()["id"]
            .clone();
        let address = json!({"target":target,"frame":frame});
        let first = crate::call_tool(&mut session, "download_arm", &address)
            .await
            .unwrap();
        crate::call_tool(&mut session,"evaluate",&json!({"target":target,"frame":frame,"script":"(()=>{const a=document.createElement('a');a.href=URL.createObjectURL(new Blob([new Uint8Array([7])]));a.download='owned.bin';a.click();return true})()"})).await.unwrap();
        let completed = crate::call_tool(
            &mut session,
            "download_wait",
            &json!({"target":target,"frame":frame,"downloadId":first["downloadId"]}),
        )
        .await
        .unwrap();
        let id = completed["artifactId"].as_str().unwrap().to_owned();
        assert_eq!(session.artifact_read(&id).unwrap().bytes, vec![7]);
        let armed = crate::call_tool(&mut session, "download_arm", &address)
            .await
            .unwrap();
        crate::call_tool(&mut session,"evaluate",&json!({"target":target,"script":"setTimeout(()=>document.querySelector('iframe').remove(),0);true"})).await.unwrap();
        let result=crate::call_tool(&mut session,"download_wait",&json!({"target":target,"frame":frame,"downloadId":armed["downloadId"],"timeout_ms":1000})).await;
        let error = result.unwrap_err();
        assert!(
            error.to_ascii_lowercase().contains("frame")
                || error.to_ascii_lowercase().contains("document"),
            "{error}"
        );
        // Inspect state directly: no later tool call gets a chance to clean it.
        assert!(session.download_captures.owners().is_empty());
        assert!(session.download_artifacts.is_empty());
        assert!(session.artifact_read(&id).is_err());
        assert_eq!(session.artifact_read(&upload.id).unwrap().bytes, vec![9]);
    }

    #[test]
    fn wait_bounds_and_capture_namespaces_fail_closed() {
        assert_eq!(wait_duration(&json!({})).unwrap(), Duration::from_secs(5));
        for n in [1, 30000] {
            assert_eq!(
                wait_duration(&json!({"timeout_ms":n})).unwrap(),
                Duration::from_millis(n)
            );
        }
        for value in [json!(0), json!(30001), json!(-1), json!(1.5), json!("1")] {
            assert!(wait_duration(&json!({"timeout_ms":value})).is_err());
        }
        let mut session = Session::default();
        assert!(capture_id(&session, &json!({"downloadId":"download-1"})).is_err());
        let namespace = session.file_namespace().unwrap().to_owned();
        assert_eq!(
            capture_id(
                &session,
                &json!({"downloadId":format!("download-{namespace}-a")})
            )
            .unwrap(),
            10
        );
        for value in [
            json!(null),
            json!(4),
            json!("download-wrong-a"),
            json!(format!("download-{namespace}-z")),
        ] {
            assert!(capture_id(&session, &json!({"downloadId":value})).is_err());
        }
    }

    #[test]
    fn document_cleanup_preserves_uploads_and_unrelated_downloads() {
        let mut session = Session::default();
        let owner = Owner {
            target: "p".into(),
            document: 1,
            frame: None,
            request_context: 1,
        };
        let other = Owner {
            target: "q".into(),
            ..owner.clone()
        };
        let upload = session.artifact_create(vec![1], "upload", "").unwrap().id;
        let download = session.artifact_create(vec![2], "download", "").unwrap().id;
        let unrelated = session.artifact_create(vec![3], "other", "").unwrap().id;
        session
            .download_artifacts
            .insert(download.clone(), owner.clone());
        session
            .download_artifacts
            .insert(unrelated.clone(), other.clone());
        let capture = session.download_captures.arm(owner.clone()).unwrap();
        let retained = session.download_captures.arm(other.clone()).unwrap();
        session.clear_document_files(&owner);
        assert!(session.artifact_read(&download).is_err());
        assert_eq!(session.artifact_read(&upload).unwrap().bytes, [1]);
        assert_eq!(session.artifact_read(&unrelated).unwrap().bytes, [3]);
        assert!(session.download_captures.owner(capture).is_err());
        assert_eq!(session.download_captures.owner(retained).unwrap(), other);
        session.clear_file_state();
        assert!(session.artifact_list().is_empty());
        assert_eq!(session.artifact_total_bytes, 0);
        assert!(session.file_namespace.is_none());
        assert!(session.download_captures.owner(retained).is_err());
    }

    #[test]
    fn tool_schemas_are_explicit_and_never_grant_host_paths() {
        let mut list = Vec::new();
        schemas(&mut list);
        assert_eq!(list.len(), 5);
        let advertised = crate::tools();
        let create = advertised["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "artifact_create")
            .unwrap();
        assert_eq!(create["inputSchema"]["required"], json!(["bytesBase64"]));
        assert_eq!(
            create["inputSchema"]["properties"]["bytesBase64"]["maxLength"],
            44_739_244
        );
        assert_eq!(create["inputSchema"]["additionalProperties"], false);
        assert_eq!(
            create["inputSchema"]["properties"]["session_name"]["type"],
            "string"
        );
        assert_eq!(
            list[0]["inputSchema"]["required"],
            json!(["selector", "files"])
        );
        assert_eq!(
            list[0]["inputSchema"]["properties"]["files"]["maxItems"],
            64
        );
        for tool in list {
            assert_eq!(
                tool["inputSchema"]["properties"]["session_name"]["type"],
                "string"
            );
            assert_eq!(tool["inputSchema"]["additionalProperties"], false);
            assert!(tool["inputSchema"]["properties"].get("path").is_none());
        }
    }
}
