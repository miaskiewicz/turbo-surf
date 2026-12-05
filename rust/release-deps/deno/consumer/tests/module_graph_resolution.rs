use deno_core::{
    JsRuntime, ModuleLoadOptions, ModuleLoadReferrer, ModuleLoadResponse, ModuleLoader,
    ModuleSpecifier, ResolutionKind, RuntimeOptions, StaticModuleLoader, v8,
};
use std::{cell::RefCell, rc::Rc};

struct ObservedLoader {
    inner: StaticModuleLoader,
    events: Rc<RefCell<Vec<(String, bool, bool)>>>,
    loads: Rc<RefCell<Vec<String>>>,
}

impl ModuleLoader for ObservedLoader {
    fn resolve(
        &self,
        specifier: &str,
        referrer: &str,
        kind: ResolutionKind,
    ) -> Result<ModuleSpecifier, deno_core::error::ModuleLoaderError> {
        self.inner.resolve(specifier, referrer, kind)
    }

    fn load(
        &self,
        specifier: &ModuleSpecifier,
        referrer: Option<&ModuleLoadReferrer>,
        options: ModuleLoadOptions,
    ) -> ModuleLoadResponse {
        self.loads.borrow_mut().push(specifier.to_string());
        self.inner.load(specifier, referrer, options)
    }

    fn module_graph_ready(
        &self,
        _: &mut v8::PinScope,
        specifier: &str,
        ready: bool,
        exception: Option<v8::Local<v8::Value>>,
    ) {
        self.events
            .borrow_mut()
            .push((specifier.into(), ready, exception.is_some()));
    }
}

#[test]
fn resolve_failure_reports_original_specifier_once_and_preserves_peer() {
    let events = Rc::new(RefCell::new(Vec::new()));
    let loads = Rc::new(RefCell::new(Vec::new()));
    let loader = ObservedLoader {
        inner: StaticModuleLoader::new([(
            ModuleSpecifier::parse("https://modules.test/peer.js").unwrap(),
            "globalThis.peerRuns=(globalThis.peerRuns||0)+1; export const value=42;",
        )]),
        events: events.clone(),
        loads: loads.clone(),
    };
    let mut runtime = JsRuntime::new(RuntimeOptions {
        module_loader: Some(Rc::new(loader)),
        ..Default::default()
    });
    runtime
        .execute_script(
            "https://modules.test/main.js",
            r#"
        globalThis.finished = false;
        globalThis.failure = null;
        Promise.allSettled([
            import('unmapped-bare-specifier'),
            import('https://modules.test/peer.js'),
        ]).then(async results => {
            if(results[0].status !== 'rejected' ||
               !results[0].reason.message.includes('unmapped-bare-specifier'))
                throw Error('resolve error lost');
            if(results[1].status !== 'fulfilled' || results[1].value.value !== 42)
                throw Error('peer failed');
            const cached = await import('https://modules.test/peer.js');
            if(cached !== results[1].value || peerRuns !== 1)
                throw Error('peer cache changed');
            finished = true;
        }).catch(error => { failure = String(error); });
    "#,
        )
        .unwrap();
    deno_core::futures::executor::block_on(runtime.run_event_loop(Default::default())).unwrap();
    runtime
        .execute_script(
            "check.js",
            "if(!finished || failure !== null) throw Error(failure || 'unfinished');",
        )
        .unwrap();
    assert_eq!(*loads.borrow(), vec!["https://modules.test/peer.js"]);
    let events = events.borrow();
    assert_eq!(
        events
            .iter()
            .filter(|(name, _, _)| name == "unmapped-bare-specifier")
            .collect::<Vec<_>>(),
        vec![&("unmapped-bare-specifier".into(), false, true)]
    );
    assert_eq!(
        events
            .iter()
            .filter(
                |(name, ready, error)| name == "https://modules.test/peer.js" && *ready && !error
            )
            .count(),
        2
    );
}
