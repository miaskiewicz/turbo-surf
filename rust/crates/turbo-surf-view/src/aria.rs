//! ARIA role + accessible-name helpers (port of `src/aria.mjs`) — pragmatic,
//! no-layout heuristics for getByRole/getByText resolution and the agent view.

use turbo_dom_parser::rtdom::tree::Handle;
use turbo_dom_parser::rtdom::Tree;

/// Collapsed, trimmed rendered text (the `dom-ops` `textOf` helper). Unlike raw
/// `textContent`, the content of non-rendered subtrees (`<style>`, `<script>`,
/// `<template>`, `<noscript>`) is excluded, so an element that inlines CSS/JS —
/// as google.com buttons do — does not leak that text into its accessible name.
pub fn text_of(tree: &Tree, h: Handle) -> String {
    let mut out = String::new();
    collect_rendered_text(tree, h, &mut out);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

const TEXT_NODE: u8 = 3;
const ELEMENT_NODE: u8 = 1;
/// Elements whose text content is not rendered (CDATA/raw-text or inert hosts).
const NON_RENDERED_TAGS: &[&str] = &["SCRIPT", "STYLE", "TEMPLATE", "NOSCRIPT"];

fn collect_rendered_text(tree: &Tree, h: Handle, out: &mut String) {
    match tree.node_type_id(h) {
        TEXT_NODE => {
            if let Some(value) = tree.node_value(h) {
                out.push_str(&value);
            }
        }
        ELEMENT_NODE => {
            let tag = tree.tag_name(h).unwrap_or_default();
            if NON_RENDERED_TAGS.contains(&tag.as_str()) {
                return;
            }
            for child in tree.children(h) {
                collect_rendered_text(tree, child, out);
            }
        }
        _ => {}
    }
}

fn input_role(type_attr: Option<&str>) -> &'static str {
    match type_attr {
        Some("checkbox") => "checkbox",
        Some("radio") => "radio",
        Some("button") | Some("submit") | Some("reset") | Some("image") => "button",
        _ => "textbox",
    }
}

/// Implicit ARIA role for a (lowercase) tag + optional input `type`.
pub fn implicit_role(tag: &str, type_attr: Option<&str>) -> &'static str {
    const ROLES: &[(&str, &str)] = &[
        ("a", "link"),
        ("button", "button"),
        ("select", "combobox"),
        ("textarea", "textbox"),
        ("h1", "heading"),
        ("h2", "heading"),
        ("h3", "heading"),
        ("h4", "heading"),
        ("h5", "heading"),
        ("h6", "heading"),
        ("img", "img"),
        ("table", "table"),
        ("thead", "rowgroup"),
        ("tbody", "rowgroup"),
        ("tfoot", "rowgroup"),
        ("tr", "row"),
        ("th", "columnheader"),
        ("td", "cell"),
        ("ul", "list"),
        ("ol", "list"),
        ("li", "listitem"),
        ("nav", "navigation"),
        ("main", "main"),
        ("article", "article"),
        ("aside", "complementary"),
        ("fieldset", "group"),
        ("option", "option"),
    ];
    if tag == "input" {
        return input_role(type_attr);
    }
    ROLES
        .iter()
        .find(|(name, _)| *name == tag)
        .map_or("generic", |(_, role)| *role)
}

pub fn heading_level(tree: &Tree, h: Handle) -> Option<u32> {
    tree.get_attribute(h, "aria-level")
        .and_then(|value| value.parse().ok())
        .or_else(|| match tree.tag_name(h).as_deref() {
            Some("H1") => Some(1),
            Some("H2") => Some(2),
            Some("H3") => Some(3),
            Some("H4") => Some(4),
            Some("H5") => Some(5),
            Some("H6") => Some(6),
            _ => None,
        })
}

