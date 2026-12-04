//! Bounded entry-module downloads. Evaluation stays with the document loader.
use super::*;
use deno_core::futures::{
    future::{AbortHandle, Abortable, LocalBoxFuture, Shared},
    FutureExt,
};
use std::{collections::HashMap, future::Future};

pub(super) type Download = LocalBoxFuture<'static, Result<ModuleSource, JsErrorBox>>;
type Completion = Rc<RefCell<Option<Result<ModuleSource, JsErrorBox>>>>;
type Pending = Shared<LocalBoxFuture<'static, Completion>>;
const LIMIT: usize = 32;

#[derive(Clone, Default)]
pub(super) struct Store(Rc<RefCell<State>>);
#[derive(Default)]
struct State {
    entries: HashMap<String, Entry>,
    retired: bool,
}
enum Entry {
    Pending(ModuleRequest, Pending, AbortHandle),
    Claimed(Option<AbortHandle>),
}
impl ModuleRequest {
    fn matches(&self, other: &Self) -> bool {
        self.credentials == other.credentials
            && self.nonce == other.nonce
            && self.integrity == other.integrity
            && self.policy.same_script_snapshot(&other.policy)
    }
}
impl Store {
    pub(super) fn retire(&self) {
        let mut state = self.0.borrow_mut();
        state.retired = true;
        for entry in state.entries.values() {
            entry.abort();
        }
        state.entries.clear();
    }
    pub(super) fn replace_document(&self) {
        self.0.borrow_mut().entries.retain(|_, entry| {
            if matches!(entry, Entry::Claimed(_)) {
                return true;
            }
            entry.abort();
            false
        });
    }
    fn reserve(
        &self,
        url: &str,
        request: ModuleRequest,
        create: impl FnOnce() -> Download,
    ) -> Option<Pending> {
        let mut state = self.0.borrow_mut();
        let entries = &mut state.entries;
        if let Some(entry) = entries.get(url) {
            return match entry {
                Entry::Pending(previous, pending, _) if previous.matches(&request) => {
                    Some(pending.clone())
                }
                _ => None,
            };
        }
        if state.retired || state.entries.len() == LIMIT {
            return None;
        }
        let (abort, registration) = AbortHandle::new_pair();
        let pending = Abortable::new(create(), registration)
            .map(|result| {
                Rc::new(RefCell::new(Some(result.unwrap_or_else(|_| {
                    Err(JsErrorBox::type_error("Module document has been retired"))
                }))))
            })
            .boxed_local()
            .shared();
        state.entries.insert(
            url.to_owned(),
            Entry::Pending(request, pending.clone(), abort),
        );
        Some(pending)
    }
    pub(super) fn take(&self, url: &str, request: &ModuleRequest) -> Option<Download> {
        let mut state = self.0.borrow_mut();
        let entries = &mut state.entries;
        let previous = entries.remove(url);
        let (download, claimed) = match previous {
            Some(Entry::Pending(previous, pending, abort)) if previous.matches(request) => {
                let download: Download = Box::pin(async move {
                    pending
                        .await
                        .borrow_mut()
                        .take()
                        .expect("module prefetch has one consumer")
                });
                (Some(download), Entry::Claimed(Some(abort)))
            }
            Some(entry @ Entry::Claimed(_)) => (None, entry),
            other => {
                if let Some(entry) = other {
                    entry.abort();
                }
                (None, Entry::Claimed(None))
            }
        };
        if entries.len() < LIMIT {
            entries.insert(url.to_owned(), claimed);
        }
        download
    }
}
impl Entry {
    fn abort(&self) {
        match self {
            Self::Pending(_, _, abort) | Self::Claimed(Some(abort)) => abort.abort(),
            Self::Claimed(None) => {}
        }
    }
}
struct Loader(Rc<NetModuleLoader>);
pub(super) fn register(scope: &mut v8::PinScope, loader: NetModuleLoader) -> bool {
    let loader = Rc::new(loader);
    if !JsRuntime::register_module_context(scope, loader.clone()) {
        return false;
    }
    scope
        .get_current_context()
        .set_slot(Rc::new(Loader(loader)));
    true
}

#[op2(fast)]
pub(super) fn op_module_prefetch_reset<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
) -> Result<(), JsErrorBox> {
    let context = module_document_context(scope, document)?;
    if let Some(policy) = context.get_slot::<CspHandle>() {
        policy.module_preloads.replace_document();
    }
    Ok(())
}

