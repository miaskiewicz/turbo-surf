//! Bounded structural snapshots retain the existing document-scoped action refs.
use crate::retained::{LiveCommand, ReadCommand};
use crate::snapshot_views::{Control, Options as ViewOptions, Scope, Snapshot};
use crate::{snapshot_dom, Session};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use turbo_dom_parser::rtdom::{tree::Handle, Tree};

const MAX_NODES: usize = 4096;
const MAX_UNITS: usize = 65536;

#[derive(Clone, Debug, Serialize)]
struct Options {
    compact: bool,
    depth: usize,
    selector: Option<String>,
    include_urls: bool,
    forms_only: bool,
    #[serde(skip)]
    max_controls: usize,
    #[serde(skip)]
    max_bytes: usize,
}

pub(super) fn handles(args: &Value) -> bool {
    ["compact", "depth", "selector", "include_urls"]
        .iter()
        .any(|key| args.get(key).is_some())
}

fn boolean(args: &Value, key: &str) -> Result<bool, String> {
    args.get(key).map_or(Ok(false), |value| {
        value
            .as_bool()
            .ok_or_else(|| format!("{key} must be a boolean"))
    })
}

fn integer(args: &Value, key: &str, default: usize) -> Result<usize, String> {
    args.get(key).map_or(Ok(default), |value| {
        value
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .ok_or_else(|| format!("{key} must be a non-negative integer"))
    })
}

fn options(args: &Value) -> Result<Options, String> {
    let forms_only = match args.get("view") {
        None => false,
        Some(value) => match value.as_str() {
            Some("interactive") => false,
            Some("forms") => true,
            _ => return Err("snapshot view must be 'interactive' or 'forms'".into()),
        },
    };
    let selector = match args.get("selector") {
        None => None,
        Some(value) => {
            let selector = value.as_str().ok_or("selector must be a string")?;
            if selector.is_empty() || selector.len() > 4096 {
                return Err("selector must contain 1 to 4096 bytes".into());
            }
            Some(selector.into())
        }
    };
    let result = Options {
        compact: boolean(args, "compact")?,
        depth: integer(args, "depth", 64)?,
        selector,
        include_urls: boolean(args, "include_urls")?,
        forms_only,
        max_controls: integer(args, "max_controls", 100)?,
        max_bytes: integer(args, "max_bytes", 32768)?,
    };
    if result.depth > 64 {
        return Err("depth must be between 0 and 64".into());
    }
    result.view(None).validate()?;
    Ok(result)
}

