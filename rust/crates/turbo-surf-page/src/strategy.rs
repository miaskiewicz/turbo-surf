//! Bounded fetch/render evidence. This module never fetches or runs a solver.

use serde::Serialize;
use turbo_dom_parser::rtdom::tree::{Handle, NodeType};
use turbo_dom_parser::rtdom::Tree;
use turbo_surf_core::challenge;

const MAX_HTML_BYTES: usize = 4 * 1024 * 1024;
const MAX_NODES: u32 = 100_000;
const MAX_DEPTH: usize = 512;
const MIN_TEXT: usize = 80;

/// An actual response or rendered document, with its final URL and status.
pub struct Response<'a> {
    pub url: &'a str,
    pub status: u16,
    pub headers: &'a [(String, String)],
    pub cookie_names: &'a [String],
    pub html: &'a str,
}

/// Geometry-free evidence, not a claim about painted or accessible content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Signals {
    pub url: String,
    pub status: u16,
    pub html_bytes: usize,
    pub meaningful_text_chars: usize,
    pub script_bytes: usize,
    pub scripts: usize,
    pub external_scripts: usize,
    pub content_elements: usize,
    pub hydration_state: bool,
    pub empty_spa_mount: bool,
    pub denied: bool,
    pub challenge: bool,
    pub vendors: Vec<String>,
    pub challenge_assets: Vec<String>,
    pub geometry_free: bool,
}

impl Signals {
    /// A successful response with content that does not need a JS probe first.
    pub fn usable(&self) -> bool {
        self.success() && !self.challenge && self.content_present()
    }

    fn success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    fn content_present(&self) -> bool {
        self.meaningful_text_chars >= MIN_TEXT
            || self.content_elements > 0
            || (self.meaningful_text_chars > 0 && self.scripts == 0)
    }

    fn needs_render(&self) -> bool {
        self.success() && !self.challenge && !self.content_present() && self.scripts > 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Fetch,
    Render,
    Blocked,
    Undetermined,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Evidence {
    pub fetched: Signals,
    pub rendered: Option<Signals>,
    pub js_required: bool,
    pub render_probe_needed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Recommendation {
    pub mode: Mode,
    pub fingerprint: Option<String>,
    pub solver: Option<String>,
    pub reason: String,
    pub signals: Evidence,
    pub confidence: f64,
}

#[derive(Default)]
struct TextCount {
    chars: usize,
    pending_space: bool,
}

impl TextCount {
    fn add(&mut self, text: &str) {
        for ch in text.chars() {
            if ch.is_whitespace() {
                self.pending_space = true;
            } else {
                self.chars += usize::from(self.pending_space && self.chars > 0) + 1;
                self.pending_space = false;
            }
        }
        self.pending_space = true;
    }
}

#[derive(Default)]
struct DocumentSignals {
    text: TextCount,
    script_bytes: usize,
    scripts: usize,
    external_scripts: usize,
    content_elements: usize,
    hydration_state: bool,
    empty_mount: bool,
    challenge_assets: Vec<String>,
}

enum Visit {
    Node(Handle, usize, bool),
    MountEnd(usize, usize),
}

fn is_mount(tree: &Tree, h: Handle) -> bool {
    matches!(tree.get_attribute(h, "id"), Some("root" | "app" | "__next"))
        || tree.has_attribute(h, "data-reactroot")
}

fn hidden(tree: &Tree, h: Handle) -> bool {
    tree.has_attribute(h, "hidden")
        || tree
            .get_attribute(h, "aria-hidden")
            .is_some_and(|value| value.eq_ignore_ascii_case("true"))
        || tree.get_attribute(h, "style").is_some_and(hidden_style)
}

fn hidden_style(style: &str) -> bool {
    style.split(';').any(|part| {
        let Some((name, value)) = part.split_once(':') else {
            return false;
        };
        let name = name.trim();
        let value = value.split('!').next().unwrap_or_default().trim();
        (name.eq_ignore_ascii_case("display") && value.eq_ignore_ascii_case("none"))
            || (name.eq_ignore_ascii_case("visibility")
                && matches!(value.to_ascii_lowercase().as_str(), "hidden" | "collapse"))
    })
}

fn content_element(tree: &Tree, h: Handle, tag: &str) -> bool {
    match tag {
        "input" => !tree
            .get_attribute(h, "type")
            .is_some_and(|value| value.eq_ignore_ascii_case("hidden")),
        "a" => tree.has_attribute(h, "href"),
        "img" => tree
            .get_attribute(h, "src")
            .is_some_and(|src| !src.is_empty()),
        "audio" | "video" => tree.has_attribute(h, "controls"),
        "button" | "select" | "textarea" => true,
        _ => false,
    }
}

fn append_unique(values: &mut Vec<String>, value: &str) {
    if !values.iter().any(|old| old == value) {
        values.push(value.into());
    }
}

fn asset_vendor(source: &str) -> Option<&'static str> {
    const ASSETS: &[(&str, &str)] = &[
        ("/cdn-cgi/challenge-platform/", "cloudflare"),
        ("geo.captcha-delivery.com", "datadome"),
        ("captcha.awswaf.com", "awswaf"),
        ("token.awswaf.com", "awswaf"),
        ("captcha.px-cdn.net", "perimeterx"),
    ];
    ASSETS
        .iter()
        .find(|(needle, _)| source.contains(needle))
        .map(|(_, vendor)| *vendor)
}

fn observe_script(tree: &Tree, h: Handle, doc: &mut DocumentSignals) {
    doc.scripts += 1;
    let body = tree.text_content(h);
    doc.script_bytes += body.len();
    if let Some(source) = tree.get_attribute(h, "src").filter(|src| !src.is_empty()) {
        doc.external_scripts += 1;
        if let Some(vendor) = asset_vendor(source) {
            append_unique(&mut doc.challenge_assets, vendor);
        }
    }
    if body.contains("__cf_chl") {
        append_unique(&mut doc.challenge_assets, "cloudflare");
    }
    doc.hydration_state |= matches!(
        tree.get_attribute(h, "id"),
        Some("__NEXT_DATA__" | "__NUXT_DATA__" | "__APOLLO_STATE__")
    ) || [
        "window.__NUXT__",
        "window.__INITIAL_STATE__",
        "window.__APOLLO_STATE__",
    ]
    .iter()
    .any(|marker| body.contains(marker));
}

fn observe_element(tree: &Tree, h: Handle, doc: &mut DocumentSignals, is_hidden: bool) {
    let Some(tag) = tree.local_name(h) else {
        return;
    };
    if tag == "script" {
        observe_script(tree, h, doc);
    }
    if tag == "iframe" {
        if let Some(vendor) = tree.get_attribute(h, "src").and_then(asset_vendor) {
            append_unique(&mut doc.challenge_assets, vendor);
        }
    }
    if !is_hidden && content_element(tree, h, tag) {
        doc.content_elements += 1;
    }
}

fn non_content_tag(tag: Option<&str>) -> bool {
    matches!(
        tag,
        Some("head" | "script" | "style" | "template" | "noscript")
    )
}

fn visit_node(
    tree: &Tree,
    h: Handle,
    depth: usize,
    parent_hidden: bool,
    doc: &mut DocumentSignals,
    pending: &mut Vec<Visit>,
) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err("detect_strategy: document depth exceeds 512".into());
    }
    let tag = tree.local_name(h);
    if matches!(tag, Some("template" | "noscript")) {
        return Ok(());
    }
    let is_hidden = parent_hidden || non_content_tag(tag) || hidden(tree, h);
    observe_element(tree, h, doc, is_hidden);
    if !is_hidden && tree.node_type(h) == NodeType::Text {
        doc.text
            .add(tree.node_value_borrowed(h).unwrap_or_default());
    }
    if is_mount(tree, h) {
        pending.push(Visit::MountEnd(doc.text.chars, doc.content_elements));
    }
    let start = pending.len();
    tree.for_each_child(h, |child| {
        pending.push(Visit::Node(child, depth + 1, is_hidden))
    });
    pending[start..].reverse();
    Ok(())
}

