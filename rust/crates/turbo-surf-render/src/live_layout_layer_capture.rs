//! Private native-layout input and owned producer records for layer capture.
use super::*;
use crate::runtime::layer_capture::{LayerCaptureOptions, LayerDetail, Matrix};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use turbo_dom_browser_env::host_internals as host;
use turbo_dom_layout::layout_snapshot::{LayerCaptureIdentity, SourceId};
use turbo_dom_parser::rtdom::{tree::Handle, Tree};

fn charge(remaining: &mut usize, amount: usize) -> Result<(), String> {
    *remaining = remaining
        .checked_sub(amount)
        .ok_or("Layer native source exceeds its global budget")?;
    Ok(())
}
fn node_bytes(tree: &Tree, node: Handle) -> Result<usize, String> {
    let mut bytes = 64usize;
    for value in [
        tree.local_name(node),
        tree.prefix(node),
        tree.namespace_uri(node),
        tree.node_value_borrowed(node),
        tree.doctype_name(node),
        tree.doctype_public_id(node),
        tree.doctype_system_id(node),
        tree.processing_instruction_target(node),
    ] {
        bytes = bytes
            .checked_add(value.map_or(0, str::len))
            .ok_or("Layer source byte overflow")?;
    }
    let mut valid = true;
    tree.for_each_attr_full(node, |prefix, name, value| {
        let length = prefix
            .len()
            .checked_add(name.len())
            .and_then(|n| n.checked_add(value.len()))
            .and_then(|n| n.checked_add(16));
        match length.and_then(|n| bytes.checked_add(n)) {
            Some(n) => bytes = n,
            None => valid = false,
        }
    });
    if !valid {
        return Err("Layer source byte overflow".into());
    }
    Ok(bytes)
}
fn walk_source(
    tree: &Tree,
    root: Handle,
    nodes: &mut usize,
    bytes: &mut usize,
    shadow: bool,
) -> Result<(), String> {
    let mut pending = vec![(root, 0usize)];
    while let Some((node, depth)) = pending.pop() {
        if depth > 256 {
            return Err("Layer source exceeds depth budget".into());
        }
        charge(nodes, 1)?;
        charge(bytes, node_bytes(tree, node)?)?;
        if shadow {
            if let Some(root) = tree.shadow_root(node) {
                pending.push((root, depth + 1));
            }
        }
        let mut child = tree.first_child(node);
        while let Some(node) = child {
            if pending.len() >= *nodes {
                return Err("Layer source exceeds node budget".into());
            }
            pending.push((node, depth + 1));
            child = tree.next_sibling(node);
        }
    }
    Ok(())
}
pub(crate) fn prepare<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    nodes: &mut usize,
    bytes: &mut usize,
) -> Result<(), String> {
    let _owner = host::enter_document_of(scope, document);
    host::with_tree(|tree| walk_source(tree, tree.root(), nodes, bytes, true))
        .ok_or("Layer native source is unavailable")??;
    if scope.is_execution_terminating() {
        return Err("Layer source inspection interrupted".into());
    }
    let mut input = crate::live_layout_dom::capture_document(scope, document)?;
    let context = input
        .owner_context
        .ok_or("Layer native owner is unavailable")?;
    let viewport = viewport(scope, context)?;
    resolve(scope, &mut input, viewport.as_ref())?;
    Ok(())
}
pub(crate) fn state<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
) -> Result<Value, String> {
    let context = document
        .get_creation_context(scope)
        .ok_or("Layer document owner is unavailable")?;
    let viewport = viewport(scope, context)?;
    let document_id = u32::try_from(host::document_id_of(scope, document))
        .map_err(|_| "Layer native document exceeds u32")?;
    let (font_epoch, _) = crate::web_fonts::document_fonts(document_id);
    let (image_epoch, _) = loaded_images(Some(context));
    let values = scroll_state(context);
    let values = values.values.borrow();
    let offsets: std::collections::BTreeMap<_, _> = values
        .iter()
        .filter(|(_, value)| **value != [0., 0.])
        .map(|(id, value)| (id.0.to_string(), *value))
        .collect();
    let root = values
        .get(&turbo_dom_layout::cssom_view::scroll::VIEWPORT)
        .copied()
        .unwrap_or([0., 0.]);
    Ok(
        json!({"viewport":[viewport.width,viewport.height],"device_scale":viewport.device_scale,"layout_scale":viewport.layout_scale,"font_epoch":font_epoch,"image_epoch":image_epoch,"scroll_offsets":offsets,"viewport_scroll":root}),
    )
}
fn check_graph(
    layers: &turbo_dom_layout::layout_snapshot::LayerStackSnapshot,
    remaining: &mut usize,
) -> Result<(), String> {
    if layers.items_truncated
        || layers.work_budget_exceeded
        || layers.total_items != layers.items.len()
    {
        return Err("Native layer graph is incomplete or exceeds producer budget".into());
    }
    charge(remaining, layers.items.len())
        .map_err(|_| "Layer graph exceeds max_items; no partial graph was returned".to_owned())?;
    let ids: BTreeSet<_> = layers.items.iter().map(|i| i.fragment_id).collect();
    for item in &layers.items {
        let valid = item
            .layout_parent
            .into_iter()
            .chain(item.paint_parent)
            .chain(std::iter::once(item.context_id))
            .chain(item.replayed_clip_fragments.iter().copied())
            .all(|id| ids.contains(&id));
        if !valid || item.source_ancestors_truncated || item.replayed_clips_truncated {
            return Err("Native layer graph has an incomplete reference chain".into());
        }
    }
    Ok(())
}
fn stringify_ids(value: &mut Value, key: Option<&str>) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                stringify_ids(value, Some(key));
            }
        }
        Value::Array(values) => {
            for value in values {
                stringify_ids(value, key);
            }
        }
        Value::Number(number)
            if matches!(
                key,
                Some(
                    "fragment_id"
                        | "layout_node_id"
                        | "layout_parent"
                        | "paint_parent"
                        | "context_id"
                        | "replayed_clip_fragments"
                        | "owner_fragment_id"
                        | "target_fragment_id"
                        | "owner_layout_node_id"
                        | "source_id"
                        | "source_ancestors"
                        | "marker_owner_source_id"
                        | "native_top_source_id"
                        | "source_ids_front_to_back"
                        | "snapshot_id"
                        | "frame_id"
                        | "document_id"
                        | "revision"
                )
            ) =>
        {
            *value = Value::String(number.to_string());
        }
        _ => {}
    }
}
fn raw_content(tree: &Tree, node: Handle, remaining: &mut usize) -> Value {
    let mut visits = (*remaining).min(50000);
    let mut bytes = (*remaining) / 6;
    let initial = visits;
    let outcome = walk_source(tree, node, &mut visits, &mut bytes, false);
    *remaining = remaining.saturating_sub(initial - visits);
    if outcome.is_err() {
        return json!({"content_status":"omitted_budget","html":null,"text":null});
    }
    let html = turbo_dom_parser::rtdom::serialize::serialize_outer(tree, node);
    let text = tree.text_content(node);
    let cost = html.encode_utf16().count() + text.encode_utf16().count() + 1;
    if cost > *remaining {
        return json!({"content_status":"omitted_budget","html":null,"text":null});
    }
    *remaining -= cost;
    json!({"content_status":"captured","html":html,"text":text})
}
fn source_record(
    tree: &Tree,
    document: u32,
    id: u64,
    style: Option<&turbo_dom_layout::cssom_view::scroll::SourceStyle>,
    content: bool,
    remaining: &mut usize,
) -> Value {
    let handle = Handle::from_raw(id as u32);
    let valid = (id >> 32) == u64::from(document);
    if !valid {
        return json!({"source_id":id.to_string(),"content_status":"native_source_unavailable"});
    }
    let pointer = style.and_then(|s| s.style.get("pointer-events"));
    let position = style.and_then(|s| s.style.get("position"));
    let mut record = json!({"source_id":id.to_string(),"tag":tree.local_name(handle),"dom_id":tree.get_attribute(handle,"id"),"node_type":tree.node_type_id(handle),"pointer_events":pointer,"position_mode":position,"disabled_attribute":tree.get_attribute(handle,"disabled").is_some(),"matches_disabled":tree.matches(handle,":disabled"),"inert_attribute":tree.get_attribute(handle,"inert").is_some(),"inherited_inert_state":{"status":"unavailable","reason":"Per-source inherited/modal/shadow inertness is not certified; point targets use the trusted native policy"},"content_status":"not_requested"});
    if content {
        let raw = raw_content(tree, handle, remaining);
        for (key, value) in raw.as_object().unwrap() {
            record[key] = value.clone();
        }
    }
    record
}
fn source_table<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    input: &crate::live_layout_dom::NativeLayoutInput<'s>,
    view: &LayoutView,
    ids: BTreeSet<u64>,
    content: bool,
    units: &mut usize,
) -> Result<Vec<Value>, String> {
    let _owner = host::enter_document_of(scope, input.document);
    host::with_tree(|tree| {
        ids.into_iter()
            .map(|id| {
                source_record(
                    tree,
                    input.tree.document_id(),
                    id,
                    view.styles.get(&SourceId(id)),
                    content,
                    units,
                )
            })
            .collect()
    })
    .ok_or("Layer source table is unavailable".into())
}
fn point_observation<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    point: Option<[f64; 2]>,
) -> Value {
    let Some(point) = point else {
        return json!({"status":"not_requested"});
    };
    match super::touch_hit_candidates(scope, document, point).and_then(|hits| {
        let target = crate::runtime::layer_hit_target_from_candidates(scope, document, hits)?;
        let target_source = target
            .map(|node| crate::remote_handles::native_source_id(scope, node))
            .transpose()?;
        let mut sources = Vec::new();
        for index in 0..hits.length() {
            let value = hits
                .get_index(scope, index)
                .and_then(|v| v8::Local::<v8::Object>::try_from(v).ok())
                .ok_or("Native layer hit node is unavailable")?;
            sources.push(crate::remote_handles::native_source_id(scope, value)?);
        }
        Ok((sources, target_source))
    }) {
        Ok((sources, target_source)) => {
            json!({"status":"observed","point_css_px":point,"source_ids_front_to_back":sources,"source_ids_semantics":"native_layout_candidates_before_input_policy","trusted_target_source_id":target_source,"semantics":"native_readonly_layout_candidates_and_trusted_touch_target","pixel_occlusion":"not_established","interactability":"not_established"})
        }
        Err(reason) => json!({"status":"unavailable","reason":reason}),
    }
}
fn attach_viewport_geometry(
    layer_json: &mut Value,
    layers: &turbo_dom_layout::layout_snapshot::LayerStackSnapshot,
    view: &LayoutView,
    offsets: &std::collections::BTreeMap<SourceId, [f64; 2]>,
) -> Result<(), String> {
    let has_scroll = offsets.values().any(|value| *value != [0., 0.]);
    for (index, item) in layers.items.iter().enumerate() {
        let local = &mut layer_json["items"][index];
        local["clip_chain"] = match layers.native_rect_clip_chain(item.fragment_id) {
            Ok(chain) => serde_json::to_value(chain).map_err(|e| e.to_string())?,
            Err(error) => json!({"status":"unavailable","reason":error.to_string()}),
        };
        let shift = match item.source_id {
            Some(id) => turbo_dom_layout::cssom_view::scroll::scroll_translation(
                &view.snapshot,
                &view.styles,
                SourceId(id),
                offsets,
            ),
            None if has_scroll => Err("Anonymous fragment scroll ownership is unavailable".into()),
            None => Ok([0., 0.]),
        };
        local["viewport_quad"] = match shift {
            Ok(shift) => {
                json!(item.document_quad.map(|p| [
                    f64::from(p[0]) - f64::from(shift[0]),
                    f64::from(p[1]) - f64::from(shift[1])
                ]))
            }
            Err(error) => {
                local["coordinate_reason"] = json!(error);
                Value::Null
            }
        };
    }
    Ok(())
}
fn top_layer_record(membership: Option<&host::NativeTopLayerMembership>, document: u32) -> Value {
    let Some(membership) = membership else {
        return json!({"status":"unavailable","reason":"Native membership unavailable"});
    };
    let sources = |nodes: &[Handle]| {
        nodes
            .iter()
            .map(|node| crate::live_layout::source_id(document, *node).0.to_string())
            .collect::<Vec<_>>()
    };
    let tracked = membership.tracked_order.as_ref().map(|nodes| nodes.iter().map(|(node, kind)| {
        let kind = match kind { host::NativeTopLayerKind::ModalDialog => "modal_dialog", host::NativeTopLayerKind::Popover => "popover", host::NativeTopLayerKind::Fullscreen => "fullscreen" };
        json!({"source_id":crate::live_layout::source_id(document,*node).0.to_string(),"kind":kind})
    }).collect::<Vec<_>>());
    json!({"status":"observed_membership","authority":"native_dom_lifecycle_membership","modal_dialogs":sources(&membership.modal_dialogs),"popovers":sources(&membership.popovers),"fullscreen":sources(&membership.fullscreen),"tracked_lifecycle_order":tracked,"truncated":membership.truncated,"membership_complete":membership.membership_complete,"cross_kind_order_available":membership.cross_kind_order_available,"backdrop_evidence_available":membership.backdrop_evidence_available,"paint_order_available":membership.paint_order_available})
}
pub(crate) struct CaptureRequest<'a> {
    pub frame: u64,
    pub snapshot: u64,
    pub options: &'a LayerCaptureOptions,
    pub point: Option<[f64; 2]>,
    pub target: Option<&'a str>,
}
pub(crate) fn capture<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    request: CaptureRequest<'_>,
    remaining: &mut usize,
    units: &mut usize,
) -> Result<Value, String> {
    let CaptureRequest {
        frame,
        snapshot,
        options,
        point,
        target,
    } = request;
    let mut input = crate::live_layout_dom::capture_document(scope, document)?;
    let context = input
        .owner_context
        .ok_or("Layer native owner is unavailable")?;
    let viewport = viewport(scope, context)?;
    let view = resolve(scope, &mut input, viewport.as_ref())?;
    let identity = LayerCaptureIdentity {
        snapshot_id: snapshot,
        frame_id: frame,
        document_id: u64::from(input.tree.document_id()),
        revision: input.tree.capture.tree_version,
    };
    let layers = view.snapshot.capture_layer_stack(identity.clone(), 10000);
    check_graph(&layers, remaining)?;
    let mut layer_json = serde_json::to_value(&layers).map_err(|e| e.to_string())?;
    let membership = host::top_layer_membership(scope, document, 1024);
    let mut sources: BTreeSet<u64> = layers
        .items
        .iter()
        .flat_map(|i| {
            i.source_id
                .into_iter()
                .chain(i.source_ancestors.iter().copied())
        })
        .collect();
    if let Some(membership) = &membership {
        for node in membership
            .modal_dialogs
            .iter()
            .chain(&membership.popovers)
            .chain(&membership.fullscreen)
        {
            sources.insert(crate::live_layout::source_id(input.tree.document_id(), *node).0);
        }
    }
    let top_layer = top_layer_record(membership.as_ref(), input.tree.document_id());
    let mut paint = if options.detail == LayerDetail::Content {
        let content =
            view.snapshot
                .capture_layer_paint_content(identity, 10000, *units / 2, *units / 2);
        charge(units, content.text_units_retained + content.glyphs_retained)?;
        serde_json::to_value(content).map_err(|e| e.to_string())?
    } else {
        json!({"status":"not_requested"})
    };
    if let Some(object) = paint.as_object_mut() {
        object.remove("layers");
    }
    let records = source_table(
        scope,
        &input,
        &view,
        sources,
        options.detail == LayerDetail::Content,
        units,
    )?;
    let state = scroll_state(context);
    let offsets = state.values.borrow();
    attach_viewport_geometry(&mut layer_json, &layers, &view, &offsets)?;
    drop(offsets);
    let point = point.or_else(|| {
        target
            .and_then(|target| {
                layer_json["items"]
                    .as_array()?
                    .iter()
                    .find(|item| {
                        item["source_id"].as_u64().map(|v| v.to_string()).as_deref() == Some(target)
                    })?
                    .get("viewport_quad")
            })
            .and_then(|value| serde_json::from_value::<[[f64; 2]; 4]>(value.clone()).ok())
            .map(|quad| {
                [
                    (quad[0][0] + quad[2][0]) / 2.,
                    (quad[0][1] + quad[2][1]) / 2.,
                ]
            })
    });
    let mut potential = json!(potential_covers(&layer_json, target));
    stringify_ids(&mut potential, None);
    stringify_ids(&mut layer_json, None);
    stringify_ids(&mut paint, None);
    Ok(
        json!({"layers":layer_json,"sources":records,"top_layer_membership":top_layer,"potential_covers":potential,"paint_content":paint,"point":point_observation(scope,document,point),"viewport_css_px":[viewport.width,viewport.height],"viewport_scroll":state.values.borrow().get(&turbo_dom_layout::cssom_view::scroll::VIEWPORT).copied().unwrap_or([0.,0.]),"clip_semantics":"native rectangular/rounded chain only; clip-path and frame clip pixel coverage not established","content_semantics":{"html":"raw outer HTML per unique native source, bounded independently; omitted subtrees explicit","text":"raw DOM textContent, not rendered innerText","paint_content":"actual native shaped text and box paint inputs, not pixel visibility"}}),
    )
}
pub(crate) fn project(
    frame: &mut Value,
    matrix: Matrix,
    root_scroll: [f64; 2],
) -> Result<(), String> {
    let items = frame["layers"]["items"]
        .as_array_mut()
        .ok_or("Layer items are unavailable")?;
    for item in items {
        if item["viewport_quad"].is_null() {
            item["root_viewport_quad"] = Value::Null;
            item["root_document_quad"] = Value::Null;
            continue;
        }
        let quad: [[f64; 2]; 4] =
            serde_json::from_value(item["viewport_quad"].clone()).map_err(|e| e.to_string())?;
        let root = quad.map(|p| crate::runtime::layer_capture::map(matrix, p));
        if root.iter().flatten().any(|value| !value.is_finite()) {
            return Err("Projected layer geometry is non-finite".into());
        }
        item["root_viewport_quad"] = json!(root);
        item["root_document_quad"] =
            json!(root.map(|p| [p[0] + root_scroll[0], p[1] + root_scroll[1]]));
    }
    Ok(())
}

