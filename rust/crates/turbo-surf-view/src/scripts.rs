//! Per-`<script>` static inventory (issue #562). One index loop over
//! `query_selector_all("script")` collects every script's DOM-exact metadata —
//! resolved `src` or inline content hash/length, module/classic type, the
//! async/defer/nomodule/crossorigin/integrity/referrerpolicy/fetchpriority
//! flags, and the full attribute map (every `data-*` and any other attribute).
//!
//! Exactness is honest and per-field: attributes, `src`, inline hash/length,
//! type and DOM order are **exact**; `static_in_html` is exact on this static
//! parsed tree (every `<script>` here came from the served HTML); the
//! ad/tracker/analytics `classification` is a **heuristic** over an overridable
//! pattern table. Execution evidence (executed/loaded/errored, fetch
//! size/timing) is NOT available on this no-JS tier — the MCP layer merges it
//! from the render-tier `ScriptInventory` and otherwise reports it as null.

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use turbo_dom_parser::rtdom::tree::Handle;
use turbo_dom_parser::rtdom::Tree;
use turbo_surf_core::url::resolve;

/// A single ad/tracker/analytics classifier: a case-insensitive substring
/// matched against a script's resolved `src` (or, for inline scripts, its
/// source text), plus the category and optional vendor it maps to. The built-in
/// table ([`builtin_classifiers`]) is data, not code; callers prepend their own
/// entries (higher precedence) to override or extend it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Classifier {
    pub pattern: String,
    pub category: String,
    #[serde(default)]
    pub vendor: Option<String>,
}

/// The heuristic classification attached to each script. `source` is always
/// `"heuristic"` so a consumer never mistakes it for exact evidence.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Classification {
    pub category: Option<String>,
    pub vendor: Option<String>,
    pub matched: Option<String>,
    pub source: &'static str,
}

/// One `<script>` element's static metadata, in DOM order.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ScriptRecord {
    /// Position among all `<script>` elements, document order (exact).
    pub index: usize,
    /// turbo-dom handle — the stable node identity (raw `u32` on the wire).
    #[serde(serialize_with = "serialize_handle")]
    pub node: Handle,
    /// Owning frame. On the static parsed tree this is always `"main"`
    /// (best-effort: cross-frame scripts need the render tier).
    pub frame: String,
    /// Resolved absolute `src` (exact), or `None` for an inline script.
    pub src: Option<String>,
    /// True when the script has no `src` attribute (its body is the program).
    pub inline: bool,
    /// Lowercase hex SHA-256 of the inline source (exact); `None` when external.
    pub content_sha256: Option<String>,
    /// Inline source length in bytes (exact); `None` when external.
    pub content_length: Option<usize>,
    /// Normalized script kind: `classic` / `module` / `importmap` /
    /// `speculationrules` / `data` (exact).
    pub r#type: String,
    pub is_module: bool,
    pub is_async: bool,
    pub defer: bool,
    pub nomodule: bool,
    pub crossorigin: Option<String>,
    pub integrity: Option<String>,
    pub referrerpolicy: Option<String>,
    pub fetchpriority: Option<String>,
    /// Every attribute (including each `data-*`), lowercase-named, sorted (exact).
    pub attributes: BTreeMap<String, String>,
    /// True on this static tier — present in the served HTML, not script-inserted.
    pub static_in_html: bool,
    pub classification: Classification,
}

// Handles are opaque newtypes; the JSON wire keeps the raw u32 index.
fn serialize_handle<S: serde::Serializer>(h: &Handle, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_u32(h.raw())
}

/// The built-in ad/tracker/analytics classifier table: `(substring, category,
/// vendor)`. Substrings match against the resolved `src` (or inline source).
/// Overridable per call — these are defaults, not a closed set.
const BUILTIN: &[(&str, &str, &str)] = &[
    ("googletagmanager.com", "analytics", "google-tag-manager"),
    ("google-analytics.com", "analytics", "google-analytics"),
    ("googlesyndication.com", "ad", "google-adsense"),
    ("doubleclick.net", "ad", "doubleclick"),
    ("adservice.google", "ad", "google-ads"),
    ("static.ads-twitter.com", "ad", "twitter-ads"),
    ("connect.facebook.net", "tracker", "facebook-pixel"),
    ("cdn.segment.com", "analytics", "segment"),
    ("static.hotjar.com", "tracker", "hotjar"),
    ("cdn.mxpnl.com", "analytics", "mixpanel"),
    ("cdn.amplitude.com", "analytics", "amplitude"),
    ("scorecardresearch.com", "tracker", "comscore"),
    ("quantserve.com", "tracker", "quantcast"),
    ("adroll.com", "ad", "adroll"),
    ("static.criteo.net", "ad", "criteo"),
    ("taboola.com", "ad", "taboola"),
    ("outbrain.com", "ad", "outbrain"),
    ("fullstory.com", "tracker", "fullstory"),
    ("clarity.ms", "tracker", "microsoft-clarity"),
    ("bat.bing.com", "tracker", "bing-uet"),
    ("snap.licdn.com", "tracker", "linkedin-insight"),
    ("plausible.io", "analytics", "plausible"),
];

