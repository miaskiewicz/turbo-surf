//! A bounded diagnostic rule profile over Surf's existing DOM accessibility model.
use crate::{retained::LiveCommand, Session};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use turbo_dom_parser::rtdom::{tree::Handle, Tree};
use turbo_surf_view as view;

const MAX_DOCUMENT_BYTES: usize = 2 * 1024 * 1024;
const MAX_DOCUMENT_NODES: usize = 20_000;

#[derive(Debug)]
struct Options {
    selector: Option<String>,
    max_nodes: usize,
    max_findings: usize,
    max_bytes: usize,
}

fn integer(
    args: &Value,
    key: &str,
    default: usize,
    min: usize,
    max: usize,
) -> Result<usize, String> {
    let value = match args.get(key) {
        None => default,
        Some(value) => value
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| format!("{key} must be an unsigned integer"))?,
    };
    if !(min..=max).contains(&value) {
        return Err(format!("{key} must be between {min} and {max}"));
    }
    Ok(value)
}

fn options(args: &Value) -> Result<Options, String> {
    let selector = match args.get("selector") {
        None => None,
        Some(value) => {
            let selector = value.as_str().ok_or("selector must be a string")?;
            if selector.trim().is_empty() || selector.len() > 4096 {
                return Err("selector must contain 1 to 4096 bytes".into());
            }
            Some(selector.into())
        }
    };
    Ok(Options {
        selector,
        max_nodes: integer(args, "max_nodes", 10_000, 1, MAX_DOCUMENT_NODES)?,
        max_findings: integer(args, "max_findings", 100, 1, 200)?,
        max_bytes: integer(args, "max_bytes", 32768, 2048, 65536)?,
    })
}

pub(super) fn handles(name: &str) -> bool {
    name == "a11y_audit"
}

pub(super) async fn run(session: &mut Session, args: &Value) -> Result<Value, String> {
    let options = options(args)?;
    if session.live.is_some() {
        let snapshot = session.live_command(args, LiveCommand::Snapshot).await?;
        let html = snapshot["html"]
            .as_str()
            .ok_or("Native audit snapshot is missing HTML")?;
        if html.len() > MAX_DOCUMENT_BYTES {
            return Err("Audit document exceeds 2 MiB".into());
        }
        let scope = json!({"kind":"retained","target":snapshot["target"],
            "frame":snapshot["frame"],"document_generation":snapshot["document_generation"]});
        return audit(&Tree::parse(html), scope, &options);
    }
    if ["target", "frame", "document_generation"]
        .iter()
        .any(|key| args.get(key).is_some())
    {
        return Err("Target addressing requires create_page retained mode".into());
    }
    let scope = json!({"kind":"static","document_generation":session.snapshot_document_generation});
    let tree = session.tree()?;
    if crate::serialize_doc(tree).len() > MAX_DOCUMENT_BYTES {
        return Err("Audit document exceeds 2 MiB".into());
    }
    audit(tree, scope, &options)
}

struct Rule {
    id: &'static str,
    impact: &'static str,
    help: &'static str,
    wcag: &'static str,
}
const RULES: &[Rule] = &[
    Rule {
        id: "button-name",
        impact: "critical",
        help: "Give the button an accessible name.",
        wcag: "4.1.2",
    },
    Rule {
        id: "link-name",
        impact: "serious",
        help: "Give the link an accessible name.",
        wcag: "2.4.4",
    },
    Rule {
        id: "image-alt",
        impact: "critical",
        help: "Give the image an alternative or explicitly mark it decorative.",
        wcag: "1.1.1",
    },
    Rule {
        id: "label",
        impact: "critical",
        help: "Associate a nonempty label, ARIA name or title with the form control.",
        wcag: "4.1.2",
    },
    Rule {
        id: "frame-title",
        impact: "serious",
        help: "Give the iframe a nonempty title.",
        wcag: "4.1.2",
    },
    Rule {
        id: "aria-checked",
        impact: "serious",
        help: "Supply a valid aria-checked state for the explicit checkbox, radio or switch role.",
        wcag: "4.1.2",
    },
    Rule {
        id: "landmark-one-main",
        impact: "moderate",
        help: "Keep one exposed main landmark per document or scoped subtree.",
        wcag: "best-practice",
    },
    Rule {
        id: "landmark-unique",
        impact: "moderate",
        help: "Give landmarks with the same role distinct accessible names.",
        wcag: "best-practice",
    },
    Rule {
        id: "document-title",
        impact: "serious",
        help: "Give the document a nonempty title.",
        wcag: "2.4.2",
    },
    Rule {
        id: "html-has-lang",
        impact: "serious",
        help: "Declare a nonempty language on the document's html element.",
        wcag: "3.1.1",
    },
];