/// Resolved role: explicit `role` attribute, else the implicit tag/type role.
pub fn role_of(tree: &Tree, h: Handle) -> String {
    if let Some(explicit) = tree.get_attribute(h, "role") {
        return explicit.to_string();
    }
    let tag = tree.tag_name(h).unwrap_or_default().to_ascii_lowercase();
    if tag == "th" && matches!(tree.get_attribute(h, "scope"), Some("row" | "rowgroup")) {
        return "rowheader".to_string();
    }
    let ty = tree
        .get_attribute(h, "type")
        .map(|s| s.to_ascii_lowercase());
    implicit_role(&tag, ty.as_deref()).to_string()
}

fn trimmed(s: Option<&str>) -> String {
    s.map(|v| v.trim().to_string()).unwrap_or_default()
}

fn normalized(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn image_name(tree: &Tree, h: Handle) -> Option<String> {
    if tree.tag_name(h).as_deref() != Some("IMG") {
        return None;
    }
    tree.get_attribute(h, "alt").map(normalized)
}

fn reference_name(tree: &Tree, h: Handle) -> String {
    let label = normalized(tree.get_attribute(h, "aria-label").unwrap_or(""));
    if !label.is_empty() {
        return label;
    }
    if let Some(name) = image_name(tree, h) {
        return name;
    }
    text_of(tree, h)
}

fn labelledby_name(tree: &Tree, h: Handle) -> Option<String> {
    let targets: Vec<_> = id_list(tree, h, "aria-labelledby")
        .into_iter()
        .filter_map(|id| tree.get_element_by_id(&id))
        .collect();
    if targets.is_empty() {
        return None;
    }
    Some(
        targets
            .into_iter()
            .map(|target| reference_name(tree, target))
            .filter(|name| !name.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
    )
}

fn labelable(tree: &Tree, h: Handle) -> bool {
    if tree.tag_name(h).as_deref() == Some("INPUT") {
        return !tree
            .get_attribute(h, "type")
            .is_some_and(|kind| kind.eq_ignore_ascii_case("hidden"));
    }
    matches!(
        tree.tag_name(h).as_deref(),
        Some("BUTTON" | "METER" | "OUTPUT" | "PROGRESS" | "SELECT" | "TEXTAREA")
    )
}

fn associated_label(tree: &Tree, label: Handle, h: Handle) -> bool {
    match tree.get_attribute(label, "for") {
        Some(id) => !id.is_empty() && tree.get_element_by_id(id) == Some(h),
        None => {
            tree.descendants(label)
                .into_iter()
                .find(|&node| labelable(tree, node))
                == Some(h)
        }
    }
}

fn native_label_name(tree: &Tree, h: Handle) -> Option<String> {
    if !labelable(tree, h) {
        return None;
    }
    let labels: Vec<_> = tree
        .query_selector_all("label")
        .iter()
        .copied()
        .filter(|&label| associated_label(tree, label, h))
        .collect();
    if labels.is_empty() {
        return None;
    }
    Some(
        labels
            .into_iter()
            .map(|label| reference_name(tree, label))
            .filter(|name| !name.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// The ordered ID/ARIA/native-label name, before content/value/title fallbacks.
/// Some("") preserves a resolved but empty naming source and its precedence.
pub fn explicit_accessible_name(tree: &Tree, h: Handle) -> Option<String> {
    if let Some(name) = labelledby_name(tree, h) {
        return Some(name);
    }
    let label = normalized(tree.get_attribute(h, "aria-label").unwrap_or(""));
    if !label.is_empty() {
        return Some(label);
    }
    native_label_name(tree, h)
}

// Native button attributes do not share text-input placeholder/value fallbacks.
fn button_name(tree: &Tree, h: Handle) -> Option<String> {
    let tag = tree.tag_name(h).unwrap_or_default();
    let ty = tree
        .get_attribute(h, "type")
        .unwrap_or("")
        .to_ascii_lowercase();
    let candidates = match (tag.as_str(), ty.as_str()) {
        ("BUTTON", _) => [text_of(tree, h), trimmed(tree.get_attribute(h, "title"))],
        ("INPUT", "image") => {
            let alt = trimmed(tree.get_attribute(h, "alt"));
            let title = trimmed(tree.get_attribute(h, "title"));
            let value = if tree.get_attribute(h, "alt").is_none() {
                trimmed(tree.get_attribute(h, "value"))
            } else {
                String::new()
            };
            return Some(
                [alt, title, value]
                    .into_iter()
                    .find(|name| !name.is_empty())
                    .map(|name| normalized(&name))
                    .unwrap_or_default(),
            );
        }
        ("INPUT", "button" | "submit" | "reset") => [
            trimmed(tree.get_attribute(h, "value")),
            trimmed(tree.get_attribute(h, "title")),
        ],
        _ => return None,
    };
    Some(
        candidates
            .into_iter()
            .find(|name| !name.is_empty())
            .map(|name| normalized(&name))
            .unwrap_or_default(),
    )
}

/// Accessible name from ordered ID references, ARIA labels, native labels and content.
pub fn accessible_name(tree: &Tree, h: Handle) -> String {
    if let Some(name) = explicit_accessible_name(tree, h) {
        return name;
    }
    if let Some(name) = button_name(tree, h) {
        return name;
    }
    if let Some(name) = image_name(tree, h) {
        return name;
    }
    let candidates = [
        text_of(tree, h),
        trimmed(tree.get_attribute(h, "placeholder")),
        trimmed(tree.get_attribute(h, "value")),
        trimmed(tree.get_attribute(h, "title")),
    ];
    candidates
        .into_iter()
        .find(|name| !name.is_empty())
        .map(|name| normalized(&name))
        .unwrap_or_default()
}

fn id_list(tree: &Tree, h: Handle, attr: &str) -> Vec<String> {
    tree.get_attribute(h, attr)
        .unwrap_or("")
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

fn resolve_ids(tree: &Tree, ids: &[String]) -> String {
    ids.iter()
        .filter_map(|id| tree.get_element_by_id(id))
        .map(|e| text_of(tree, e))
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Accessible description: aria-describedby targets, else the `title` attribute.
pub fn accessible_description(tree: &Tree, h: Handle) -> String {
    let ids = id_list(tree, h, "aria-describedby");
    if !ids.is_empty() {
        return resolve_ids(tree, &ids);
    }
    trimmed(tree.get_attribute(h, "title"))
}

/// Accessible error message: aria-errormessage targets, only when aria-invalid.
pub fn accessible_error_message(tree: &Tree, h: Handle) -> String {
    if tree.get_attribute(h, "aria-invalid") != Some("true") {
        return String::new();
    }
    resolve_ids(tree, &id_list(tree, h, "aria-errormessage"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first(tree: &Tree, sel: &str) -> Handle {
        tree.query_selector(sel).unwrap()
    }

    #[test]
    fn implicit_roles() {
        assert_eq!(implicit_role("a", None), "link");
        assert_eq!(implicit_role("button", None), "button");
        assert_eq!(implicit_role("select", None), "combobox");
        assert_eq!(implicit_role("textarea", None), "textbox");
        assert_eq!(implicit_role("input", Some("checkbox")), "checkbox");
        assert_eq!(implicit_role("input", Some("submit")), "button");
        assert_eq!(implicit_role("input", None), "textbox");
        assert_eq!(implicit_role("div", None), "generic");
    }

    #[test]
    fn native_heading_table_and_image_roles() {
        let tree = Tree::parse("<h2 id='heading'>Title</h2><table><tr><th id='column'>Name</th><th id='row' scope='row'>Alice</th><td id='cell'>Value</td></tr></table><img id='image' alt='Company logo'>");
        for (id, role) in [
            ("heading", "heading"),
            ("column", "columnheader"),
            ("row", "rowheader"),
            ("cell", "cell"),
            ("image", "img"),
        ] {
            assert_eq!(role_of(&tree, tree.get_element_by_id(id).unwrap()), role);
        }
        assert_eq!(
            heading_level(&tree, tree.get_element_by_id("heading").unwrap()),
            Some(2)
        );
        assert_eq!(
            accessible_name(&tree, tree.get_element_by_id("image").unwrap()),
            "Company logo"
        );
    }

    #[test]
    fn role_explicit_beats_implicit() {
        let tree = Tree::parse("<button role='tab'>x</button>");
        assert_eq!(role_of(&tree, first(&tree, "button")), "tab");
    }

    #[test]
    fn role_implicit_for_input_type() {
        let tree = Tree::parse("<input type='RADIO'>");
        assert_eq!(role_of(&tree, first(&tree, "input")), "radio");
    }

    #[test]
    fn accessible_name_excludes_non_rendered_subtrees() {
        // Inline <style>/<script> text is not rendered and must not leak into
        // the accessible name (observed on google.com, where buttons inline CSS).
        let tree = Tree::parse(
            "<a href='/x'><style>.q{display:none}</style>Click me</a>\
             <button>Go<script>var x=1</script></button>\
             <a href='/y'><template>ignored</template>Deals</a>",
        );
        assert_eq!(accessible_name(&tree, first(&tree, "a")), "Click me");
        assert_eq!(accessible_name(&tree, first(&tree, "button")), "Go");
        assert_eq!(text_of(&tree, first(&tree, "a[href='/y']")), "Deals");
    }

    #[test]
    fn accessible_name_priority() {
        let t1 = Tree::parse("<button aria-label='Lbl'>Text</button>");
        assert_eq!(accessible_name(&t1, first(&t1, "button")), "Lbl");
        let t2 = Tree::parse("<button>  Text  </button>");
        assert_eq!(accessible_name(&t2, first(&t2, "button")), "Text");
        let t3 = Tree::parse("<input placeholder='Ph'>");
        assert_eq!(accessible_name(&t3, first(&t3, "input")), "Ph");
        let t4 = Tree::parse("<input value='V'>");
        assert_eq!(accessible_name(&t4, first(&t4, "input")), "V");
        let t5 = Tree::parse("<a title='T'></a>");
        assert_eq!(accessible_name(&t5, first(&t5, "a")), "T");
        let t6 = Tree::parse("<span></span>");
        assert_eq!(accessible_name(&t6, first(&t6, "span")), "");
    }

    #[test]
    fn text_of_skips_comment_node_children() {
        // A comment child is neither a text nor an element node, so it exercises
        // the catch-all branch of collect_rendered_text and its content must not
        // leak into the rendered text.
        let tree = Tree::parse("<div id='d'>before<!--skip me-->after</div>");
        assert_eq!(
            text_of(&tree, tree.get_element_by_id("d").unwrap()),
            "beforeafter"
        );
    }

    #[test]
    fn accessible_names_use_idref_order_native_labels_and_valid_empty_references() {
        let tree = Tree::parse("<button id='named' aria-label='wrong' aria-labelledby='a b'>Fallback</button><span id='a' hidden>Pay</span><span id='b'>employees</span><label for='field'>Employee</label><label for='field'>name</label><input id='field'><label>Wrapped<input id='wrapped'></label><button id='empty' aria-labelledby='blank' aria-label='wrong'>fallback</button><span id='blank'></span><button id='self' aria-labelledby='self'>Self text</button>");
        for (id, expected) in [
            ("named", "Pay employees"),
            ("field", "Employee name"),
            ("wrapped", "Wrapped"),
            ("empty", ""),
            ("self", "Self text"),
        ] {
            assert_eq!(
                accessible_name(&tree, tree.get_element_by_id(id).unwrap()),
                expected
            );
        }
    }

    #[test]
    fn description_from_ids_then_title() {
        let t1 =
            Tree::parse("<input aria-describedby='d1 d2'><p id='d1'>one</p><p id='d2'>two</p>");
        assert_eq!(accessible_description(&t1, first(&t1, "input")), "one two");
        let t2 = Tree::parse("<input title='Tip'>");
        assert_eq!(accessible_description(&t2, first(&t2, "input")), "Tip");
    }

    #[test]
    fn error_message_only_when_invalid() {
        let ok = Tree::parse("<input aria-errormessage='e'><p id='e'>bad</p>");
        assert_eq!(accessible_error_message(&ok, first(&ok, "input")), "");
        let bad = Tree::parse("<input aria-invalid='true' aria-errormessage='e'><p id='e'>bad</p>");
        assert_eq!(accessible_error_message(&bad, first(&bad, "input")), "bad");
    }
    #[test]
    fn explicit_names_keep_precedence_empty_sources_and_native_label_ownership() {
        let tree = Tree::parse(
            r#"<span id=empty></span><span id=reference>Reference</span><input id=ordered aria-labelledby=reference aria-label=Fallback><input id=empty-ref aria-labelledby=empty aria-label=Fallback title=Fallback><input id=invalid-ref aria-labelledby=missing aria-label=' Fallback Name '><label aria-label=' Label Name ' for=owned></label><input id=owned><label for=empty-native></label><input id=empty-native title=Fallback><label>Wrap<input id=first><input id=second></label><input id=plain placeholder=Placeholder value=Value><input id=title title=Title><img id=image alt=Alternative><button id=content>Content</button>"#,
        );
        for (id, expected) in [
            ("ordered", Some("Reference")),
            ("empty-ref", Some("")),
            ("invalid-ref", Some("Fallback Name")),
            ("owned", Some("Label Name")),
            ("empty-native", Some("")),
            ("first", Some("Wrap")),
            ("second", None),
            ("plain", None),
            ("title", None),
            ("image", None),
            ("content", None),
        ] {
            assert_eq!(
                explicit_accessible_name(&tree, tree.get_element_by_id(id).unwrap()).as_deref(),
                expected,
                "{id}"
            );
        }
        for (id, expected) in [
            ("ordered", "Reference"),
            ("empty-ref", ""),
            ("invalid-ref", "Fallback Name"),
            ("owned", "Label Name"),
            ("empty-native", ""),
            ("first", "Wrap"),
            ("second", ""),
            ("plain", "Placeholder"),
            ("title", "Title"),
            ("image", "Alternative"),
            ("content", "Content"),
        ] {
            assert_eq!(
                accessible_name(&tree, tree.get_element_by_id(id).unwrap()),
                expected,
                "{id}"
            );
        }
    }
    #[test]
    fn native_buttons_use_their_own_name_sources() {
        let tree = Tree::parse(
            r#"<span id=empty></span><input id=image type=IMAGE alt=' Send  photo ' placeholder=Wrong value=Wrong><input id=image-title type=image alt=' ' title=' Send '><input id=image-value type=image value=Submit><input id=image-ignored-value type=image alt='' value=Wrong><input id=image-none type=image placeholder=Wrong><input id=image-empty type=image alt=''><input id=explicit type=image alt=Fallback aria-labelledby=empty><button id=button placeholder=Wrong value=Wrong></button><button id=title placeholder=Wrong value=Wrong title=' Go '></button><button id=content value=Wrong> Continue </button><input id=input-button type=button value=' Send ' placeholder=Wrong><input id=input-title type=button title=Go placeholder=Wrong><input id=input-none type=button placeholder=Wrong><input id=submit type=submit value=Send><input id=reset type=reset value=Clear><input id=plain placeholder=Keep value=Value>"#,
        );
        for (id, name) in [
            ("image", "Send photo"),
            ("image-title", "Send"),
            ("image-value", "Submit"),
            ("image-ignored-value", ""),
            ("image-none", ""),
            ("image-empty", ""),
            ("explicit", ""),
            ("button", ""),
            ("title", "Go"),
            ("content", "Continue"),
            ("input-button", "Send"),
            ("input-title", "Go"),
            ("input-none", ""),
            ("submit", "Send"),
            ("reset", "Clear"),
            ("plain", "Keep"),
        ] {
            let node = tree.get_element_by_id(id).unwrap();
            assert_eq!(accessible_name(&tree, node), name, "{id}");
            assert_eq!(
                role_of(&tree, node),
                if id == "plain" { "textbox" } else { "button" },
                "{id}"
            );
        }
    }
}
