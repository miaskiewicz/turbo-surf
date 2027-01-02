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
//! render response record). `frame` / `contextId` are exact (#582): the owning
//! document's frame path, the same dotted per-depth `iframe` index `frame_map`
//! uses, so the rows join the frame tree — and, unlike `frame_map`'s DOM walk,
//! it works *through* a cross-origin SafeFrame (the creative's isolated realm
//! still stamps its own frame path on each subresource). `kind` / `keepalive`
//! / `beacon` are exact markers (#584): a `navigator.sendBeacon` POST shows
//! `beacon:true`, a `fetch(…, {keepalive:true})` shows `keepalive:true`.
//! `timing` is exact-but-partial (#583): real `startTime` / `duration` /
//! `responseEnd` / `initiatorType` from the engine's `PerformanceResource
//! Timing` buffer, folded on by URL + frame — but only parser/declarative
//! subresources (script/img/link/css) are recorded there, so fetch / XHR /
//! sendBeacon rows carry no `timing`, and the buffer's sizes are always 0 (use
//! the `size` field's Content-Length instead). `size` is best-effort (the
//! `Content-Length` response header only; encoded/transfer size is not
//! observed and response bytes are dropped before retention). `initiator` is
//! best-effort (resource type plus the navigation flag; no call stack).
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

/// The owning frame path (#582): the `context.frame.path` index vector joined
/// with `"."` — the same identity `frame_map` emits, so the rows join the frame
/// tree. An empty path (`[]`) is the main frame (`""`); an absent path is
/// `None` (no frame identity on the record).
fn frame_path(body: &Value) -> Option<String> {
    body.pointer("/context/frame/path")
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter_map(Value::as_u64)
                .map(|index| index.to_string())
                .collect::<Vec<_>>()
                .join(".")
        })
}

/// Build one inventory record from a captured network `SessionEvent`. The
/// optional per-resource `timing` capture (#583) is folded on by URL + frame.
fn record(event: &SessionEvent, timing: Option<&[Value]>) -> Value {
    let body = event.body.clone().unwrap_or_else(|| json!({}));
    let complete = event.kind == "response";
    let resource_type = body
        .pointer("/context/resourceType")
        .and_then(Value::as_str);
    let size = match content_length(&body) {
        Some(bytes) => json!({ "bytes": bytes, "source": "content-length" }),
        None => json!({ "bytes": Value::Null, "source": "unavailable" }),
    };
    let url = body.get("url").and_then(Value::as_str);
    let frame = frame_path(&body);
    json!({
        "url": url,
        "method": body.get("method").and_then(Value::as_str).unwrap_or("GET"),
        "status": complete.then(|| body.get("status").and_then(Value::as_u64)).flatten(),
        "ok": complete.then(|| body.get("ok").and_then(Value::as_bool)).flatten(),
        "statusText": body.get("statusText").and_then(Value::as_str),
        "type": request_type(resource_type),
        "resourceType": resource_type,
        "target": event.target,
        // The owning document's frame path (#582); null = no frame identity, "" = main frame.
        "frame": frame,
        "contextId": body.pointer("/context/frame/contextId").and_then(Value::as_u64),
        // Tracking-beacon markers (#584): exact booleans; kind is beacon > keepalive, else absent.
        "keepalive": body.pointer("/context/keepalive").and_then(Value::as_bool).unwrap_or(false),
        "beacon": body.pointer("/context/beacon").and_then(Value::as_bool).unwrap_or(false),
        "kind": body.pointer("/context/kind").and_then(Value::as_str),
        "phase": if complete { "complete" } else { "pending" },
        "redirectFrom": body.get("redirectFrom").and_then(Value::as_u64),
        "provenance": body.get("provenance").and_then(Value::as_str),
        "downloadName": body.get("downloadName").and_then(Value::as_str),
        "error": body.get("error").and_then(Value::as_str),
        "observedAtSecs": event.at_secs,
        "size": size,
        // Real per-resource timing (#583), folded by URL + frame; null when the
        // request is not in the ResourceTiming buffer (fetch/XHR/beacon never are).
        "timing": timing_for(url, frame.as_deref(), timing),
        // A body existed but its bytes are dropped before retention (use fetch_raw for bytes).
        "bodyPresent": body.get("bodyDropped").and_then(Value::as_bool).unwrap_or(false),
    })
}

