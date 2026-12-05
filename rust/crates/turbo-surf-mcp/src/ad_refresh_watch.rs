//! ad_refresh_watch (#579): detect ad-slot refresh/reload over time by sampling
//! the live frame tree and diffing it across samples.
//!
//! Every sample reads the per-frame tree #577 surfaced through `list_targets`
//! (`{id, parent, main, document_generation, url, …}` per frame, across every
//! retained target). Between samples the owner thread keeps polling the page, so
//! a slot that refreshes is caught on a later sample. Two shapes of refresh show
//! up, because a frame id here is a per-DOCUMENT token:
//!
//!   * A **same-document** change keeps the frame id: a url move with no new
//!     document (pushState / fragment / cross-origin creative that only re-points
//!     its own Location) is a `url_change`; a generation bump on the same id is a
//!     `reload`.
//!   * A **cross-document** load (an iframe `location.reload()`, a src swap, a
//!     full navigation) retires the old token and mints a NEW frame id under the
//!     SAME parent with a higher global generation. The watcher pairs the
//!     disappeared child with the appeared sibling under that parent and reports
//!     a `reload` when the url is unchanged (a same-origin reload) or a
//!     `url_change` when it moved (a creative swap). Generation is a global,
//!     monotonic document counter and is NOT a reliable per-id signal across the
//!     origin boundary, so the url is the discriminator.
//!
//! A frame that only appears (a genuinely new slot) or only disappears (a removed
//! slot) with no sibling to pair is not a refresh and is ignored. The loop is
//! bounded by `max_samples` and a `max_ms` wall-clock budget and returns the
//! collected events plus the reason it stopped. There is no static tier (the
//! no-JS path holds no live frame tree), so `retained_tools` rejects the tool
//! until `create_page` opens a Page.
use crate::retained::LiveCommand;
use crate::Session;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

const MAX_SAMPLES_DEFAULT: u64 = 20;
const MAX_SAMPLES_CAP: u64 = 1_000;
const INTERVAL_MS_DEFAULT: u64 = 100;
const INTERVAL_MS_CAP: u64 = 10_000;
const MAX_MS_DEFAULT: u64 = 10_000;
const MAX_MS_CAP: u64 = 60_000;

/// One frame's identity signals in a single sample.
#[derive(Clone, PartialEq, Eq, Debug)]
struct FrameState {
    parent: Option<String>,
    generation: u64,
    url: String,
}

/// Why the sampling loop stopped.
#[derive(Clone, Copy)]
enum StopReason {
    MaxSamples,
    MaxTime,
}

impl StopReason {
    fn as_str(self) -> &'static str {
        match self {
            StopReason::MaxSamples => "max_samples",
            StopReason::MaxTime => "max_time",
        }
    }
}

struct Config {
    interval: Duration,
    max_samples: u64,
    max_ms: u128,
}

fn bounded(args: &Value, key: &str, default: u64, min: u64, cap: u64) -> Result<u64, String> {
    match args.get(key) {
        None => Ok(default),
        Some(value) => {
            let number = value
                .as_u64()
                .ok_or_else(|| format!("{key} must be an unsigned integer"))?;
            if number < min || number > cap {
                Err(format!("{key} must be between {min} and {cap}"))
            } else {
                Ok(number)
            }
        }
    }
}

impl Config {
    fn parse(args: &Value) -> Result<Config, String> {
        Ok(Config {
            interval: Duration::from_millis(bounded(
                args,
                "interval_ms",
                INTERVAL_MS_DEFAULT,
                1,
                INTERVAL_MS_CAP,
            )?),
            max_samples: bounded(args, "max_samples", MAX_SAMPLES_DEFAULT, 2, MAX_SAMPLES_CAP)?,
            max_ms: u128::from(bounded(args, "max_ms", MAX_MS_DEFAULT, 1, MAX_MS_CAP)?),
        })
    }
}