fn eligible(tree: &Tree, node: Handle) -> bool {
    !(tree.tag_name(node).as_deref() == Some("INPUT") && input_kind(tree, node) == "hidden")
        && view::locator::matches_role_options(tree, node, &Default::default())
        && !matches!(
            tree.tag_name(node).as_deref(),
            Some("HEAD" | "STYLE" | "SCRIPT" | "TEMPLATE" | "NOSCRIPT" | "TITLE" | "META" | "LINK")
        )
}

fn selected(tree: &Tree, selector: Option<&str>) -> Result<Vec<Handle>, String> {
    if tree.node_count() as usize > MAX_DOCUMENT_NODES {
        return Err("Audit document exceeds 20000 DOM nodes".into());
    }
    let all = tree.query_selector_all("*");
    let mut depths = HashMap::new();
    for &node in all.iter() {
        let depth = tree
            .parent(node)
            .and_then(|parent| depths.get(&parent))
            .copied()
            .unwrap_or(0)
            + 1;
        if depth > 128 {
            return Err("Audit document exceeds 128 element levels".into());
        }
        depths.insert(node, depth);
    }
    let Some(selector) = selector else {
        return Ok(all.to_vec());
    };
    let roots = tree
        .query_selector_all_checked(selector)
        .map_err(|error| format!("Invalid audit selector: {error}"))?;
    let roots: HashSet<_> = roots.iter().copied().collect();
    let mut included = HashSet::new();
    let mut result = Vec::new();
    for &node in all.iter() {
        if roots.contains(&node)
            || tree
                .parent(node)
                .is_some_and(|parent| included.contains(&parent))
        {
            included.insert(node);
            result.push(node);
        }
    }
    Ok(result)
}

fn nonempty(tree: &Tree, node: Handle, name: &str) -> bool {
    tree.get_attribute(node, name)
        .is_some_and(|value| !value.trim().is_empty())
}

fn form_has_name(tree: &Tree, node: Handle) -> bool {
    match view::aria::explicit_accessible_name(tree, node) {
        Some(name) => !name.is_empty(),
        None => nonempty(tree, node, "title"),
    }
}

fn unsupported_role_fallback(tree: &Tree, node: Handle) -> bool {
    tree.get_attribute(node, "role")
        .is_some_and(|role| role.split_whitespace().count() > 1)
}

fn input_kind(tree: &Tree, node: Handle) -> String {
    tree.get_attribute(node, "type")
        .unwrap_or("text")
        .to_ascii_lowercase()
}

fn native_button_default(tree: &Tree, node: Handle) -> bool {
    tree.tag_name(node).as_deref() == Some("INPUT")
        && matches!(input_kind(tree, node).as_str(), "submit" | "reset")
        && tree.get_attribute(node, "value").is_none()
        && view::aria::explicit_accessible_name(tree, node).is_none()
}

fn name_rule(tree: &Tree, node: Handle, role: &str, tag: &str) -> Option<usize> {
    let rule = match role {
        "button" => 0,
        "link"
            if tag != "A"
                || tree.get_attribute(node, "href").is_some()
                || tree.get_attribute(node, "role") == Some("link") =>
        {
            1
        }
        _ => return None,
    };
    (view::accessible_name(tree, node).is_empty() && !native_button_default(tree, node))
        .then_some(rule)
}

fn form_rule(tree: &Tree, node: Handle, tag: &str) -> bool {
    let labelable = match tag {
        "TEXTAREA" | "SELECT" => true,
        "INPUT" => !matches!(
            input_kind(tree, node).as_str(),
            "hidden" | "button" | "submit" | "reset" | "image"
        ),
        _ => false,
    };
    labelable && !form_has_name(tree, node)
}

