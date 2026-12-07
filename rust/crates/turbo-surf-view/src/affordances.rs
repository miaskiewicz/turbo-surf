//! affordances (#560): a grouped actionable-element taxonomy over the page, each
//! entry carrying a stable resolvable `ref`, the native invoke verb, and an
//! `effect` honesty tag (`exact` | `heuristic`).
//!
//! The grouping pass is pure over the turbo-dom `rtdom::Tree` (it builds on
//! [`interactive_elements`](crate::extract::interactive_elements) and the
//! `aria`/`dom_ops` passes). Handler classification is honest: a native
//! navigation/submission/form control, or a real tracked event listener, is
//! `exact`; an `onclick` content attribute with no live listener is `heuristic`.
//! A clickable with no own listener whose ancestor carries a delegated activation
//! listener is attributed to that ancestor (never reported as having none).
//!
//! Live handler/geometry facts are optional enrichment supplied by the render
//! tier (keyed by the same rtdom [`Handle`]); with none (the static/no-JS tier)
//! the pass falls back to the `onclick`-attribute heuristic.

use crate::aria::accessible_name;
use crate::dom_ops::{is_checked, is_enabled, selected_values};
use crate::extract::{interactive_elements, Interactive};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use turbo_dom_parser::rtdom::tree::Handle;
use turbo_dom_parser::rtdom::{DocumentExt, Tree};

/// How a reported live listener was registered (mirrors the render tier's
/// browser-env accessor so the view crate stays free of that dependency).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ListenerSource {
    AddEventListener,
    Property,
}

impl ListenerSource {
    fn as_str(self) -> &'static str {
        match self {
            ListenerSource::AddEventListener => "addEventListener",
            ListenerSource::Property => "property",
        }
    }
}

/// One live event listener the render tier observed on a node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listener {
    pub event_type: String,
    pub capture: bool,
    pub passive: bool,
    pub once: bool,
    pub source: ListenerSource,
}

/// Live listeners keyed by the rtdom handle they are registered on.
pub type ListenerMap = HashMap<Handle, Vec<Listener>>;

/// Live-layout geometry for one node (CSS pixels). `occluded` is `None` when the
/// tier did not determine occlusion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub visible: bool,
    pub occluded: Option<bool>,
}

/// Live-layout geometry keyed by rtdom handle.
pub type GeometryMap = HashMap<Handle, Geometry>;

/// Which groups to return.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    All,
    Forms,
    Controls,
    Widgets,
    Links,
}

impl View {
    /// Parse the wire `view` string; unknown values fall back to [`View::All`].
    pub fn parse(raw: Option<&str>) -> View {
        match raw {
            Some("forms") => View::Forms,
            Some("controls") => View::Controls,
            Some("widgets") => View::Widgets,
            Some("links") => View::Links,
            _ => View::All,
        }
    }
}

/// Scan options (the caller resolves the wire bounds first).
#[derive(Clone, Copy, Debug)]
pub struct ScanOptions {
    pub view: View,
    pub include_handlers: bool,
    pub include_geometry: bool,
    pub max_items: usize,
    pub max_bytes: usize,
}

// Activation events: a listener for any of these means a click/tap/keyboard
// activation reaches a real handler, so the element's effect is exact.
const ACTIVATION: &[&str] = &[
    "click",
    "dblclick",
    "mousedown",
    "mouseup",
    "pointerdown",
    "pointerup",
    "touchstart",
    "touchend",
    "keydown",
    "keyup",
    "keypress",
];

// Primary category an element is sorted into (exactly one).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Category {
    FormControl,
    Submission,
    Link,
    Button,
    AriaWidget,
    LoadMore,
}

impl Category {
    fn key(self) -> &'static str {
        match self {
            Category::FormControl => "form_controls",
            Category::Submission => "submission_points",
            Category::Link => "links",
            Category::Button => "buttons",
            Category::AriaWidget => "aria_widgets",
            Category::LoadMore => "load_more",
        }
    }

    // Whether this category is emitted under the requested view.
    fn in_view(self, view: View) -> bool {
        match view {
            View::All => true,
            View::Links => self == Category::Link,
            View::Widgets => self == Category::AriaWidget,
            View::Forms => matches!(self, Category::FormControl | Category::Submission),
            View::Controls => !matches!(self, Category::Link),
        }
    }
}

