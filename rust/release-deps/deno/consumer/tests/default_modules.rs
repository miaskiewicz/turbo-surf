//! Existing loaders need no new hooks to preserve ordinary module behavior.
use deno_core::{JsRuntime, ModuleLoader, ModuleSpecifier, RuntimeOptions, StaticModuleLoader};
use std::rc::Rc;

#[test]
fn default_loader_keeps_source_urls_cache_identity_and_error_semantics() {
    let loader = Rc::new(StaticModuleLoader::new([
        (
            ModuleSpecifier::parse("https://modules.test/main.js").unwrap(),
            "import {value} from './dependency.js'; globalThis.mainRuns=(globalThis.mainRuns||0)+1; export {value}; export const url=import.meta.url; export const text='é😀';",
        ),
        (
            ModuleSpecifier::parse("https://modules.test/dependency.js").unwrap(),
            "export const value=42;",
        ),
        (
            ModuleSpecifier::parse("https://modules.test/syntax.js").unwrap(),
            "export const = ;",
        ),
        (
            ModuleSpecifier::parse("https://modules.test/link.js").unwrap(),
            "import {absent} from './dependency.js';globalThis.invalidBody=true;",
        ),
        (
            ModuleSpecifier::parse("https://modules.test/throw.js").unwrap(),
            "throw new RangeError('owned error');",
        ),
    ]));
    assert_eq!(
        loader.module_source_url("https://modules.test/main.js"),
        "https://modules.test/main.js"
    );
    assert!(
        loader
            .module_source_code_units("https://modules.test/main.js")
            .is_none()
    );
    assert!(!loader.pump_event_loop_during_load());
    let mut runtime = JsRuntime::new(RuntimeOptions {
        module_loader: Some(loader),
        ..Default::default()
    });
    runtime.execute_script("test.js",r#"
      globalThis.finished=false;
      globalThis.failed=null;
      (async()=>{
        const first=await import('https://modules.test/main.js');
        const second=await import('https://modules.test/main.js');
        if(first!==second || mainRuns!==1)throw Error('cache identity changed');
        if(first.url!=='https://modules.test/main.js' || first.value!==42)throw Error('source URL or relative resolution changed');
        if(first.text!=='é😀' || first.text.length!==3)throw Error('default UTF-8 source changed');
        const results=await Promise.allSettled(['syntax','link','missing','throw'].map(name=>import('https://modules.test/'+name+'.js')));
        if(results.some(result=>result.status!=='rejected'))throw Error('invalid module resolved');
        if(!(results[0].reason instanceof SyntaxError) || !(results[1].reason instanceof SyntaxError))throw Error('syntax/link error class changed');
        if(!results[2].reason.message.includes('Module not found'))throw Error('load error changed');
        if(!(results[3].reason instanceof RangeError) || results[3].reason.message!=='owned error')throw Error('evaluation error changed');
        if(globalThis.invalidBody!==undefined)throw Error('unlinked body executed');
        if((await import('https://modules.test/dependency.js')).value!==42)throw Error('failed graph poisoned peer');
        finished=true;
      })().catch(error=>{failed=String(error)});
    "#).unwrap();
    deno_core::futures::executor::block_on(runtime.run_event_loop(Default::default())).unwrap();
    runtime
        .execute_script(
            "check.js",
            "if(!finished || failed!==null)throw Error(failed || 'module work did not finish')",
        )
        .unwrap();
}