/// The built-in classifier table as [`Classifier`] values.
pub fn builtin_classifiers() -> Vec<Classifier> {
    BUILTIN
        .iter()
        .map(|&(pattern, category, vendor)| Classifier {
            pattern: pattern.to_string(),
            category: category.to_string(),
            vendor: Some(vendor.to_string()),
        })
        .collect()
}

// Normalize a `type` attribute to a script kind. Absent/empty and the classic
// JS MIME types are `classic`; module scripts are `module`; import maps and
// speculation rules keep their names; anything else is an inert `data` block.
fn script_kind(raw: Option<&str>) -> &'static str {
    let value = raw.unwrap_or("").trim().to_ascii_lowercase();
    match value.as_str() {
        "module" => "module",
        ""
        | "text/javascript"
        | "application/javascript"
        | "text/ecmascript"
        | "application/ecmascript" => "classic",
        "importmap" => "importmap",
        "speculationrules" => "speculationrules",
        _ => "data",
    }
}

// First classifier (caller overrides first, then built-ins) whose pattern is a
// case-insensitive substring of `haystack`.
fn classify(haystack: &str, extra: &[Classifier], builtin: &[Classifier]) -> Classification {
    let lower = haystack.to_ascii_lowercase();
    let hit = extra
        .iter()
        .chain(builtin.iter())
        .find(|c| !c.pattern.is_empty() && lower.contains(&c.pattern.to_ascii_lowercase()));
    match hit {
        Some(c) => Classification {
            category: Some(c.category.clone()),
            vendor: c.vendor.clone(),
            matched: Some(c.pattern.clone()),
            source: "heuristic",
        },
        None => Classification {
            category: None,
            vendor: None,
            matched: None,
            source: "heuristic",
        },
    }
}

fn to_record(
    tree: &Tree,
    h: Handle,
    index: usize,
    base: &str,
    extra: &[Classifier],
    builtin: &[Classifier],
) -> ScriptRecord {
    let attributes: BTreeMap<String, String> = tree.attributes(h).into_iter().collect();
    let raw_src = attributes.get("src").map(String::as_str);
    let src = raw_src.map(|s| resolve(base, s).unwrap_or_else(|| s.to_string()));
    let inline = src.is_none();
    let (content_sha256, content_length) = if inline {
        let text = tree.text_content(h);
        let hash = format!("{:x}", Sha256::digest(text.as_bytes()));
        (Some(hash), Some(text.len()))
    } else {
        (None, None)
    };
    let kind = script_kind(attributes.get("type").map(String::as_str));
    // Classify over the src (external) or the inline source text (inline), so an
    // inline GTM/pixel snippet that names its vendor host is still hinted.
    let subject = match &src {
        Some(url) => url.clone(),
        None => tree.text_content(h),
    };
    ScriptRecord {
        index,
        node: h,
        frame: "main".to_string(),
        src,
        inline,
        content_sha256,
        content_length,
        r#type: kind.to_string(),
        is_module: kind == "module",
        is_async: attributes.contains_key("async"),
        defer: attributes.contains_key("defer"),
        nomodule: attributes.contains_key("nomodule"),
        crossorigin: attributes.get("crossorigin").cloned(),
        integrity: attributes.get("integrity").cloned(),
        referrerpolicy: attributes.get("referrerpolicy").cloned(),
        fetchpriority: attributes.get("fetchpriority").cloned(),
        static_in_html: true,
        classification: classify(&subject, extra, builtin),
        attributes,
    }
}