// The ARIA widget roles the taxonomy surfaces as their own group.
fn is_widget_role(role: &str) -> bool {
    matches!(
        role,
        "tab"
            | "menu"
            | "menubar"
            | "menuitem"
            | "menuitemcheckbox"
            | "menuitemradio"
            | "combobox"
            | "listbox"
            | "option"
            | "dialog"
            | "alertdialog"
            | "slider"
            | "switch"
    )
}

// A control that submits its form (native or ARIA-less default button).
fn is_submit(tree: &Tree, el: &Interactive) -> bool {
    match el.tag.as_str() {
        "input" => matches!(el.r#type.as_deref(), Some("submit") | Some("image")),
        "button" => {
            // A <button> defaults to type=submit inside a form.
            match el.r#type.as_deref() {
                Some("submit") => true,
                Some(_) => false,
                None => owning_form(tree, el.node).is_some(),
            }
        }
        _ => false,
    }
}

// A text-entry / selection form control (fill or choose a value).
fn is_form_control(el: &Interactive) -> bool {
    match el.tag.as_str() {
        "select" | "textarea" => true,
        "input" => !matches!(
            el.r#type.as_deref(),
            Some("submit") | Some("image") | Some("reset") | Some("button")
        ),
        _ => el.role == "checkbox" || el.role == "radio",
    }
}

fn is_checkable(role: &str) -> bool {
    matches!(role, "checkbox" | "radio" | "switch")
}

// Name patterns that mark a load-more / infinite-scroll trigger.
fn is_load_more(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "load more",
        "show more",
        "view more",
        "see more",
        "load older",
        "older posts",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn category(tree: &Tree, el: &Interactive) -> Category {
    let is_clickable = el.tag == "button"
        || el.tag == "a"
        || el.role == "button"
        || el.role == "link"
        || el.role == "menuitem";
    if is_clickable && is_load_more(&el.name) {
        return Category::LoadMore;
    }
    if el.tag == "a" || el.role == "link" {
        return Category::Link;
    }
    if is_submit(tree, el) {
        return Category::Submission;
    }
    // Native form controls win over their implicit widget role (a <select> is a
    // combobox/listbox by role, but belongs with the form controls).
    if is_form_control(el) {
        return Category::FormControl;
    }
    if is_widget_role(&el.role) {
        return Category::AriaWidget;
    }
    Category::Button
}

// The native invoke verb for an element.
fn invoke(tree: &Tree, el: &Interactive, category: Category) -> &'static str {
    match category {
        Category::Link => "navigate",
        Category::Submission => "submit",
        Category::LoadMore => "click",
        Category::FormControl => match el.tag.as_str() {
            "select" => "select",
            "textarea" => "fill",
            "input" if is_checkable(&el.role) => "check",
            "input" => "fill",
            _ if is_checkable(&el.role) => "check",
            _ => "fill",
        },
        Category::AriaWidget => {
            if tree.get_attribute(el.node, "aria-expanded").is_some() {
                "expand"
            } else if is_checkable(&el.role) {
                "check"
            } else {
                "click"
            }
        }
        Category::Button => "click",
    }
}

// ---- stable refs (the #547 identity scheme: unique id, else a positional path) ----

fn id_counts(tree: &Tree) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for &node in tree.query_selector_all("[id]").iter() {
        if let Some(id) = tree.get_attribute(node, "id") {
            *counts.entry(id.to_string()).or_insert(0) += 1;
        }
    }
    counts
}

fn element_ref(tree: &Tree, node: Handle, ids: &HashMap<String, usize>) -> String {
    if let Some(id) = tree.get_attribute(node, "id") {
        if ids.get(id) == Some(&1) {
            return format!("id:{id}");
        }
    }
    positional(tree, node)
}

fn positional(tree: &Tree, mut node: Handle) -> String {
    let mut path = Vec::new();
    while let Some(parent) = tree.parent(node) {
        let children = tree.children(parent);
        let index = children
            .iter()
            .filter(|&&child| tree.tag_name(child).is_some())
            .position(|&child| child == node)
            .unwrap();
        path.push(format!("*:nth-child({})", index + 1));
        node = parent;
    }
    path.reverse();
    path.join(" > ")
}

// ---- form ownership ----

fn owning_form(tree: &Tree, node: Handle) -> Option<Handle> {
    if let Some(owner) = tree.get_attribute(node, "form") {
        return tree
            .query_selector_all("[id]")
            .iter()
            .copied()
            .find(|&candidate| tree.get_attribute(candidate, "id") == Some(owner))
            .filter(|&candidate| tree.tag_name(candidate).as_deref() == Some("FORM"));
    }
    let mut parent = tree.parent(node);
    while let Some(current) = parent {
        if tree.tag_name(current).as_deref() == Some("FORM") {
            return Some(current);
        }
        parent = tree.parent(current);
    }
    None
}

