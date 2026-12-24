//! Named isolated sessions and opt-in checkpoint commands.
use super::{
    checkpoints::{Checkpoint, CheckpointStore, OriginState},
    Session,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn text<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("missing {key}"))
}
fn origins(args: &Value) -> Result<Vec<String>, String> {
    serde_json::from_value(args.get("origins").cloned().ok_or("missing origins")?)
        .map_err(|e| e.to_string())
}
fn store() -> Result<CheckpointStore, String> {
    use base64::Engine;
    let directory = std::env::var("TURBO_SURF_CHECKPOINT_DIR")
        .map_err(|_| "checkpoint persistence is not enabled")?;
    let encoded = std::env::var("TURBO_SURF_CHECKPOINT_KEY")
        .map_err(|_| "checkpoint key is not configured")?;
    let key: [u8; 32] = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| "invalid checkpoint key")?
        .try_into()
        .map_err(|_| "checkpoint key must contain 32 bytes")?;
    CheckpointStore::new(directory.into(), &key)
}

pub(super) fn command(
    root: &mut Session,
    name: &str,
    args: &Value,
) -> Option<Result<Value, String>> {
    match name {
        "session_create" => Some(create(root, args)),
        "session_delete" => Some(delete(root, args)),
        "session_list" => Some(Ok(json!(root.named_sessions.keys().collect::<Vec<_>>()))),
        "session_checkpoint" => Some(save(root, args)),
        "session_restore" => Some(restore(root, args)),
        "checkpoint_delete" => Some((|| {
            store()?.delete(text(args, "reference")?)?;
            Ok(json!({"deleted":true}))
        })()),
        _ => None,
    }
}
fn create(root: &mut Session, args: &Value) -> Result<Value, String> {
    let name = text(args, "name")?;
    if name.len() > 128 || root.named_sessions.contains_key(name) {
        return Err("session name invalid or already exists".into());
    }
    let mut fresh = Session::new();
    let inherited = root.client_hints.network_conditions().access().fork();
    fresh.client_hints = fresh.client_hints.with_network_access(inherited);
    crate::network_config::apply(&mut fresh, args)?;
    root.named_sessions.insert(name.into(), fresh);
    Ok(json!({"name":name}))
}
fn delete(root: &mut Session, args: &Value) -> Result<Value, String> {
    root.named_sessions
        .remove(text(args, "name")?)
        .ok_or("unknown session")?;
    Ok(json!({"deleted":true}))
}
fn save(root: &Session, args: &Value) -> Result<Value, String> {
    let name = text(args, "name")?;
    let session = root.named_sessions.get(name).ok_or("unknown session")?;
    let allowed = origins(args)?;
    let cookies: Vec<Value> =
        serde_json::from_str(&session.jar.storage_state()).map_err(|e| e.to_string())?;
    let storage: Vec<Value> =
        serde_json::from_str(&session.browsing_storage.local_storage_state()?)
            .map_err(|e| e.to_string())?;
    let mut scoped = BTreeMap::new();
    for origin in &allowed {
        let url = url::Url::parse(origin).map_err(|e| e.to_string())?;
        let selected = cookies
            .iter()
            .filter(|c| c["domain"].as_str() == url.host_str() && c["host_only"] == true)
            .cloned()
            .collect();
        let native = storage
            .iter()
            .find(|s| s["origin"] == *origin)
            .map(|s| s["localStorage"].clone())
            .unwrap_or(json!([]));
        scoped.insert(
            origin.clone(),
            OriginState {
                cookies: selected,
                local_storage: BTreeMap::new(),
                session_storage: BTreeMap::new(),
                native_local_storage: native,
            },
        );
    }
    let reference = store()?.save(
        &Checkpoint {
            name: name.into(),
            origins: scoped,
        },
        &allowed,
    )?;
    Ok(json!({"reference":reference}))
}
fn restore(root: &mut Session, args: &Value) -> Result<Value, String> {
    let state = store()?.load(text(args, "reference")?, &origins(args)?)?;
    let name = text(args, "name")?;
    if name.len() > 128 {
        return Err("session name too long".into());
    }
    let mut replacement = prepare(&state)?;
    let access = match root.named_sessions.get(name) {
        Some(previous) => previous.client_hints.network_conditions().access(),
        None => root.client_hints.network_conditions().access().fork(),
    };
    replacement.client_hints = replacement.client_hints.with_network_access(access);
    super::network_config::apply(&mut replacement, args)?;
    root.named_sessions.insert(name.into(), replacement);
    Ok(json!({"name":name}))
}
fn prepare(state: &Checkpoint) -> Result<Session, String> {
    state.validate(&state.origins.keys().cloned().collect::<Vec<_>>())?;
    let mut fresh = Session::new();
    let mut cookies = Vec::new();
    let mut storage = Vec::new();
    for (origin, values) in &state.origins {
        cookies.extend(values.cookies.iter().cloned().map(|mut cookie| {
            cookie["same_site"] = cookie["same_site"]
                .as_str()
                .unwrap()
                .to_ascii_lowercase()
                .into();
            cookie
        }));
        storage.push(json!({"origin":origin,"localStorage":values.native_local_storage}));
    }
    fresh
        .browsing_storage
        .import_local_storage_state(&serde_json::to_string(&storage).map_err(|e| e.to_string())?)?;
    fresh.jar = turbo_surf_core::cookies::CookieJar::from_storage_state(
        &serde_json::to_string(&cookies).map_err(|e| e.to_string())?,
    );
    Ok(fresh)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn named_sessions_are_independent_and_deleted_explicitly() {
        let mut root = Session::default();
        create(&mut root, &json!({"name":"one"})).unwrap();
        create(&mut root, &json!({"name":"two"})).unwrap();
        root.named_sessions.get_mut("one").unwrap().url = "https://one.test".into();
        assert!(root.named_sessions["two"].url.is_empty());
        assert!(root.url.is_empty());
        assert!(create(&mut root, &json!({"name":"one"})).is_err());
        assert!(create(&mut root, &json!({"name":""})).is_err());
        assert!(create(&mut root, &json!({"name":"x".repeat(129)})).is_err());
        assert_eq!(
            command(&mut root, "session_list", &json!({}))
                .unwrap()
                .unwrap(),
            json!(["one", "two"])
        );
        delete(&mut root, &json!({"name":"one"})).unwrap();
        assert!(delete(&mut root, &json!({"name":"one"})).is_err());
        assert!(root.named_sessions.contains_key("two"));
        assert!(command(&mut root, "unknown", &json!({})).is_none());
    }
    #[test]
    fn create_inherits_domain_authority_and_rejects_invalid_policy_before_insertion() {
        let mut root = Session::default();
        crate::network_config::apply(&mut root, &json!({"allowedHosts":["*.allowed.test"]}))
            .unwrap();
        create(&mut root, &json!({"name":"child","allowedHosts":["specific.allowed.test"],"blockTrackers":true,"trackerHosts":["tracker.allowed.test"]})).unwrap();
        let child = root.named_sessions["child"]
            .client_hints
            .network_conditions()
            .access();
        assert!(child.domain_restricted());
        assert!(child.check("https://specific.allowed.test/").is_ok());
        assert!(child.check("https://outside.test/").is_err());
        assert!(child.check("https://peer.allowed.test/").is_err());
        assert!(root
            .client_hints
            .network_conditions()
            .access()
            .check("https://peer.allowed.test/")
            .is_ok());
        for (name, invalid) in [
            ("bad-empty", json!({"allowedHosts":[]})),
            ("bad-type", json!({"blockTrackers":"yes"})),
            ("bad-host", json!({"trackerHosts":["https://invalid.test"]})),
        ] {
            let mut args = invalid;
            args["name"] = json!(name);
            assert!(create(&mut root, &args).is_err());
            assert!(!root.named_sessions.contains_key(name));
        }
        create(&mut root, &json!({"name":"inherited"})).unwrap();
        let inherited = root.named_sessions["inherited"]
            .client_hints
            .network_conditions()
            .access();
        assert!(inherited.check("https://outside.test/").is_err());
        assert!(inherited.check("https://peer.allowed.test/").is_ok());
    }
    #[test]
    fn named_tracker_switch_is_copied_once_and_can_be_disabled_independently() {
        let mut root = Session::default();
        crate::network_config::apply(&mut root, &json!({"blockTrackers":true,"trackerHosts":["tracker.test"],"extraTrackerHosts":["extra.test"],"trackerAllowHosts":["safe.test"]})).unwrap();
        create(&mut root, &json!({"name":"copied"})).unwrap();
        let child = root.named_sessions["copied"]
            .client_hints
            .network_conditions()
            .access();
        let copied = child.tracker_config();
        assert!(copied.enabled);
        assert_eq!(copied.replace_hosts, Some(vec!["tracker.test".to_string()]));
        assert_eq!(copied.extra_hosts, ["extra.test"]);
        assert_eq!(copied.allow_hosts, ["safe.test"]);
        crate::network_config::apply(&mut root, &json!({"blockTrackers":false})).unwrap();
        assert!(child.check("https://tracker.test/").is_err());
        crate::network_config::apply(
            root.named_sessions.get_mut("copied").unwrap(),
            &json!({"blockTrackers":false}),
        )
        .unwrap();
        assert!(child.check("https://tracker.test/").is_ok());
        assert!(
            !root
                .client_hints
                .network_conditions()
                .access()
                .tracker_config()
                .enabled
        );
    }
    #[test]
    fn fresh_restore_preserves_utf16_and_never_mutates_existing_state() {
        let origin = "https://one.test";
        let mut checkpoint = Checkpoint {
            name: "saved".into(),
            origins: BTreeMap::from([(
                origin.into(),
                OriginState {
                    cookies: vec![],
                    native_local_storage: json!([{"name":[55296],"value":[57343]}]),
                    local_storage: BTreeMap::new(),
                    session_storage: BTreeMap::new(),
                },
            )]),
        };
        checkpoint.validate(&[origin.into()]).unwrap();
        let good = prepare(&checkpoint).unwrap();
        let expected = good.browsing_storage.local_storage_state().unwrap();
        assert!(expected.contains("55296"));
        assert!(expected.contains("57343"));
        checkpoint
            .origins
            .get_mut(origin)
            .unwrap()
            .native_local_storage = json!([{"name":"bad","value":[]}]);
        assert!(prepare(&checkpoint).is_err());
        assert_eq!(
            good.browsing_storage.local_storage_state().unwrap(),
            expected
        );
        let entry = checkpoint.origins.get_mut(origin).unwrap();
        entry.native_local_storage = json!([]);
        let cookie = json!({"name":"token","value":"secret","domain":"one.test","path":"/","host_only":true,"secure":true,"http_only":true,"same_site":"lax","expires_at":null});
        for (field, invalid) in [
            ("same_site", json!("bad")),
            ("path", json!("relative")),
            ("expires_at", json!("not-time")),
        ] {
            let mut bad = cookie.clone();
            bad[field] = invalid;
            checkpoint.origins.get_mut(origin).unwrap().cookies = vec![bad];
            assert!(prepare(&checkpoint).is_err());
            assert_eq!(
                good.browsing_storage.local_storage_state().unwrap(),
                expected
            );
        }
        assert!(origins(&json!({})).is_err());
        assert!(origins(&json!({"origins":42})).is_err());
    }
    #[test]
    fn commands_checkpoint_restore_and_delete_real_state() {
        use base64::Engine;
        let dir =
            std::env::temp_dir().join(format!("surf-named-checkpoints-{}", std::process::id()));
        std::env::set_var("TURBO_SURF_CHECKPOINT_DIR", &dir);
        std::env::set_var(
            "TURBO_SURF_CHECKPOINT_KEY",
            base64::engine::general_purpose::STANDARD.encode([7; 32]),
        );
        let mut root = Session::default();
        create(&mut root, &json!({"name":"one"})).unwrap();
        root.named_sessions["one"].browsing_storage.import_local_storage_state(r#"[{"origin":"https://one.test","localStorage":[{"name":[97],"value":[98]}]},{"origin":"https://other.test","localStorage":[{"name":[99],"value":[100]}]}]"#).unwrap();
        root.named_sessions
            .get_mut("one")
            .unwrap()
            .jar
            .set_from_response(
                "https://one.test/",
                &["token=owned; Path=/; Secure".into()],
                0.0,
            );
        root.named_sessions
            .get_mut("one")
            .unwrap()
            .jar
            .set_from_response(
                "https://other.test/",
                &["token=foreign; Path=/; Secure".into()],
                0.0,
            );
        root.named_sessions
            .get_mut("one")
            .unwrap()
            .jar
            .set_from_response(
                "https://one.test/",
                &["broad=excluded; Domain=one.test; Path=/".into()],
                0.0,
            );
        let empty = save(
            &root,
            &json!({"name":"one","origins":["https://empty.test"]}),
        )
        .unwrap();
        let empty_state = store()
            .unwrap()
            .load(
                empty["reference"].as_str().unwrap(),
                &["https://empty.test".into()],
            )
            .unwrap();
        assert!(empty_state.origins["https://empty.test"].cookies.is_empty());
        assert_eq!(
            empty_state.origins["https://empty.test"].native_local_storage,
            json!([])
        );
        store()
            .unwrap()
            .delete(empty["reference"].as_str().unwrap())
            .unwrap();
        let saved = save(&root, &json!({"name":"one","origins":["https://one.test"]})).unwrap();
        let args = json!({"name":"restored","reference":saved["reference"],"origins":["https://one.test"]});
        let mut too_long = args.clone();
        too_long["name"] = "x".repeat(129).into();
        assert!(restore(&mut root, &too_long).is_err());
        root.client_hints
            .network_conditions()
            .access()
            .set_allowed_hosts(&["one.test".into()])
            .unwrap();
        restore(&mut root, &args).unwrap();
        let authority = root.named_sessions["restored"]
            .client_hints
            .network_conditions()
            .access();
        authority.set_allowed_hosts(&["one.test".into()]).unwrap();
        assert!(authority.check("https://one.test/").is_ok());
        assert!(authority.check("https://other.test/").is_err());
        authority
            .set_trackers(turbo_surf_core::tracker_policy::TrackerConfig {
                enabled: true,
                replace_hosts: Some(vec!["one.test".into()]),
                ..Default::default()
            })
            .unwrap();
        assert!(authority.check("https://one.test/").is_err());
        let mut widening = args.clone();
        widening["allowedHosts"] = json!(["other.test"]);
        widening["blockTrackers"] = json!(false);
        assert!(restore(&mut root, &widening).is_err());
        assert!(
            root.named_sessions["restored"]
                .client_hints
                .network_conditions()
                .access()
                .tracker_config()
                .enabled
        );
        restore(&mut root, &args).unwrap();
        let restored_access = root.named_sessions["restored"]
            .client_hints
            .network_conditions()
            .access();
        assert!(restored_access.check("https://other.test/").is_err());
        assert_eq!(restored_access.blocked_tracker_count(), 1);
        assert!(restored_access.check("https://one.test/").is_err());
        assert_eq!(authority.blocked_tracker_count(), 2);
        assert_eq!(root.named_sessions["restored"].jar.all().len(), 1);
        assert_eq!(root.named_sessions["restored"].jar.all()[0].value, "owned");
        let actual = root.named_sessions["restored"]
            .browsing_storage
            .local_storage_state()
            .unwrap();
        assert!(actual.contains("one.test"));
        assert!(!actual.contains("other.test"));
        let bad = json!({"name":"restored","reference":saved["reference"],"origins":["https://other.test"]});
        assert!(restore(&mut root, &bad).is_err());
        assert_eq!(
            root.named_sessions["restored"]
                .browsing_storage
                .local_storage_state()
                .unwrap(),
            actual
        );
        for key in ["not-base64", "YQ=="] {
            std::env::set_var("TURBO_SURF_CHECKPOINT_KEY", key);
            assert!(restore(&mut root, &args).is_err());
            assert_eq!(
                root.named_sessions["restored"]
                    .browsing_storage
                    .local_storage_state()
                    .unwrap(),
                actual
            );
        }
        std::env::remove_var("TURBO_SURF_CHECKPOINT_KEY");
        assert!(restore(&mut root, &args).is_err());
        std::env::set_var(
            "TURBO_SURF_CHECKPOINT_KEY",
            base64::engine::general_purpose::STANDARD.encode([7; 32]),
        );
        command(&mut root, "checkpoint_delete", &saved)
            .unwrap()
            .unwrap();
        assert!(restore(&mut root, &args).is_err());
        std::env::remove_var("TURBO_SURF_CHECKPOINT_DIR");
        std::env::remove_var("TURBO_SURF_CHECKPOINT_KEY");
        assert!(store().is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[tokio::test]
    async fn dispatch_selects_only_explicit_named_session() {
        let mut root = Session::default();
        assert!(
            super::super::call_tool(&mut root, "session_checkpoint", &json!({}))
                .await
                .is_err()
        );
        assert!(super::super::call_tool(
            &mut root,
            "session_checkpoint",
            &json!({"name":"missing"})
        )
        .await
        .is_err());
        super::super::call_tool(&mut root, "session_create", &json!({"name":"one"}))
            .await
            .unwrap();
        root.named_sessions
            .get_mut("one")
            .unwrap()
            .jar
            .set_from_response("https://one.test/", &["token=named; Path=/".into()], 0.0);
        let named =
            super::super::call_tool(&mut root, "get_cookies", &json!({"session_name":"one"}))
                .await
                .unwrap();
        assert_eq!(named[0]["value"], "named");
        assert_eq!(
            super::super::call_tool(&mut root, "get_cookies", &json!({}))
                .await
                .unwrap(),
            json!([])
        );
        assert!(
            super::super::call_tool(&mut root, "get_cookies", &json!({"session_name":true}))
                .await
                .is_err()
        );
        assert!(super::super::call_tool(
            &mut root,
            "get_cookies",
            &json!({"session_name":"missing"})
        )
        .await
        .is_err());
    }
    #[tokio::test]
    async fn snapshot_refs_follow_named_owners_and_never_revive() {
        async fn tool(root: &mut Session, name: &str, args: Value) -> Value {
            super::super::call_tool(root, name, &args).await.unwrap()
        }
        async fn load(root: &mut Session, name: &str, live: bool) {
            tool(root, "session_create", json!({"name":name})).await;
            if live {
                tool(root,"create_page",json!({"session_name":name,"url":"https://same.test/","html":"<input id=field value=old>"})).await;
            } else {
                root.named_sessions
                    .get_mut(name)
                    .unwrap()
                    .load("https://same.test/", "<input id=field value=old>");
            }
        }
        for live in [false, true] {
            let mut root = Session::new();
            root.load("https://same.test/", "<input id=field value=root>");
            load(&mut root, "one", live).await;
            load(&mut root, "two", live).await;
            let a = tool(
                &mut root,
                "snapshot",
                json!({"session_name":"one","view":"forms"}),
            )
            .await;
            let b = tool(
                &mut root,
                "snapshot",
                json!({"session_name":"two","view":"forms"}),
            )
            .await;
            let reference = a["controls"][0]["ref"].clone();
            assert_ne!(reference, b["controls"][0]["ref"]);
            assert!(super::super::call_tool(
                &mut root,
                "fill",
                &json!({"session_name":"two","ref":reference,"value":"wrong"})
            )
            .await
            .is_err());
            assert!(super::super::call_tool(
                &mut root,
                "fill",
                &json!({"ref":reference,"value":"wrong"})
            )
            .await
            .is_err());
            assert_eq!(
                tool(
                    &mut root,
                    "input_value",
                    json!({"session_name":"two","selector":"#field"})
                )
                .await,
                "old"
            );
            assert_eq!(
                tool(&mut root, "input_value", json!({"selector":"#field"})).await,
                "root"
            );
            tool(
                &mut root,
                "fill",
                json!({"session_name":"one","ref":reference,"value":"owned"}),
            )
            .await;
            assert_eq!(
                tool(
                    &mut root,
                    "input_value",
                    json!({"session_name":"one","selector":"#field"})
                )
                .await,
                "owned"
            );
            assert!(super::super::call_tool(
                &mut root,
                "snapshot_diff",
                &json!({"session_name":"one","baseline":a["id"],"current":b["id"]})
            )
            .await
            .is_err());
            tool(&mut root, "session_delete", json!({"name":"one"})).await;
            load(&mut root, "one", live).await;
            let replacement = tool(
                &mut root,
                "snapshot",
                json!({"session_name":"one","view":"forms"}),
            )
            .await;
            assert_ne!(reference, replacement["controls"][0]["ref"]);
            assert!(super::super::call_tool(
                &mut root,
                "fill",
                &json!({"session_name":"one","ref":reference,"value":"wrong"})
            )
            .await
            .is_err());
            assert_eq!(
                tool(
                    &mut root,
                    "input_value",
                    json!({"session_name":"one","selector":"#field"})
                )
                .await,
                "old"
            );
            tool(&mut root,"fill",json!({"session_name":"one","ref":replacement["controls"][0]["ref"],"value":"fresh"})).await;
            assert_eq!(
                tool(
                    &mut root,
                    "input_value",
                    json!({"session_name":"one","selector":"#field"})
                )
                .await,
                "fresh"
            );
            assert_eq!(
                tool(
                    &mut root,
                    "input_value",
                    json!({"session_name":"two","selector":"#field"})
                )
                .await,
                "old"
            );
        }
    }
}