/// Every `<script>` in the tree, in document order, with full static metadata.
/// `extra` classifiers take precedence over the built-in table.
pub fn list_scripts(tree: &Tree, base: &str, extra: &[Classifier]) -> Vec<ScriptRecord> {
    let builtin = builtin_classifiers();
    let nodes = tree.query_selector_all("script");
    let mut out = Vec::with_capacity(nodes.len());
    for &h in nodes.iter() {
        let index = out.len();
        out.push(to_record(tree, h, index, base, extra, &builtin));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(html: &str) -> Tree {
        Tree::parse(html)
    }

    #[test]
    fn script_kind_covers_every_branch() {
        assert_eq!(script_kind(None), "classic");
        assert_eq!(script_kind(Some("")), "classic");
        assert_eq!(script_kind(Some("  TEXT/JavaScript ")), "classic");
        assert_eq!(script_kind(Some("application/ecmascript")), "classic");
        assert_eq!(script_kind(Some("module")), "module");
        assert_eq!(script_kind(Some("importmap")), "importmap");
        assert_eq!(script_kind(Some("speculationrules")), "speculationrules");
        assert_eq!(script_kind(Some("application/json")), "data");
    }

    #[test]
    fn external_script_resolves_src_flags_and_attributes() {
        let tree = parse(
            r#"<script src="/a.js" async defer nomodule crossorigin="anonymous"
                integrity="sha384-x" referrerpolicy="no-referrer" fetchpriority="high"
                data-track="1" id="loader"></script>"#,
        );
        let scripts = list_scripts(&tree, "https://host.test/dir/", &[]);
        assert_eq!(scripts.len(), 1);
        let s = &scripts[0];
        assert_eq!(s.index, 0);
        assert_eq!(s.frame, "main");
        assert_eq!(s.src.as_deref(), Some("https://host.test/a.js"));
        assert!(!s.inline);
        assert_eq!(s.content_sha256, None);
        assert_eq!(s.content_length, None);
        assert_eq!(s.r#type, "classic");
        assert!(!s.is_module);
        assert!(s.is_async && s.defer && s.nomodule);
        assert_eq!(s.crossorigin.as_deref(), Some("anonymous"));
        assert_eq!(s.integrity.as_deref(), Some("sha384-x"));
        assert_eq!(s.referrerpolicy.as_deref(), Some("no-referrer"));
        assert_eq!(s.fetchpriority.as_deref(), Some("high"));
        assert_eq!(
            s.attributes.get("data-track").map(String::as_str),
            Some("1")
        );
        assert_eq!(s.attributes.get("id").map(String::as_str), Some("loader"));
        assert!(s.static_in_html);
        assert_eq!(s.classification.category, None);
        assert_eq!(s.classification.source, "heuristic");
    }

    #[test]
    fn unresolvable_src_is_kept_raw() {
        let tree = parse(r#"<script src="::::bad"></script>"#);
        let scripts = list_scripts(&tree, "not-a-base", &[]);
        assert_eq!(scripts[0].src.as_deref(), Some("::::bad"));
    }

    #[test]
    fn inline_script_is_hashed_and_measured() {
        let tree = parse(r#"<script type="module">export const x=1;</script>"#);
        let scripts = list_scripts(&tree, "https://host.test/", &[]);
        let s = &scripts[0];
        assert!(s.inline);
        assert!(s.is_module);
        assert_eq!(s.r#type, "module");
        assert_eq!(s.content_length, Some("export const x=1;".len()));
        let expect = format!("{:x}", Sha256::digest(b"export const x=1;"));
        assert_eq!(s.content_sha256.as_deref(), Some(expect.as_str()));
        assert!(!s.is_async && !s.defer && !s.nomodule);
        assert_eq!(s.crossorigin, None);
    }

    #[test]
    fn classifies_known_external_vendor() {
        let tree = parse(r#"<script src="https://www.googletagmanager.com/gtm.js?id=X"></script>"#);
        let scripts = list_scripts(&tree, "https://host.test/", &[]);
        let c = &scripts[0].classification;
        assert_eq!(c.category.as_deref(), Some("analytics"));
        assert_eq!(c.vendor.as_deref(), Some("google-tag-manager"));
        assert_eq!(c.matched.as_deref(), Some("googletagmanager.com"));
    }

    #[test]
    fn classifies_inline_by_vendor_substring_in_body() {
        let tree = parse(
            r#"<script>(function(){var s='https://connect.facebook.net/en_US/fbevents.js';})();</script>"#,
        );
        let scripts = list_scripts(&tree, "https://host.test/", &[]);
        assert_eq!(
            scripts[0].classification.category.as_deref(),
            Some("tracker")
        );
    }

    #[test]
    fn caller_override_wins_over_builtin_and_empty_pattern_skipped() {
        let tree = parse(r#"<script src="https://www.googletagmanager.com/gtm.js"></script>"#);
        let extra = vec![
            Classifier {
                pattern: String::new(),
                category: "x".into(),
                vendor: None,
            },
            Classifier {
                pattern: "googletagmanager".into(),
                category: "ad".into(),
                vendor: Some("override".into()),
            },
        ];
        let scripts = list_scripts(&tree, "https://host.test/", &extra);
        let c = &scripts[0].classification;
        assert_eq!(c.category.as_deref(), Some("ad"));
        assert_eq!(c.vendor.as_deref(), Some("override"));
    }

    #[test]
    fn builtin_classifiers_round_trip() {
        let list = builtin_classifiers();
        assert_eq!(list.len(), BUILTIN.len());
        assert!(list.iter().all(|c| c.vendor.is_some()));
    }

    #[test]
    fn no_scripts_is_empty() {
        let tree = parse("<p>nothing here</p>");
        assert!(list_scripts(&tree, "https://host.test/", &[]).is_empty());
    }

    #[test]
    fn record_serializes_handle_as_raw_u32() {
        let tree = parse(r#"<script src="/a.js"></script>"#);
        let scripts = list_scripts(&tree, "https://host.test/", &[]);
        let value = serde_json::to_value(&scripts[0]).unwrap();
        assert_eq!(value["node"], serde_json::json!(scripts[0].node.raw()));
        assert_eq!(value["src"], "https://host.test/a.js");
    }
}
