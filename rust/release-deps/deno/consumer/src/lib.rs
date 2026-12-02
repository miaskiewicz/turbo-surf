#[test]
fn coherent_runtime_crypto_and_type_graph() {
    let mut runtime: deno_core::JsRuntime = deno_bench_util::create_js_runtime(|| vec![
        deno_webidl::deno_webidl::init(),
        deno_web::deno_web::init(
            deno_web::BlobStore::default_arc(), None, false,
            deno_web::InMemoryBroadcastChannel::default(),
        ),
        deno_crypto::deno_crypto::init(None),
    ]);
    let answer = runtime.execute_script("arithmetic.js", "6 * 7").unwrap();
    {
        deno_core::scope!(scope, runtime);
        let local: v8::Local<v8::Value> = v8::Local::new(scope, answer);
        let value: i32 = serde_v8::from_v8(scope, local).unwrap();
        assert_eq!(value, 42);
    }
    let key = runtime.execute_script("key.js", r#"
        globalThis.setterCalls = 0;
        Object.defineProperty(Object.prototype, 'keyData', {
            set() { globalThis.setterCalls++; }, configurable: true
        });
        const provider = Deno.core.loadExtScript('ext:deno_crypto/00_crypto.js');
        globalThis.crypto = provider.crypto;
        provider.importCryptoKeySync('raw', new Uint8Array(16),
            {name: 'AES-GCM'}, false, ['encrypt']);
    "#).unwrap();
    {
        deno_core::scope!(scope, runtime);
        let key: v8::Local<v8::Value> = v8::Local::new(scope, key);
        assert!(deno_crypto::is_crypto_key(scope, key));
        let snapshot = deno_crypto::NativeKeySnapshot::capture(scope, key).unwrap();
        assert!(snapshot.size_bytes() >= 16);
        let restored = snapshot.restore(scope);
        assert!(deno_crypto::is_crypto_key(scope, restored.into()));
        let global = scope.get_current_context().global(scope);
        let name = v8::String::new(scope, "restoredKey").unwrap();
        assert!(global.set(scope, name.into(), restored.into()).unwrap());
    }
    runtime.execute_script("check.js", r#"
        if (setterCalls !== 0) throw Error('private key bytes reached inherited setter');
        if (restoredKey.extractable !== false || restoredKey.type !== 'secret' ||
            restoredKey.algorithm.name !== 'AES-GCM' || restoredKey.usages.join() !== 'encrypt')
            throw Error('restored native key policy changed');
        delete Object.prototype.keyData;
    "#).unwrap();
}

#[test]
fn pending_module_cancel_api_does_not_register_the_infrastructure_context() {
    let mut runtime = deno_core::JsRuntime::new(Default::default());
    deno_core::scope!(scope, runtime);
    let context = scope.get_current_context();
    assert!(!deno_core::JsRuntime::cancel_module_context_pending_work(
        scope, context
    ));
}

#[test]
fn v8_158_dynamic_imports_and_callbacks_survive_gc() {
    assert!(v8::V8::get_version().starts_with("15.8."));
    let loader = deno_core::StaticModuleLoader::with(
        deno_core::ModuleSpecifier::parse("file:///answer.js").unwrap(),
        "export const answer = await Promise.resolve(42);",
    );
    let mut runtime = deno_core::JsRuntime::new(deno_core::RuntimeOptions {
        module_loader: Some(std::rc::Rc::new(loader)),
        ..Default::default()
    });
    runtime.execute_script("imports.js", r#"
        globalThis.results = [];
        import('file:///answer.js').then(m => results.push(m.answer));
        import('file:///missing.js').catch(e => results.push(e instanceof Error));
    "#).unwrap();
    runtime.v8_isolate().low_memory_notification();
    deno_core::futures::executor::block_on(runtime.run_event_loop(Default::default())).unwrap();
    runtime.v8_isolate().low_memory_notification();
    runtime.execute_script("check-imports.js", r#"
        if (results.length !== 2 || !results.includes(42) || !results.includes(true))
            throw Error('dynamic import or rejection callback lost after GC');
    "#).unwrap();
}