/// Flatten every frame of every target into `id -> FrameState`. A frame with no
/// url (about:blank) keeps an empty string so a later real src still diffs.
fn flatten(targets: &Value) -> BTreeMap<String, FrameState> {
    let mut frames = BTreeMap::new();
    let Some(list) = targets["targets"].as_array() else {
        return frames;
    };
    for target in list {
        let Some(nested) = target["frames"].as_array() else {
            continue;
        };
        for frame in nested {
            let Some(id) = frame["id"].as_str() else {
                continue;
            };
            frames.insert(
                id.to_owned(),
                FrameState {
                    parent: frame["parent"].as_str().map(str::to_owned),
                    generation: frame["document_generation"].as_u64().unwrap_or(0),
                    url: frame["url"].as_str().unwrap_or_default().to_owned(),
                },
            );
        }
    }
    frames
}

fn event(
    kind: &str,
    old_id: &str,
    old: &FrameState,
    new_id: &str,
    new: &FrameState,
    sample: u64,
    elapsed_ms: u128,
) -> Value {
    json!({
        "frame": new_id,
        "old_frame": old_id,
        "new_frame": new_id,
        "kind": kind,
        "old_generation": old.generation,
        "new_generation": new.generation,
        "old_url": old.url,
        "new_url": new.url,
        "sample": sample,
        "elapsed_ms": elapsed_ms as u64,
    })
}

/// Same-document change on a surviving frame id: a generation bump is a reload,
/// a url move with no bump is a url_change, anything else is not a refresh.
fn same_id_event(
    id: &str,
    old: &FrameState,
    new: &FrameState,
    sample: u64,
    elapsed_ms: u128,
) -> Option<Value> {
    let kind = if new.generation > old.generation {
        "reload"
    } else if new.url != old.url {
        "url_change"
    } else {
        return None;
    };
    Some(event(kind, id, old, id, new, sample, elapsed_ms))
}

/// Cross-document replacement: a disappeared child was replaced by an appeared
/// sibling under the same parent. Same url is a reload; a moved url is a swap.
fn replacement_events(
    previous: &BTreeMap<String, FrameState>,
    current: &BTreeMap<String, FrameState>,
    sample: u64,
    elapsed_ms: u128,
) -> Vec<Value> {
    let gone: Vec<(&String, &FrameState)> = previous
        .iter()
        .filter(|(id, _)| !current.contains_key(*id))
        .collect();
    let mut used: HashSet<&String> = HashSet::new();
    let mut events = Vec::new();
    for (new_id, new) in current.iter().filter(|(id, _)| !previous.contains_key(*id)) {
        // Pair with a disappeared sibling under the same parent, preferring one
        // whose url matches (a plain reload) over any remaining sibling.
        let siblings = gone
            .iter()
            .filter(|(id, old)| !used.contains(id) && old.parent == new.parent);
        let pick = siblings
            .clone()
            .find(|(_, old)| old.url == new.url)
            .or_else(|| siblings.clone().next());
        if let Some((old_id, old)) = pick {
            used.insert(old_id);
            let kind = if old.url == new.url {
                "reload"
            } else {
                "url_change"
            };
            events.push(event(kind, old_id, old, new_id, new, sample, elapsed_ms));
        }
    }
    events
}

/// Compare a whole sample against the previous one into refresh events.
fn diff_sample(
    previous: &BTreeMap<String, FrameState>,
    current: &BTreeMap<String, FrameState>,
    sample: u64,
    elapsed_ms: u128,
) -> Vec<Value> {
    let mut events: Vec<Value> = current
        .iter()
        .filter_map(|(id, new)| {
            previous
                .get(id)
                .and_then(|old| same_id_event(id, old, new, sample, elapsed_ms))
        })
        .collect();
    events.extend(replacement_events(previous, current, sample, elapsed_ms));
    events
}

