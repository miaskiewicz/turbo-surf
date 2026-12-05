//! Host-owned download capture. Only native records enter this module.
use crate::{sanitize_artifact_name, MAX_ARTIFACT_BYTES, MAX_ARTIFACT_TOTAL_BYTES};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Owner {
    pub target: String,
    pub document: u64,
    pub frame: Option<String>,
    pub request_context: u32,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Download {
    pub name: String,
    pub mime: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug)]
enum State {
    Armed,
    Receiving {
        request: u64,
        name: String,
        mime: String,
    },
    Complete(Download),
    Failed(String),
}

#[derive(Debug)]
struct Capture {
    owner: Owner,
    state: State,
}

pub(crate) struct Captures {
    budget: u64,
    entries: BTreeMap<u64, Capture>,
}

impl Default for Captures {
    fn default() -> Self {
        Self {
            budget: MAX_ARTIFACT_TOTAL_BYTES,
            entries: BTreeMap::new(),
        }
    }
}

impl Captures {
    pub fn owners(&self) -> Vec<Owner> {
        self.entries
            .values()
            .map(|capture| capture.owner.clone())
            .collect()
    }

    pub fn bytes(&self) -> u64 {
        self.entries
            .values()
            .map(|capture| match &capture.state {
                State::Complete(file) => file.bytes.len() as u64,
                _ => 0,
            })
            .sum()
    }

    pub fn set_budget(&mut self, budget: u64) {
        self.budget = budget;
    }

    pub fn owner(&self, id: u64) -> Result<Owner, String> {
        self.entries
            .get(&id)
            .map(|capture| capture.owner.clone())
            .ok_or_else(|| "unknown download capture".into())
    }

    pub fn observe_network(&mut self, event: &Value) {
        let owners: Vec<Owner> = self.entries.values().filter(|capture| {
            (event["target"].as_str() == Some(capture.owner.target.as_str()) && event.pointer("/context/frame/contextId").and_then(Value::as_u64) == Some(u64::from(capture.owner.request_context))) ||
            matches!(&capture.state, State::Receiving { request, .. } if Some(*request) == event["id"].as_u64())
        }).map(|capture|capture.owner.clone()).collect();
        for owner in owners {
            self.observe_http(&owner, event);
        }
    }

    pub fn arm(&mut self, owner: Owner) -> Result<u64, String> {
        if self.entries.len() >= 64 {
            return Err("download capture limit reached; delete a capture first".into());
        }
        if self
            .entries
            .values()
            .any(|entry| entry.owner == owner && matches!(entry.state, State::Armed))
        {
            return Err("a download capture is already armed for this document".into());
        }
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = NEXT
            .fetch_update(
                std::sync::atomic::Ordering::Relaxed,
                std::sync::atomic::Ordering::Relaxed,
                |value| value.checked_add(1),
            )
            .map_err(|_| "download capture IDs exhausted")?;
        self.entries.insert(
            id,
            Capture {
                owner,
                state: State::Armed,
            },
        );
        Ok(id)
    }

    pub fn observe_http(&mut self, owner: &Owner, event: &Value) {
        let Some(request) = event["id"].as_u64() else {
            return;
        };
        let limit = self
            .budget
            .saturating_sub(self.bytes())
            .min(MAX_ARTIFACT_BYTES as u64) as usize;
        for capture in self
            .entries
            .values_mut()
            .filter(|capture| capture.owner == *owner)
        {
            observe_response(&mut capture.state, request, event, limit);
        }
    }

    pub fn observe_blob(&mut self, owner: &Owner, event: &Value) {
        let limit = self
            .budget
            .saturating_sub(self.bytes())
            .min(MAX_ARTIFACT_BYTES as u64) as usize;
        let Some(capture) = self
            .entries
            .values_mut()
            .find(|capture| capture.owner == *owner && matches!(capture.state, State::Armed))
        else {
            return;
        };
        let name = event["filename"].as_str().unwrap_or("download");
        let mime = event["mime"].as_str().unwrap_or("application/octet-stream");
        capture.state = completed(name, mime, event, limit);
    }

    pub fn take(&mut self, id: u64, owner: &Owner) -> Result<Option<Download>, String> {
        let capture = self.entries.get(&id).ok_or("unknown download capture")?;
        if capture.owner != *owner {
            return Err("download capture belongs to another target or document".into());
        }
        match &capture.state {
            State::Armed | State::Receiving { .. } => return Ok(None),
            State::Failed(message) => return Err(message.clone()),
            State::Complete(_) => {}
        }
        match self.entries.remove(&id).unwrap().state {
            State::Complete(download) => Ok(Some(download)),
            _ => unreachable!("completed capture checked before removal"),
        }
    }

