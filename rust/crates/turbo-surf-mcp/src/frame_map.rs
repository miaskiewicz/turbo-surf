//! frame_map (#563): enumerate the live iframe tree with per-frame metadata,
//! live-layout geometry and an overridable ad/tracker/embed classification.
//!
//! The tree, geometry and loaded state come from one host-only engine read
//! (`frame_map.js`) over the render frame registry the engine already holds:
//! it descends only into same-origin content the engine exposes and stops at
//! cross-origin frames with no fake document read. Origin comparison and
//! classification are resolved here, in Rust, from each frame's own resolved
//! `src`, so the data table stays deterministic and caller-overridable.
use crate::retained::LiveCommand;
use crate::Session;
use serde_json::{json, Value};
use url::Url;

const MAX_DEPTH_DEFAULT: u64 = 16;
const MAX_DEPTH_CAP: u64 = 64;
const MAX_FRAMES: u64 = 1024;

const JS: &str = include_str!("frame_map.js");

// Built-in host-suffix → category table. Overrides are checked first; maps is
// resolved separately because it is a path under a shared Google host.
const ADS: &[&str] = &[
    "doubleclick.net",
    "googlesyndication.com",
    "adnxs.com",
    "amazon-adsystem.com",
    "adservice.google.com",
    "ads.yahoo.com",
    "rubiconproject.com",
];
const TRACKERS: &[&str] = &[
    "google-analytics.com",
    "googletagmanager.com",
    "scorecardresearch.com",
    "hotjar.com",
    "segment.io",
    "quantserve.com",
];
const YOUTUBE: &[&str] = &["youtube.com", "youtube-nocookie.com", "youtu.be"];

pub(super) async fn run(session: &mut Session, args: &Value) -> Result<Value, String> {
    let max_depth = max_depth(args)?;
    let overrides = overrides(args)?;
    // `frame_map.js` is kept free of a top-level `return` so biome can parse and
    // format it as an ordinary script; the host read convention needs the function
    // body to return, so the result is returned here.
    let source = format!(
        "{body}\nreturn frameMap;",
        body = JS
            .replace("__MAX_DEPTH__", &max_depth.to_string())
            .replace("__MAX_FRAMES__", &MAX_FRAMES.to_string())
    );
    let raw = session
        .live_command(args, LiveCommand::Read(source))
        .await?;
    let page_url = raw["page_url"].as_str().unwrap_or_default().to_owned();
    let page_origin = origin_of(&page_url);
    let mut totals = Totals::default();
    let frames = transform(
        &raw["frames"],
        page_origin.as_deref(),
        &overrides,
        &mut totals,
    );
    Ok(json!({
        "page_url": page_url,
        "page_origin": page_origin,
        "frame_count": totals.count,
        "loaded_count": totals.loaded,
        "depth": totals.depth,
        "frames": frames,
    }))
}

#[derive(Default)]
struct Totals {
    count: u64,
    loaded: u64,
    depth: u64,
}

fn max_depth(args: &Value) -> Result<u64, String> {
    match args.get("max_depth") {
        None => Ok(MAX_DEPTH_DEFAULT),
        Some(value) => {
            let depth = value
                .as_u64()
                .ok_or("max_depth must be an unsigned integer")?;
            if (1..=MAX_DEPTH_CAP).contains(&depth) {
                Ok(depth)
            } else {
                Err(format!("max_depth must be between 1 and {MAX_DEPTH_CAP}"))
            }
        }
    }
}

fn overrides(args: &Value) -> Result<Vec<(String, String)>, String> {
    let Some(value) = args.get("classify_overrides") else {
        return Ok(Vec::new());
    };
    let table = value
        .as_object()
        .ok_or("classify_overrides must be an object")?;
    let mut pairs = Vec::with_capacity(table.len());
    for (host, category) in table {
        let category = category
            .as_str()
            .ok_or("classify_overrides values must be strings")?;
        pairs.push((host.to_lowercase(), category.to_owned()));
    }
    Ok(pairs)
}

fn transform(
    frames: &Value,
    page_origin: Option<&str>,
    overrides: &[(String, String)],
    totals: &mut Totals,
) -> Value {
    let list = frames.as_array().cloned().unwrap_or_default();
    let mapped = list
        .iter()
        .map(|frame| node(frame, page_origin, overrides, totals))
        .collect::<Vec<_>>();
    json!(mapped)
}

