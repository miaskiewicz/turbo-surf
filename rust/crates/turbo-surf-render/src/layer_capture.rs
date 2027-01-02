//! Owned native layer evidence from one coherent frame transaction.
use super::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use turbo_dom_browser_env::host_internals as host;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerDetail {
    Structural,
    #[default]
    Geometry,
    Content,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerCoordinateSpace {
    FrameViewport,
    #[default]
    RootViewport,
    RootDocument,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerPoint {
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub coordinate_space: LayerCoordinateSpace,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LayerCaptureOptions {
    pub include_descendant_frames: bool,
    pub detail: LayerDetail,
    pub max_items: usize,
    pub max_content_units: usize,
    pub max_bytes: usize,
    pub point: Option<LayerPoint>,
}
impl Default for LayerCaptureOptions {
    fn default() -> Self {
        Self {
            include_descendant_frames: true,
            detail: LayerDetail::Geometry,
            max_items: 2048,
            max_content_units: 16384,
            max_bytes: 4 * 1024 * 1024,
            point: None,
        }
    }
}
impl LayerCaptureOptions {
    pub fn validate(&self) -> Result<(), String> {
        for (name, value) in [("max_items", self.max_items), ("max_bytes", self.max_bytes)] {
            if value == 0 {
                return Err(format!("{name} must be at least 1"));
            }
        }
        for (name, value, max) in [
            ("max_items", self.max_items, 10000),
            ("max_content_units", self.max_content_units, 65536),
            ("max_bytes", self.max_bytes, 16 * 1024 * 1024),
        ] {
            if value > max {
                return Err(format!("{name} exceeds {max}"));
            }
        }
        if self
            .point
            .as_ref()
            .is_some_and(|p| !p.x.is_finite() || !p.y.is_finite())
        {
            return Err("layer point must be finite".into());
        }
        Ok(())
    }
}
pub(crate) type Matrix = [f64; 6];
pub(super) const IDENTITY: Matrix = [1., 0., 0., 1., 0., 0.];
pub(crate) fn map(m: Matrix, p: [f64; 2]) -> [f64; 2] {
    [
        m[0] * p[0] + m[2] * p[1] + m[4],
        m[1] * p[0] + m[3] * p[1] + m[5],
    ]
}
pub(super) fn compose(a: Matrix, b: Matrix) -> Matrix {
    [
        a[0] * b[0] + a[2] * b[1],
        a[1] * b[0] + a[3] * b[1],
        a[0] * b[2] + a[2] * b[3],
        a[1] * b[2] + a[3] * b[3],
        a[0] * b[4] + a[2] * b[5] + a[4],
        a[1] * b[4] + a[3] * b[5] + a[5],
    ]
}
fn inverse(m: Matrix) -> Result<Matrix, String> {
    let d = m[0] * m[3] - m[1] * m[2];
    if !d.is_finite() || d == 0. || m.iter().any(|v| !v.is_finite()) {
        return Err("Frame coordinate transform is singular or non-finite".into());
    }
    let a = [m[3] / d, -m[1] / d, -m[2] / d, m[0] / d, 0., 0.];
    let p = map(a, [-m[4], -m[5]]);
    Ok([a[0], a[1], a[2], a[3], p[0], p[1]])
}
fn check(rt: &mut JsRuntime, deadline: Instant) -> Result<(), String> {
    if host_cancel::canceled(&host_cancel::signal(rt.v8_isolate())) {
        return Err("Layer capture canceled".into());
    }
    if Instant::now() >= deadline || Watchdog::has_exceeded(rt.v8_isolate()) {
        return Err("Layer capture exceeded its execution budget".into());
    }
    Ok(())
}
fn selected_tokens(
    documents: &[DocumentHandle],
    selected: u64,
    descendants: bool,
) -> Result<BTreeSet<u64>, String> {
    let parents: BTreeMap<_, _> = documents
        .iter()
        .map(|d| (d.token(), d.parent_token()))
        .collect();
    if parents.len() != documents.len() || !parents.contains_key(&selected) {
        return Err("Layer frame identity is stale or ambiguous".into());
    }
    let mut result = BTreeSet::new();
    for document in documents {
        let mut current = Some(document.token());
        let mut seen = BTreeSet::new();
        while let Some(token) = current {
            if !seen.insert(token) || seen.len() > 64 {
                return Err("Layer frame tree is cyclic or too deep".into());
            }
            if token == selected && (descendants || token == document.token()) {
                result.insert(document.token());
            }
            current = *parents
                .get(&token)
                .ok_or("Layer frame parent is unavailable")?;
        }
    }
    if result.len() > 64 {
        return Err("Layer capture exceeds 64 frame documents".into());
    }
    Ok(result)
}
fn needed_tokens(documents: &[DocumentHandle], selected: &BTreeSet<u64>) -> BTreeSet<u64> {
    let mut result = selected.clone();
    for d in documents {
        if !selected.contains(&d.token()) {
            continue;
        }
        let mut current = d.parent_token();
        while let Some(token) = current {
            result.insert(token);
            current = documents
                .iter()
                .find(|d| d.token() == token)
                .and_then(DocumentHandle::parent_token);
        }
    }
    result
}
#[derive(PartialEq)]
struct DocumentStamp {
    token: u64,
    generation: u64,
    parent: Option<u64>,
    embedding: Option<String>,
    url: Option<String>,
    origin: Option<String>,
    version: u64,
    checkpoint: Option<host::DocumentCheckpoint>,
    layout: Value,
    top_layer: Option<host::NativeTopLayerMembership>,
}
#[derive(PartialEq)]
struct Stamp {
    documents: Vec<DocumentStamp>,
    styles: host::StyleRevisions,
    emulation: Value,
}
fn stamp(
    rt: &mut JsRuntime,
    documents: &[DocumentHandle],
    needed: &BTreeSet<u64>,
    deadline: Instant,
) -> Result<Stamp, String> {
    let mut records = Vec::new();
    for document in documents {
        check(rt, deadline)?;
        let selected = input_documents::resolve_layer(rt, document)?;
        deno_core::scope!(scope, rt);
        let context = v8::Local::new(scope, selected);
        let scope = &mut v8::ContextScope::new(scope, context);
        let object = context
            .get_slot::<ActiveDocument>()
            .and_then(|d| d.0.to_local(scope))
            .ok_or("Layer document is unavailable")?;
        let _owner = host::enter_document_of(scope, object);
        let version =
            host::with_tree(|tree| tree.version).ok_or("Layer native tree is unavailable")?;
        records.push(DocumentStamp {
            token: document.token(),
            generation: document.generation(),
            parent: document.parent_token(),
            embedding: document.embedding_source_id().map(str::to_owned),
            url: document.url().map(str::to_owned),
            origin: document.origin().map(str::to_owned),
            version,
            checkpoint: host::document_checkpoint(scope, object),
            top_layer: if needed.contains(&document.token()) {
                host::top_layer_membership(scope, object, 1024)
            } else {
                None
            },
            layout: if needed.contains(&document.token()) {
                crate::live_layout_backend::layer_capture::state(scope, object)?
            } else {
                Value::Null
            },
        });
    }
    records.sort_by_key(|d| d.token);
    let emulation = rt
        .op_state()
        .borrow()
        .borrow::<BrowserStorage>()
        .with_emulation(|value| serde_json::to_value(value))
        .map_err(|e| e.to_string())?;
    Ok(Stamp {
        documents: records,
        styles: host::style_revisions(),
        emulation,
    })
}
fn prepare(
    rt: &mut JsRuntime,
    documents: &[DocumentHandle],
    deadline: Instant,
) -> Result<(), String> {
    let mut nodes = 50000;
    let mut bytes = 2 * 1024 * 1024;
    for document in documents {
        check(rt, deadline)?;
        let selected = input_documents::resolve_layer(rt, document)?;
        deno_core::scope!(scope, rt);
        let context = v8::Local::new(scope, selected);
        let scope = &mut v8::ContextScope::new(scope, context);
        let object = context
            .get_slot::<ActiveDocument>()
            .and_then(|d| d.0.to_local(scope))
            .ok_or("Layer document is unavailable")?;
        crate::live_layout_backend::layer_capture::prepare(scope, object, &mut nodes, &mut bytes)?;
    }
    check(rt, deadline)
}
fn target_source(
    rt: &mut JsRuntime,
    document: &DocumentHandle,
    handle: Option<u32>,
) -> Result<Option<String>, String> {
    let Some(handle) = handle else {
        return Ok(None);
    };
    let value = document_reads::execute_collection(
        rt,
        document,
        &format!("return __tsNs.remoteNodeSourceId(__tsNs.remoteHandleGet({handle},window));"),
    )?;
    let encoded = document_reads::result(rt, document, value)?;
    let source: String =
        serde_json::from_str(&encoded).map_err(|e| format!("Invalid layer target source: {e}"))?;
    let source_id = source
        .parse::<u64>()
        .map_err(|_| "Invalid layer target source identity")?;
    let selected = input_documents::resolve_layer(rt, document)?;
    deno_core::scope!(scope, rt);
    let context = v8::Local::new(scope, selected);
    let object = context
        .get_slot::<ActiveDocument>()
        .and_then(|value| value.0.to_local(scope))
        .ok_or("Layer target document is unavailable")?;
    let physical = host::document_id_of(scope, object);
    if (source_id >> 32) != physical {
        return Err("stale layer target: node belongs to another physical document".into());
    }
    Ok(Some(source))
}
fn transforms(
    rt: &mut JsRuntime,
    documents: &[DocumentHandle],
    deadline: Instant,
) -> Result<BTreeMap<u64, Result<Matrix, String>>, String> {
    let mut result: BTreeMap<u64, Result<Matrix, String>> = BTreeMap::new();
    let mut pending: Vec<_> = documents.iter().collect();
    for _ in 0..=documents.len() {
        if pending.is_empty() {
            return Ok(result);
        }
        let mut next = Vec::new();
        for document in pending {
            check(rt, deadline)?;
            let Some(parent) = document.parent_token() else {
                result.insert(document.token(), Ok(IDENTITY));
                continue;
            };
            let Some(parent_matrix) = result.get(&parent) else {
                next.push(document);
                continue;
            };
            let parent_matrix = parent_matrix.clone();
            let selected = input_documents::resolve_layer(rt, document)?;
            deno_core::scope!(scope, rt);
            let context = v8::Local::new(scope, selected);
            let local = context
                .get_slot::<FrameHost>()
                .and_then(|h| h.0.to_local(scope))
                .ok_or_else(|| "Frame embedding is unavailable".to_owned())
                .and_then(|host| crate::live_layout_backend::frame_viewport_transform(scope, host));
            result.insert(
                document.token(),
                parent_matrix.and_then(|parent| {
                    local.and_then(|local| {
                        let combined = compose(parent, local);
                        if combined.iter().all(|value| value.is_finite()) {
                            Ok(combined)
                        } else {
                            Err("Frame transform composition is non-finite".into())
                        }
                    })
                }),
            );
        }
        pending = next;
    }
    Err("Layer frame transform graph is invalid".into())
}
fn root_scroll(stamp: &Stamp, documents: &[DocumentHandle]) -> Result<[f64; 2], String> {
    let root = documents
        .iter()
        .find(|d| d.is_main_frame())
        .ok_or("Layer root frame is unavailable")?;
    let layout = &stamp
        .documents
        .iter()
        .find(|d| d.token == root.token())
        .ok_or("Layer root stamp is unavailable")?
        .layout;
    serde_json::from_value(layout["viewport_scroll"].clone()).map_err(|e| e.to_string())
}
fn point_in_frame(
    point: &LayerPoint,
    matrix: Matrix,
    root_scroll: [f64; 2],
    selected: bool,
) -> Result<Option<[f64; 2]>, String> {
    let mut input = [point.x, point.y];
    match point.coordinate_space {
        LayerCoordinateSpace::FrameViewport if !selected => return Ok(None),
        LayerCoordinateSpace::FrameViewport => return Ok(Some(input)),
        LayerCoordinateSpace::RootDocument => {
            input[0] -= root_scroll[0];
            input[1] -= root_scroll[1];
        }
        LayerCoordinateSpace::RootViewport => {}
    }
    Ok(Some(map(inverse(matrix)?, input)))
}
fn access_classification(origin: Option<&str>, root_origin: Option<&str>) -> &'static str {
    match (origin, root_origin) {
        (Some(origin), Some(root)) if origin == root => "same_origin",
        (Some(_), Some(_)) => "cross_origin",
        _ => "unknown",
    }
}
#[cfg(test)]
type CaptureHook = fn(&mut JsRuntime, &DocumentHandle) -> Result<(), String>;
#[cfg(test)]
thread_local! { static CAPTURE_HOOK: std::cell::Cell<Option<CaptureHook>> = const { std::cell::Cell::new(None) }; }
struct Pass<'a> {
    options: &'a LayerCaptureOptions,
    snapshot: u64,
    root_scroll: [f64; 2],
    selected: u64,
    root_origin: Option<&'a str>,
    matrices: BTreeMap<u64, Result<Matrix, String>>,
    remaining: usize,
    units: usize,
    target: Option<&'a str>,
}
impl Pass<'_> {
    fn frame(&mut self, rt: &mut JsRuntime, document: &DocumentHandle) -> Result<Value, String> {
        let matrix = self
            .matrices
            .get(&document.token())
            .cloned()
            .ok_or("Layer frame transform missing")?;
        let context = input_documents::resolve_layer(rt, document)?;
        deno_core::scope!(scope, rt);
        let context = v8::Local::new(scope, context);
        let scope = &mut v8::ContextScope::new(scope, context);
        let object = context
            .get_slot::<ActiveDocument>()
            .and_then(|d| d.0.to_local(scope))
            .ok_or("Layer document is unavailable")?;
        let local = self
            .options
            .point
            .as_ref()
            .map(|p| {
                matrix.clone().and_then(|m| {
                    point_in_frame(p, m, self.root_scroll, document.token() == self.selected)
                })
            })
            .transpose();
        let point = match &local {
            Ok(Some(p)) => *p,
            _ => None,
        };
        let request = crate::live_layout_backend::layer_capture::CaptureRequest {
            frame: document.token(),
            snapshot: self.snapshot,
            options: self.options,
            point,
            target: if document.token() == self.selected {
                self.target
            } else {
                None
            },
        };
        let mut frame = crate::live_layout_backend::layer_capture::capture(
            scope,
            object,
            request,
            &mut self.remaining,
            &mut self.units,
        )?;
        frame["frame_id"] = json!(document.token().to_string());
        frame["parent_frame_id"] = json!(document.parent_token().map(|v| v.to_string()));
        frame["document_generation"] = json!(document.generation().to_string());
        frame["embedding_source_id"] = json!(document.embedding_source_id());
        frame["url"] = json!(document.url());
        frame["origin"] = json!(document.origin());
        frame["access"] = json!({"classification":access_classification(document.origin(), self.root_origin),"authority":"trusted_native_host","page_script_access":"unchanged"});
        frame["document_state"] = json!("current_committed_document");
        frame["status"] = json!("captured");
        frame["root_viewport_transform"] = json!(matrix.as_ref().ok());
        frame["coordinate_status"] = match &matrix {
            Ok(_) => json!({"status":"available","semantics":"child_viewport_to_root_viewport"}),
            Err(e) => json!({"status":"unavailable","reason":e}),
        };
        if let Err(reason) = local {
            frame["point"] = json!({"status":"unavailable","reason":reason});
        }
        if let Ok(matrix) = matrix {
            crate::live_layout_backend::layer_capture::project(
                &mut frame,
                matrix,
                self.root_scroll,
            )?;
        }
        Ok(frame)
    }
    fn ancestor(&self, document: &DocumentHandle) -> Value {
        json!({"frame_id":document.token().to_string(),"parent_frame_id":document.parent_token().map(|v|v.to_string()),"document_generation":document.generation().to_string(),"embedding_source_id":document.embedding_source_id(),"status":"ancestor_metadata","url":document.url(),"origin":document.origin(),"access":{"classification":access_classification(document.origin(),self.root_origin),"authority":"trusted_native_host","page_script_access":"unchanged"},"root_viewport_transform":self.matrices.get(&document.token()).and_then(|v|v.as_ref().ok())})
    }
}
fn target_fragments(frames: &[Value], selected: u64, target: Option<&str>) -> Vec<String> {
    let Some(target) = target else {
        return Vec::new();
    };
    let selected_id = selected.to_string();
    frames
        .iter()
        .find(|frame| frame["frame_id"].as_str() == Some(selected_id.as_str()))
        .and_then(|frame| frame["layers"]["items"].as_array())
        .into_iter()
        .flatten()
        .filter(|item| item["source_id"] == target)
        .filter_map(|item| item["fragment_id"].as_str().map(str::to_owned))
        .collect()
}
struct CollectionPlan {
    documents: Vec<DocumentHandle>,
    tokens: BTreeSet<u64>,
    needed: BTreeSet<u64>,
    needed_documents: Vec<DocumentHandle>,
    before: Stamp,
}
fn collection_plan(
    rt: &mut JsRuntime,
    selected: &DocumentHandle,
    options: &LayerCaptureOptions,
    deadline: Instant,
) -> Result<CollectionPlan, String> {
    check(rt, deadline)?;
    input_documents::resolve_layer(rt, selected)?;
    let documents = input_documents::snapshot_layer_documents(rt, selected.page_id(), &mut |rt| {
        check(rt, deadline)
    })?;
    let tokens = selected_tokens(
        &documents,
        selected.token(),
        options.include_descendant_frames,
    )?;
    let needed = needed_tokens(&documents, &tokens);
    let needed_documents: Vec<_> = documents
        .iter()
        .filter(|d| needed.contains(&d.token()))
        .cloned()
        .collect();
    prepare(rt, &needed_documents, deadline)?;
    let before = stamp(rt, &documents, &needed, deadline)?;
    Ok(CollectionPlan {
        documents,
        tokens,
        needed,
        needed_documents,
        before,
    })
}
fn capture_graph(
    rt: &mut JsRuntime,
    selected: &DocumentHandle,
    options: &LayerCaptureOptions,
    target: Option<&str>,
    plan: &CollectionPlan,
    deadline: Instant,
) -> Result<(u64, Vec<Value>), String> {
    let matrices = transforms(rt, &plan.needed_documents, deadline)?;
    let root_scroll = root_scroll(&plan.before, &plan.documents)?;
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let snapshot = NEXT
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
        .map_err(|_| "Layer snapshot identity exhausted")?;
    let root_origin = plan
        .documents
        .iter()
        .find(|document| document.is_main_frame())
        .and_then(DocumentHandle::origin);
    let mut pass = Pass {
        options,
        snapshot,
        root_scroll,
        selected: selected.token(),
        root_origin,
        matrices,
        remaining: options.max_items,
        units: options.max_content_units,
        target,
    };
    let mut frames = Vec::new();
    for document in &plan.needed_documents {
        check(rt, deadline)?;
        frames.push(if plan.tokens.contains(&document.token()) {
            pass.frame(rt, document)?
        } else {
            pass.ancestor(document)
        });
    }
    Ok((snapshot, frames))
}
fn verify_commit(
    rt: &mut JsRuntime,
    selected: &DocumentHandle,
    handle: Option<u32>,
    target: Option<&str>,
    plan: &CollectionPlan,
    deadline: Instant,
) -> Result<(), String> {
    #[cfg(test)]
    if let Some(hook) = CAPTURE_HOOK.with(|slot| slot.take()) {
        hook(rt, selected)?;
    }
    let current = input_documents::snapshot_layer_documents(rt, selected.page_id(), &mut |rt| {
        check(rt, deadline)
    })?;
    let after = stamp(rt, &current, &plan.needed, deadline)?;
    if plan.before != after {
        return Err("Layer capture changed before commit".into());
    }
    if target_source(rt, selected, handle)?.as_deref() != target {
        return Err("Layer target changed before commit".into());
    }
    check(rt, deadline)?;
    Ok(())
}
fn bounded_capture_output(
    snapshot: u64,
    selected: &DocumentHandle,
    options: &LayerCaptureOptions,
    target: Option<String>,
    frames: Vec<Value>,
) -> Result<Value, String> {
    let fragments = target_fragments(&frames, selected.token(), target.as_deref());
    let target_status = if target.is_none() {
        "not_requested"
    } else if fragments.is_empty() {
        "no_layout"
    } else {
        "captured"
    };
    let result = json!({"schema_version":1,"snapshot_id":snapshot.to_string(),"selected_frame_id":selected.token().to_string(),"complete":true,"frames":frames,"target_source_id":target,"target_fragment_ids":fragments,"target_layout_status":target_status,"provenance":{"producer":"turbo-dom-layout@0.8.11","geometry":"native_live_layout","freshness":"before_after_native_document_tree_styles_emulation_resources_viewport_scroll","paint_order":"per_document_native_paint_tree; child content participates through embedding_source_id","pixel_occlusion":"not_established","browser_parity":"not_established"},"limits":{"max_items":options.max_items,"max_content_units":options.max_content_units,"max_bytes":options.max_bytes}});
    let mut writer = BoundedWriter {
        length: 0,
        maximum: options.max_bytes,
    };
    serde_json::to_writer(&mut writer, &result)
        .map_err(|_| "Layer capture exceeds max_bytes; no partial graph was returned")?;
    Ok(result)
}
fn collect(
    rt: &mut JsRuntime,
    selected: &DocumentHandle,
    options: &LayerCaptureOptions,
    handle: Option<u32>,
    deadline: Instant,
) -> Result<Value, String> {
    let plan = collection_plan(rt, selected, options, deadline)?;
    let target = target_source(rt, selected, handle)?;
    let (snapshot, frames) =
        capture_graph(rt, selected, options, target.as_deref(), &plan, deadline)?;
    verify_commit(rt, selected, handle, target.as_deref(), &plan, deadline)?;
    let result = bounded_capture_output(snapshot, selected, options, target, frames)?;
    check(rt, deadline)?;
    Ok(result)
}