// ---- effect classification ----

struct Effect {
    tag: &'static str,
    reason: String,
    delegated: Option<Value>,
}

fn own_activation(listeners: &[Listener]) -> Option<&Listener> {
    listeners
        .iter()
        .find(|listener| ACTIVATION.contains(&listener.event_type.as_str()))
}

fn delegated_activation(
    tree: &Tree,
    node: Handle,
    listeners: &ListenerMap,
    ids: &HashMap<String, usize>,
) -> Option<Value> {
    let mut parent = tree.parent(node);
    while let Some(current) = parent {
        // Only element ancestors delegate; the document root carries no useful
        // per-element attribution (a root/document handler catches everything).
        let listener = tree
            .tag_name(current)
            .is_some()
            .then(|| {
                listeners
                    .get(&current)
                    .and_then(|list| own_activation(list))
            })
            .flatten();
        if let Some(listener) = listener {
            return Some(json!({
                "ancestor_ref": element_ref(tree, current, ids),
                "ancestor_handle": current.raw(),
                "event_type": listener.event_type,
                "source": listener.source.as_str(),
            }));
        }
        parent = tree.parent(current);
    }
    None
}

// The native-semantics effect that holds regardless of live listeners.
fn native_effect(el: &Interactive, category: Category) -> Option<&'static str> {
    match category {
        Category::Link => el.href.as_ref().map(|_| "native navigation"),
        Category::Submission => Some("native form submission"),
        Category::FormControl => Some("native form control"),
        _ => None,
    }
}

fn effect(
    tree: &Tree,
    el: &Interactive,
    category: Category,
    listeners: Option<&ListenerMap>,
    ids: &HashMap<String, usize>,
) -> Effect {
    if let Some(reason) = native_effect(el, category) {
        return Effect {
            tag: "exact",
            reason: reason.into(),
            delegated: None,
        };
    }
    if let Some(map) = listeners {
        if let Some(listener) = map.get(&el.node).and_then(|list| own_activation(list)) {
            return Effect {
                tag: "exact",
                reason: format!(
                    "live {} listener ({})",
                    listener.event_type,
                    listener.source.as_str()
                ),
                delegated: None,
            };
        }
        if let Some(delegated) = delegated_activation(tree, el.node, map, ids) {
            let event = delegated["event_type"]
                .as_str()
                .unwrap_or("click")
                .to_string();
            return Effect {
                tag: "exact",
                reason: format!("reachable via delegated {event} listener on ancestor"),
                delegated: Some(delegated),
            };
        }
    }
    if tree.get_attribute(el.node, "onclick").is_some() {
        return Effect {
            tag: "heuristic",
            reason: "onclick attribute (no live listener)".into(),
            delegated: None,
        };
    }
    Effect {
        tag: "heuristic",
        reason: "no detected handler".into(),
        delegated: None,
    }
}

// ---- per-category enrichment ----

fn listener_list(listeners: Option<&ListenerMap>, node: Handle) -> Value {
    let Some(map) = listeners else {
        return Value::Null;
    };
    let mut by_type: HashMap<&str, (usize, bool, bool, &'static str)> = HashMap::new();
    for listener in map.get(&node).into_iter().flatten() {
        let entry = by_type.entry(listener.event_type.as_str()).or_insert((
            0,
            false,
            false,
            listener.source.as_str(),
        ));
        entry.0 += 1;
        entry.1 |= listener.capture;
        entry.2 |= listener.passive;
    }
    let mut rows: Vec<Value> = by_type
        .into_iter()
        .map(|(event_type, (count, capture, passive, source))| {
            json!({
                "event_type": event_type,
                "count": count,
                "capture": capture,
                "passive": passive,
                "source": source,
            })
        })
        .collect();
    rows.sort_by(|a, b| a["event_type"].as_str().cmp(&b["event_type"].as_str()));
    json!(rows)
}

fn geometry_value(geometry: Option<&GeometryMap>, node: Handle) -> Value {
    let Some(map) = geometry else {
        return Value::Null;
    };
    match map.get(&node) {
        None => Value::Null,
        Some(geo) => json!({
            "rect": {"x": geo.x, "y": geo.y, "width": geo.width, "height": geo.height},
            "visible": geo.visible,
            "occluded": geo.occluded,
        }),
    }
}

fn link_kind(href: Option<&str>) -> &'static str {
    match href {
        None => "none",
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.starts_with('#') {
                "anchor"
            } else if starts_ci(trimmed, "mailto:") {
                "mailto"
            } else if starts_ci(trimmed, "tel:") {
                "tel"
            } else {
                "navigation"
            }
        }
    }
}

