//! Bounded structural snapshots retain the existing document-scoped action refs.
use crate::retained::{LiveCommand, ReadCommand};
use crate::snapshot_views::{
    Control, Options as ViewOptions, Scope, ScopedControl, Snapshot, SnapshotStore,
};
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
    inline_frames: bool,
    frame_depth: usize,
    #[serde(skip)]
    max_controls: usize,
    #[serde(skip)]
    max_bytes: usize,
}

pub(super) fn handles(args: &Value) -> bool {
    [
        "compact",
        "depth",
        "selector",
        "include_urls",
        "frame_depth",
    ]
    .iter()
    .any(|key| args.get(key).is_some())
        || args
            .get("inline_frames")
            .is_some_and(|value| value != &Value::Bool(false))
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

fn forms_only(args: &Value) -> Result<bool, String> {
    match args.get("view") {
        None => Ok(false),
        Some(value) => match value.as_str() {
            Some("interactive") => Ok(false),
            Some("forms") => Ok(true),
            _ => Err("snapshot view must be 'interactive' or 'forms'".into()),
        },
    }
}

fn selector(args: &Value) -> Result<Option<String>, String> {
    match args.get("selector") {
        None => Ok(None),
        Some(value) => {
            let selector = value.as_str().ok_or("selector must be a string")?;
            if selector.is_empty() || selector.len() > 4096 {
                return Err("selector must contain 1 to 4096 bytes".into());
            }
            Ok(Some(selector.into()))
        }
    }
}

fn options(args: &Value) -> Result<Options, String> {
    let forms_only = forms_only(args)?;
    let selector = selector(args)?;
    let result = Options {
        compact: boolean(args, "compact")?,
        depth: integer(args, "depth", 64)?,
        selector,
        include_urls: boolean(args, "include_urls")?,
        forms_only,
        inline_frames: match args.get("inline_frames") {
            None => true,
            Some(value) => value.as_bool().ok_or("inline_frames must be a boolean")?,
        },
        frame_depth: integer(args, "frame_depth", 4)?,
        max_controls: integer(args, "max_controls", 100)?,
        max_bytes: integer(args, "max_bytes", 32768)?,
    };
    if result.depth > 64 {
        return Err("depth must be between 0 and 64".into());
    }
    if result.frame_depth > 4 {
        return Err("frame_depth must be between 0 and 4".into());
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
    #[serde(default)]
    source_node: Option<String>,
    #[serde(skip)]
    scope: Option<Scope>,
    tag: Option<String>,
    text: Option<String>,
    key: Option<String>,
    role: Option<String>,
    status: bool,
    url: Option<String>,
    url_error: bool,
}

#[derive(Debug, Deserialize)]
struct RawCapture {
    controls: Vec<Control>,
    nodes: Vec<RawNode>,
    #[serde(skip)]
    source_nodes: Vec<Handle>,
    #[serde(skip)]
    scoped_controls: Option<Vec<ScopedControl>>,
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

fn node_key(node: &RawNode, root: &Scope) -> Option<(Scope, String)> {
    node.key
        .as_ref()
        .map(|key| (node.scope.as_ref().unwrap_or(root).clone(), key.clone()))
}

fn control_keys(raw: &RawCapture, selected: &[usize], root: &Scope) -> BTreeSet<(Scope, String)> {
    selected
        .iter()
        .filter_map(|&index| node_key(&raw.nodes[index], root))
        .collect()
}

fn capture_controls(raw: &RawCapture, root: &Scope) -> Vec<ScopedControl> {
    raw.scoped_controls.clone().unwrap_or_else(|| {
        raw.controls
            .iter()
            .map(|control| ScopedControl {
                scope: root.clone(),
                control: control.clone(),
            })
            .collect()
    })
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
    let keys = control_keys(raw, selected, &snapshot.scope);
    let mut snapshot = snapshot;
    snapshot.controls.retain(|entry| {
        keys.contains(&(
            entry.scope.as_ref().unwrap_or(&snapshot.scope).clone(),
            entry.control.key.clone(),
        ))
    });
    let references: BTreeMap<_, _> = snapshot
        .controls
        .iter()
        .map(|entry| {
            (
                (
                    entry.scope.as_ref().unwrap_or(&snapshot.scope).clone(),
                    entry.control.key.clone(),
                ),
                entry.reference.clone(),
            )
        })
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
            reference: node_key(source, &snapshot.scope)
                .and_then(|key| references.get(&key).cloned()),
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
    mut snapshot: Snapshot,
    raw: &RawCapture,
    options: &Options,
    depths: &[usize],
) -> Result<Shaped, String> {
    snapshot.truncated |= !options.inline_frames && snapshot.scope.frame.is_some();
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
    commit_capture(&mut session.snapshots, scope, raw, &options)
}

fn commit_capture(
    store: &mut SnapshotStore,
    scope: Scope,
    raw: RawCapture,
    options: &Options,
) -> Result<Value, String> {
    let depth = depths(&raw.nodes)?;
    let all: Vec<_> = (0..raw.nodes.len()).collect();
    let all_keys = control_keys(&raw, &all, &scope);
    let eligible = control_keys(&raw, &kept_nodes(&raw, options, &depth), &scope);
    let controls: Vec<_> = capture_controls(&raw, &scope)
        .into_iter()
        .filter(|row| eligible.contains(&(row.scope.clone(), row.control.key.clone())))
        .collect();
    let mut shaped = None;
    store.capture_scoped_transform(
        scope,
        &raw.url,
        &raw.title,
        &controls,
        options.view(Some(all_keys.len())),
        |snapshot| {
            let result = bounded(snapshot, &raw, options, &depth)?;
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
    let captured = session
        .live_command(
            args,
            LiveCommand::NativeRead(ReadCommand::ShapeSnapshot(json!(options))),
        )
        .await?;
    let scope: Scope = serde_json::from_value(captured["scope"].clone())
        .map_err(|error| format!("Invalid live snapshot scope: {error}"))?;
    let raw = if captured.get("documents").is_some() {
        merge_frames(&scope, &captured, options)?
    } else {
        parse_raw(captured["shape"].clone())?
    };
    Ok((scope, raw))
}

fn parse_raw(shape: Value) -> Result<RawCapture, String> {
    let controls = crate::snapshot_hints::from_live(shape["controls"].clone())?;
    let mut raw: RawCapture = serde_json::from_value(shape)
        .map_err(|error| format!("Invalid live shaped snapshot: {error}"))?;
    raw.controls = controls;
    depths(&raw.nodes)?;
    if raw.visited_nodes > MAX_NODES {
        return Err("Snapshot source exceeds 4096 visited nodes".into());
    }
    for node in &mut raw.nodes {
        if let Some(text) = &mut node.text {
            *text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        }
    }
    Ok(raw)
}

struct FrameRaw {
    scope: Scope,
    parent: Option<usize>,
    embedding: Option<String>,
    raw: RawCapture,
}

fn frame_documents(root: &Scope, captured: &Value) -> Result<Vec<FrameRaw>, String> {
    let rows = captured["documents"]
        .as_array()
        .ok_or("Invalid snapshot frame documents")?;
    if rows.is_empty() || rows.len() > 64 {
        return Err("Snapshot frame capture requires 1 to 64 documents".into());
    }
    let mut documents: Vec<FrameRaw> = Vec::new();
    let mut scopes = BTreeMap::new();
    for row in rows {
        let scope: Scope = serde_json::from_value(row["scope"].clone())
            .map_err(|_| "Invalid snapshot frame scope")?;
        if scope.target != root.target || scopes.contains_key(&scope) {
            return Err("Invalid or duplicate snapshot frame owner".into());
        }
        let parent_scope: Option<Scope> = serde_json::from_value(row["parent_scope"].clone())
            .map_err(|_| "Invalid snapshot parent scope")?;
        let parent = parent_scope
            .as_ref()
            .map(|scope| {
                scopes
                    .get(scope)
                    .copied()
                    .ok_or("Snapshot frames must follow their physical parent")
            })
            .transpose()?;
        let embedding: Option<String> = serde_json::from_value(row["embedding_node"].clone())
            .map_err(|_| "Invalid snapshot embedding node")?;
        validate_frame_join(
            root,
            &scope,
            parent,
            embedding.as_deref(),
            documents.is_empty(),
        )?;
        scopes.insert(scope.clone(), documents.len());
        documents.push(FrameRaw {
            scope,
            parent,
            embedding,
            raw: parse_raw(row["shape"].clone())?,
        });
    }
    Ok(documents)
}

fn validate_frame_join(
    root: &Scope,
    scope: &Scope,
    parent: Option<usize>,
    embedding: Option<&str>,
    first: bool,
) -> Result<(), String> {
    if first {
        if scope != root || parent.is_some() || embedding.is_some() {
            return Err("Invalid snapshot root document".into());
        }
    } else if parent.is_none()
        || embedding
            .and_then(|value| value.parse::<u64>().ok())
            .is_none()
    {
        return Err("Snapshot child requires its physical embedding node".into());
    }
    Ok(())
}

fn content_frames(documents: &[FrameRaw], depths: &[usize], max_depth: usize) -> Vec<bool> {
    let mut content: Vec<_> = documents
        .iter()
        .enumerate()
        .map(|(index, document)| {
            depths[index] <= max_depth
                && document.raw.nodes.iter().any(|node| {
                    node.text.as_ref().is_some_and(|text| !text.is_empty())
                        || node.key.is_some()
                        || node.status
                        || node.role.as_ref().is_some_and(|role| !role.is_empty())
                        || node.url.is_some()
                })
        })
        .collect();
    for index in (1..documents.len()).rev() {
        let document = &documents[index];
        let parent = document.parent.expect("validated child parent");
        let embedded = documents[parent]
            .raw
            .nodes
            .iter()
            .any(|node| node.source_node == document.embedding);
        content[parent] |= content[index] && embedded;
    }
    content
}

type FrameJoinMap = BTreeMap<(usize, String), usize>;

/// Join children to their parent embedding node, but only within `max_depth`.
/// The `depth_capped` flag tells the caller whether any frame was dropped by
/// the depth cap so merge_frames can mark the resulting capture as truncated.
fn frame_joins(documents: &[FrameRaw], max_depth: usize) -> Result<(FrameJoinMap, bool), String> {
    let mut joins = BTreeMap::new();
    let mut depths = vec![0; documents.len()];
    for (index, document) in documents.iter().enumerate().skip(1) {
        depths[index] = depths[document.parent.expect("validated child parent")] + 1;
    }
    let content = content_frames(documents, &depths, max_depth);
    let mut depth_capped = false;
    for (index, document) in documents.iter().enumerate().skip(1) {
        let parent = document.parent.expect("validated child parent");
        if !content[index] || depths[index] > max_depth {
            // The frame was present but deeper than the requested depth cap;
            // record the truncation so the caller can surface it honestly.
            if depths[index] > max_depth {
                depth_capped = true;
            }
            continue;
        }
        let embedding = document
            .embedding
            .clone()
            .expect("validated child embedding");
        if !documents[parent]
            .raw
            .nodes
            .iter()
            .any(|node| node.source_node.as_ref() == Some(&embedding))
        {
            continue;
        }
        if joins.insert((parent, embedding), index).is_some() {
            return Err("Snapshot frames share an embedding node".into());
        }
    }
    Ok((joins, depth_capped))
}

fn local_children(raw: &RawCapture) -> (Vec<usize>, Vec<Vec<usize>>) {
    let mut roots = Vec::new();
    let mut children = vec![Vec::new(); raw.nodes.len()];
    for (index, node) in raw.nodes.iter().enumerate() {
        if let Some(parent) = node.parent {
            children[parent].push(index);
        } else {
            roots.push(index);
        }
    }
    (roots, children)
}

fn source_units(node: &RawNode) -> usize {
    [
        &node.source_node,
        &node.tag,
        &node.text,
        &node.key,
        &node.role,
        &node.url,
    ]
    .iter()
    .filter_map(|field| field.as_ref())
    .map(|value| value.encode_utf16().count())
    .sum()
}

fn frame_controls(documents: &[FrameRaw]) -> Result<BTreeMap<(Scope, String), Control>, String> {
    let mut result = BTreeMap::new();
    for document in documents {
        for control in &document.raw.controls {
            if result
                .insert(
                    (document.scope.clone(), control.key.clone()),
                    control.clone(),
                )
                .is_some()
            {
                return Err("Snapshot document controls have duplicate identity keys".into());
            }
        }
    }
    if result.len() > 1024 {
        return Err("Snapshot source exceeds 1024 controls".into());
    }
    Ok(result)
}

fn merge_frames(root: &Scope, captured: &Value, options: &Options) -> Result<RawCapture, String> {
    let documents = frame_documents(root, captured)?;
    let (joins, depth_capped) = frame_joins(&documents, options.frame_depth)?;
    let available = frame_controls(&documents)?;
    let visited_nodes: usize = documents
        .iter()
        .map(|document| document.raw.visited_nodes)
        .sum();
    if visited_nodes > MAX_NODES {
        return Err("Snapshot source exceeds 4096 visited nodes".into());
    }
    let edges: Vec<_> = documents
        .iter()
        .map(|document| local_children(&document.raw))
        .collect();
    let mut stack: Vec<_> = edges[0]
        .0
        .iter()
        .rev()
        .map(|&node| (0, node, None))
        .collect();
    let mut nodes = Vec::new();
    let mut units = 0;
    // An iframe node whose embedding has no joined child document means the
    // native cap ended before that frame was walked into — report that as a
    // truncation even when the native layer didn't flag it (e.g. the cap was
    // reached silently or the pending child was not yet admitted).
    let dangling_iframe = documents.iter().enumerate().any(|(index, document)| {
        document.raw.nodes.iter().any(|node| {
            node.tag.as_deref().map(str::to_ascii_uppercase).as_deref() == Some("IFRAME")
                && node
                    .source_node
                    .as_ref()
                    .is_some_and(|source| !joins.contains_key(&(index, source.clone())))
        })
    });
    let mut truncated = captured["source_truncated"]
        .as_bool()
        .ok_or("Invalid snapshot truncation state")?
        || depth_capped
        || dangling_iframe;
    while let Some((document, local, parent)) = stack.pop() {
        let mut node = documents[document].raw.nodes[local].clone();
        let cost = source_units(&node);
        if nodes.len() == MAX_NODES || cost > MAX_UNITS - units {
            truncated = true;
            break;
        }
        units += cost;
        node.parent = parent;
        node.scope = Some(documents[document].scope.clone());
        let current = nodes.len();
        let child = node
            .source_node
            .as_ref()
            .and_then(|source| joins.get(&(document, source.clone())));
        nodes.push(node);
        if let Some(&child) = child {
            stack.extend(
                edges[child]
                    .0
                    .iter()
                    .rev()
                    .map(|&node| (child, node, Some(current))),
            );
        }
        stack.extend(
            edges[document].1[local]
                .iter()
                .rev()
                .map(|&node| (document, node, Some(current))),
        );
    }
    let mut seen = BTreeSet::new();
    let controls = nodes
        .iter()
        .filter_map(|node| node_key(node, root))
        .filter(|key| seen.insert(key.clone()))
        .filter_map(|identity| {
            available.get(&identity).map(|control| ScopedControl {
                scope: identity.0,
                control: control.clone(),
            })
        })
        .collect();
    Ok(RawCapture {
        controls: Vec::new(),
        nodes,
        source_nodes: Vec::new(),
        scoped_controls: Some(controls),
        url: documents[0].raw.url.clone(),
        title: documents[0].raw.title.clone(),
        matched_roots: documents[0].raw.matched_roots,
        source_truncated: truncated
            || documents
                .iter()
                .any(|document| document.raw.source_truncated),
        visited_nodes,
    })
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
        scoped_controls: None,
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
        source_node: None,
        scope: None,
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
            "selector":{"type":"string","minLength":1,"maxLength":4096},"include_urls":{"type":"boolean","default":false},
            "inline_frames":{"type":"boolean","default":true},"frame_depth":{"type":"integer","minimum":0,"maximum":4,"default":4}
        }).as_object().unwrap().clone());
        tool["description"]=json!(format!("{} Shaping flags return a bounded structural tree with scoped control refs; compact keeps text/status/controls and their ancestors, depth counts each selected root as zero, selector includes every match, and include_urls adds resolved link URLs.",tool["description"].as_str().unwrap()));
    }
}

#[cfg(test)]
#[path = "snapshot_shape_tests.rs"]
mod tests;