fn image_rule(tree: &Tree, node: Handle, tag: &str) -> bool {
    if tag != "IMG" || unsupported_role_fallback(tree, node) {
        return false;
    }
    if matches!(
        tree.get_attribute(node, "role"),
        Some("none" | "presentation")
    ) {
        return false;
    }
    if let Some(name) = view::aria::explicit_accessible_name(tree, node) {
        return name.is_empty();
    }
    tree.get_attribute(node, "alt").is_none() && view::accessible_name(tree, node).is_empty()
}

fn checked_rule(tree: &Tree, node: Handle, tag: &str) -> bool {
    let role = tree.get_attribute(node, "role").unwrap_or("");
    if !matches!(role, "checkbox" | "radio" | "switch") {
        return false;
    }
    if tag == "INPUT" && matches!(input_kind(tree, node).as_str(), "checkbox" | "radio") {
        return false;
    }
    match tree.get_attribute(node, "aria-checked") {
        Some("true" | "false") => false,
        Some("mixed") => role != "checkbox",
        _ => true,
    }
}

fn landmark_role<'a>(tree: &'a Tree, node: Handle, tag: &str) -> Option<&'a str> {
    match tree.get_attribute(node, "role") {
        Some(
            role @ ("main" | "navigation" | "complementary" | "banner" | "contentinfo" | "search"
            | "region"),
        ) => Some(role),
        Some(_) => None,
        None => match tag {
            "MAIN" => Some("main"),
            "NAV" => Some("navigation"),
            _ => None,
        },
    }
}

#[derive(Default)]
struct Findings {
    values: Vec<Value>,
    total: usize,
}
impl Findings {
    fn add(&mut self, tree: &Tree, node: Handle, rule: usize, max: usize) {
        self.total += 1;
        if self.values.len() == max {
            return;
        }
        let rule = &RULES[rule];
        let name = view::accessible_name(tree, node);
        let short_name: String = name.chars().take(256).collect();
        let role = view::role_of(tree, node);
        let short_role: String = role.chars().take(128).collect();
        self.values.push(json!({"ruleId":rule.id,"impact":rule.impact,"help":rule.help,"wcag":rule.wcag,
            "nodes":[{"selector":diagnostic_selector(tree,node),"ref":null,
            "tag":tree.tag_name(node).unwrap_or_default().chars().take(128).collect::<String>(),"tagTruncated":tree.tag_name(node).is_some_and(|tag|tag.chars().count()>128),"role":short_role,"roleTruncated":short_role.len()!=role.len(),"name":short_name,"nameTruncated":short_name.len()!=name.len()}]}));
    }
}

fn diagnostic_selector(tree: &Tree, node: Handle) -> Option<String> {
    let mut current = tree.parent(node);
    let mut depth = 0;
    while let Some(parent) = current {
        depth += 1;
        if depth > 128 {
            return None;
        }
        current = tree.parent(parent);
    }
    Some(crate::snapshot_dom::selector(tree, node))
}

fn node_findings(tree: &Tree, node: Handle, findings: &mut Findings, max: usize) {
    let tag = tree.tag_name(node).unwrap_or_default();
    let role = view::role_of(tree, node);
    if let Some(rule) = name_rule(tree, node, &role, &tag) {
        findings.add(tree, node, rule, max);
    }
    for (matches, rule) in [
        (image_rule(tree, node, &tag), 2),
        (form_rule(tree, node, &tag), 3),
        (tag == "IFRAME" && !nonempty(tree, node, "title"), 4),
        (checked_rule(tree, node, &tag), 5),
    ] {
        if matches {
            findings.add(tree, node, rule, max);
        }
    }
}

fn landmark_findings(
    tree: &Tree,
    landmarks: BTreeMap<(String, String), Vec<Handle>>,
    findings: &mut Findings,
    max: usize,
) {
    for ((role, _), nodes) in landmarks {
        if nodes.len() < 2 {
            continue;
        }
        let rule = if role == "main" { 6 } else { 7 };
        for node in nodes {
            findings.add(tree, node, rule, max);
        }
    }
}

fn document_title(tree: &Tree, html: Handle) -> Option<String> {
    const HTML: &str = "http://www.w3.org/1999/xhtml";
    let head = tree.children(html).into_iter().find(|&node| {
        tree.tag_name(node).as_deref() == Some("HEAD") && tree.namespace_uri(node) == Some(HTML)
    })?;
    tree.children(head)
        .into_iter()
        .find(|&node| {
            tree.tag_name(node).as_deref() == Some("TITLE")
                && tree.namespace_uri(node) == Some(HTML)
        })
        .map(|node| view::aria::text_of(tree, node))
}