#[op2]
pub(super) fn op_module_prefetch<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    element: v8::Local<'s, v8::Object>,
    #[string] specifier: String,
) -> Result<impl Future<Output = ()> + use<>, JsErrorBox> {
    let context = module_document_context(scope, element)?;
    let request = module_request(scope, element)?;
    let url = ModuleSpecifier::parse(&specifier)
        .map_err(|error| JsErrorBox::type_error(error.to_string()))?;
    let pending = context.get_slot::<Loader>().and_then(|loader| {
        if !matches!(url.scheme(), "http" | "https") {
            return None;
        }
        loader
            .0
            .csp
            .module_preloads
            .reserve(url.as_str(), request.clone(), || {
                loader.0.fetch_module(url.clone(), request)
            })
    });
    Ok(async move {
        if let Some(pending) = pending {
            pending.await;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use deno_core::futures::{executor::block_on, future};
    fn request() -> ModuleRequest {
        ModuleRequest {
            initiator: None,
            credentials: Credentials::SameOrigin,
            nonce: "nonce".into(),
            integrity: "sha256-value".into(),
            policy: crate::csp::Policy::new("https://example.test/", []),
        }
    }
    fn source() -> Download {
        Box::pin(async {
            let url = ModuleSpecifier::parse("https://example.test/module").unwrap();
            Ok(ModuleSource::new(
                ModuleType::JavaScript,
                ModuleSourceCode::String("export const value=42;".to_owned().into()),
                &url,
                None,
            ))
        })
    }
    #[test]
    fn one_download_has_one_consumer_and_preserves_source() {
        let store = Store::default();
        let request = request();
        let pending = store.reserve("entry", request.clone(), source).unwrap();
        let repeated = store
            .reserve("entry", request.clone(), || panic!("duplicate download"))
            .unwrap();
        assert!(Rc::ptr_eq(&block_on(pending), &block_on(repeated)));
        let mut source = block_on(store.take("entry", &request).unwrap()).unwrap();
        assert_eq!(
            source.cheap_copy_module_url_specified().as_str(),
            "https://example.test/module"
        );
        assert!(store.take("entry", &request).is_none());
        assert!(store
            .reserve("entry", request, || panic!("already claimed"))
            .is_none());
    }
    #[test]
    fn changed_script_metadata_does_not_consume_prefetch() {
        let original = request();
        let mut changes = vec![original.clone(); 4];
        changes[0].credentials = Credentials::Include;
        changes[1].nonce.push('x');
        changes[2].integrity.clear();
        changes[3].policy =
            crate::csp::Policy::new("https://example.test/", ["script-src 'none'".into()]);
        for changed in changes {
            let store = Store::default();
            drop(store.reserve("entry", original.clone(), source).unwrap());
            assert!(store
                .reserve("entry", changed.clone(), || panic!(
                    "changed speculative request"
                ))
                .is_none());
            assert!(store.take("entry", &changed).is_none());
        }
        let mut other_origin = original.clone();
        other_origin.policy = crate::csp::Policy::new("https://other.test/", []);
        assert!(!original.matches(&other_origin));
    }
    #[test]
    fn absent_and_full_cache_never_prevent_normal_load() {
        let store = Store::default();
        let request = request();
        assert!(store.take("normal", &request).is_none());
        for index in 1..LIMIT {
            drop(
                store
                    .reserve(&index.to_string(), request.clone(), source)
                    .unwrap(),
            );
        }
        assert!(store
            .reserve("overflow", request.clone(), || panic!(
                "bounded speculative work"
            ))
            .is_none());
        assert!(store.take("overflow", &request).is_none());
        assert!(store.take("1", &request).is_some());
        assert_eq!(store.0.borrow().entries.len(), LIMIT);
    }
    #[test]
    fn fetch_error_is_delivered_only_to_actual_module_load() {
        let store = Store::default();
        let request = request();
        let pending = store
            .reserve("entry", request.clone(), || {
                Box::pin(async { Err(JsErrorBox::type_error("MIME rejected")) })
            })
            .unwrap();
        block_on(pending);
        let error = block_on(store.take("entry", &request).unwrap())
            .err()
            .unwrap();
        assert!(error.to_string().contains("MIME rejected"));
    }
    #[test]
    fn retirement_cancels_pending_downloads_including_claimed_ones() {
        let store = Store::default();
        let request = request();
        let pending = store
            .reserve("entry", request.clone(), || Box::pin(future::pending()))
            .unwrap();
        let consumer = store.take("entry", &request).unwrap();
        store.retire();
        block_on(pending);
        assert!(block_on(consumer)
            .err()
            .unwrap()
            .to_string()
            .contains("retired"));
        assert!(store.0.borrow().entries.is_empty());
        assert!(store
            .reserve("later", request, || panic!("retired document"))
            .is_none());
        store.retire();
    }
    #[test]
    fn replacement_aborts_only_unclaimed_downloads() {
        let store = Store::default();
        let request = request();
        let unused = store
            .reserve("unused", request.clone(), || Box::pin(future::pending()))
            .unwrap();
        drop(store.reserve("claimed", request.clone(), source).unwrap());
        let claimed = store.take("claimed", &request).unwrap();
        assert!(store.take("normal", &request).is_none());
        store.replace_document();
        assert!(block_on(unused).borrow().as_ref().unwrap().is_err());
        assert!(block_on(claimed).is_ok());
        assert!(!store.0.borrow().entries.contains_key("unused"));
        assert!(store.0.borrow().entries.contains_key("claimed"));
        assert!(store.0.borrow().entries.contains_key("normal"));
        drop(store.reserve("new", request, source).unwrap());
        store.retire();
    }
}
