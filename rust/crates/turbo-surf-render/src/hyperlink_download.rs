//! Download hyperlinks use native admission and never replace the owning Page.
use super::*;
use turbo_dom_browser_env::host_internals as binding;

pub(super) struct DownloadName(pub String);

pub(super) fn activate<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    anchor: v8::Local<'s, v8::Object>,
) -> Option<bool> {
    let name = crate::browser_env::node_attribute(scope, anchor, "download")?;
    let href = crate::browser_env::node_attribute(scope, anchor, "href")?;
    let context = binding::current_document_context(scope)?;
    let scope = &mut v8::ContextScope::new(scope, context);
    let base = host_capability(scope, context, "documentBaseURL")?;
    let receiver = v8::undefined(scope).into();
    let base = base.call(scope, receiver, &[])?.to_rust_string_lossy(scope);
    let base = url::Url::parse(&base).ok()?;
    let url = base.join(&href).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return Some(false);
    }
    let source = window_origin(scope, context);
    // Cross-origin download attributes do not grant download authority.
    if url.origin().ascii_serialization() != source {
        binding::open_auxiliary_hyperlink(scope, anchor);
        return Some(true);
    }
    let id = binding::auxiliary_context_identity(context)?.id;
    let rel = crate::browser_env::node_attribute(scope, anchor, "rel").unwrap_or_default();
    let noreferrer = rel
        .split_ascii_whitespace()
        .any(|token| token.eq_ignore_ascii_case("noreferrer"));
    let request = binding::OpenRequest {
        source_id: id,
        target_id: id,
        new_context: false,
        navigate: true,
        source_base_url: base.into(),
        url: url.into(),
        target: "_top".encode_utf16().collect(),
        features: Default::default(),
        noopener: false,
        noreferrer,
        source: binding::OpenSource::Hyperlink,
    };
    // Existing _top admission only snapshots and queues native work. It cannot
    // run guest code or reenter this action before the slot is removed.
    context.set_slot(Rc::new(DownloadName(name)));
    binding::open_auxiliary_context(scope, context, &request);
    context.remove_slot::<DownloadName>();
    Some(true)
}