fn global_findings(tree: &Tree, findings: &mut Findings, max: usize) {
    let html = tree
        .query_selector("html")
        .expect("parsed HTML has document element");
    let title = document_title(tree, html);
    if title.is_none_or(|value| value.trim().is_empty()) {
        findings.add(tree, html, 8, max);
    }
    if !nonempty(tree, html, "lang") {
        findings.add(tree, html, 9, max);
    }
}

fn audit(tree: &Tree, scope: Value, options: &Options) -> Result<Value, String> {
    let nodes = selected(tree, options.selector.as_deref())?;
    let mut findings = Findings::default();
    let mut unmeasured_role_nodes = 0usize;
    let mut landmarks = BTreeMap::<(String, String), Vec<Handle>>::new();
    let scanned = nodes.len().min(options.max_nodes);
    for &node in nodes.iter().take(scanned) {
        if !eligible(tree, node) {
            continue;
        }
        if unsupported_role_fallback(tree, node) {
            unmeasured_role_nodes += 1;
        }
        node_findings(tree, node, &mut findings, options.max_findings);
        let tag = tree.tag_name(node).unwrap_or_default();
        if let Some(role) = landmark_role(tree, node, &tag) {
            let name = if role == "main" {
                String::new()
            } else {
                view::accessible_name(tree, node)
            };
            landmarks.entry((role.into(), name)).or_default().push(node);
        }
    }
    landmark_findings(tree, landmarks, &mut findings, options.max_findings);
    if options.selector.is_none() {
        global_findings(tree, &mut findings, options.max_findings);
    }
    let mut report = json!({"profile":"surf-dom-audit-v1","scope":scope,
        "model":"serialized DOM plus Surf role/name and declared CSS visibility",
        "scanComplete":scanned==nodes.len(),"scannedNodes":scanned,"selectedNodes":nodes.len(),
        "unmeasuredRoleFallbackNodes":unmeasured_role_nodes,
        "totalFindings":findings.total,"truncated":findings.total>findings.values.len(),"findings":findings.values,
        "evaluatedRules":RULES.iter().enumerate().filter(|(index,_)|options.selector.is_none() || *index<8).map(|(_,rule)|rule.id).collect::<Vec<_>>(),
        "notEvaluated":[{"ruleId":"color-contrast","reason":"Native resolved styles and composited pixels were not collected; no pass is inferred."},
        {"ruleId":"interaction-and-platform","reason":"Keyboard/screen-reader behavior, shadow trees and nested frame documents require separate audits."},
        {"ruleId":"full-aria-semantics","reason":"Complete browser accessible-name/CSSOM computation, role-token fallback, required attributes/ownership, language validity and other WCAG criteria are outside this profile."}],
        "locatorKind":"diagnostic selectors in this capture; no persistent action refs"});
    while report.to_string().len() > options.max_bytes {
        let values = report["findings"]
            .as_array_mut()
            .expect("host findings are an array");
        if values.pop().is_none() {
            return Err("Audit metadata exceeds max_bytes".into());
        }
        report["truncated"] = json!(true);
    }
    Ok(report)
}

pub(super) fn schemas(list: &mut Vec<Value>) {
    list.push(json!({"name":"a11y_audit","description":"Run Surf's bounded DOM accessibility rule profile. Returns findings with ruleId/impact/WCAG/help and capture-scoped diagnostic selectors. This is not a full WCAG/axe conformance result: contrast and interaction checks are explicitly not evaluated.",
        "inputSchema":{"type":"object","additionalProperties":false,"properties":{
        "session_name":{"type":"string"},"target":{"type":"string"},"frame":{"type":"string"},
        "document_generation":{"type":"integer","minimum":1},"timeout_ms":{"type":"integer","minimum":1,"maximum":30000},
        "selector":{"type":"string","minLength":1,"maxLength":4096},
        "max_nodes":{"type":"integer","minimum":1,"maximum":20000,"default":10000},
        "max_findings":{"type":"integer","minimum":1,"maximum":200,"default":100},
        "max_bytes":{"type":"integer","minimum":2048,"maximum":65536,"default":32768}}}}));
}

#[cfg(test)]
#[path = "a11y_audit_tests.rs"]
mod tests;
