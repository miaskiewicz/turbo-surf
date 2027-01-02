//! One fixed synchronous MCP collection; never retained across guest execution.
use super::*;
use std::{cell::RefCell, rc::Rc};
use turbo_dom_browser_env::host_internals as host;

type Slot = Rc<Collection>;
struct Collection {
    document: u64,
    view: RefCell<Option<Memo>>,
}
struct Memo {
    view: Rc<LayoutView>,
    document: u32,
    version: u64,
    checkpoint: host::DocumentCheckpoint,
    viewport: Viewport,
    images: u64,
    fonts: u64,
    revisions: host::StyleRevisions,
}
thread_local! { static CURRENT: RefCell<Option<Slot>> = const { RefCell::new(None) }; }
pub(crate) struct Guard(Option<Slot>);
impl Guard {
    pub(crate) fn enter(document: u64) -> Self {
        let collection = Rc::new(Collection {
            document,
            view: RefCell::new(None),
        });
        Self(CURRENT.with(|current| current.replace(Some(collection))))
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        CURRENT.with(|current| current.replace(self.0.take()));
    }
}
#[cfg(test)]
thread_local! { static COUNTS: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) }; }
#[cfg(test)]
pub(super) fn record_capture() {
    COUNTS.with(|counts| {
        let (captures, hits) = counts.get();
        counts.set((captures + 1, hits));
    });
}
fn current() -> Option<Slot> {
    CURRENT.with(|current| current.borrow().clone())
}
fn viewport_matches(left: &Viewport, right: &Viewport) -> bool {
    left.realm == right.realm
        && left.width == right.width
        && left.height == right.height
        && left.device_scale == right.device_scale
        && left.layout_scale == right.layout_scale
        && left.host == right.host
}
pub(super) fn remember(
    scope: &mut v8::PinScope,
    input: &crate::live_layout_dom::NativeLayoutInput<'_>,
    viewport: &Viewport,
    view: &Rc<LayoutView>,
    revisions: host::StyleRevisions,
) {
    let Some(collection) = current() else { return };
    if revisions != host::style_revisions() {
        return;
    }
    if collection.view.borrow().is_some()
        || u64::from(input.tree.document_id()) != collection.document
    {
        return;
    }
    let admitted = LAYOUT_CACHE.with(|cache| {
        cache
            .borrow()
            .iter()
            .any(|entry| entry.key.resource_query.is_none() && Rc::ptr_eq(&entry.snapshot, view))
    });
    if !admitted {
        return;
    }
    let _owner = host::enter_document_of(scope, input.document);
    let Some(checkpoint) = crate::live_layout_dom::current_document_checkpoint(scope) else {
        return;
    };
    if host::with_tree(|tree| tree.version == input.tree.capture.tree_version) != Some(true) {
        return;
    }
    *collection.view.borrow_mut() = Some(Memo {
        view: view.clone(),
        document: input.tree.document_id(),
        version: input.tree.capture.tree_version,
        checkpoint,
        revisions,
        viewport: *viewport,
        images: loaded_images(input.owner_context).0,
        fonts: crate::web_fonts::document_fonts(input.tree.document_id()).0,
    });
}
pub(super) fn measure(
    scope: &mut v8::PinScope,
    receiver: v8::Local<v8::Object>,
) -> Result<Option<Geometry>, String> {
    let Some(collection) = current() else {
        return Ok(None);
    };
    let Some(context) = receiver.get_creation_context(scope) else {
        return Ok(None);
    };
    if crate::runtime::native_frame_is_retired(context) {
        return Ok(None);
    }
    // Child dimensions and emulation are normalized before borrowing the memo.
    let viewport = super::viewport(scope, context)?;
    let view = collection.view.borrow();
    let Some(memo) = view.as_ref() else {
        return Ok(None);
    };
    if !viewport_matches(&viewport, &memo.viewport) {
        return Ok(None);
    }
    let _owner = host::enter_document_of(scope, receiver);
    let Some(handle) = host::handle_of(scope, receiver) else {
        return Ok(None);
    };
    if !memo_is_current(scope, receiver, context, memo, handle) {
        drop(view);
        collection.view.borrow_mut().take();
        return Ok(None);
    }
    #[cfg(test)]
    COUNTS.with(|counts| {
        let (captures, hits) = counts.get();
        counts.set((captures, hits + 1));
    });
    let id = crate::live_layout::source_id(memo.document, handle);
    measured_geometry(context, id, &memo.viewport, &memo.view)
        .map(|geometry| Some(geometry_value(geometry)))
}

fn memo_is_current(
    scope: &mut v8::PinScope,
    receiver: v8::Local<v8::Object>,
    context: v8::Local<v8::Context>,
    memo: &Memo,
    handle: turbo_dom_browser_env::host_internals::Handle,
) -> bool {
    let fresh = crate::live_layout_dom::current_document_checkpoint(scope);
    host::is_browsing_context()
        && host::style_revisions() == memo.revisions
        && fresh.as_ref() == Some(&memo.checkpoint)
        && host::document_id_of(scope, receiver) == u64::from(memo.document)
        && host::with_tree(|tree| tree.version == memo.version && host::is_connected(tree, handle))
            == Some(true)
        && loaded_images(Some(context)).0 == memo.images
        && crate::web_fonts::document_fonts(memo.document).0 == memo.fonts
}

#[cfg(test)]
#[path = "live_layout_collection_tests.rs"]
mod tests;