    pub fn delete(&mut self, id: u64) -> Result<(), String> {
        self.entries
            .remove(&id)
            .map(|_| ())
            .ok_or_else(|| "unknown download capture".into())
    }

    pub fn restore(&mut self, id: u64, owner: Owner, download: Download) {
        self.entries.insert(
            id,
            Capture {
                owner,
                state: State::Complete(download),
            },
        );
    }

    pub fn close(&mut self, owner: &Owner) {
        self.entries.retain(|_, capture| capture.owner != *owner);
    }
}

fn header<'a>(event: &'a Value, name: &str) -> Option<&'a str> {
    event["headers"].as_array()?.iter().find_map(|pair| {
        pair[0]
            .as_str()
            .filter(|key| key.eq_ignore_ascii_case(name))
            .and_then(|_| pair[1].as_str())
    })
}

fn attachment_name(event: &Value) -> Option<String> {
    if event["context"]["navigation"] != true {
        return None;
    }
    if event["status"]
        .as_u64()
        .is_some_and(|status| (300..400).contains(&status) || matches!(status, 204 | 205))
    {
        return None;
    }
    let forced = event["downloadName"].as_str();
    let disposition = header(event, "content-disposition").unwrap_or("");
    let mut parts = disposition_parts(disposition).into_iter();
    if !parts.next()?.trim().eq_ignore_ascii_case("attachment") && forced.is_none() {
        return None;
    }
    let parameters: Vec<_> = parts
        .filter_map(|part| {
            let (key, value) = part.trim().split_once('=')?;
            Some((key.trim(), disposition_value(value.trim())))
        })
        .collect();
    let extended = parameters.iter().find_map(|(key, value)| {
        if !key.eq_ignore_ascii_case("filename*") {
            return None;
        }
        let (charset, rest) = value.split_once('\'')?;
        let (_, encoded) = rest.split_once('\'')?;
        if !charset.eq_ignore_ascii_case("utf-8") {
            return None;
        }
        percent_encoding::percent_decode_str(encoded)
            .decode_utf8()
            .ok()
            .map(|name| name.into_owned())
    });
    let plain = parameters.iter().find_map(|(key, value)| {
        key.eq_ignore_ascii_case("filename")
            .then_some(value.as_str())
    });
    let name = extended
        .as_deref()
        .or(plain)
        .or(forced)
        .unwrap_or("download");
    Some(sanitize_artifact_name(name))
}

fn disposition_parts(value: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (index, ch) in value.char_indices() {
        if escaped {
            escaped = false;
        } else if quoted && ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            quoted = !quoted;
        } else if ch == ';' && !quoted {
            parts.push(&value[start..index]);
            start = index + 1;
        }
    }
    parts.push(&value[start..]);
    parts
}

fn disposition_value(value: &str) -> String {
    let Some(quoted) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) else {
        return value.into();
    };
    let mut chars = quoted.chars();
    let mut result = String::new();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            result.push(chars.next().unwrap_or(ch));
        } else {
            result.push(ch);
        }
    }
    result
}

fn observe_response(state: &mut State, request: u64, event: &Value, limit: usize) {
    if let State::Receiving {
        request: expected,
        name,
        mime,
    } = state
    {
        if *expected == request && event["event"] == "responsebody" {
            *state = completed(name, mime, event, limit);
        }
        return;
    }
    if !matches!(state, State::Armed) {
        return;
    }
    let Some(name) = attachment_name(event) else {
        return;
    };
    let mime = header(event, "content-type")
        .unwrap_or("application/octet-stream")
        .to_owned();
    if event["bodyPending"] == true {
        *state = State::Receiving {
            request,
            name,
            mime,
        };
    } else {
        *state = completed(&name, &mime, event, limit);
    }
}

fn completed(name: &str, mime: &str, event: &Value, limit: usize) -> State {
    match download_bytes(event, limit) {
        Ok(bytes) => State::Complete(Download {
            name: sanitize_artifact_name(name),
            mime: mime.into(),
            bytes,
        }),
        Err(error) => State::Failed(error),
    }
}

