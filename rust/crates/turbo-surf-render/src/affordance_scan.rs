//! scan_affordances (#560): run the turbo-surf-view affordance taxonomy over the
//! LIVE rtdom tree of a document, enriched with host-internals facts this tier
//! alone can see — tracked event listeners (`listeners_summary`) for honest
//! handler classification, and live-layout geometry/visibility.
//!
//! The grouping logic itself lives in `turbo_surf_view::affordances`; this module
//! only bridges the live isolate to it: it enters the document realm (as
//! `serialize_in_document` does), collects the listener map and optional geometry
//! keyed by the same rtdom `Handle` the view pass indexes, and hands both to the
//! pure pass. No page JS is advanced.
use super::*;
use input_documents::DocumentHandle;
use serde_json::Value;
use turbo_dom_browser_env::host_internals as host;
use turbo_dom_parser::rtdom::tree::Handle;
use turbo_surf_view as view;

// Translate a host-internals listener record into the view crate's own type, so
// the view pass never depends on turbo-dom-browser-env.
fn listener_from(info: host::ListenerInfo) -> view::Listener {
    view::Listener {
        event_type: info.event_type,
        capture: info.capture,
        passive: info.passive,
        once: info.once,
        source: match info.source {
            host::ListenerSource::AddEventListener => view::ListenerSource::AddEventListener,
            host::ListenerSource::Property => view::ListenerSource::Property,
        },
    }
}

// The whole live listener table, grouped by node handle, in view types.
fn listener_map() -> view::ListenerMap {
    host::listeners_summary()
        .into_iter()
        .map(|(handle, infos)| (handle, infos.into_iter().map(listener_from).collect()))
        .collect()
}

// Live-layout geometry for one node via its v8 wrapper. Errors (a retired or
// cross-realm node) collapse to a zero box rather than dropping the entry.
fn geometry_of(scope: &mut v8::PinScope, handle: Handle) -> view::Geometry {
    let object = host::wrap(scope, handle);
    let bounds = crate::live_layout_backend::element_border_box(scope, object).unwrap_or_default();
    let visible = crate::live_layout_backend::element_is_visible(scope, object);
    view::Geometry {
        x: f64::from(bounds[0]),
        y: f64::from(bounds[1]),
        width: f64::from(bounds[2]),
        height: f64::from(bounds[3]),
        visible,
        occluded: None,
    }
}

impl PageSession {
    /// Grouped affordance taxonomy for the live document, with honest listener
    /// classification and (optionally) live-layout geometry. Read-only.
    pub fn scan_affordances_in_document(
        &mut self,
        handle: &DocumentHandle,
        base: &str,
        opts: view::ScanOptions,
    ) -> Result<Value, String> {
        let _activation = self.rt.activation_key().enter();
        let selected = input_documents::resolve(&mut self.rt, handle)?;
        deno_core::scope!(scope, self.rt);
        let context = v8::Local::new(scope, selected);
        let document = context
            .get_slot::<ActiveDocument>()
            .and_then(|document| document.0.to_local(scope))
            .ok_or("Document is unavailable")?;
        let _document = host::enter_document_of(scope, document);
        let handles = host::with_tree(|tree| {
            view::interactive_elements(tree, base, true)
                .iter()
                .map(|element| element.node)
                .collect::<Vec<_>>()
        })
        .ok_or("Document has retired")?;
        let geometry = opts.include_geometry.then(|| {
            handles
                .iter()
                .map(|&handle| (handle, geometry_of(scope, handle)))
                .collect::<view::GeometryMap>()
        });
        let listeners = listener_map();
        host::with_tree(|tree| {
            view::scan_affordances(tree, base, opts, Some(&listeners), geometry.as_ref())
        })
        .ok_or_else(|| "Document has retired".into())
    }

    /// Registered listeners for the first element matching `selector` (the
    /// `element_handlers` capability). Reads the live listener table.
    pub fn element_handlers_in_document(
        &mut self,
        handle: &DocumentHandle,
        selector: &str,
    ) -> Result<Value, String> {
        let _activation = self.rt.activation_key().enter();
        let selected = input_documents::resolve(&mut self.rt, handle)?;
        deno_core::scope!(scope, self.rt);
        let context = v8::Local::new(scope, selected);
        let document = context
            .get_slot::<ActiveDocument>()
            .and_then(|document| document.0.to_local(scope))
            .ok_or("Document is unavailable")?;
        let _document = host::enter_document_of(scope, document);
        let listeners = listener_map();
        host::with_tree(|tree| match tree.query_selector(selector) {
            Some(node) => Ok(view::element_handlers(tree, node, Some(&listeners))),
            None => Err(format!("No element matches selector: {selector}")),
        })
        .ok_or("Document has retired")?
    }
}