struct BoundedWriter {
    length: usize,
    maximum: usize,
}
impl std::io::Write for BoundedWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.length = self
            .length
            .checked_add(bytes.len())
            .filter(|n| *n <= self.maximum)
            .ok_or_else(|| std::io::Error::other("Layer byte limit"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl PageSession {
    /// Read one immutable native graph. Whole-graph limits fail atomically.
    pub fn capture_layer_stack(
        &mut self,
        document: &DocumentHandle,
        options: &LayerCaptureOptions,
    ) -> Result<Value, String> {
        self.capture_layer_stack_for_handle(document, options, None)
    }
    /// The retained target is checked in the same physical-document transaction.
    pub fn capture_layer_stack_for_handle(
        &mut self,
        document: &DocumentHandle,
        options: &LayerCaptureOptions,
        target_handle: Option<u32>,
    ) -> Result<Value, String> {
        options.validate()?;
        let _activation = self.rt.activation_key().enter();
        let deadline = Instant::now()
            .checked_add(Duration::from_millis(self.budget_ms))
            .ok_or("Layer deadline exceeds monotonic clock")?;
        let watchdog = Watchdog::until(self.rt.v8_isolate(), deadline);
        let result = collect(&mut self.rt, document, options, target_handle, deadline);
        let exceeded = watchdog.exceeded.load(Ordering::Relaxed);
        drop(watchdog);
        self.rt.v8_isolate().cancel_terminate_execution();
        auxiliary_navigation::retire_interrupted_frames(&mut self.rt);
        if exceeded {
            return Err("Layer capture exceeded its execution budget".into());
        }
        check(&mut self.rt, deadline)?;
        result
    }
}
#[cfg(test)]
#[path = "layer_capture_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "layer_capture_lifecycle_tests.rs"]
mod lifecycle_tests;

#[cfg(test)]
#[path = "layer_capture_coherence_tests.rs"]
mod coherence_tests;