fn download_bytes(event: &Value, limit: usize) -> Result<Vec<u8>, String> {
    if let Some(error) = event["error"].as_str() {
        return Err(format!("download failed: {error}"));
    }
    if event["bodyIncomplete"] == true || event["bodyUnavailable"] == true {
        return Err("download response bytes are incomplete or unavailable".into());
    }
    let bytes = event["bodyBytes"]
        .as_array()
        .ok_or("download omitted exact body bytes")?;
    if bytes.len() > limit {
        return Err("download exceeds the per-artifact cap".into());
    }
    bytes
        .iter()
        .map(|value| {
            value
                .as_u64()
                .and_then(|byte| u8::try_from(byte).ok())
                .ok_or_else(|| "download contains an invalid byte".into())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn owner() -> Owner {
        Owner {
            target: "page-a".into(),
            document: 1,
            frame: None,
            request_context: 1,
        }
    }
    fn response() -> Value {
        json!({"id":9,"event":"response","context":{"navigation":true},"headers":[["Content-Disposition","attachment; filename=\"../../export.bin\""],["Content-Type","application/x-binary"]],"bodyBytes":[0,255,128]})
    }

    #[test]
    fn attachment_names_handle_quoted_delimiters_and_encoded_utf8() {
        let mut event = response();
        event["headers"][0][1] = "attachment; filename=\"quarter;one.csv\"".into();
        assert_eq!(attachment_name(&event).as_deref(), Some("quarter;one.csv"));
        event["headers"][0][1] =
            "attachment; filename=plain.txt; filename*=UTF-8''%E2%82%AC%20report.txt".into();
        assert_eq!(attachment_name(&event).as_deref(), Some("€ report.txt"));
        event["headers"][0][1] =
            "attachment; filename=safe.txt; filename*=UTF-8''bad%FF.txt".into();
        assert_eq!(attachment_name(&event).as_deref(), Some("safe.txt"));
        for (header, expected) in [
            (
                r#"attachment; filename="quote\";end.txt""#,
                "quote\";end.txt",
            ),
            (
                "attachment; filename=safe.txt; filename*=ISO-8859-1''bad",
                "safe.txt",
            ),
            (
                "attachment; invalid; filename=safe.txt; filename*=broken",
                "safe.txt",
            ),
            (
                "attachment; filename*=UTF-8'en'plus+name.txt",
                "plus+name.txt",
            ),
            (
                "attachment; filename*=UTF-8'en'%2F..%2Fname.txt",
                "name.txt",
            ),
        ] {
            event["headers"][0][1] = header.into();
            assert_eq!(
                attachment_name(&event).as_deref(),
                Some(expected),
                "{header}"
            );
        }
    }

    #[test]
    fn armed_http_capture_keeps_exact_bytes_and_does_not_replay() {
        let mut captures = Captures::default();
        captures.observe_http(&owner(), &response());
        let id = captures.arm(owner()).unwrap();
        assert_eq!(captures.take(id, &owner()).unwrap(), None);
        captures.observe_http(&owner(), &response());
        let file = captures.take(id, &owner()).unwrap().unwrap();
        assert_eq!(
            file,
            Download {
                name: "export.bin".into(),
                mime: "application/x-binary".into(),
                bytes: vec![0, 255, 128]
            }
        );
        assert!(captures.take(id, &owner()).is_err());
    }

    #[test]
    fn redirects_and_empty_statuses_wait_for_the_final_forced_download() {
        let mut captures = Captures::default();
        let id = captures.arm(owner()).unwrap();
        for status in [301, 302, 307, 399, 204, 205] {
            let mut event = response();
            event["status"] = status.into();
            captures.observe_http(&owner(), &event);
            assert!(captures.take(id, &owner()).unwrap().is_none(), "{status}");
        }
        let final_response = json!({"id":9,"event":"response","status":200,
            "context":{"navigation":true},"downloadName":"../../forced.bin",
            "headers":[["Content-Disposition","inline"],["Content-Type","application/x-exact"]],
            "bodyBytes":[0,255]});
        captures.observe_http(&owner(), &final_response);
        assert_eq!(captures.bytes(), 2);
        captures.observe_http(&owner(), &response());
        assert_eq!(
            captures.take(id, &owner()).unwrap().unwrap(),
            Download {
                name: "forced.bin".into(),
                mime: "application/x-exact".into(),
                bytes: vec![0, 255],
            }
        );
    }

    #[test]
    fn pending_native_body_ignores_other_request_ids_and_wrong_event_phases() {
        let mut captures = Captures::default();
        let id = captures.arm(owner()).unwrap();
        let mut headers = response();
        headers["target"] = owner().target.into();
        headers["context"]["frame"] = json!({"contextId":1});
        headers["bodyPending"] = true.into();
        captures.observe_network(&headers);
        captures.observe_network(&json!({"id":10,"event":"responsebody","bodyBytes":[42]}));
        captures.observe_network(&json!({"id":9,"event":"request","bodyBytes":[42]}));
        assert_eq!(captures.bytes(), 0);
        assert!(captures.take(id, &owner()).unwrap().is_none());
        captures.observe_network(&json!({"id":9,"event":"responsebody","bodyBytes":[0,255,1]}));
        assert_eq!(
            captures.take(id, &owner()).unwrap().unwrap().bytes,
            vec![0, 255, 1]
        );
    }

    #[test]
    fn held_body_waits_for_matching_native_request_and_reports_failure() {
        let mut captures = Captures::default();
        let id = captures.arm(owner()).unwrap();
        let mut response = response();
        response["bodyPending"] = true.into();
        captures.observe_http(&owner(), &response);
        captures.observe_http(
            &owner(),
            &json!({"id":10,"event":"responsebody","bodyBytes":[3]}),
        );
        assert_eq!(captures.take(id, &owner()).unwrap(), None);
        captures.observe_http(
            &owner(),
            &json!({"id":9,"event":"responsebody","error":"socket closed","bodyIncomplete":true}),
        );
        assert_eq!(
            captures.take(id, &owner()).unwrap_err(),
            "download failed: socket closed"
        );
        captures.delete(id).unwrap();
        assert!(captures.delete(id).is_err());
    }

    #[test]
    fn blobs_are_owned_and_empty_exports_are_real_files() {
        let mut captures = Captures::default();
        let id = captures.arm(owner()).unwrap();
        assert!(captures.arm(owner()).is_err());
        let other = Owner {
            target: "page-b".into(),
            document: 1,
            frame: None,
            request_context: 1,
        };
        captures.observe_blob(&other, &json!({"bodyBytes":[12]}));
        assert_eq!(captures.take(id, &owner()).unwrap(), None);
        assert!(captures.take(id, &other).is_err());
        captures.observe_blob(
            &owner(),
            &json!({"filename":"..\\empty.txt","mime":"text/plain","bodyBytes":[]}),
        );
        assert_eq!(
            captures.take(id, &owner()).unwrap().unwrap(),
            Download {
                name: "empty.txt".into(),
                mime: "text/plain".into(),
                bytes: vec![]
            }
        );
        let id = captures.arm(owner()).unwrap();
        captures.close(&owner());
        assert!(captures.take(id, &owner()).is_err());
    }
}

#[cfg(test)]
mod bounds_tests {
    use super::*;
    use serde_json::json;
    fn owner(target: &str) -> Owner {
        Owner {
            target: target.into(),
            document: 1,
            frame: None,
            request_context: 1,
        }
    }
    #[test]
    fn missing_incomplete_failed_and_oversize_bytes_never_complete() {
        for event in [
            json!({}),
            json!({"bodyBytes":[256]}),
            json!({"bodyBytes":[-1]}),
            json!({"bodyBytes":["1"]}),
            json!({"bodyBytes":[0,1]}),
            json!({"bodyBytes":[],"bodyIncomplete":true}),
            json!({"bodyBytes":[],"bodyUnavailable":true}),
            json!({"bodyBytes":[],"error":"network failed"}),
        ] {
            assert!(download_bytes(&event, 1).is_err(), "{event}");
        }
        assert_eq!(
            download_bytes(&json!({"bodyBytes":[255]}), 1).unwrap(),
            [255]
        );
    }
    #[test]
    fn native_response_ownership_and_aggregate_caps_are_enforced() {
        let mut captures = Captures::default();
        captures.set_budget(3);
        let a = captures.arm(owner("a")).unwrap();
        let b = captures.arm(owner("b")).unwrap();
        captures.observe_network(&json!({"id":1,"target":"a","context":{"navigation":true,"frame":{"contextId":2}},"headers":[["Content-Disposition","attachment"]],"bodyBytes":[0,1]}));
        assert!(captures.take(a, &owner("a")).unwrap().is_none());
        captures.observe_network(&json!({"id":1,"target":"a","context":{"navigation":true,"frame":{"contextId":1}},"headers":[["Content-Disposition","attachment"]],"bodyPending":true}));
        captures.observe_network(&json!({"id":1,"event":"responsebody","bodyBytes":[0,1]}));
        assert_eq!(captures.bytes(), 2);
        captures.observe_blob(&owner("b"), &json!({"bodyBytes":[2,3]}));
        assert!(captures.take(b, &owner("b")).unwrap_err().contains("cap"));
        assert_eq!(
            captures.take(a, &owner("a")).unwrap().unwrap().bytes,
            [0, 1]
        );
        assert_eq!(captures.bytes(), 0);
    }
    #[test]
    fn capture_count_is_bounded_and_unrelated_records_do_not_match() {
        let mut captures = Captures::default();
        for n in 0..64 {
            captures.arm(owner(&n.to_string())).unwrap();
        }
        assert!(captures.arm(owner("65")).unwrap_err().contains("limit"));
        let mut captures = Captures::default();
        let id = captures.arm(owner("a")).unwrap();
        for event in [
            json!({}),
            json!({"id":1}),
            json!({"id":1,"context":{"navigation":true}}),
            json!({"id":1,"context":{"navigation":true},"headers":[["Content-Disposition","inline"]]}),
        ] {
            captures.observe_http(&owner("a"), &event);
        }
        assert!(captures.take(id, &owner("a")).unwrap().is_none());
    }
}
