//! Structured network inventory (#565). A per-request rollup —
//! method / url / status / type / size / timing / initiator — over the same
//! captured network events that `events_read` streams raw. It never drains or
//! re-captures: it reads the already-redacted `response` / `request` entries
//! that `Session::capture_network_events` landed in the session event log, so
//! the two tools can never disagree. `events_read` stays the incremental raw
//! stream; this tool is its structured network half (the deferred part of
//! #524), not a duplicate.
//!
//! Honesty: `method` / `url` / `status` / `type` are exact (they ride on the
//! render response record). `size` is best-effort (the `Content-Length`
//! response header only; encoded/transfer size is not observed and response
//! bytes are dropped before retention). `timing` is best-effort (the coarse
//! capture-time second; there is no per-request start/duration clock on the
//! host queue). `initiator` is best-effort (resource type plus the navigation
//! flag; there is no initiator call stack).
use crate::SessionEvent;
use serde_json::{json, Value};
use std::collections::VecDeque;

/// Map a render `resourceType` onto the issue's coarse request-type enum.
fn request_type(resource_type: Option<&str>) -> &'static str {
    match resource_type {
        Some("xhr") => "xhr",
        Some("fetch") => "fetch",
        Some("document") => "document",
        Some("script") => "script",
        Some("image") => "img",
        _ => "other",
    }
}

/// Case-insensitive `Content-Length` lookup over whichever header bag the
/// capture layer preserved (`headers` on the render response record,
/// `responseHeaders` on the request/response diagnostic shape). A non-numeric
/// or redacted value yields `None` so the size stays honestly unavailable.
fn content_length(body: &Value) -> Option<u64> {
    ["headers", "responseHeaders"]
        .into_iter()
        .filter_map(|bag| body.get(bag).and_then(Value::as_object))
        .flat_map(|bag| bag.iter())
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| match value {
            Value::String(text) => text.trim().parse().ok(),
            Value::Number(number) => number.as_u64(),
            _ => None,
        })
}

/// Build one inventory record from a captured network `SessionEvent`.
fn record(event: &SessionEvent) -> Value {
    let body = event.body.clone().unwrap_or_else(|| json!({}));
    let complete = event.kind == "response";
    let resource_type = body
        .pointer("/context/resourceType")
        .and_then(Value::as_str);
    let size = match content_length(&body) {
        Some(bytes) => json!({ "bytes": bytes, "source": "content-length" }),
        None => json!({ "bytes": Value::Null, "source": "unavailable" }),
    };
    json!({
        "url": body.get("url").and_then(Value::as_str),
        "method": body.get("method").and_then(Value::as_str).unwrap_or("GET"),
        "status": complete.then(|| body.get("status").and_then(Value::as_u64)).flatten(),
        "ok": complete.then(|| body.get("ok").and_then(Value::as_bool)).flatten(),
        "statusText": body.get("statusText").and_then(Value::as_str),
        "type": request_type(resource_type),
        "resourceType": resource_type,
        "target": event.target,
        "phase": if complete { "complete" } else { "pending" },
        "redirectFrom": body.get("redirectFrom").and_then(Value::as_u64),
        "provenance": body.get("provenance").and_then(Value::as_str),
        "downloadName": body.get("downloadName").and_then(Value::as_str),
        "error": body.get("error").and_then(Value::as_str),
        "observedAtSecs": event.at_secs,
        "size": size,
        // A body existed but its bytes are dropped before retention (use fetch_raw for bytes).
        "bodyPresent": body.get("bodyDropped").and_then(Value::as_bool).unwrap_or(false),
    })
}

/// A `request` event is only surfaced when no `response` event already covers
/// the same fetch — correlated by `id` when both carry one, else by `url`.
/// The render net path emits responses only, so in practice nothing is
/// dropped; this just prevents double-counting the request/response pair of a
/// single fetch on the diagnostic shape that emits both.
fn covered_by_response(
    event: &SessionEvent,
    response_ids: &[u64],
    response_urls: &[String],
) -> bool {
    let body = event.body.as_ref();
    let id = body.and_then(|body| body.get("id")).and_then(Value::as_u64);
    if let Some(id) = id {
        return response_ids.contains(&id);
    }
    let url = body
        .and_then(|body| body.get("url"))
        .and_then(Value::as_str);
    url.is_some_and(|url| response_urls.iter().any(|seen| seen == url))
}