fn node(
    frame: &Value,
    page_origin: Option<&str>,
    overrides: &[(String, String)],
    totals: &mut Totals,
) -> Value {
    totals.count += 1;
    let depth = frame["depth"].as_u64().unwrap_or(0);
    totals.depth = totals.depth.max(depth);
    if frame["loaded"] == Value::Bool(true) {
        totals.loaded += 1;
    }
    let src = frame["src"].as_str().unwrap_or_default();
    let has_srcdoc = frame["has_srcdoc"] == Value::Bool(true);
    let children = transform(&frame["children"], page_origin, overrides, totals);
    json!({
        "path": frame["path"],
        "depth": depth,
        "name": frame["name"],
        "src": frame["src"],
        "src_attr": frame["src_attr"],
        "origin": origin_of(src),
        "same_origin": same_origin(src, has_srcdoc, page_origin),
        "sandbox": sandbox(&frame["sandbox"]),
        "allow": frame["allow"],
        "allowfullscreen": frame["allowfullscreen"],
        "loading": frame["loading"],
        "width": frame["width"],
        "height": frame["height"],
        "rect": frame["rect"],
        "visible": frame["visible"],
        "occluded": frame["occluded"],
        "loaded": frame["loaded"],
        "content_accessible": frame["content_accessible"],
        "classification": classify(src, has_srcdoc, overrides),
        "children": children,
    })
}

// A present but empty `sandbox=""` restricts every capability; model it as an
// empty token list, while absence stays null.
fn sandbox(value: &Value) -> Value {
    match value.as_str() {
        None => Value::Null,
        Some(raw) => json!(raw.split_whitespace().collect::<Vec<_>>()),
    }
}

fn origin_of(src: &str) -> Option<String> {
    let url = Url::parse(src).ok()?;
    let origin = url.origin();
    origin.is_tuple().then(|| origin.ascii_serialization())
}

fn same_origin(src: &str, has_srcdoc: bool, page_origin: Option<&str>) -> Option<bool> {
    let trimmed = src.trim();
    if has_srcdoc || trimmed.is_empty() || trimmed.eq_ignore_ascii_case("about:blank") {
        return Some(true);
    }
    if is_data(trimmed) {
        return Some(false);
    }
    let origin = origin_of(trimmed)?;
    Some(page_origin == Some(origin.as_str()))
}

fn classify(src: &str, has_srcdoc: bool, overrides: &[(String, String)]) -> String {
    if has_srcdoc {
        return "srcdoc".into();
    }
    let trimmed = src.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("about:blank") {
        return "about:blank".into();
    }
    if is_data(trimmed) {
        return "data".into();
    }
    let Ok(url) = Url::parse(trimmed) else {
        return "unknown".into();
    };
    let host = url.host_str().unwrap_or_default().to_lowercase();
    for (suffix, category) in overrides {
        if host_matches(&host, suffix) {
            return category.clone();
        }
    }
    builtin(&host, url.path()).into()
}

fn builtin(host: &str, path: &str) -> &'static str {
    if YOUTUBE.iter().any(|suffix| host_matches(host, suffix)) {
        return "embed:youtube";
    }
    if is_maps(host, path) {
        return "embed:maps";
    }
    if host_matches(host, "stripe.com") {
        return "embed:stripe";
    }
    if ADS.iter().any(|suffix| host_matches(host, suffix)) {
        return "ad";
    }
    if TRACKERS.iter().any(|suffix| host_matches(host, suffix)) {
        return "tracker";
    }
    "unknown"
}

fn is_maps(host: &str, path: &str) -> bool {
    if host.starts_with("maps.google.") {
        return true;
    }
    is_google(host) && path.starts_with("/maps")
}

fn is_google(host: &str) -> bool {
    host == "google.com" || host.ends_with(".google.com")
}

fn is_data(src: &str) -> bool {
    src.len() >= 5 && src[..5].eq_ignore_ascii_case("data:")
}