fn inspect_document(tree: &Tree) -> Result<DocumentSignals, String> {
    let mut doc = DocumentSignals::default();
    let mut pending = vec![Visit::Node(tree.root(), 0, false)];
    while let Some(visit) = pending.pop() {
        match visit {
            Visit::Node(h, depth, is_hidden) => {
                visit_node(tree, h, depth, is_hidden, &mut doc, &mut pending)?;
            }
            Visit::MountEnd(text, controls) => {
                doc.empty_mount |= text == doc.text.chars && controls == doc.content_elements;
            }
        }
    }
    Ok(doc)
}

fn explicit_challenge(headers: &[(String, String)]) -> Option<&'static str> {
    headers.iter().find_map(|(name, value)| {
        let value = value.trim();
        if name.eq_ignore_ascii_case("cf-mitigated") && value.eq_ignore_ascii_case("challenge") {
            return Some("cloudflare");
        }
        (name.eq_ignore_ascii_case("x-amzn-waf-action")
            && matches!(value.to_ascii_lowercase().as_str(), "challenge" | "captcha"))
        .then_some("awswaf")
    })
}

fn cookie_vendor(name: &str) -> Option<&'static str> {
    match name {
        "_abck" | "bm_sz" | "ak_bmsc" => Some("akamai"),
        "cf_clearance" | "__cf_bm" => Some("cloudflare"),
        "aws-waf-token" => Some("awswaf"),
        "datadome" => Some("datadome"),
        "_px3" | "_pxvid" => Some("perimeterx"),
        _ => None,
    }
}

fn vendors(response: &Response<'_>, assets: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(vendor) = explicit_challenge(response.headers) {
        append_unique(&mut out, vendor);
    }
    for vendor in assets {
        append_unique(&mut out, vendor);
    }
    if let Some(wall) = challenge::detect(
        response.url,
        response.status,
        response.headers,
        response.html,
    ) {
        append_unique(&mut out, wall.vendor.as_str());
    }
    for name in response.cookie_names {
        if let Some(vendor) = cookie_vendor(name) {
            append_unique(&mut out, vendor);
        }
    }
    out
}

