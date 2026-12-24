//! One bounded synchronous semantic capture over owned physical documents.
use super::*;
use input_documents::DocumentHandle;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::{Duration, Instant};
use turbo_dom_browser_env::host_internals as host;

#[derive(Debug)]
pub struct McpFrameShapeDocument {
    pub document: DocumentHandle,
    /// Actual embedding source in the parent native document, as a decimal ID.
    pub embedding_source: Option<String>,
    pub shape: Value,
}
#[derive(Debug)]
pub struct McpFrameShapeCapture {
    pub documents: Vec<McpFrameShapeDocument>,
    pub source_truncated: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Limits {
    nodes: usize,
    units: usize,
    controls: usize,
    bytes: usize,
    depth: usize,
}
fn bound(options: &Value, name: &str, default: usize, maximum: usize) -> Result<usize, String> {
    let value = match options.get(name) {
        None => default,
        Some(value) => value
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .ok_or_else(|| format!("{name} must be a non-negative integer"))?,
    };
    if value > maximum {
        return Err(format!("{name} exceeds {maximum}"));
    }
    Ok(value)
}
impl Limits {
    fn parse(options: &Value) -> Result<Self, String> {
        if !options.is_object() {
            return Err("Frame snapshot options must be an object".into());
        }
        Ok(Self {
            nodes: bound(options, "source_max_nodes", 4096, 4096)?,
            units: bound(options, "source_max_units", 65536, 65536)?,
            controls: bound(options, "source_max_controls", 1024, 1024)?,
            bytes: bound(
                options,
                "source_max_bytes",
                16 * 1024 * 1024,
                16 * 1024 * 1024,
            )?,
            depth: bound(options, "frame_depth", 4, 4)?,
        })
    }
    fn options(self, options: &Value, selected: bool) -> Value {
        let mut result = options.clone();
        result["source_max_nodes"] = serde_json::json!(self.nodes);
        result["source_max_units"] = serde_json::json!(self.units);
        result["source_max_controls"] = serde_json::json!(self.controls);
        if !selected || result.get("selector").is_none() {
            result["selector"] = Value::Null;
        }
        result
    }
    fn charge(&mut self, shape: &Value, bytes: usize) -> Result<(), String> {
        let nodes = counter(shape, "visited_nodes")?;
        let units = counter(shape, "source_units")?;
        let controls = counter(shape, "source_controls")?;
        let emitted_nodes = shape["nodes"]
            .as_array()
            .ok_or("Invalid native frame shape nodes")?
            .len();
        let emitted_controls = shape["controls"]
            .as_array()
            .ok_or("Invalid native frame shape controls")?
            .len();
        if nodes > self.nodes
            || units > self.units
            || controls > self.controls
            || bytes > self.bytes
            || emitted_nodes > nodes
            || emitted_controls != controls
        {
            return Err("Native frame shape exceeded its shared source budget".into());
        }
        self.nodes -= nodes;
        self.units -= units;
        self.controls -= controls;
        self.bytes -= bytes;
        Ok(())
    }
}
fn counter(shape: &Value, name: &str) -> Result<usize, String> {
    shape[name]
        .as_u64()
        .and_then(|value| usize::try_from(value).ok())
        .ok_or_else(|| format!("Invalid native frame shape {name}"))
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Edge {
    token: u64,
    parent: Option<u64>,
}
fn topology_indices(edges: &[Edge], selected: u64) -> Result<BTreeMap<u64, usize>, String> {
    if edges.is_empty() || edges.len() > 1024 {
        return Err("Frame snapshot tree exceeds its frame budget".into());
    }
    let indices: BTreeMap<_, _> = edges
        .iter()
        .enumerate()
        .map(|(index, edge)| (edge.token, index))
        .collect();
    if indices.len() != edges.len() || !indices.contains_key(&selected) {
        return Err("Frame snapshot document identity is invalid or stale".into());
    }
    if edges.iter().filter(|edge| edge.parent.is_none()).count() != 1
        || edges.iter().any(|edge| {
            edge.parent
                .is_some_and(|parent| !indices.contains_key(&parent))
        })
    {
        return Err("Frame snapshot tree has invalid parent metadata".into());
    }
    validate_ancestry(edges, &indices)?;
    Ok(indices)
}
fn validate_ancestry(edges: &[Edge], indices: &BTreeMap<u64, usize>) -> Result<(), String> {
    for edge in edges {
        let mut ancestors = BTreeSet::new();
        let mut current = Some(edge.token);
        while let Some(token) = current {
            if !ancestors.insert(token) || ancestors.len() > 64 {
                return Err("Frame snapshot tree is cyclic or too deep".into());
            }
            current = edges[indices[&token]].parent;
        }
    }
    Ok(())
}
fn plan(edges: &[Edge], selected: u64, depth: usize) -> Result<(Vec<usize>, bool), String> {
    let indices = topology_indices(edges, selected)?;
    let mut queue = VecDeque::from([(selected, 0)]);
    let mut result = Vec::new();
    let mut truncated = false;
    while let Some((token, level)) = queue.pop_front() {
        if result.len() == 64 {
            truncated = true;
            break;
        }
        result.push(indices[&token]);
        let mut children: Vec<_> = edges
            .iter()
            .filter(|edge| edge.parent == Some(token))
            .map(|edge| edge.token)
            .collect();
        children.sort_unstable();
        if level == depth {
            truncated |= !children.is_empty();
        } else {
            queue.extend(children.into_iter().map(|token| (token, level + 1)));
        }
    }
    Ok((result, truncated))
}
fn embedding_captured(
    parent: Option<u64>,
    source: Option<&str>,
    captured: &BTreeMap<u64, BTreeSet<String>>,
) -> bool {
    match (parent, source) {
        (Some(parent), Some(source)) => captured
            .get(&parent)
            .is_some_and(|nodes| nodes.contains(source)),
        _ => false,
    }
}

#[derive(Debug, PartialEq)]
struct DocumentStamp {
    token: u64,
    generation: u64,
    parent: Option<u64>,
    embedding: Option<String>,
    origin: Option<String>,
    url: Option<String>,
    version: u64,
}
#[derive(Debug, PartialEq)]
struct Stamp {
    documents: Vec<DocumentStamp>,
    styles: host::StyleRevisions,
    emulation: Value,
}
fn stamp(
    rt: &mut JsRuntime,
    documents: &[DocumentHandle],
    deadline: Instant,
) -> Result<Stamp, String> {
    let mut records = Vec::with_capacity(documents.len());
    for document in documents {
        check_budget(rt, deadline)?;
        input_documents::snapshot_context_count(rt)?;
        let selected = input_documents::resolve(rt, document)?;
        deno_core::scope!(scope, rt);
        let context = v8::Local::new(scope, selected);
        let object = context
            .get_slot::<ActiveDocument>()
            .and_then(|active| active.0.to_local(scope))
            .ok_or("Frame snapshot document is unavailable")?;
        let _owner = host::enter_document_of(scope, object);
        let version =
            host::with_tree(|tree| tree.version).ok_or("Frame snapshot document is unavailable")?;
        records.push(DocumentStamp {
            token: document.token(),
            generation: document.generation(),
            parent: document.parent_token(),
            embedding: document.embedding_source_id().map(str::to_owned),
            origin: document.origin().map(str::to_owned),
            url: document.url().map(str::to_owned),
            version,
        });
    }
    check_budget(rt, deadline)?;
    records.sort_by_key(|record| record.token);
    let emulation = rt
        .op_state()
        .borrow()
        .borrow::<BrowserStorage>()
        .with_emulation(|emulation| serde_json::to_value(emulation))
        .map_err(|error| error.to_string())?;
    Ok(Stamp {
        documents: records,
        styles: host::style_revisions(),
        emulation,
    })
}
fn check_budget(rt: &mut JsRuntime, deadline: Instant) -> Result<(), String> {
    if host_cancel::canceled(&host_cancel::signal(rt.v8_isolate())) {
        return Err("Frame snapshot capture canceled".into());
    }
    if Instant::now() >= deadline || Watchdog::has_exceeded(rt.v8_isolate()) {
        return Err("Frame snapshot capture exceeded its execution budget".into());
    }
    Ok(())
}
struct FramePass<'a> {
    selected: u64,
    options: &'a Value,
    remaining: Limits,
    deadline: Instant,
}
impl FramePass<'_> {
    fn shape(
        &mut self,
        rt: &mut JsRuntime,
        document: &DocumentHandle,
    ) -> Result<Option<Value>, String> {
        let source = format!(
            "return __tsNs.mcp.shape({});",
            self.remaining
                .options(self.options, document.token() == self.selected)
        );
        let value = super::document_reads::execute_collection(rt, document, &source)?;
        let encoded = super::document_reads::result(rt, document, value)?;
        if encoded.len() > self.remaining.bytes {
            return Ok(None);
        }
        let shape: Value = serde_json::from_str(&encoded)
            .map_err(|error| format!("Invalid native frame shape: {error}"))?;
        self.remaining.charge(&shape, encoded.len())?;
        Ok(Some(shape))
    }
    fn run(
        mut self,
        rt: &mut JsRuntime,
        documents: &[DocumentHandle],
        indices: Vec<usize>,
        mut truncated: bool,
    ) -> Result<McpFrameShapeCapture, String> {
        let mut captured = Vec::new();
        let mut sources = BTreeMap::new();
        for index in indices {
            check_budget(rt, self.deadline)?;
            let document = &documents[index];
            if document.token() != self.selected
                && !embedding_captured(
                    document.parent_token(),
                    document.embedding_source_id(),
                    &sources,
                )
            {
                continue;
            }
            if self.remaining.nodes == 0 || self.remaining.bytes == 0 {
                truncated = true;
                break;
            }
            let Some(shape) = self.shape(rt, document)? else {
                truncated = true;
                break;
            };
            truncated |= shape["source_truncated"]
                .as_bool()
                .ok_or("Invalid native frame shape truncation")?;
            let emitted = shape["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|node| node["source_node"].as_str().map(str::to_owned))
                .collect();
            sources.insert(document.token(), emitted);
            captured.push(McpFrameShapeDocument {
                document: document.clone(),
                embedding_source: document.embedding_source_id().map(str::to_owned),
                shape,
            });
        }
        Ok(McpFrameShapeCapture {
            documents: captured,
            source_truncated: truncated,
        })
    }
}
fn prepare_styles(
    rt: &mut JsRuntime,
    documents: &[DocumentHandle],
    indices: &[usize],
    deadline: Instant,
) -> Result<(), String> {
    for index in indices {
        check_budget(rt, deadline)?;
        // Materialize lazy CSS/media read caches before freezing their revisions.
        document_reads::execute_collection(
            rt,
            &documents[*index],
            "return __tsNs.mcp.prepareShape();",
        )?;
    }
    check_budget(rt, deadline)
}
fn collect(
    rt: &mut JsRuntime,
    selected: &DocumentHandle,
    options: &Value,
    remaining: Limits,
    deadline: Instant,
) -> Result<McpFrameShapeCapture, String> {
    check_budget(rt, deadline)?;
    input_documents::snapshot_context_count(rt)?;
    input_documents::resolve(rt, selected)?;
    let documents = input_documents::snapshot_documents(rt, selected.page_id(), &mut |rt| {
        check_budget(rt, deadline)
    })?;
    let edges: Vec<_> = documents
        .iter()
        .map(|document| Edge {
            token: document.token(),
            parent: document.parent_token(),
        })
        .collect();
    let (indices, truncated) = plan(&edges, selected.token(), remaining.depth)?;
    if remaining.nodes > 0 && remaining.bytes > 0 {
        prepare_styles(rt, &documents, &indices, deadline)?;
    }
    let before = stamp(rt, &documents, deadline)?;
    let capture = FramePass {
        selected: selected.token(),
        options,
        remaining,
        deadline,
    }
    .run(rt, &documents, indices, truncated)?;
    let current = input_documents::snapshot_documents(rt, selected.page_id(), &mut |rt| {
        check_budget(rt, deadline)
    })?;
    let after = stamp(rt, &current, deadline)?;
    if before != after {
        return Err(format!("Frame snapshot capture changed before commit (documents={}, styles={}, emulation={}; versions={:?}->{:?}; style_epochs={:?}->{:?})", before.documents != after.documents, before.styles != after.styles, before.emulation != after.emulation, before.documents.iter().map(|doc|doc.version).take(8).collect::<Vec<_>>(),after.documents.iter().map(|doc|doc.version).take(8).collect::<Vec<_>>(), before.styles, after.styles));
    }
    check_budget(rt, deadline)?;
    Ok(capture)
}

impl PageSession {
    /// Capture selected-frame semantic trees without guest tasks or per-frame budget resets.
    pub fn collect_mcp_frame_shapes(
        &mut self,
        selected: &DocumentHandle,
        options: &Value,
    ) -> Result<McpFrameShapeCapture, String> {
        let limits = Limits::parse(options)?;
        let _activation = self.rt.activation_key().enter();
        let deadline = Instant::now()
            .checked_add(Duration::from_millis(self.budget_ms))
            .ok_or("Frame snapshot deadline exceeds the monotonic clock")?;
        let watchdog = Watchdog::until(self.rt.v8_isolate(), deadline);
        let value = collect(&mut self.rt, selected, options, limits, deadline);
        let exceeded = watchdog.exceeded.load(std::sync::atomic::Ordering::Relaxed);
        drop(watchdog);
        self.rt.v8_isolate().cancel_terminate_execution();
        auxiliary_navigation::retire_interrupted_frames(&mut self.rt);
        if exceeded {
            return Err("Frame snapshot capture exceeded its execution budget".into());
        }
        check_budget(&mut self.rt, deadline)?;
        value
    }
}
#[cfg(test)]
#[path = "frame_snapshots_tests.rs"]
mod tests;
