//! Native boundaries must rehome foreign exceptions without reading out a DOM.
use super::*;

fn creator_value(page: &mut PageSession, source: &str) -> v8::Global<v8::Value> {
    let _activation = page.rt.activation_key().enter();
    let target = page.replaced_root_target().unwrap();
    auxiliary_pages::execute_target(
        &mut page.rt,
        turbo_dom_browser_env::host_internals::AuxiliaryContextId(target),
        source,
        false,
    )
    .unwrap()
}

fn probe_named(
    page: &mut PageSession,
    value: v8::Global<v8::Value>,
    name: &str,
) -> serde_json::Value {
    let worker = page
        .rt
        .op_state()
        .borrow()
        .borrow::<Workers>()
        .entries
        .values()
        .next()
        .unwrap()
        .clone();
    let _activation = page.rt.activation_key().enter();
    deno_core::scope!(scope, page.rt);
    let context = v8::Local::new(scope, &worker.borrow().context);
    let scope = &mut v8::ContextScope::new(scope, context);
    let key = v8::String::new(scope, name).unwrap();
    let function = context.global(scope).get(scope, key.into()).unwrap();
    let function = v8::Local::<v8::Function>::try_from(function).unwrap();
    let value = v8::Local::new(scope, value);
    let receiver = v8::undefined(scope);
    let result = function.call(scope, receiver.into(), &[value]).unwrap();
    serde_json::from_str(&result.to_rust_string_lossy(scope)).unwrap()
}

fn probe(page: &mut PageSession, value: v8::Global<v8::Value>) -> serde_json::Value {
    probe_named(page, value, "nativeBoundaryProbe")
}

#[tokio::test(flavor = "current_thread")]
async fn native_foreign_exceptions_cannot_recover_the_creator_document() {
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    page.eval(r#"
      const source=`globalThis.nativeBoundaryProbe=value=>{
        try { structuredClone({get item(){throw value}}); return '"accepted"'; }
        catch(error) { return JSON.stringify({name:error.name,message:error.message,
          ownException:error instanceof DOMException,ownTypeError:error instanceof TypeError,
          original:error===value,realm:error.constructor.constructor('return typeof document')(),node:typeof error.nodeType}); }
      };globalThis.nativeStringProbe=value=>{
        const Original=String;let calls=0;
        globalThis.String=()=>{calls++;return 'intercepted'};
        try { const result=JSON.parse(nativeBoundaryProbe(value));return JSON.stringify({calls,name:result.name,realm:result.realm}); }
        finally {globalThis.String=Original;}
      };`;
      globalThis.nativeWorker=new Worker(URL.createObjectURL(new Blob([source],{type:'text/javascript'})));
    "#).await.unwrap();
    let foreign = creator_value(
        &mut page,
        "({name:'BoundaryError',message:'foreign detail'})",
    );
    assert_eq!(
        probe(&mut page, foreign),
        serde_json::json!({"name":"BoundaryError","message":"foreign detail","ownException":true,"ownTypeError":false,"original":false,"realm":"undefined","node":"undefined"})
    );
    // Trusted native injection exercises the adapter, not a public worker API.
    let foreign_dom = creator_value(
        &mut page,
        "new DOMException('foreign host detail','QuotaExceededError')",
    );
    assert_eq!(
        probe(&mut page, foreign_dom),
        serde_json::json!({"name":"QuotaExceededError","message":"foreign host detail","ownException":true,"ownTypeError":false,"original":false,"realm":"undefined","node":"undefined"})
    );
    let poisoned = creator_value(
        &mut page,
        "({name:'TypeError',get message(){throw document}})",
    );
    assert_eq!(
        probe(&mut page, poisoned),
        serde_json::json!({"name":"TypeError","message":"Worker host operation failed","ownException":false,"ownTypeError":true,"original":false,"realm":"undefined","node":"undefined"})
    );
    let object_message = creator_value(&mut page, "({name:'BoundaryError',message:document})");
    assert_eq!(
        probe_named(&mut page, object_message, "nativeStringProbe"),
        serde_json::json!({"calls":0,"name":"BoundaryError","realm":"undefined"})
    );
    assert_eq!(page.eval_json_expression("6*7").await.unwrap(), "42");
    page.close();
}

fn with_worker(
    page: &mut PageSession,
    action: impl FnOnce(&mut v8::PinScope, u32, &Rc<RefCell<Worker>>),
) {
    let (id, worker) = page
        .rt
        .op_state()
        .borrow()
        .borrow::<Workers>()
        .entries
        .iter()
        .next()
        .map(|(id, worker)| (*id, worker.clone()))
        .unwrap();
    let _activation = page.rt.activation_key().enter();
    deno_core::scope!(scope, page.rt);
    let context = v8::Local::new(scope, &worker.borrow().context);
    let scope = &mut v8::ContextScope::new(scope, context);
    async_owner::with_document(scope, context, |scope| action(scope, id, &worker)).unwrap();
}

fn native_function<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    worker: &Rc<RefCell<Worker>>,
    name: &str,
) -> (v8::Local<'s, v8::Object>, v8::Local<'s, v8::Function>) {
    let owner = v8::Local::new(scope, &worker.borrow().owner);
    let core = owner
        .get_slot::<RuntimeCore>()
        .unwrap()
        .0
        .to_local(scope)
        .unwrap();
    let key = v8::String::new(scope, "ops").unwrap();
    let ops = core.get(scope, key.into()).unwrap();
    let ops = v8::Local::<v8::Object>::try_from(ops).unwrap();
    let key = v8::String::new(scope, name).unwrap();
    let function = ops.get(scope, key.into()).unwrap();
    let function = v8::Local::<v8::Function>::try_from(function).unwrap();
    (ops, function)
}