/// Fold the matching `PerformanceResourceTiming` entry (#583) onto a row,
/// matched by URL and, when both sides carry one, frame path. Returns the
/// `{ startTime, duration, responseEnd, initiatorType }` timing object, or
/// `Value::Null` when no capture entry matches (fetch/XHR/beacon are never in
/// the buffer). Sizes are omitted — the buffer models them as 0 (see `size`).
fn timing_for(url: Option<&str>, frame: Option<&str>, timing: Option<&[Value]>) -> Value {
    let (Some(url), Some(entries)) = (url, timing) else {
        return Value::Null;
    };
    let by_url = || {
        entries
            .iter()
            .find(|entry| entry["name"].as_str() == Some(url))
    };
    // Prefer an entry whose frame also matches; fall back to the first URL match.
    let matched = entries
        .iter()
        .find(|entry| {
            entry["name"].as_str() == Some(url)
                && frame.is_some()
                && entry["frame"].as_str() == frame
        })
        .or_else(by_url);
    match matched {
        Some(entry) => json!({
            "startTime": entry.get("startTime").and_then(Value::as_f64),
            "duration": entry.get("duration").and_then(Value::as_f64),
            "responseEnd": entry.get("responseEnd").and_then(Value::as_f64),
            "initiatorType": entry.get("initiatorType").and_then(Value::as_str),
        }),
        None => Value::Null,
    }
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
    frame_filter: Option<&str>,
    timing: Option<&[Value]>,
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
        .map(|event| record(event, timing))
        .filter(|row| target.is_none_or(|target| row["target"] == json!(target)))
        .filter(|row| type_filter.is_none_or(|kind| row["type"] == json!(kind)))
        .filter(|row| frame_filter.is_none_or(|frame| row["frame"] == json!(frame)))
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
            "frame": "exact: owning document frame path (joins frame_map.path); null = no frame identity, \"\" = main frame; works through cross-origin SafeFrames",
            "kind": "exact: beacon/keepalive marker (sendBeacon => beacon:true, fetch keepalive => keepalive:true)",
            "size": "best-effort: Content-Length response header only; encoded/transfer size unavailable, body bytes dropped",
            "timing": "exact-but-partial: startTime/duration/responseEnd/initiatorType from the engine ResourceTiming buffer (script/img/link/css only; fetch/XHR/beacon not recorded, sizes always 0); null until a JS render runs",
            "observedAtSecs": "best-effort: coarse capture-time second; no per-request start/duration on the host queue",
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
        &session.events_read(None).0.into(),
        args.get("target").and_then(Value::as_str),
        args.get("type").and_then(Value::as_str),
        args.get("frame").and_then(Value::as_str),
        session.resource_timing_capture.as_deref(),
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
        let row = record(
            &event(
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
            ),
            None,
        );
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
        // No frame identity / no beacon markers / no timing on a plain record.
        assert_eq!(row["frame"], Value::Null);
        assert_eq!(row["contextId"], Value::Null);
        assert_eq!(row["keepalive"], false);
        assert_eq!(row["beacon"], false);
        assert_eq!(row["kind"], Value::Null);
        assert_eq!(row["timing"], Value::Null);
    }

    #[test]
    fn request_only_record_is_pending_with_null_status_and_defaults() {
        let row = record(
            &event("request", None, json!({"url": "https://x.test/p"})),
            None,
        );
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
        let empty = record(
            &SessionEvent {
                cursor: 2,
                kind: "request".into(),
                target: None,
                at_secs: 0,
                body: None,
            },
            None,
        );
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

        let out = build(&events, None, None, None, None);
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
        assert_eq!(build(&events, Some("page-1"), None, None, None)["count"], 1);
        assert_eq!(build(&events, None, Some("script"), None, None)["count"], 1);
        assert_eq!(
            build(&events, Some("page-1"), Some("script"), None, None)["count"],
            0
        );
        assert_eq!(build(&events, None, None, None, None)["count"], 2);
    }

    #[test]
    fn frame_path_joins_present_empty_and_absent_paths() {
        // #582: a nested path joins with "."; the main frame is "" ([]); any
        // non-u64 member is skipped; a record with no frame identity is None.
        assert_eq!(
            frame_path(&json!({"context": {"frame": {"path": [0, 1]}}})),
            Some("0.1".to_owned())
        );
        assert_eq!(
            frame_path(&json!({"context": {"frame": {"path": []}}})),
            Some(String::new())
        );
        assert_eq!(
            frame_path(&json!({"context": {"frame": {"path": [2, "x", 3]}}})),
            Some("2.3".to_owned())
        );
        assert_eq!(frame_path(&json!({"context": {"frame": {}}})), None);
        assert_eq!(frame_path(&json!({})), None);
    }

    #[test]
    fn record_surfaces_frame_context_id_and_beacon_markers() {
        // #582 + #584: a cross-origin iframe's POST beacon carries its frame
        // path, contextId and the beacon/keepalive/kind markers.
        let row = record(
            &event(
                "response",
                Some("page-1"),
                json!({
                    "url": "https://ads.test/collect",
                    "method": "POST",
                    "status": 204,
                    "context": {
                        "resourceType": "fetch",
                        "frame": {"path": [0, 1], "contextId": 7},
                        "keepalive": true,
                        "beacon": true,
                        "kind": "beacon"
                    }
                }),
            ),
            None,
        );
        assert_eq!(row["frame"], "0.1");
        assert_eq!(row["contextId"], 7);
        assert_eq!(row["keepalive"], true);
        assert_eq!(row["beacon"], true);
        assert_eq!(row["kind"], "beacon");
        // A keepalive-only fetch (no beacon) keeps keepalive but not beacon.
        let keep = record(
            &event(
                "response",
                None,
                json!({"url": "https://x.test/k",
                       "context": {"keepalive": true, "kind": "keepalive"}}),
            ),
            None,
        );
        assert_eq!(keep["keepalive"], true);
        assert_eq!(keep["beacon"], false);
        assert_eq!(keep["kind"], "keepalive");
    }

    #[test]
    fn timing_for_matches_by_url_then_frame_else_null() {
        let entries = vec![
            json!({"name": "https://x.test/a.js", "startTime": 10.0, "duration": 5.0,
                   "responseEnd": 15.0, "initiatorType": "script", "frame": ""}),
            json!({"name": "https://x.test/a.js", "startTime": 40.0, "duration": 2.0,
                   "responseEnd": 42.0, "initiatorType": "script", "frame": "0"}),
        ];
        // Frame-specific match wins over the same-URL main-frame entry.
        let in_frame = timing_for(Some("https://x.test/a.js"), Some("0"), Some(&entries));
        assert_eq!(in_frame["startTime"], 40.0);
        assert_eq!(in_frame["initiatorType"], "script");
        // A frame with no entry falls back to the first URL match.
        let fallback = timing_for(Some("https://x.test/a.js"), Some("9"), Some(&entries));
        assert_eq!(fallback["startTime"], 10.0);
        // No frame on the row: first URL match.
        let no_frame = timing_for(Some("https://x.test/a.js"), None, Some(&entries));
        assert_eq!(no_frame["startTime"], 10.0);
        assert_eq!(no_frame["responseEnd"], 15.0);
        // Unmatched URL, missing url, and missing capture all stay null.
        assert_eq!(
            timing_for(Some("https://x.test/none"), None, Some(&entries)),
            Value::Null
        );
        assert_eq!(timing_for(None, Some("0"), Some(&entries)), Value::Null);
        assert_eq!(
            timing_for(Some("https://x.test/a.js"), None, None),
            Value::Null
        );
    }

    #[test]
    fn build_applies_frame_filter_and_folds_timing() {
        // #582 filter + #583 fold: two frames request the same script URL; the
        // frame filter narrows to one, and the matching timing lands on the row.
        let mut events = VecDeque::new();
        events.push_back(event(
            "response",
            Some("page-1"),
            json!({"url": "https://x.test/a.js", "status": 200,
                   "context": {"resourceType": "script", "frame": {"path": []}}}),
        ));
        events.push_back(event(
            "response",
            Some("page-1"),
            json!({"url": "https://x.test/a.js", "status": 200,
                   "context": {"resourceType": "script", "frame": {"path": [0]}}}),
        ));
        let timing = vec![
            json!({"name": "https://x.test/a.js", "startTime": 1.0, "duration": 2.0,
                   "responseEnd": 3.0, "initiatorType": "script", "frame": ""}),
            json!({"name": "https://x.test/a.js", "startTime": 7.0, "duration": 1.0,
                   "responseEnd": 8.0, "initiatorType": "script", "frame": "0"}),
        ];
        // No frame filter: both rows, each folding its own frame's timing.
        let all = build(&events, None, None, None, Some(&timing));
        assert_eq!(all["count"], 2);
        assert_eq!(all["requests"][0]["frame"], "");
        assert_eq!(all["requests"][0]["timing"]["startTime"], 1.0);
        assert_eq!(all["requests"][1]["frame"], "0");
        assert_eq!(all["requests"][1]["timing"]["startTime"], 7.0);
        // Frame filter narrows to the child frame only.
        let child = build(&events, None, None, Some("0"), Some(&timing));
        assert_eq!(child["count"], 1);
        assert_eq!(child["requests"][0]["frame"], "0");
        assert_eq!(child["requests"][0]["timing"]["startTime"], 7.0);
        // The main-frame filter ("") narrows to the top document's request.
        let main = build(&events, None, None, Some(""), Some(&timing));
        assert_eq!(main["count"], 1);
        assert_eq!(main["requests"][0]["frame"], "");
        // Honest provenance advertises the new fields.
        assert!(all["fields"]["frame"]
            .as_str()
            .unwrap()
            .contains("joins frame_map"));
        assert!(all["fields"]["timing"]
            .as_str()
            .unwrap()
            .contains("ResourceTiming"));
    }
}