fn host_matches(host: &str, suffix: &str) -> bool {
    host == suffix || host.ends_with(&format!(".{suffix}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(src: &str, srcdoc: bool, depth: u64, loaded: Value) -> Value {
        json!({
            "path":"0","depth":depth,"name":Value::Null,"src":src,"src_attr":src,
            "has_srcdoc":srcdoc,"sandbox":Value::Null,"allow":Value::Null,
            "allowfullscreen":false,"loading":Value::Null,"width":Value::Null,
            "height":Value::Null,"rect":json!({"x":0.0,"y":0.0,"width":0.0,"height":0.0}),
            "visible":false,"occluded":false,"content_accessible":loaded==Value::Bool(true),
            "loaded":loaded,"children":Value::Null
        })
    }

    fn category(src: &str) -> String {
        classify(src, false, &[])
    }

    #[test]
    fn max_depth_defaults_validates_and_rejects() {
        assert_eq!(max_depth(&json!({})).unwrap(), MAX_DEPTH_DEFAULT);
        assert_eq!(max_depth(&json!({"max_depth":4})).unwrap(), 4);
        assert_eq!(max_depth(&json!({"max_depth":64})).unwrap(), 64);
        assert!(max_depth(&json!({"max_depth":"x"})).is_err());
        assert!(max_depth(&json!({"max_depth":0})).is_err());
        assert!(max_depth(&json!({"max_depth":65})).is_err());
    }

    #[test]
    fn overrides_parse_and_reject() {
        assert!(overrides(&json!({})).unwrap().is_empty());
        let parsed = overrides(&json!({"classify_overrides":{"Ads.CO":"ad"}})).unwrap();
        assert_eq!(parsed, vec![("ads.co".to_owned(), "ad".to_owned())]);
        assert!(overrides(&json!({"classify_overrides":5})).is_err());
        assert!(overrides(&json!({"classify_overrides":{"a":5}})).is_err());
    }

    #[test]
    fn classify_covers_every_category() {
        assert_eq!(classify("", true, &[]), "srcdoc");
        assert_eq!(category(""), "about:blank");
        assert_eq!(category("about:blank"), "about:blank");
        assert_eq!(category("data:text/html,<p>x</p>"), "data");
        assert_eq!(category("DATA:text/html,x"), "data");
        assert_eq!(category("::::"), "unknown");
        assert_eq!(category("https://www.youtube.com/embed/x"), "embed:youtube");
        assert_eq!(category("https://youtu.be/x"), "embed:youtube");
        assert_eq!(category("https://maps.google.de/x"), "embed:maps");
        assert_eq!(
            category("https://www.google.com/maps/embed?pb=1"),
            "embed:maps"
        );
        assert_eq!(category("https://www.google.com/search?q=x"), "unknown");
        assert_eq!(category("https://js.stripe.com/v3"), "embed:stripe");
        assert_eq!(category("https://ad.doubleclick.net/x"), "ad");
        assert_eq!(category("https://www.google-analytics.com/x"), "tracker");
        assert_eq!(category("https://example.com/x"), "unknown");
        // Host-less URL exercises the empty-host path.
        assert_eq!(category("file:///x/maps"), "unknown");
    }

    #[test]
    fn overrides_win_over_builtin() {
        let table = vec![("youtube.com".to_owned(), "blocked".to_owned())];
        assert_eq!(
            classify("https://www.youtube.com/e", false, &table),
            "blocked"
        );
        assert_eq!(classify("https://other.test/e", false, &table), "unknown");
    }

    #[test]
    fn same_origin_classes() {
        let page = Some("http://a.test");
        assert_eq!(same_origin("x", true, page), Some(true));
        assert_eq!(same_origin("", false, page), Some(true));
        assert_eq!(same_origin("about:blank", false, page), Some(true));
        assert_eq!(same_origin("data:text/html,x", false, page), Some(false));
        assert_eq!(same_origin("http://a.test/p", false, page), Some(true));
        assert_eq!(same_origin("http://b.test/p", false, page), Some(false));
        assert_eq!(same_origin("::bad", false, page), None);
    }

    #[test]
    fn origin_opaque_and_tuple() {
        assert_eq!(
            origin_of("http://a.test:81/x"),
            Some("http://a.test:81".to_owned())
        );
        assert_eq!(origin_of("data:text/html,x"), None);
        assert_eq!(origin_of("not a url"), None);
    }

    #[test]
    fn sandbox_tokenizes() {
        assert_eq!(sandbox(&Value::Null), Value::Null);
        assert_eq!(sandbox(&json!("")), json!([]));
        assert_eq!(
            sandbox(&json!("allow-scripts  allow-forms")),
            json!(["allow-scripts", "allow-forms"])
        );
    }

    #[test]
    fn transform_counts_tree_and_shapes_nodes() {
        let mut child = frame("http://a.test/deep", false, 2, Value::Bool(true));
        child["path"] = json!("0.0");
        let mut root = frame("http://a.test/one", false, 1, Value::Bool(true));
        root["children"] = json!([child]);
        let orphan = frame("http://b.test/two", false, 1, Value::Null);
        let frames = json!([root, orphan]);
        let mut totals = Totals::default();
        let out = transform(&frames, Some("http://a.test"), &[], &mut totals);
        assert_eq!(totals.count, 3);
        assert_eq!(totals.loaded, 2);
        assert_eq!(totals.depth, 2);
        assert_eq!(out[0]["same_origin"], json!(true));
        assert_eq!(out[0]["classification"], json!("unknown"));
        assert_eq!(out[0]["children"][0]["depth"], json!(2));
        assert_eq!(out[1]["same_origin"], json!(false));
        // A missing/non-array children list degrades to an empty tree.
        assert_eq!(out[0]["children"][0]["children"], json!([]));
    }

    #[test]
    fn transform_tolerates_missing_fields() {
        let mut totals = Totals::default();
        let out = transform(&json!([{}]), None, &[], &mut totals);
        assert_eq!(totals.count, 1);
        assert_eq!(totals.depth, 0);
        assert_eq!(out[0]["classification"], json!("about:blank"));
        assert_eq!(out[0]["same_origin"], json!(true));
    }
}