fn starts_ci(value: &str, prefix: &str) -> bool {
    value.len() >= prefix.len() && value[..prefix.len()].eq_ignore_ascii_case(prefix)
}

fn constraints(tree: &Tree, node: Handle) -> Value {
    let mut map = Map::new();
    for name in [
        "required",
        "minlength",
        "maxlength",
        "min",
        "max",
        "step",
        "pattern",
        "readonly",
        "multiple",
    ] {
        if let Some(value) = tree.get_attribute(node, name) {
            map.insert(name.into(), json!(value));
        }
    }
    Value::Object(map)
}

fn options_of(tree: &Tree, node: Handle) -> Value {
    let options: Vec<Value> = tree
        .node(node)
        .query_selector_all("option")
        .iter()
        .map(|option| {
            let handle = option.handle();
            json!({
                "value": tree.get_attribute(handle, "value").map(str::to_string)
                    .unwrap_or_else(|| tree.text_content(handle).split_whitespace().collect::<Vec<_>>().join(" ")),
                "label": tree.text_content(handle).split_whitespace().collect::<Vec<_>>().join(" "),
                "selected": tree.get_attribute(handle, "selected").is_some(),
            })
        })
        .collect();
    json!(options)
}

// Static native validity subset (valueMissing only; the live tier never runs here).
fn validity(tree: &Tree, el: &Interactive) -> Value {
    let required = tree.get_attribute(el.node, "required").is_some();
    let empty = match el.tag.as_str() {
        "select" => selected_values(tree, el.node).is_empty(),
        "textarea" => {
            tree.text_content(el.node).trim().is_empty()
                && tree
                    .get_attribute(el.node, "value")
                    .is_none_or(str::is_empty)
        }
        _ if is_checkable(&el.role) => !is_checked(tree, el.node),
        _ => el.value.as_deref().unwrap_or("").is_empty(),
    };
    json!({ "value_missing": required && empty })
}

fn aria_state(tree: &Tree, node: Handle) -> Value {
    let mut map = Map::new();
    for name in [
        "aria-expanded",
        "aria-selected",
        "aria-checked",
        "aria-controls",
        "aria-haspopup",
    ] {
        if let Some(value) = tree.get_attribute(node, name) {
            map.insert(name.trim_start_matches("aria-").into(), json!(value));
        }
    }
    Value::Object(map)
}

// ---- entry assembly ----

struct Context<'a> {
    tree: &'a Tree,
    opts: ScanOptions,
    listeners: Option<&'a ListenerMap>,
    geometry: Option<&'a GeometryMap>,
    ids: HashMap<String, usize>,
}

fn entry(context: &Context, el: &Interactive, category: Category) -> Value {
    let tree = context.tree;
    let effect = effect(tree, el, category, context.listeners, &context.ids);
    let mut object = Map::new();
    object.insert(
        "ref".into(),
        json!(element_ref(tree, el.node, &context.ids)),
    );
    object.insert("handle".into(), json!(el.node.raw()));
    object.insert("tag".into(), json!(el.tag));
    object.insert("role".into(), json!(el.role));
    object.insert("name".into(), json!(el.name));
    object.insert("invoke".into(), json!(invoke(tree, el, category)));
    object.insert("effect".into(), json!(effect.tag));
    object.insert("effect_reason".into(), json!(effect.reason));
    object.insert("visible".into(), json!(el.visible));
    object.insert("enabled".into(), json!(is_enabled(tree, el.node)));
    if let Some(delegated) = effect.delegated {
        object.insert("delegated".into(), delegated);
    }
    insert_category_fields(&mut object, context, el, category);
    if context.opts.include_handlers {
        object.insert(
            "listeners".into(),
            listener_list(context.listeners, el.node),
        );
    }
    if context.opts.include_geometry {
        object.insert("geometry".into(), geometry_value(context.geometry, el.node));
    }
    Value::Object(object)
}

