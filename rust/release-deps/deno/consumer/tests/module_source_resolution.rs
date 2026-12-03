use deno_core::{
    JsRuntime, ModuleLoadOptions, ModuleLoadReferrer, ModuleLoadResponse, ModuleLoader,
    ModuleSpecifier, ResolutionKind, RuntimeOptions, StaticModuleLoader, v8,
};
use std::{cell::RefCell, rc::Rc};

const CACHE: &str = "https://cache.test/private/inline.mjs";
const SHOWN: &str = "https://shown.test/document.html";

struct SourceLoader {
    inner: StaticModuleLoader,
    mode: u8,
    loads: Rc<RefCell<Vec<String>>>,
}

impl ModuleLoader for SourceLoader {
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

    fn module_source_url(&self, specifier: &str) -> String {
        if specifier == CACHE {
            SHOWN.into()
        } else {
            specifier.into()
        }
    }

    fn get_host_defined_options<'s, 'i>(
        &self,
        scope: &mut v8::PinScope<'s, 'i>,
        name: &str,
    ) -> Option<v8::Local<'s, v8::Data>> {
        if self.mode == 0 || name != CACHE {
            return None;
        }
        if self.mode == 1 {
            return Some(deno_core::create_host_defined_options_with_kind(
                scope,
                deno_core::host_defined_options_kind::VM_DYNAMIC_IMPORT_MISSING,
            ));
        }
        let global = scope.get_current_context().global(scope);
        for name in ["decoyImport", "approvedImport"] {
            let key = v8::String::new(scope, name).unwrap();
            let value = global.get(scope, key.into()).unwrap();
            let callback = v8::Local::<v8::Function>::try_from(value).unwrap();
            let id = deno_core::register_vm_dynamic_import_callback(scope, callback);
            if name == "approvedImport" {
                return Some(deno_core::create_host_defined_options_with_kind_and_key(
                    scope,
                    deno_core::host_defined_options_kind::VM_DYNAMIC_IMPORT_CALLBACK,
                    id,
                ));
            }
        }
        unreachable!()
    }
}

fn run(mode: u8) {
    let loads = Rc::new(RefCell::new(Vec::new()));
    let loader = SourceLoader {
        inner: StaticModuleLoader::new([
            (
                ModuleSpecifier::parse(CACHE).unwrap(),
                "import * as ns from './dep.mjs'; globalThis.approvedNamespace=ns; export const value=ns.value; export const url=import.meta.url; export const resolved=import.meta.resolve('./dep.mjs'); export const dynamic=()=>import('./dep.mjs');",
            ),
            (
                ModuleSpecifier::parse("https://cache.test/private/dep.mjs").unwrap(),
                "export const value=42;",
            ),
            (
                ModuleSpecifier::parse("https://shown.test/dep.mjs").unwrap(),
                "throw Error('display URL leaked into resolution');",
            ),
        ]),
        mode,
        loads: loads.clone(),
    };
    let mut runtime = JsRuntime::new(RuntimeOptions {
        module_loader: Some(Rc::new(loader)),
        ..Default::default()
    });
    runtime
        .execute_script(
            "callbacks.js",
            r#"
        globalThis.callbackCalls=[];
        globalThis.decoyImport=()=>{throw Error('wrong callback registry key')};
        globalThis.approvedImport=(specifier, attributes)=>{
            callbackCalls.push([specifier,Object.keys(attributes)]);
            return Promise.resolve(approvedNamespace);
        };
    "#,
        )
        .unwrap();
    let blocked = mode == 1;
    let callback = mode == 2;
    let script = format!(
        r#"
        globalThis.finished=false; globalThis.failure=null;
        (async()=>{{
            const m=await import('{CACHE}');
            if(m.url!=='{SHOWN}' || m.value!==42) throw Error('source or static import changed');
            if({blocked}) {{
                try {{ await m.dynamic(); throw Error('policy escaped'); }}
                catch(error) {{ if(error.code!=='ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING') throw error; }}
            }} else if((await m.dynamic()).value!==42) throw Error('dynamic import changed');
            if(m.resolved!=='https://cache.test/private/dep.mjs') throw Error('meta resolve used display URL: '+m.resolved);
            if({callback} && JSON.stringify(callbackCalls)!=='[["./dep.mjs",[]]]') throw Error('authorized callback route changed');
            if(!{callback} && callbackCalls.length!==0) throw Error('unexpected callback');
            finished=true;
        }})().catch(error=>{{failure=String(error)}});
    "#
    );
    runtime
        .execute_script("https://caller.test/main.js", script)
        .unwrap();
    deno_core::futures::executor::block_on(runtime.run_event_loop(Default::default())).unwrap();
    runtime
        .execute_script(
            "check.js",
            "if(!finished || failure!==null) throw Error(failure || 'unfinished');",
        )
        .unwrap();
    if mode == 2 {
        run_ordinary_script_callback(&mut runtime);
    }
    assert_eq!(
        *loads.borrow(),
        vec![CACHE, "https://cache.test/private/dep.mjs"]
    );
}

#[test]
fn displayed_source_url_preserves_static_meta_and_dynamic_resolution() {
    run(0);
}

#[test]
fn displayed_source_url_preserves_missing_dynamic_callback_policy() {
    run(1);
}

#[test]
fn displayed_source_url_preserves_registered_dynamic_callback_key() {
    run(2);
}

fn run_ordinary_script_callback(runtime: &mut JsRuntime) {
    {
        deno_core::scope!(scope, runtime);
        let global = scope.get_current_context().global(scope);
        let key = v8::String::new(scope, "approvedImport").unwrap();
        let value = global.get(scope, key.into()).unwrap();
        let callback = v8::Local::<v8::Function>::try_from(value).unwrap();
        let id = deno_core::register_vm_dynamic_import_callback(scope, callback);
        let options = deno_core::create_host_defined_options_with_kind_and_key(
            scope,
            deno_core::host_defined_options_kind::VM_DYNAMIC_IMPORT_CALLBACK,
            id,
        );
        let name = v8::String::new(scope, "https://ordinary.test/script.js").unwrap();
        let origin = v8::ScriptOrigin::new(
            scope,
            name.into(),
            0,
            0,
            false,
            0,
            None,
            false,
            false,
            false,
            Some(options),
        );
        let source = v8::String::new(scope, "globalThis.hostDone=false;globalThis.hostFailure=null;import('./host-approved.mjs').then(ns=>{if(ns!==approvedNamespace)throw Error('wrong namespace');hostDone=true}).catch(error=>{hostFailure=String(error)})").unwrap();
        let script = v8::Script::compile(scope, source, Some(&origin)).unwrap();
        script.run(scope).unwrap();
    }
    deno_core::futures::executor::block_on(runtime.run_event_loop(Default::default())).unwrap();
    runtime.execute_script("host-check.js", "if(!hostDone || hostFailure!==null || JSON.stringify(callbackCalls)!=='[[\"./dep.mjs\",[]],[\"./host-approved.mjs\",[]]]')throw Error(hostFailure || 'ordinary host callback changed')").unwrap();
}