pub(super) async fn run(session: &mut Session, args: &Value) -> Result<Value, String> {
    let config = Config::parse(args)?;
    let start = Instant::now();
    let mut events: Vec<Value> = Vec::new();
    let mut previous: Option<BTreeMap<String, FrameState>> = None;
    let mut seen: HashSet<String> = HashSet::new();
    let mut samples = 0_u64;

    let reason = loop {
        let targets = session.live_command(args, LiveCommand::List).await?;
        let current = flatten(&targets);
        samples += 1;
        seen.extend(current.keys().cloned());
        if let Some(prev) = &previous {
            events.extend(diff_sample(
                prev,
                &current,
                samples,
                start.elapsed().as_millis(),
            ));
        }
        previous = Some(current);

        if samples >= config.max_samples {
            break StopReason::MaxSamples;
        }
        if start.elapsed().as_millis() >= config.max_ms {
            break StopReason::MaxTime;
        }
        tokio::time::sleep(config.interval).await;
    };

    Ok(json!({
        "events": events.clone(),
        "refresh_count": events.len(),
        "samples": samples,
        "frames_tracked": seen.len(),
        "stop_reason": reason.as_str(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::call_tool;

    fn state(parent: Option<&str>, generation: u64, url: &str) -> FrameState {
        FrameState {
            parent: parent.map(str::to_owned),
            generation,
            url: url.to_owned(),
        }
    }

    fn map(entries: &[(&str, FrameState)]) -> BTreeMap<String, FrameState> {
        entries
            .iter()
            .map(|(id, s)| ((*id).to_owned(), s.clone()))
            .collect()
    }

    #[test]
    fn config_defaults_and_bounds() {
        let config = Config::parse(&json!({})).unwrap();
        assert_eq!(config.interval, Duration::from_millis(INTERVAL_MS_DEFAULT));
        assert_eq!(config.max_samples, MAX_SAMPLES_DEFAULT);
        assert_eq!(config.max_ms, u128::from(MAX_MS_DEFAULT));

        let config = Config::parse(&json!({
            "interval_ms": 5, "max_samples": 4, "max_ms": 50,
        }))
        .unwrap();
        assert_eq!(config.interval, Duration::from_millis(5));
        assert_eq!(config.max_samples, 4);
        assert_eq!(config.max_ms, 50);
    }

    #[test]
    fn config_rejects_bad_inputs() {
        for args in [
            json!({ "interval_ms": 0 }),
            json!({ "interval_ms": INTERVAL_MS_CAP + 1 }),
            json!({ "interval_ms": "x" }),
            json!({ "max_samples": 1 }),
            json!({ "max_samples": MAX_SAMPLES_CAP + 1 }),
            json!({ "max_samples": "x" }),
            json!({ "max_ms": 0 }),
            json!({ "max_ms": MAX_MS_CAP + 1 }),
            json!({ "max_ms": "x" }),
        ] {
            assert!(Config::parse(&args).is_err(), "{args}");
        }
    }

    #[test]
    fn flatten_reads_every_frame_and_tolerates_gaps() {
        let targets = json!({"targets":[
            {"frames":[
                {"id":"frame-1","parent":Value::Null,"document_generation":1,"url":"https://a.test/"},
                {"id":"frame-2","parent":"frame-1","document_generation":2,"url":Value::Null},
                {"document_generation":9,"url":"https://orphan.test/"}
            ]},
            {"frames":[{"id":"frame-3","parent":"frame-1","document_generation":3,"url":"https://b.test/"}]},
            {"other":true}
        ]});
        let frames = flatten(&targets);
        assert_eq!(frames.len(), 3);
        assert_eq!(frames["frame-1"], state(None, 1, "https://a.test/"));
        // A null url degrades to the empty string.
        assert_eq!(frames["frame-2"], state(Some("frame-1"), 2, ""));
        assert_eq!(
            frames["frame-3"],
            state(Some("frame-1"), 3, "https://b.test/")
        );
        // A non-array targets payload yields an empty map.
        assert!(flatten(&json!({})).is_empty());
    }

    #[test]
    fn same_id_event_covers_every_branch() {
        // Generation bump on a surviving id -> reload.
        let reload = same_id_event("f", &state(None, 1, "u"), &state(None, 2, "u"), 5, 42).unwrap();
        assert_eq!(reload["kind"], "reload");
        assert_eq!(reload["old_generation"], 1);
        assert_eq!(reload["new_generation"], 2);
        assert_eq!(reload["frame"], "f");
        assert_eq!(reload["sample"], 5);
        assert_eq!(reload["elapsed_ms"], 42);
        // No bump but the url moved -> url_change (pushState / same-document).
        let swap = same_id_event("f", &state(None, 4, "a"), &state(None, 4, "b"), 1, 0).unwrap();
        assert_eq!(swap["kind"], "url_change");
        assert_eq!(swap["old_url"], "a");
        assert_eq!(swap["new_url"], "b");
        // Nothing moved -> no event.
        assert!(same_id_event("f", &state(None, 4, "a"), &state(None, 4, "a"), 1, 0).is_none());
    }

    #[test]
    fn replacement_pairs_a_reloaded_slot_under_the_same_parent() {
        // Same url, new token under the same parent -> reload.
        let prev = map(&[("c1", state(Some("main"), 2, "https://ad.test/slot"))]);
        let cur = map(&[("c2", state(Some("main"), 3, "https://ad.test/slot"))]);
        let events = replacement_events(&prev, &cur, 2, 10);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["kind"], "reload");
        assert_eq!(events[0]["old_frame"], "c1");
        assert_eq!(events[0]["new_frame"], "c2");
        assert_eq!(events[0]["frame"], "c2");

        // Moved url, new token under the same parent -> url_change (creative swap).
        let prev = map(&[("c1", state(Some("main"), 2, "https://ad.test/a"))]);
        let cur = map(&[("c2", state(Some("main"), 3, "https://ad.test/b"))]);
        let events = replacement_events(&prev, &cur, 2, 10);
        assert_eq!(events[0]["kind"], "url_change");
    }

    #[test]
    fn replacement_ignores_unpaired_and_cross_parent_frames() {
        // A genuinely new frame under a DIFFERENT parent is not a refresh.
        let prev = map(&[("c1", state(Some("main"), 2, "u"))]);
        let cur = map(&[
            ("c1", state(Some("main"), 2, "u")),
            ("c9", state(Some("other"), 3, "u")),
        ]);
        assert!(replacement_events(&prev, &cur, 1, 0).is_empty());
        // A removed frame with no replacement sibling is not a refresh.
        let prev = map(&[("c1", state(Some("main"), 2, "u"))]);
        let cur = map(&[("keep", state(None, 1, "root"))]);
        assert!(replacement_events(&prev, &cur, 1, 0).is_empty());
    }

    #[test]
    fn replacement_prefers_a_url_match_then_falls_back() {
        // Two slots churn at once: the url match pairs first, the leftover pairs
        // the remaining sibling (exercising the find-then-fallback branch).
        let prev = map(&[
            ("a1", state(Some("main"), 2, "https://ad.test/x")),
            ("b1", state(Some("main"), 3, "https://ad.test/y")),
        ]);
        let cur = map(&[
            ("a2", state(Some("main"), 4, "https://ad.test/x")), // matches a1 by url
            ("b2", state(Some("main"), 5, "https://ad.test/z")), // no url match -> fallback
        ]);
        let events = replacement_events(&prev, &cur, 1, 0);
        assert_eq!(events.len(), 2);
        let reload = events.iter().find(|e| e["new_frame"] == "a2").unwrap();
        assert_eq!(reload["kind"], "reload");
        assert_eq!(reload["old_frame"], "a1");
        let swap = events.iter().find(|e| e["new_frame"] == "b2").unwrap();
        assert_eq!(swap["kind"], "url_change");
        assert_eq!(swap["old_frame"], "b1");
    }

    #[test]
    fn diff_sample_combines_same_id_and_replacement_events() {
        let prev = map(&[
            ("main", state(None, 1, "root")),
            ("slot", state(Some("main"), 2, "https://ad.test/a")),
        ]);
        let cur = map(&[
            ("main", state(None, 1, "root?x")), // same-document url_change on main
            ("slot2", state(Some("main"), 3, "https://ad.test/a")), // reloaded slot
        ]);
        let events = diff_sample(&prev, &cur, 3, 15);
        assert_eq!(events.len(), 2);
        assert!(events
            .iter()
            .any(|e| e["frame"] == "main" && e["kind"] == "url_change"));
        assert!(events
            .iter()
            .any(|e| e["frame"] == "slot2" && e["kind"] == "reload"));
    }

    #[tokio::test]
    async fn requires_a_retained_page() {
        let mut session = Session::new();
        let error = call_tool(&mut session, "ad_refresh_watch", &json!({}))
            .await
            .unwrap_err();
        assert!(error.contains("create_page"), "{error}");
    }

    #[tokio::test]
    async fn static_page_reports_no_refresh_and_stops_on_max_samples() {
        let mut session = Session::new();
        call_tool(
            &mut session,
            "create_page",
            &json!({"url":"https://static.test/","html":"<body><p>no ads</p></body>"}),
        )
        .await
        .unwrap();
        let out = call_tool(
            &mut session,
            "ad_refresh_watch",
            &json!({ "max_samples": 3, "interval_ms": 1 }),
        )
        .await
        .unwrap();
        assert_eq!(out["stop_reason"], "max_samples");
        assert_eq!(out["samples"], 3);
        assert_eq!(out["refresh_count"], 0);
        assert_eq!(out["events"], json!([]));
        assert!(out["frames_tracked"].as_u64().unwrap() >= 1);
        call_tool(&mut session, "close_session", &json!({}))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn wall_clock_budget_stops_the_run() {
        let mut session = Session::new();
        call_tool(
            &mut session,
            "create_page",
            &json!({"url":"https://static.test/","html":"<body></body>"}),
        )
        .await
        .unwrap();
        let out = call_tool(
            &mut session,
            "ad_refresh_watch",
            &json!({ "max_samples": 1000, "interval_ms": 1, "max_ms": 1 }),
        )
        .await
        .unwrap();
        assert_eq!(out["stop_reason"], "max_time");
        assert!(out["samples"].as_u64().unwrap() < 1000);
        call_tool(&mut session, "close_session", &json!({}))
            .await
            .unwrap();
    }

    // A same-origin main-document creative that moves its own url via pushState
    // (same document, no new token) exercises the same-document url_change branch
    // end to end, offline.
    #[tokio::test]
    async fn detects_a_same_document_url_change_on_a_frame() {
        let mut session = Session::new();
        call_tool(
            &mut session,
            "create_page",
            &json!({"url":"https://ads.test/","html":
                "<body><script>setTimeout(function(){history.pushState({},'', '/creative-2')},10)</script></body>"}),
        )
        .await
        .unwrap();
        let out = call_tool(
            &mut session,
            "ad_refresh_watch",
            &json!({ "max_samples": 60, "interval_ms": 10, "max_ms": 5000 }),
        )
        .await
        .unwrap();
        let events = out["events"].as_array().unwrap();
        let swap = events
            .iter()
            .find(|event| event["kind"] == "url_change")
            .unwrap_or_else(|| panic!("no url_change event: {out}"));
        assert!(swap["new_url"].as_str().unwrap().ends_with("/creative-2"));
        assert_eq!(swap["old_generation"], swap["new_generation"]);
        assert_eq!(swap["old_frame"], swap["new_frame"]);
        call_tool(&mut session, "close_session", &json!({}))
            .await
            .unwrap();
    }
}