fn interstitial_title(tree: &Tree) -> bool {
    let Some(title) = tree.query_selector("title") else {
        return false;
    };
    let title = tree.text_content(title).trim().to_ascii_lowercase();
    [
        "just a moment",
        "attention required",
        "verify you are human",
        "access denied",
        "security check",
        "are you a robot",
        "robot check",
    ]
    .iter()
    .any(|prefix| title.starts_with(prefix))
}

/// Inspect one bounded, actual document. Cookie values never enter the result.
pub fn inspect(response: Response<'_>) -> Result<Signals, String> {
    if !turbo_surf_core::url::is_http_url(response.url) {
        return Err("detect_strategy: final URL must use http or https".into());
    }
    if !(100..=599).contains(&response.status) {
        return Err("detect_strategy: invalid HTTP status".into());
    }
    if response.html.len() > MAX_HTML_BYTES {
        return Err("detect_strategy: document exceeds 4 MiB".into());
    }
    let tree = Tree::parse(response.html);
    if tree.node_count() > MAX_NODES {
        return Err("detect_strategy: document exceeds 100000 nodes".into());
    }
    let doc = inspect_document(&tree)?;
    let vendors = vendors(&response, &doc.challenge_assets);
    let denied = matches!(response.status, 403 | 429 | 503);
    let sparse = doc.text.chars < MIN_TEXT && doc.content_elements == 0;
    let challenge = explicit_challenge(response.headers).is_some()
        || (denied && !vendors.is_empty())
        || (sparse && !doc.challenge_assets.is_empty())
        || (sparse && !vendors.is_empty() && interstitial_title(&tree));
    Ok(Signals {
        url: response.url.into(),
        status: response.status,
        html_bytes: response.html.len(),
        meaningful_text_chars: doc.text.chars,
        script_bytes: doc.script_bytes,
        scripts: doc.scripts,
        external_scripts: doc.external_scripts,
        content_elements: doc.content_elements,
        hydration_state: doc.hydration_state,
        empty_spa_mount: doc.empty_mount,
        denied,
        challenge,
        vendors,
        challenge_assets: doc.challenge_assets,
        geometry_free: true,
    })
}

fn mapped_solver(vendor: &str) -> Option<&'static str> {
    match vendor {
        "cloudflare" => Some("cloudflare"),
        "awswaf" => Some("awswaf"),
        "akamai" => Some("hyper"),
        "recaptcha" => Some("recaptcha"),
        "datadome" | "kasada" | "perimeterx" => Some("browser"),
        _ => None,
    }
}

fn decision(fetched: &Signals, rendered: Option<&Signals>) -> (Mode, &'static str, f64) {
    if fetched.usable() {
        return (
            Mode::Fetch,
            "successful fetch already has meaningful content",
            0.95,
        );
    }
    if rendered.is_some_and(Signals::usable) {
        return (
            Mode::Render,
            "actual render supplies content absent from the fetch",
            0.95,
        );
    }
    if fetched.challenge || fetched.denied {
        return (
            Mode::Blocked,
            "response is denied or presents challenge evidence",
            0.95,
        );
    }
    if let Some(rendered) = rendered {
        if rendered.challenge || rendered.denied {
            return (
                Mode::Blocked,
                "rendered response remains denied or challenged",
                0.9,
            );
        }
        return (
            Mode::Undetermined,
            "render probe did not establish usable content",
            0.3,
        );
    }
    if fetched.needs_render() {
        return (
            Mode::Undetermined,
            "sparse script-bearing page needs an actual render probe",
            0.4,
        );
    }
    (
        Mode::Undetermined,
        "response does not establish usable content or a JS requirement",
        0.2,
    )
}

/// Recommend only from supplied evidence; never imply a solver was attempted.
pub fn recommend(fetched: &Signals, rendered: Option<&Signals>) -> Recommendation {
    let (mode, reason, confidence) = decision(fetched, rendered);
    let blocked = if fetched.challenge || fetched.denied {
        fetched
    } else {
        rendered.unwrap_or(fetched)
    };
    let solver = (mode == Mode::Blocked)
        .then(|| {
            blocked
                .vendors
                .first()
                .and_then(|vendor| mapped_solver(vendor))
        })
        .flatten()
        .map(str::to_owned);
    // When the ladder reaches Blocked with a vendor Surf knows how to solve,
    // name the native-baseline fingerprint so a caller can match it before
    // retrying. The MCP boundary fills in the actual Chrome version and
    // coherence evidence on top of this stable identifier.
    let fingerprint = solver
        .as_ref()
        .map(|_| String::from("chrome-native-baseline"));
    Recommendation {
        mode,
        fingerprint,
        solver,
        reason: reason.into(),
        confidence,
        signals: Evidence {
            fetched: fetched.clone(),
            rendered: rendered.cloned(),
            js_required: mode == Mode::Render,
            render_probe_needed: rendered.is_none() && fetched.needs_render(),
        },
    }
}

#[cfg(test)]
#[path = "strategy_tests.rs"]
mod tests;