fn quad_bounds(value: &Value) -> Option<[f64; 4]> {
    let points: [[f64; 2]; 4] = serde_json::from_value(value.clone()).ok()?;
    let minx = points.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
    let miny = points.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
    let maxx = points
        .iter()
        .map(|p| p[0])
        .fold(f64::NEG_INFINITY, f64::max);
    let maxy = points
        .iter()
        .map(|p| p[1])
        .fold(f64::NEG_INFINITY, f64::max);
    Some([minx, miny, maxx, maxy])
}
fn potential_covers(layers: &Value, target: Option<&str>) -> Vec<Value> {
    let Some(target) = target else {
        return Vec::new();
    };
    let Some(items) = layers["items"].as_array() else {
        return Vec::new();
    };
    let Some(index) = items.iter().position(|item| {
        item["source_id"].as_u64().map(|v| v.to_string()).as_deref() == Some(target)
    }) else {
        return Vec::new();
    };
    let Some(bounds) = quad_bounds(&items[index]["viewport_quad"]) else {
        return Vec::new();
    };
    items.iter().skip(index+1).filter_map(|item|{
  let candidate=quad_bounds(&item["viewport_quad"])?;
  if candidate[0]>=bounds[2]||candidate[2]<=bounds[0]||candidate[1]>=bounds[3]||candidate[3]<=bounds[1]{return None;}
  Some(json!({"fragment_id":item["fragment_id"],"source_id":item["source_id"].as_u64().map(|v|v.to_string()),"evidence":"later_native_paint_order_and_bounds_overlap_only","occlusion":"not_established"}))
 }).collect()
}

#[cfg(test)]
#[path = "layer_capture_backend_tests.rs"]
mod tests;