/// Assemble the structured inventory from the session event log, applying the
/// optional `target` (opaque Page id) and `type` (coarse enum) filters.
pub(crate) fn build(
    events: &VecDeque<SessionEvent>,
    target: Option<&str>,
    type_filter: Option<&str>,
) -> Value {
    let overflow = events.iter().any(|event| event.kind == "networkoverflow");
    let responses: Vec<&SessionEvent> = events
        .iter()
        .filter(|event| event.kind == "response")
        .collect();
    let response_ids: Vec<u64> = responses
        .iter()
        .filter_map(|event| {
            event
                .body
                .as_ref()
                .and_then(|body| body.get("id"))
                .and_then(Value::as_u64)
        })
        .collect();
    let response_urls: Vec<String> = responses
        .iter()
        .filter_map(|event| {
            event
                .body
                .as_ref()
                .and_then(|body| body.get("url"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect();

    let requests: Vec<Value> = events
        .iter()
        .filter(|event| event.kind == "response" || event.kind == "request")
        .filter(|event| {
            event.kind == "response" || !covered_by_response(event, &response_ids, &response_urls)
        })
        .map(record)
        .filter(|row| target.is_none_or(|target| row["target"] == json!(target)))
        .filter(|row| type_filter.is_none_or(|kind| row["type"] == json!(kind)))
        .collect();

    json!({
        "count": requests.len(),
        "requests": requests,
        // A capacity overflow dropped the oldest events; the list is partial.
        "overflow": overflow,
        // Honest per-field provenance so an agent never over-trusts a value.
        "fields": {
            "method": "exact",
            "url": "exact",
            "status": "exact",
            "type": "exact (from render resourceType)",
            "size": "best-effort: Content-Length response header only; encoded/transfer size unavailable, body bytes dropped",
            "timing": "best-effort: coarse capture-time second (observedAtSecs); no per-request start/duration",
            "initiator": "best-effort: resourceType + navigation flag; no initiator call stack"
        },
        // events_read streams these same captured events raw and incrementally.
        "relatedTool": "events_read"
    })
}

/// Dispatch entry: the session event log is the capture sink shared with
/// `events_read`, so the inventory needs no page loaded and never drains.
pub(crate) fn inventory(session: &crate::Session, args: &Value) -> Value {
    build(
        &session.event_log,
        args.get("target").and_then(Value::as_str),
        args.get("type").and_then(Value::as_str),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: &str, target: Option<&str>, body: Value) -> SessionEvent {
        SessionEvent {
            cursor: 1,
            kind: kind.to_owned(),
            target: target.map(str::to_owned),
            at_secs: 42,
            body: Some(body),
        }
    }

    #[test]
    fn request_type_maps_every_resource_type_branch() {
        assert_eq!(request_type(Some("xhr")), "xhr");
        assert_eq!(request_type(Some("fetch")), "fetch");
        assert_eq!(request_type(Some("document")), "document");
        assert_eq!(request_type(Some("script")), "script");
        assert_eq!(request_type(Some("image")), "img");
        assert_eq!(request_type(Some("font")), "other");
        assert_eq!(request_type(None), "other");
    }

    #[test]
    fn content_length_reads_string_number_and_rejects_the_rest() {
        assert_eq!(
            content_length(&json!({"headers": {"Content-Length": " 12 "}})),
            Some(12)
        );
        assert_eq!(
            content_length(&json!({"responseHeaders": {"content-length": 34}})),
            Some(34)
        );
        // Redacted / non-numeric / array / missing all stay unavailable.
        assert_eq!(
            content_length(&json!({"headers": {"content-length": "<redacted>"}})),
            None
        );
        assert_eq!(
            content_length(&json!({"headers": {"content-length": [1]}})),
            None
        );
        assert_eq!(content_length(&json!({"headers": {"accept": "*/*"}})), None);
        assert_eq!(content_length(&json!({})), None);
    }

    #[test]
    fn response_record_is_complete_with_exact_fields_and_header_size() {
        let row = record(&event(
            "response",
            Some("page-1"),
            json!({
                "url": "https://x.test/api",
                "method": "POST",
                "status": 201,
                "ok": true,
                "statusText": "Created",
                "redirectFrom": 7,
                "provenance": "intercepted",
                "downloadName": "f.bin",
                "error": null,
                "bodyDropped": true,
                "headers": {"content-length": "128"},
                "context": {"resourceType": "xhr"}
            }),
        ));
        assert_eq!(row["phase"], "complete");
        assert_eq!(row["method"], "POST");
        assert_eq!(row["status"], 201);
        assert_eq!(row["ok"], true);
        assert_eq!(row["statusText"], "Created");
        assert_eq!(row["type"], "xhr");
        assert_eq!(row["resourceType"], "xhr");
        assert_eq!(row["target"], "page-1");
        assert_eq!(row["redirectFrom"], 7);
        assert_eq!(row["provenance"], "intercepted");
        assert_eq!(row["downloadName"], "f.bin");
        assert_eq!(row["observedAtSecs"], 42);
        assert_eq!(
            row["size"],
            json!({"bytes": 128, "source": "content-length"})
        );
        assert_eq!(row["bodyPresent"], true);
    }

    #[test]
    fn request_only_record_is_pending_with_null_status_and_defaults() {
        let row = record(&event("request", None, json!({"url": "https://x.test/p"})));
        assert_eq!(row["phase"], "pending");
        assert_eq!(row["status"], Value::Null);
        assert_eq!(row["ok"], Value::Null);
        assert_eq!(row["method"], "GET");
        assert_eq!(row["type"], "other");
        assert_eq!(row["resourceType"], Value::Null);
        assert_eq!(row["target"], Value::Null);
        assert_eq!(
            row["size"],
            json!({"bytes": Value::Null, "source": "unavailable"})
        );
        assert_eq!(row["bodyPresent"], false);
        // A missing body still yields a well-formed record.
        let empty = record(&SessionEvent {
            cursor: 2,
            kind: "request".into(),
            target: None,
            at_secs: 0,
            body: None,
        });
        assert_eq!(empty["url"], Value::Null);
    }

    #[test]
    fn covered_by_response_correlates_by_id_then_url() {
        let by_id = event("request", None, json!({"id": 5, "url": "https://x.test/a"}));
        assert!(covered_by_response(&by_id, &[5], &[]));
        assert!(!covered_by_response(&by_id, &[6], &[]));
        let by_url = event("request", None, json!({"url": "https://x.test/a"}));
        assert!(covered_by_response(
            &by_url,
            &[],
            &["https://x.test/a".to_owned()]
        ));
        assert!(!covered_by_response(&by_url, &[], &[]));
        // No id and no url: nothing can cover it.
        let bare = SessionEvent {
            cursor: 3,
            kind: "request".into(),
            target: None,
            at_secs: 0,
            body: None,
        };
        assert!(!covered_by_response(&bare, &[], &[]));
    }

    #[test]
    fn build_dedupes_request_response_pair_and_reports_overflow() {
        let mut events = VecDeque::new();
        events.push_back(event("console", None, json!({"level": "log"})));
        events.push_back(event(
            "request",
            None,
            json!({"id": 1, "url": "https://x.test/api"}),
        ));
        events.push_back(event(
            "response",
            Some("page-1"),
            json!({"id": 1, "url": "https://x.test/api", "status": 200,
                   "context": {"resourceType": "fetch"}}),
        ));
        // A pending request with no matching response survives.
        events.push_back(event(
            "request",
            None,
            json!({"url": "https://x.test/pending"}),
        ));
        events.push_back(event("networkoverflow", None, json!({"message": "capped"})));

        let out = build(&events, None, None);
        assert_eq!(out["count"], 2);
        assert_eq!(out["overflow"], true);
        let urls: Vec<&str> = out["requests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["url"].as_str().unwrap())
            .collect();
        assert_eq!(urls, ["https://x.test/api", "https://x.test/pending"]);
        assert_eq!(out["relatedTool"], "events_read");
        assert_eq!(out["fields"]["method"], "exact");
    }

    #[test]
    fn build_applies_target_and_type_filters() {
        let mut events = VecDeque::new();
        events.push_back(event(
            "response",
            Some("page-1"),
            json!({"url": "https://x.test/x", "status": 200,
                   "context": {"resourceType": "xhr"}}),
        ));
        events.push_back(event(
            "response",
            Some("page-2"),
            json!({"url": "https://x.test/s", "status": 200,
                   "context": {"resourceType": "script"}}),
        ));
        assert_eq!(build(&events, Some("page-1"), None)["count"], 1);
        assert_eq!(build(&events, None, Some("script"))["count"], 1);
        assert_eq!(build(&events, Some("page-1"), Some("script"))["count"], 0);
        assert_eq!(build(&events, None, None)["count"], 2);
    }
}