fn native_op(scope: &mut v8::PinScope, worker: &Rc<RefCell<Worker>>, name: &str, id: u32) {
    let (ops, function) = native_function(scope, worker, name);
    let id = v8::Integer::new_from_unsigned(scope, id);
    let outgoing = v8::Boolean::new(scope, true);
    function
        .call(scope, ops.into(), &[id.into(), outgoing.into()])
        .unwrap();
}

fn rejected<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    worker: &Rc<RefCell<Worker>>,
    name: &str,
    args: &[v8::Local<'s, v8::Value>],
    expected: &str,
) {
    v8::tc_scope!(let scope, scope);
    let (ops, function) = native_function(scope, worker, name);
    assert!(
        function.call(scope, ops.into(), args).is_none(),
        "{name} accepted invalid native input"
    );
    let exception = scope.exception().unwrap();
    let message = exception.to_rust_string_lossy(scope);
    assert!(message.contains(expected), "{name}: {message}");
    scope.reset();
}

async fn messaging_page() -> PageSession {
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    page.eval(r#"
      globalThis.nativeEvents=[];
      globalThis.nativeWorker=new Worker(URL.createObjectURL(new Blob(['onmessage=()=>{}'],{type:'text/javascript'})));
      nativeWorker.onmessage=event=>nativeEvents.push({type:event.type,data:event.data,trusted:event.isTrusted});
      nativeWorker.onmessageerror=event=>nativeEvents.push({type:event.type,data:event.data,trusted:event.isTrusted,ports:event.ports.length});
    "#).await.unwrap();
    page
}

#[tokio::test(flavor = "current_thread")]
async fn consumed_native_port_transfer_reports_messageerror_without_poisoning_owner() {
    let mut page = messaging_page().await;
    with_worker(&mut page, |scope, id, worker| {
        run_classic(
            scope,
            "const pair=new MessageChannel();postMessage(pair.port1,[pair.port1]);",
            "native-worker-transfer.js",
        )
        .unwrap();
        // A transfer is single-owner. Once moved out, the old envelope cannot deliver it.
        let transferred = worker
            .borrow()
            .outgoing
            .front()
            .unwrap()
            .take_port_transfers();
        assert_eq!(transferred.len(), 1);
        drop(transferred);
        native_op(scope, worker, "op_worker_deliver", id);
        run_classic(scope, "postMessage(42)", "native-worker-next.js").unwrap();
        native_op(scope, worker, "op_worker_deliver", id);
    });
    let events: serde_json::Value =
        serde_json::from_str(&page.eval_json_expression("nativeEvents").await.unwrap()).unwrap();
    assert_eq!(
        events,
        serde_json::json!([
            {"type":"messageerror","data":null,"ports":0,"trusted":true},
            {"type":"message","data":42,"trusted":true}
        ])
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn native_close_preserves_queued_output_but_rejects_new_parent_delivery() {
    let mut page = messaging_page().await;
    with_worker(&mut page, |scope, id, worker| {
        run_classic(scope, "postMessage(42)", "native-worker-close.js").unwrap();
        native_op(scope, worker, "op_worker_close", id);
        assert!(worker.borrow().closed);
        let context = scope.get_current_context();
        assert_eq!(owns_context(scope, context), Some(false));
        assert!(owner_context(scope, context).is_none());
        let denied = async_owner::with_document(scope, context, |_| ())
            .expect_err("closed worker cannot own new native work");
        assert!(denied.contains("retired worker"), "{denied}");
        let sources = worker.borrow().sources.clone();
        let error = register_modules(scope, "https://workers.example.test/closed.js", sources)
            .expect_err("retired worker module graph must not revive");
        assert_eq!(error.to_string(), "Worker module graph unavailable");
        let id_value = v8::Integer::new_from_unsigned(scope, id);
        let source = v8::String::new(scope, "postMessage('must not run')").unwrap();
        let url = v8::String::new(scope, "https://workers.example.test/closed.js").unwrap();
        let headers = v8::Array::new(scope, 0);
        for (name, args) in [
            (
                "op_worker_start",
                vec![id_value.into(), source.into(), url.into(), headers.into()],
            ),
            (
                "op_worker_classic",
                vec![id_value.into(), source.into(), url.into()],
            ),
            (
                "op_worker_host",
                vec![id_value.into(), source.into(), headers.into()],
            ),
        ] {
            let (ops, function) = native_function(scope, worker, name);
            assert!(function
                .call(scope, ops.into(), &args)
                .unwrap()
                .is_null_or_undefined());
        }
        let incoming = v8::Boolean::new(scope, false);
        let (ops, function) = native_function(scope, worker, "op_worker_deliver");
        assert!(function
            .call(scope, ops.into(), &[id_value.into(), incoming.into()])
            .unwrap()
            .is_null_or_undefined());

        assert_eq!(worker.borrow().outgoing.len(), 1);
    });
    page.eval("nativeWorker.postMessage('late')").await.unwrap();
    let events: serde_json::Value =
        serde_json::from_str(&page.eval_json_expression("nativeEvents").await.unwrap()).unwrap();
    assert_eq!(
        events,
        serde_json::json!([{ "type":"message","data":42,"trusted":true }])
    );
    assert!(page
        .rt
        .op_state()
        .borrow()
        .borrow::<Workers>()
        .entries
        .is_empty());
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn native_platform_ops_reject_wrong_realms_and_unknown_sources() {
    let mut page = messaging_page().await;
    with_worker(&mut page, |scope, id, worker| {
        let parent = v8::Local::new(scope, &worker.borrow().owner);
        let parent_global = parent.global(scope);
        let current = scope.get_current_context();
        let worker_global = current.global(scope);
        let source = v8::String::new(scope, "turbo-surf:worker-fetch").unwrap();
        rejected(
            scope,
            worker,
            "op_worker_platform",
            &[parent_global.into(), source.into()],
            "Worker platform owner unavailable",
        );
        rejected(
            scope,
            worker,
            "op_worker_request_source",
            &[parent_global.into()],
            "Worker request owner unavailable",
        );
        rejected(
            scope,
            worker,
            "op_worker_facts",
            &[parent_global.into()],
            "Worker global unavailable",
        );
        let source = v8::String::new(scope, "not-a-published-worker-module").unwrap();
        rejected(
            scope,
            worker,
            "op_worker_platform",
            &[worker_global.into(), source.into()],
            "Worker platform source unavailable",
        );
        let plain = v8::Context::new(scope, Default::default());
        let callback_owner = plain.global(scope);
        let url = v8::String::new(scope, "https://workers.example.test/worker.js").unwrap();
        let name = v8::String::empty(scope);
        let module = v8::Boolean::new(scope, false);
        let credentials = v8::String::new(scope, "same-origin").unwrap();
        rejected(
            scope,
            worker,
            "op_worker_create",
            &[
                callback_owner.into(),
                url.into(),
                name.into(),
                module.into(),
                credentials.into(),
            ],
            "Worker runtime unavailable",
        );
        plain.detach_global();
        rejected(
            scope,
            worker,
            "op_worker_create",
            &[
                callback_owner.into(),
                url.into(),
                name.into(),
                module.into(),
                credentials.into(),
            ],
            "Worker owner unavailable",
        );
        rejected(
            scope,
            worker,
            "op_worker_platform",
            &[callback_owner.into(), source.into()],
            "Worker platform owner unavailable",
        );
        let missing = v8::Integer::new_from_unsigned(scope, 0);
        let outgoing = v8::Boolean::new(scope, true);
        rejected(
            scope,
            worker,
            "op_worker_deliver",
            &[missing.into(), outgoing.into()],
            "Worker is no longer available",
        );
        let id = v8::Integer::new_from_unsigned(scope, id);
        let name = v8::String::new(scope, "missingCallback").unwrap();
        let args = v8::Array::new(scope, 0);
        rejected(
            scope,
            worker,
            "op_worker_host",
            &[id.into(), name.into(), args.into()],
            "Worker host callback missing",
        );
    });
    assert_eq!(page.eval_json_expression("6*7").await.unwrap(), "42");
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn failed_native_worker_bootstrap_rolls_back_registry_and_policy_ownership() {
    let mut page = messaging_page().await;
    with_worker(&mut page, |scope, id, worker| {
        let state = JsRuntime::op_state_from(scope);
        let workers = state.borrow().borrow::<Workers>().entries.len();
        let policies = state.borrow().borrow::<CspContexts>().0.len();
        let callbacks = v8::Local::new(scope, &worker.borrow().callbacks);
        let url = v8::String::new(scope, "not a valid absolute URL").unwrap();
        let name = v8::String::empty(scope);
        let module = v8::Boolean::new(scope, false);
        let credentials = v8::String::new(scope, "same-origin").unwrap();
        rejected(
            scope,
            worker,
            "op_worker_create",
            &[
                callbacks.into(),
                url.into(),
                name.into(),
                module.into(),
                credentials.into(),
            ],
            "Worker global initialization failed",
        );
        assert_eq!(state.borrow().borrow::<Workers>().entries.len(), workers);
        assert_eq!(state.borrow().borrow::<CspContexts>().0.len(), policies);
        run_classic(scope, "postMessage(42)", "surviving-worker.js").unwrap();
        assert_eq!(worker.borrow().outgoing.len(), 1);
        native_op(scope, worker, "op_worker_deliver", id);
    });
    let events: serde_json::Value =
        serde_json::from_str(&page.eval_json_expression("nativeEvents").await.unwrap()).unwrap();
    assert_eq!(
        events,
        serde_json::json!([{ "type":"message","data":42,"trusted":true }])
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn native_factory_rejects_bad_sources_and_non_functions_without_poisoning_realm() {
    let mut page = messaging_page().await;
    with_worker(&mut page, |scope, _id, _worker| {
        for source in ["(", "42", "(()=>{throw 17})()"] {
            v8::tc_scope!(let scope, scope);
            assert_eq!(
                compile_function(scope, source).unwrap_err().to_string(),
                "Worker bootstrap compilation failed"
            );
            scope.reset();
        }
        let factory = compile_function(scope, "(()=>42)").unwrap();
        let receiver = v8::undefined(scope);
        assert_eq!(
            factory
                .call(scope, receiver.into(), &[])
                .unwrap()
                .integer_value(scope),
            Some(42)
        );
    });
    assert_eq!(page.eval_json_expression("6*7").await.unwrap(), "42");
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn native_module_worker_rejects_classic_script_execution() {
    let mut page = messaging_page().await;
    page.eval(r#"
      globalThis.nativeModuleWorker=new Worker(URL.createObjectURL(new Blob(['export const value=42;'],{type:'text/javascript'})),{type:'module'});
      nativeModuleWorker.onmessage=event=>nativeEvents.push(event.data);
    "#).await.unwrap();
    let (id, worker) = page
        .rt
        .op_state()
        .borrow()
        .borrow::<Workers>()
        .entries
        .iter()
        .find(|(_, worker)| worker.borrow().module)
        .map(|(id, worker)| (*id, worker.clone()))
        .unwrap();
    {
        let _activation = page.rt.activation_key().enter();
        deno_core::scope!(scope, page.rt);
        let context = v8::Local::new(scope, &worker.borrow().context);
        let scope = &mut v8::ContextScope::new(scope, context);
        async_owner::with_document(scope, context, |scope| {
            let id = v8::Integer::new_from_unsigned(scope, id);
            let source = v8::String::new(scope, "postMessage('must not execute')").unwrap();
            let url = v8::String::new(scope, "https://workers.example.test/import.js").unwrap();
            rejected(
                scope,
                &worker,
                "op_worker_classic",
                &[id.into(), source.into(), url.into()],
                "Module workers do not support importScripts",
            );
        })
        .unwrap();
    }
    assert_eq!(
        page.eval_json_expression("nativeEvents").await.unwrap(),
        "[]"
    );
    assert_eq!(page.eval_json_expression("6*7").await.unwrap(), "42");
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn empty_worker_delivery_and_classic_script_failure_preserve_the_actor() {
    let mut page = messaging_page().await;
    with_worker(&mut page, |scope, id, worker| {
        assert!(worker.borrow().incoming.is_empty());
        assert!(worker.borrow().outgoing.is_empty());
        let (ops, deliver) = native_function(scope, worker, "op_worker_deliver");
        let identity = v8::Integer::new_from_unsigned(scope, id);
        for outgoing in [false, true] {
            let outgoing = v8::Boolean::new(scope, outgoing);
            assert!(deliver
                .call(scope, ops.into(), &[identity.into(), outgoing.into()])
                .is_some());
        }
        assert_eq!(worker.borrow().bytes, 0);
        let source = v8::String::new(scope, "throw new Error('import execution failed')").unwrap();
        let url = v8::String::new(scope, "https://workers.example.test/import-failure.js").unwrap();
        rejected(
            scope,
            worker,
            "op_worker_classic",
            &[identity.into(), source.into(), url.into()],
            "import execution failed",
        );
        run_classic(scope, "postMessage(42)", "healthy-after-import.js").unwrap();
        native_op(scope, worker, "op_worker_deliver", id);
    });
    let events: serde_json::Value =
        serde_json::from_str(&page.eval_json_expression("nativeEvents").await.unwrap()).unwrap();
    assert_eq!(
        events,
        serde_json::json!([{"type":"message","data":42,"trusted":true}])
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn failed_crypto_function_factory_preserves_existing_worker_crypto() {
    let mut page = messaging_page().await;
    with_worker(&mut page, |scope, id, worker| {
        let owner = v8::Local::new(scope, &worker.borrow().owner);
        let core = owner
            .get_slot::<RuntimeCore>()
            .unwrap()
            .0
            .to_local(scope)
            .unwrap();
        let factory =
            compile_function(scope, "()=>{throw new Error('crypto factory refused')}").unwrap();
        let error =
            crate::crypto_backend::install_with_factory(scope, core, true, factory).unwrap_err();
        assert!(error.contains("crypto factory refused"), "{error}");
        run_classic(scope, "const bytes=new Uint8Array(8);crypto.getRandomValues(bytes);postMessage({length:bytes.length,own:bytes instanceof Uint8Array,dom:typeof document})", "crypto-after-factory.js").unwrap();
        native_op(scope, worker, "op_worker_deliver", id);
    });
    let events: serde_json::Value =
        serde_json::from_str(&page.eval_json_expression("nativeEvents").await.unwrap()).unwrap();
    assert_eq!(
        events,
        serde_json::json!([{"type":"message","data":{"length":8,"own":true,"dom":"undefined"},"trusted":true}])
    );
    page.close();
}

struct CryptoCompileBudget(std::cell::Cell<u8>);

unsafe extern "C" fn interrupt_crypto_compilation(raw: v8::UnsafeRawIsolatePtr) {
    // V8 invokes this callback while this actor owns the isolate.
    let isolate = unsafe { v8::Isolate::ref_from_raw_isolate_ptr(&raw) };
    if let Some(budget) = isolate.get_slot::<CryptoCompileBudget>() {
        let completed = budget.0.get() + 1;
        budget.0.set(completed);
        if completed == 2 {
            isolate.terminate_execution();
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn crypto_bootstrap_compilation_interruption_keeps_the_worker_recoverable() {
    let mut page = messaging_page().await;
    with_worker(&mut page, |scope, id, worker| {
        let owner = v8::Local::new(scope, &worker.borrow().owner);
        let core = owner
            .get_slot::<RuntimeCore>()
            .unwrap()
            .0
            .to_local(scope)
            .unwrap();
        let factory = compile_function(scope, "(fn)=>fn").unwrap();
        scope.set_slot(CryptoCompileBudget(std::cell::Cell::new(0)));
        scope.add_call_completed_callback(interrupt_crypto_compilation);
        let result = crate::crypto_backend::install_with_factory(scope, core, true, factory);
        scope.remove_call_completed_callback(interrupt_crypto_compilation);
        scope.cancel_terminate_execution();
        let completed = scope
            .remove_slot::<CryptoCompileBudget>()
            .unwrap()
            .0
            .into_inner();
        // The interrupted evaluation also ends an outermost V8 invocation.
        assert_eq!(completed, 3);
        assert!(
            result.is_err(),
            "terminated crypto compilation was accepted"
        );
        run_classic(scope, "const random=new Uint8Array(4);crypto.getRandomValues(random);postMessage(random.byteLength)", "crypto-after-interruption.js").unwrap();
        native_op(scope, worker, "op_worker_deliver", id);
    });
    let events: serde_json::Value =
        serde_json::from_str(&page.eval_json_expression("nativeEvents").await.unwrap()).unwrap();
    assert_eq!(
        events,
        serde_json::json!([{"type":"message","data":4,"trusted":true}])
    );
    page.close();
}