fn insert_category_fields(
    object: &mut Map<String, Value>,
    context: &Context,
    el: &Interactive,
    category: Category,
) {
    let tree = context.tree;
    match category {
        Category::Link | Category::LoadMore if el.tag == "a" || el.href.is_some() => {
            let raw = tree.get_attribute(el.node, "href");
            let href = el.href.clone().or_else(|| raw.map(String::from));
            object.insert("href".into(), json!(href));
            object.insert("link_kind".into(), json!(link_kind(raw)));
        }
        Category::FormControl => {
            object.insert("type".into(), json!(el.r#type));
            object.insert(
                "required".into(),
                json!(tree.get_attribute(el.node, "required").is_some()),
            );
            object.insert("constraints".into(), constraints(tree, el.node));
            object.insert("validity".into(), validity(tree, el));
            if el.tag == "select" {
                object.insert("options".into(), options_of(tree, el.node));
                object.insert("value".into(), json!(selected_values(tree, el.node)));
            } else if is_checkable(&el.role) {
                object.insert("checked".into(), json!(is_checked(tree, el.node)));
            } else {
                object.insert("value".into(), json!(el.value));
            }
        }
        Category::AriaWidget => {
            object.insert("aria".into(), aria_state(tree, el.node));
        }
        Category::Submission => {
            let form = owning_form(tree, el.node);
            object.insert(
                "form".into(),
                json!(form.map(|node| element_ref(tree, node, &context.ids))),
            );
        }
        _ => {}
    }
}

// ---- overlays / consent banners (a separate container scan) ----

const OVERLAY_SELECTOR: &str = "[role=dialog],[role=alertdialog],[aria-modal=true]";

fn overlay_hint(tree: &Tree, node: Handle) -> Option<&'static str> {
    if tree.get_attribute(node, "aria-modal") == Some("true") {
        return Some("aria-modal");
    }
    match tree.get_attribute(node, "role") {
        Some("dialog") => Some("role=dialog"),
        Some("alertdialog") => Some("role=alertdialog"),
        _ => None,
    }
}

fn consent_hint(tree: &Tree, node: Handle) -> bool {
    let haystack = format!(
        "{} {}",
        tree.get_attribute(node, "id").unwrap_or(""),
        tree.get_attribute(node, "class").unwrap_or("")
    )
    .to_ascii_lowercase();
    ["cookie", "consent", "gdpr", "cmp", "privacy-banner"]
        .iter()
        .any(|needle| haystack.contains(needle))
}

fn overlays(context: &Context) -> Vec<Value> {
    let tree = context.tree;
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let candidates = tree
        .query_selector_all(OVERLAY_SELECTOR)
        .iter()
        .copied()
        .chain(tree.query_selector_all("[id],[class]").iter().copied())
        .collect::<Vec<_>>();
    for node in candidates {
        if !seen.insert(node) {
            continue;
        }
        let hint = overlay_hint(tree, node);
        let consent = consent_hint(tree, node);
        if hint.is_none() && !consent {
            continue;
        }
        let reason = hint.unwrap_or("consent/banner keyword");
        out.push(json!({
            "ref": element_ref(tree, node, &context.ids),
            "handle": node.raw(),
            "tag": tree.tag_name(node).unwrap_or_default().to_ascii_lowercase(),
            "role": tree.get_attribute(node, "role"),
            "name": accessible_name(tree, node),
            "kind": if consent { "consent" } else { "dialog" },
            "reason": reason,
            "effect": "heuristic",
        }));
    }
    out
}

// ---- top-level scan ----

/// Scan the tree into the grouped affordance taxonomy (see the module docs).
pub fn scan_affordances(
    tree: &Tree,
    base: &str,
    opts: ScanOptions,
    listeners: Option<&ListenerMap>,
    geometry: Option<&GeometryMap>,
) -> Value {
    let context = Context {
        tree,
        opts,
        listeners,
        geometry,
        ids: id_counts(tree),
    };
    let elements = interactive_elements(tree, base, true);
    // Classify in document order, keeping only categories in the requested view.
    let classified: Vec<(Category, &Interactive)> = elements
        .iter()
        .map(|el| (category(tree, el), el))
        .filter(|(category, _)| category.in_view(opts.view))
        .collect();
    let total = classified.len();
    let kept = &classified[..classified.len().min(opts.max_items)];
    let mut groups: Map<String, Value> = Map::new();
    // Form controls are grouped under their owning form; every other category is
    // a flat array in document order.
    let mut form_groups: Vec<(Option<Handle>, Vec<Value>)> = Vec::new();
    for (category, el) in kept {
        let value = entry(&context, el, *category);
        if *category == Category::FormControl {
            push_form_control(tree, &mut form_groups, el.node, value);
        } else {
            push_group(&mut groups, *category, value);
        }
    }
    if !form_groups.is_empty() {
        groups.insert(
            "form_controls".into(),
            nest_forms(tree, &context.ids, form_groups),
        );
    }
    let want_overlays = matches!(opts.view, View::All);
    let overlay_list = if want_overlays {
        overlays(&context)
    } else {
        Vec::new()
    };
    let mut report = json!({
        "url": base,
        "view": view_name(opts.view),
        "groups": groups,
        "overlays": overlay_list,
        "total": total,
        "returned": kept.len(),
        "truncated": total > kept.len(),
        "effect_summary": effect_summary(&context, &classified),
    });
    enforce_byte_budget(&mut report, opts.max_bytes);
    report
}

// Append a form-control entry under its owning form, preserving form order.
fn push_form_control(
    tree: &Tree,
    form_groups: &mut Vec<(Option<Handle>, Vec<Value>)>,
    node: Handle,
    value: Value,
) {
    let owner = owning_form(tree, node);
    match form_groups.iter_mut().find(|(form, _)| *form == owner) {
        Some((_, controls)) => controls.push(value),
        None => form_groups.push((owner, vec![value])),
    }
}

// Build the `form_controls` group: one entry per owning form (null for orphans).
fn nest_forms(
    tree: &Tree,
    ids: &HashMap<String, usize>,
    form_groups: Vec<(Option<Handle>, Vec<Value>)>,
) -> Value {
    let nested: Vec<Value> = form_groups
        .into_iter()
        .map(|(form, controls)| json!({ "form": form_meta(tree, ids, form), "controls": controls }))
        .collect();
    json!(nested)
}

fn form_meta(tree: &Tree, ids: &HashMap<String, usize>, form: Option<Handle>) -> Value {
    match form {
        None => Value::Null,
        Some(node) => json!({
            "ref": element_ref(tree, node, ids),
            "name": accessible_name(tree, node),
            "action": tree.get_attribute(node, "action"),
            "method": tree.get_attribute(node, "method"),
        }),
    }
}

fn push_group(groups: &mut Map<String, Value>, category: Category, value: Value) {
    groups
        .entry(category.key().to_string())
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .expect("group is an array")
        .push(value);
}

fn view_name(view: View) -> &'static str {
    match view {
        View::All => "all",
        View::Forms => "forms",
        View::Controls => "controls",
        View::Widgets => "widgets",
        View::Links => "links",
    }
}

