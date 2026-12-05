//! One shared native CSS `:hover` commit and owner-scoped hover reconciliation.
//!
//! `mouse.move`, `Locator.hover` and the stationary maintenance pass all drive the
//! single hit/boundary/commit path in `host_input.js`. This module owns the trusted
//! commit op over the published `turbo-dom-browser-env` seam (turbo-dom#597) and the
//! maintenance authority that reconciles hover off host geometry — never the old
//! shim-side `shimHoverTarget`/`tcApplyHover` attribute rewrite.
use super::*;
use std::sync::atomic::Ordering;
use turbo_dom_browser_env::host_internals;

/// Commit the hovered element and its shadow-including ancestors as the physical
/// document's native `:hover` chain. The chain is the embedder's own hit chain, in
/// any order; an empty chain clears hover. Returns `1` when the committed chain
/// changed, `0` when it is identical (no needless cache invalidation). A foreign,
/// stale or forged node, or a retired/unavailable document, is rejected atomically
/// (the prior chain is kept) and surfaces as a thrown error rather than a silent
/// no-op — callers only ever pass this document's own live ancestors, so neither
/// case arises on the trusted boundary path.
#[op2(fast)]
pub(super) fn op_host_hover_commit<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    chain: v8::Local<'s, v8::Array>,
) -> Result<i32, JsErrorBox> {
    hover_commit_from_array(scope, document, chain)
}

fn hover_commit_from_array<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    chain: v8::Local<'s, v8::Array>,
) -> Result<i32, JsErrorBox> {
    let mut nodes = Vec::with_capacity(chain.length() as usize);
    for index in 0..chain.length() {
        let value = chain
            .get_index(scope, index)
            .unwrap_or_else(|| v8::undefined(scope).into());
        let node = value
            .try_cast::<v8::Object>()
            .map_err(|_| JsErrorBox::type_error("Hover chain entry is not an element"))?;
        nodes.push(node);
    }
    host_internals::commit_hover_chain(scope, document, &nodes)
        .map(|changed| changed as i32)
        .map_err(|error| JsErrorBox::type_error(format!("Hover chain rejected: {error:?}")))
}

impl PageSession {
    /// Run one bounded, owner-scoped native hover reconciliation pass in exactly the
    /// physical document named by `handle`. Re-hit-tests the stationary cursor and,
    /// when the hovered chain changed under a layout/DOM mutation, recommits the
    /// native `:hover` chain and fires the pointer/mouse boundary events. The pass
    /// runs under a fresh maintenance authority (its own deadline, recognized by
    /// `op_host_input_check`), not a completed input run, and a stale handle, held
    /// button, capture or pointer lock makes it a no-op.
    pub fn reconcile_hover(&mut self, handle: &DocumentHandle) -> Result<HoverReconcile, String> {
        let _activation = self.rt.activation_key().enter();
        let selected = input_documents::resolve(&mut self.rt, handle)?;
        let run = input_runs::begin_maintenance(
            &mut self.rt,
            &selected,
            handle.page_id(),
            self.budget_ms,
        )?;
        let watchdog = Watchdog::start(self.rt.v8_isolate(), self.budget_ms);
        let changed = {
            deno_core::scope!(scope, self.rt);
            let context = v8::Local::new(scope, &selected);
            let scope = &mut v8::ContextScope::new(scope, context);
            // A cancelled or runaway boundary listener throws; contain it here so the
            // pass reports failure without leaving a pending isolate exception.
            v8::tc_scope!(let scope, scope);
            let callback = v8::Local::new(scope, &run.callback);
            let receiver = v8::undefined(scope).into();
            match callback.call(scope, receiver, &[]) {
                Some(value) => Ok(value.boolean_value(scope)),
                None => Err("Hover reconcile dispatch failed".to_string()),
            }
        };
        let exceeded = watchdog.exceeded.load(Ordering::Relaxed);
        drop(watchdog);
        self.rt.v8_isolate().cancel_terminate_execution();
        auxiliary_navigation::retire_interrupted_frames(&mut self.rt);
        input_runs::finish(&mut self.rt, run.key, exceeded || changed.is_err());
        let settled = self.finish_history_command(changed);
        if exceeded {
            return Err("Hover reconcile exceeded its execution budget".into());
        }
        let revision = self.hover_revision(&selected)?;
        Ok(HoverReconcile {
            changed: settled?,
            revision,
        })
    }

    fn hover_revision(&mut self, selected: &v8::Global<v8::Context>) -> Result<u64, String> {
        deno_core::scope!(scope, self.rt);
        let context = v8::Local::new(scope, selected);
        let document = context
            .get_slot::<ActiveDocument>()
            .and_then(|document| document.0.to_local(scope))
            .ok_or("Document is unavailable")?;
        let _owner = host_internals::enter_document_of(scope, document);
        Ok(host_internals::style_revisions().live_state)
    }

    /// Drive the real `op_host_hover_commit` admission over a chain built from
    /// `selectors` resolved in `handle`'s document, optionally appending a node
    /// from another `foreign` document and/or a non-element entry. Host-only; it
    /// exercises the seam's atomic admission (foreign/stale rejection) with real
    /// document nodes rather than a fabricated handle.
    #[doc(hidden)]
    pub fn commit_hover_for_testing(
        &mut self,
        handle: &DocumentHandle,
        selectors: &[&str],
        foreign: Option<(&DocumentHandle, &str)>,
        include_non_element: bool,
    ) -> Result<i32, String> {
        let _activation = self.rt.activation_key().enter();
        let selected = input_documents::resolve(&mut self.rt, handle)?;
        let foreign_resolved = foreign
            .map(|(document, _)| input_documents::resolve(&mut self.rt, document))
            .transpose()?;
        deno_core::scope!(scope, self.rt);
        let context = v8::Local::new(scope, &selected);
        let scope = &mut v8::ContextScope::new(scope, context);
        let document = context
            .get_slot::<ActiveDocument>()
            .and_then(|document| document.0.to_local(scope))
            .ok_or("Document is unavailable")?;
        let mut values: Vec<v8::Local<v8::Value>> = Vec::new();
        for selector in selectors {
            values.push(query_element(scope, document, selector)?);
        }
        if let (Some(foreign_context), Some((_, selector))) = (foreign_resolved.as_ref(), foreign) {
            let foreign_context = v8::Local::new(scope, foreign_context);
            let foreign_document = foreign_context
                .get_slot::<ActiveDocument>()
                .and_then(|document| document.0.to_local(scope))
                .ok_or("Foreign document is unavailable")?;
            values.push(query_element(scope, foreign_document, selector)?);
        }
        if include_non_element {
            values.push(v8::Integer::new(scope, 7).into());
        }
        let array = v8::Array::new_with_elements(scope, &values);
        hover_commit_from_array(scope, document, array).map_err(|error| error.to_string())
    }
}

fn query_element<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    selector: &str,
) -> Result<v8::Local<'s, v8::Value>, String> {
    let key = v8::String::new(scope, "querySelector").ok_or("querySelector key unavailable")?;
    let method = document
        .get(scope, key.into())
        .and_then(|value| value.try_cast::<v8::Function>().ok())
        .ok_or("querySelector is unavailable")?;
    let argument = v8::String::new(scope, selector).ok_or("Selector string unavailable")?;
    method
        .call(scope, document.into(), &[argument.into()])
        .filter(|value| !value.is_null())
        .ok_or_else(|| format!("No element matched {selector}"))
}