impl Options {
    fn view(&self, observed_total: Option<usize>) -> ViewOptions {
        ViewOptions {
            forms_only: self.forms_only,
            max_controls: self.max_controls,
            max_bytes: self.max_bytes,
            observed_total,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
struct RawNode {
    parent: Option<usize>,
    tag: Option<String>,
    text: Option<String>,
    key: Option<String>,
    role: Option<String>,
    status: bool,
    url: Option<String>,
    url_error: bool,
}

#[derive(Deserialize)]
struct RawCapture {
    controls: Vec<Control>,
    nodes: Vec<RawNode>,
    #[serde(skip)]
    source_nodes: Vec<Handle>,
    url: String,
    title: String,
    matched_roots: usize,
    source_truncated: bool,
    visited_nodes: usize,
}

#[derive(Clone, Debug, Serialize)]
struct Node {
    #[serde(skip_serializing_if = "Option::is_none")]
    tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    status: bool,
    #[serde(rename = "ref", skip_serializing_if = "Option::is_none")]
    reference: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    url_error: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    children: Vec<Node>,
}

#[derive(Serialize)]
struct Shaped {
    #[serde(flatten)]
    snapshot: Snapshot,
    tree: Vec<Node>,
    matched_roots: usize,
    returned_roots: usize,
    total_nodes: usize,
    returned_nodes: usize,
    visited_nodes: usize,
    source_truncated: bool,
    total_is_lower_bound: bool,
    depth_limited: bool,
    byte_truncated: bool,
}

fn depths(nodes: &[RawNode]) -> Result<Vec<usize>, String> {
    if nodes.len() > MAX_NODES {
        return Err("Snapshot source exceeds 4096 nodes".into());
    }
    let mut result = Vec::with_capacity(nodes.len());
    for (index, node) in nodes.iter().enumerate() {
        let depth = match node.parent {
            Some(parent) if parent < index => result[parent] + 1,
            Some(_) => return Err("Invalid snapshot source parent order".into()),
            None => 0,
        };
        result.push(depth);
    }
    Ok(result)
}

fn kept_nodes(raw: &RawCapture, options: &Options, depths: &[usize]) -> Vec<usize> {
    let mut keep: Vec<_> = raw
        .nodes
        .iter()
        .enumerate()
        .map(|(index, node)| {
            depths[index] <= options.depth
                && (!options.compact || node.text.is_some() || node.key.is_some() || node.status)
        })
        .collect();
    if options.compact {
        for (index, node) in raw.nodes.iter().enumerate().rev() {
            if keep[index] {
                if let Some(parent) = node.parent {
                    keep[parent] = true;
                }
            }
        }
    }
    keep.iter()
        .enumerate()
        .filter_map(|(index, &keep)| keep.then_some(index))
        .collect()
}

fn control_keys(raw: &RawCapture, selected: &[usize]) -> BTreeSet<String> {
    selected
        .iter()
        .filter_map(|&index| raw.nodes[index].key.clone())
        .collect()
}

fn make_shape(
    snapshot: Snapshot,
    raw: &RawCapture,
    selected: &[usize],
    limit: usize,
    depth_limited: bool,
    selector_scoped: bool,
) -> Shaped {
    let selected = &selected[..limit];
    let keys = control_keys(raw, selected);
    let mut snapshot = snapshot;
    snapshot
        .controls
        .retain(|entry| keys.contains(&entry.control.key));
    let references: BTreeMap<_, _> = snapshot
        .controls
        .iter()
        .map(|entry| (entry.control.key.clone(), entry.reference.clone()))
        .collect();
    let mut children = vec![Vec::<usize>::new(); raw.nodes.len()];
    let mut roots = Vec::new();
    for &index in selected {
        if let Some(parent) = raw.nodes[index].parent {
            children[parent].push(index);
        } else {
            roots.push(index);
        }
    }
    let mut nodes: Vec<Option<Node>> = vec![None; raw.nodes.len()];
    for &index in selected.iter().rev() {
        let source = &raw.nodes[index];
        nodes[index] = Some(Node {
            tag: source.tag.clone(),
            text: source.text.clone(),
            role: source.role.clone(),
            status: source.status,
            reference: source
                .key
                .as_ref()
                .and_then(|key| references.get(key).cloned()),
            url: source.url.clone(),
            url_error: source.url_error,
            children: children[index]
                .iter()
                .filter_map(|&child| nodes[child].take())
                .collect(),
        });
    }
    let tree: Vec<_> = roots
        .iter()
        .filter_map(|&root| nodes[root].take())
        .collect();
    let byte_truncated = false;
    snapshot.truncated |= raw.source_truncated || depth_limited || selector_scoped;
    Shaped {
        snapshot,
        returned_roots: tree.len(),
        tree,
        matched_roots: raw.matched_roots,
        total_nodes: 0,
        returned_nodes: limit,
        visited_nodes: raw.visited_nodes,
        source_truncated: raw.source_truncated,
        total_is_lower_bound: raw.source_truncated,
        depth_limited,
        byte_truncated,
    }
}

fn bounded(
    snapshot: Snapshot,
    raw: &RawCapture,
    options: &Options,
    depths: &[usize],
) -> Result<Shaped, String> {
    let selected = kept_nodes(raw, options, depths);
    let depth_limited = depths.iter().any(|&depth| depth > options.depth);
    let build = |limit| {
        let mut result = make_shape(
            snapshot.clone(),
            raw,
            &selected,
            limit,
            depth_limited,
            options.selector.is_some(),
        );
        crate::snapshot_hints::select(&mut result.snapshot.controls);
        result.total_nodes = selected.len();
        result.byte_truncated = limit < selected.len();
        result.snapshot.truncated |=
            result.byte_truncated || result.snapshot.controls.len() < snapshot.controls.len();
        result
    };
    let fits = |result: &Shaped| {
        serde_json::to_vec(result)
            .expect("shaped snapshot is JSON-safe")
            .len()
            <= options.max_bytes
    };
    let full = build(selected.len());
    if fits(&full) {
        return Ok(full);
    }
    let empty = build(0);
    if !fits(&empty) {
        return Err("snapshot metadata exceeds max_bytes".into());
    }
    let (mut low, mut high) = (0, selected.len());
    while low < high {
        let middle = (low + high).div_ceil(2);
        if fits(&build(middle)) {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    Ok(build(low))
}

pub(super) async fn capture(session: &mut Session, args: &Value) -> Result<Value, String> {
    let options = options(args)?;
    let (scope, raw) = if session.live.is_some() {
        live(session, args, &options).await?
    } else {
        static_capture(session, args, &options)?
    };
    let depth = depths(&raw.nodes)?;
    let all: Vec<_> = (0..raw.nodes.len()).collect();
    let all_keys = control_keys(&raw, &all);
    let eligible = control_keys(&raw, &kept_nodes(&raw, &options, &depth));
    let controls: Vec<_> = raw
        .controls
        .iter()
        .filter(|control| eligible.contains(&control.key))
        .cloned()
        .collect();
    let mut shaped = None;
    session.snapshots.capture_transform(
        scope,
        &raw.url,
        &raw.title,
        &controls,
        options.view(Some(all_keys.len())),
        |snapshot| {
            let result = bounded(snapshot, &raw, &options, &depth)?;
            let snapshot = result.snapshot.clone();
            shaped = Some(result);
            Ok(snapshot)
        },
    )?;
    Ok(json!(
        shaped.expect("successful capture ran shape transform")
    ))
}

async fn live(
    session: &mut Session,
    args: &Value,
    options: &Options,
) -> Result<(Scope, RawCapture), String> {
    let snapshot = session.live_command(args, LiveCommand::Snapshot).await?;
    let scope: Scope = serde_json::from_value(snapshot)
        .map_err(|error| format!("Invalid live snapshot scope: {error}"))?;
    let mut pinned = args.clone();
    pinned["target"] = json!(scope.target);
    pinned["frame"] = json!(scope.frame);
    if scope.frame.is_none() {
        pinned.as_object_mut().unwrap().remove("frame");
    }
    pinned["document_generation"] = json!(scope.document_generation);
    let captured = session
        .live_command(
            &pinned,
            LiveCommand::NativeRead(ReadCommand::ShapeSnapshot(json!(options))),
        )
        .await?;
    let controls = crate::snapshot_hints::from_live(captured["controls"].clone())?;
    let mut raw: RawCapture = serde_json::from_value(captured)
        .map_err(|error| format!("Invalid live shaped snapshot: {error}"))?;
    raw.controls = controls;
    for node in &mut raw.nodes {
        if let Some(text) = &mut node.text {
            *text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        }
    }
    Ok((scope, raw))
}

fn static_capture(
    session: &Session,
    args: &Value,
    options: &Options,
) -> Result<(Scope, RawCapture), String> {
    if ["target", "frame", "document_generation"]
        .iter()
        .any(|key| args.get(key).is_some())
    {
        return Err("Target addressing requires create_page retained mode".into());
    }
    let tree = session.tree()?;
    let scope = Scope {
        target: session
            .root_target
            .clone()
            .ok_or("No current snapshot target")?,
        frame: None,
        document_generation: session.snapshot_document_generation,
    };
    Ok((scope, static_raw(tree, &session.url, options)?))
}

fn static_raw(tree: &Tree, url: &str, options: &Options) -> Result<RawCapture, String> {
    let roots = match &options.selector {
        Some(selector) => tree
            .query_selector_all_checked(selector)
            .map_err(|error| format!("Invalid snapshot selector: {error}"))?
            .to_vec(),
        None => tree
            .query_selector("body")
            .or_else(|| tree.query_selector("html"))
            .into_iter()
            .collect(),
    };
    let keys = BTreeMap::new();
    let base = effective_base(tree, url);
    let mut capture = RawCapture {
        controls: Vec::new(),
        nodes: Vec::new(),
        source_nodes: Vec::new(),
        url: url.into(),
        title: crate::title_of(tree),
        matched_roots: roots.len(),
        source_truncated: false,
        visited_nodes: 0,
    };
    let mut budget = SourceBudget::default();
    for root in roots {
        if static_walk(tree, root, &keys, &base, options, &mut capture, &mut budget) {
            capture.source_truncated = true;
            break;
        }
    }
    capture.visited_nodes = budget.visited;
    let (controls, keys, control_truncated) =
        scoped_static_controls(tree, url, options, &capture.source_nodes)?;
    capture.controls = controls;
    capture.source_truncated |= control_truncated;
    for (record, node) in capture.nodes.iter_mut().zip(&capture.source_nodes) {
        record.key = keys.get(node).cloned();
    }
    Ok(capture)
}

type StaticControls = (Vec<Control>, BTreeMap<Handle, String>, bool);

fn scoped_static_controls(
    tree: &Tree,
    url: &str,
    options: &Options,
    nodes: &[Handle],
) -> Result<StaticControls, String> {
    let selected: BTreeSet<_> = nodes.iter().copied().collect();
    let mut controls = Vec::new();
    let mut keys = BTreeMap::new();
    if selected.is_empty() {
        return Ok((controls, keys, false));
    }
    for control in snapshot_dom::controls_where(tree, url, |node| selected.contains(&node)) {
        if options.forms_only && control.form.is_none() {
            continue;
        }
        if controls.len() == 1024 {
            return Ok((controls, keys, true));
        }
        let selector = snapshot_dom::resolve_selector(tree, &control.key)?;
        let Some(node) = tree.query_selector(&selector) else {
            continue;
        };
        keys.insert(node, control.key.clone());
        controls.push(control);
    }
    Ok((controls, keys, false))
}

#[derive(Default)]
struct SourceBudget {
    visited: usize,
    units: usize,
}

impl SourceBudget {
    fn visit(&mut self) -> bool {
        if self.visited == MAX_NODES {
            return false;
        }
        self.visited += 1;
        true
    }
}

fn static_walk(
    tree: &Tree,
    root: Handle,
    keys: &BTreeMap<Handle, String>,
    base: &Option<url::Url>,
    options: &Options,
    capture: &mut RawCapture,
    budget: &mut SourceBudget,
) -> bool {
    match hidden_root(tree, root, budget) {
        Ok(true) => return false,
        Err(()) => return true,
        Ok(false) => {}
    }
    let mut stack = vec![(root, None, false)];
    while let Some((node, parent, sibling)) = stack.pop() {
        if !budget.visit() {
            return true;
        }
        if sibling {
            if let Some(next) = tree.next_sibling(node) {
                stack.push((next, parent, true));
            }
        }
        let Some(record) = static_node(tree, node, parent, keys, base, options) else {
            continue;
        };
        let cost = [&record.text, &record.role, &record.url]
            .iter()
            .filter_map(|value| value.as_ref())
            .map(|value| value.encode_utf16().count())
            .sum::<usize>();
        if budget.units + cost > MAX_UNITS {
            return true;
        }
        budget.units += cost;
        let index = capture.nodes.len();
        capture.nodes.push(record);
        capture.source_nodes.push(node);
        if tree.node_type_id(node) == 1 {
            if let Some(child) = tree.first_child(node) {
                stack.push((child, Some(index), true));
            }
        }
    }
    false
}

fn effective_base(tree: &Tree, url: &str) -> Option<url::Url> {
    let base = url::Url::parse(url).ok()?;
    Some(
        tree.query_selector("base[href]")
            .and_then(|node| tree.get_attribute(node, "href"))
            .and_then(|href| base.join(href).ok())
            .unwrap_or(base),
    )
}

fn pruned(tree: &Tree, node: Handle) -> bool {
    let display = turbo_surf_view::css_value(tree, node, "display");
    let opacity = turbo_surf_view::css_value(tree, node, "opacity");
    display == "none" || opacity == "0"
}

fn hidden_root(tree: &Tree, mut node: Handle, budget: &mut SourceBudget) -> Result<bool, ()> {
    loop {
        if tree.node_type_id(node) != 1 {
            return Ok(false);
        }
        if !budget.visit() {
            return Err(());
        }
        if pruned(tree, node) {
            return Ok(true);
        }
        let Some(parent) = tree.parent(node) else {
            return Ok(false);
        };
        node = parent;
    }
}

fn empty_node(parent: Option<usize>) -> RawNode {
    RawNode {
        parent,
        tag: None,
        text: None,
        key: None,
        role: None,
        status: false,
        url: None,
        url_error: false,
    }
}

fn static_node(
    tree: &Tree,
    node: Handle,
    parent: Option<usize>,
    keys: &BTreeMap<Handle, String>,
    base: &Option<url::Url>,
    options: &Options,
) -> Option<RawNode> {
    match tree.node_type_id(node) {
        1 => static_element(tree, node, parent, keys, base, options),
        3 | 4 => static_text(tree, node, parent),
        _ => None,
    }
}

fn static_status(tree: &Tree, node: Handle, role: Option<&str>) -> bool {
    role.is_some_and(|role| {
        ["status", "alert", "log", "marquee", "timer", "progressbar"].contains(&role)
    }) || tree
        .get_attribute(node, "aria-live")
        .is_some_and(|live| live != "off")
}

fn static_element(
    tree: &Tree,
    node: Handle,
    parent: Option<usize>,
    keys: &BTreeMap<Handle, String>,
    base: &Option<url::Url>,
    options: &Options,
) -> Option<RawNode> {
    let tag = tree.tag_name(node)?;
    if ["HEAD", "SCRIPT", "STYLE", "TEMPLATE", "NOSCRIPT"]
        .contains(&tag.to_ascii_uppercase().as_str())
        || pruned(tree, node)
    {
        return None;
    }
    let mut record = empty_node(parent);
    if turbo_surf_view::is_visible(tree, node) {
        record.key = keys.get(&node).cloned();
        record.role = tree.get_attribute(node, "role").map(str::to_owned);
        record.status = static_status(tree, node, record.role.as_deref());
    }
    if options.include_urls && ["A", "AREA", "a"].contains(&tag.as_str()) {
        if let Some(href) = tree.get_attribute(node, "href") {
            record.url = base
                .as_ref()
                .and_then(|base| base.join(href).ok())
                .map(|url| url.to_string());
            record.url_error = record.url.is_none();
        }
    }
    record.tag = Some(tag);
    Some(record)
}

fn static_text(tree: &Tree, node: Handle, parent: Option<usize>) -> Option<RawNode> {
    if tree
        .parent(node)
        .is_some_and(|parent| !turbo_surf_view::is_visible(tree, parent))
    {
        return None;
    }
    let text = tree
        .node_value_borrowed(node)?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if text.is_empty() {
        return None;
    }
    let mut record = empty_node(parent);
    record.text = Some(text);
    Some(record)
}

pub(super) fn schemas(list: &mut [Value]) {
    for tool in list.iter_mut().filter(|tool| tool["name"] == "snapshot") {
        tool["inputSchema"]["properties"].as_object_mut().expect("snapshot properties").extend(json!({
            "compact":{"type":"boolean","default":false},"depth":{"type":"integer","minimum":0,"maximum":64,"default":64},
            "selector":{"type":"string","minLength":1,"maxLength":4096},"include_urls":{"type":"boolean","default":false}
        }).as_object().unwrap().clone());
        tool["description"]=json!(format!("{} Shaping flags return a bounded structural tree with scoped control refs; compact keeps text/status/controls and their ancestors, depth counts each selected root as zero, selector includes every match, and include_urls adds resolved link URLs.",tool["description"].as_str().unwrap()));
    }
}

#[cfg(test)]
#[path = "snapshot_shape_tests.rs"]
mod tests;