fn effect_summary(context: &Context, classified: &[(Category, &Interactive)]) -> Value {
    let mut exact = 0usize;
    let mut heuristic = 0usize;
    for (category, el) in classified {
        match effect(context.tree, el, *category, context.listeners, &context.ids).tag {
            "exact" => exact += 1,
            _ => heuristic += 1,
        }
    }
    json!({ "exact": exact, "heuristic": heuristic })
}

// Drop whole trailing group entries until the serialized report fits max_bytes.
fn enforce_byte_budget(report: &mut Value, max_bytes: usize) {
    if max_bytes == 0 || report.to_string().len() <= max_bytes {
        return;
    }
    // form_controls is a nested (by-form) group, bounded already by max_items;
    // the byte trimmer only pops from the flat document-order groups.
    let order = [
        "load_more",
        "aria_widgets",
        "buttons",
        "submission_points",
        "links",
    ];
    for key in order {
        while report.to_string().len() > max_bytes {
            let removed = report["groups"]
                .get_mut(key)
                .and_then(Value::as_array_mut)
                .filter(|array| !array.is_empty())
                .map(|array| array.pop());
            match removed {
                Some(_) => {
                    let returned = report["returned"].as_u64().unwrap_or(0).saturating_sub(1);
                    report["returned"] = json!(returned);
                    report["truncated"] = json!(true);
                }
                None => break,
            }
        }
        if report.to_string().len() <= max_bytes {
            break;
        }
    }
}

/// Registered listeners for one element (the `element_handlers` capability).
/// Returns `{ ref, handle, listeners }`, or `listeners: null` on the static tier.
pub fn element_handlers(tree: &Tree, node: Handle, listeners: Option<&ListenerMap>) -> Value {
    let ids = id_counts(tree);
    json!({
        "ref": element_ref(tree, node, &ids),
        "handle": node.raw(),
        "listeners": listener_list(listeners, node),
    })
}

#[cfg(test)]
#[path = "affordances_tests.rs"]
mod tests;
