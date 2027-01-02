//! Default-profile secondary-realm module services.

pub(super) mod frame_modules {
    use super::super::*;

    pub(in crate::runtime) fn register_frame_modules<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        base: &str,
    ) -> Result<(), JsErrorBox> {
        let context = scope.get_current_context();
        if context.get_slot::<FrameRetired>().is_some()
            || context
                .get_slot::<FrameSandbox>()
                .is_some_and(|policy| policy.scripts_blocked)
        {
            return Ok(());
        }
        let loader = realm_loader(scope, context, base)?;
        if !module_preloads::register(scope, loader) {
            return Err(JsErrorBox::generic(
                "Native Page module context unavailable",
            ));
        }
        context.set_slot(Rc::new(NativePageModuleContext));
        Ok(())
    }

    fn realm_loader<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        context: v8::Local<'s, v8::Context>,
        base: &str,
    ) -> Result<NetModuleLoader, JsErrorBox> {
        let csp = context
            .get_slot::<CspHandle>()
            .ok_or_else(|| JsErrorBox::generic("Native Page module policy unavailable"))?;
        let source = context
            .get_slot::<FrameDocumentUrl>()
            .map_or_else(|| base.to_owned(), |source| source.0.clone());
        let mut top = context;
        while let Some(parent) = top.get_slot::<FrameParent>() {
            top = parent
                .0
                .to_local(scope)
                .ok_or_else(|| JsErrorBox::generic("Frame parent context unavailable"))?;
        }
        let top_level_source = top
            .get_slot::<FrameDocumentUrl>()
            .map_or_else(|| source.clone(), |source| source.0.clone());
        let credentials = ModuleCredentials::default();
        context.set_slot(Rc::new(credentials.clone()));
        let origins = Rc::new(ModuleOrigins::new(
            window_is_opaque(scope, context),
            frame_cookie_site_is_opaque(scope, context),
        ));
        context.set_slot(origins.clone());
        let state = JsRuntime::op_state_from(scope);
        let state = state.borrow();
        let storage = state.borrow::<BrowserStorage>();
        Ok(NetModuleLoader {
            diagnostic: diagnostic::from_state(&state),
            module_stages: Some(state.borrow::<ModuleStages>().clone()),
            network: state.borrow::<ModuleNetworkLog>().clone(),
            max_resource_bytes: state.borrow::<ResourceBudget>().0,
            base: base.to_owned(),
            source: source.clone(),
            top_level_source,
            origins,
            jar: csp.partition.clone().map_or_else(
                || state.borrow::<Jar>().clone(),
                |partition| partition.jar.clone(),
            ),
            ua: state.borrow::<Ua>().0.clone(),
            client_hints: state.borrow::<ClientHints>().clone(),
            http_cache: storage.http_cache(),
            storage_effects: storage.partition_response_effects(
                csp.partition.as_ref().map_or(0, |partition| partition.id),
            ),
            emulation: storage.4.clone(),
            inline_sources: state.borrow::<InlineModules>().clone(),
            credentials,
            csp: (*csp).clone(),
            worker_blob_key: None,
            blob_store: state.borrow::<blob_urls::Store>().clone(),
        })
    }

    #[op2(reentrant)]
    pub(in crate::runtime) fn op_frame_module<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        window: v8::Local<v8::Object>,
        index: u32,
    ) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
        let context = window
            .get_creation_context(scope)
            .ok_or_else(|| JsErrorBox::generic("iframe context unavailable"))?;
        if context.get_slot::<FrameRetired>().is_some()
            || context
                .get_slot::<FrameSandbox>()
                .is_some_and(|flags| flags.scripts_blocked)
        {
            return Err(JsErrorBox::generic("frame module execution is blocked"));
        }
        let policy = context
            .get_slot::<FrameScriptPolicy>()
            .ok_or_else(|| JsErrorBox::generic("frame script policy unavailable"))?;
        if !policy
            .scripts
            .iter()
            .any(|script| script.module && script.index == index as usize)
        {
            return Err(JsErrorBox::generic(
                "frame module is not authorized by its document",
            ));
        }
        let scope = &mut v8::ContextScope::new(scope, context);
        let index = v8::Integer::new_from_unsigned(scope, index);
        async_owner::with_document(scope, context, |scope| {
            call_frame_helper(scope, "executeFrameModule", &[index.into()])
        })
        .map_err(JsErrorBox::generic)?
        .ok_or_else(|| JsErrorBox::generic("frame module dispatch failed"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;

    fn registered<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        context: v8::Local<'s, v8::Context>,
    ) -> v8::Local<'s, v8::Function> {
        let core = context.get_slot::<RuntimeCore>().unwrap();
        let core = crate::context_ownership::local(scope, &core.0);
        let ops = private_boundary::frame_probe::own_value(scope, core, "ops").unwrap();
        let ops = v8::Local::<v8::Object>::try_from(ops).unwrap();
        let function =
            private_boundary::frame_probe::own_value(scope, ops, "op_frame_module").unwrap();
        v8::Local::<v8::Function>::try_from(function).unwrap()
    }

    fn rejects(
        scope: &mut v8::PinScope,
        function: v8::Local<v8::Function>,
        window: v8::Local<v8::Object>,
        index: u32,
        expected: &str,
    ) {
        v8::tc_scope!(let scope, scope);
        let receiver = v8::undefined(scope);
        let index = v8::Integer::new_from_unsigned(scope, index);
        assert!(function
            .call(scope, receiver.into(), &[window.into(), index.into()])
            .is_none());
        assert!(!scope.has_terminated());
        let exception = scope.exception().unwrap();
        assert!(exception.to_rust_string_lossy(scope).contains(expected));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn native_dispatch_rejects_classic_unknown_sandboxed_and_retired_frame_scripts() {
        let mut page = PageSession::open(
            "<iframe id=live srcdoc=\"<script>globalThis.classicRuns=1</script><script type=module>globalThis.moduleRuns=1</script>\"></iframe><iframe sandbox srcdoc=\"<script type=module>globalThis.moduleRuns=99</script>\"></iframe>",
            "https://frames.test/", "", "", 5000,
        ).await.unwrap();
        let result = page.eval("globalThis.__RESULT=JSON.stringify([document.getElementById('live').contentWindow.classicRuns,document.getElementById('live').contentWindow.moduleRuns])").await.unwrap();
        assert_eq!(result, "[1,1]");
        let contexts = page
            .rt
            .op_state()
            .borrow()
            .borrow::<FrameContexts>()
            .contexts
            .clone();
        let children: Vec<_> = {
            let _activation = page.rt.activation_key().enter();
            deno_core::scope!(scope, page.rt);
            contexts
                .into_iter()
                .filter(|context| {
                    v8::Local::new(scope, context)
                        .get_slot::<FrameParent>()
                        .is_some()
                })
                .collect()
        };
        assert_eq!(children.len(), 2);
        let infrastructure = {
            let _activation = page.rt.activation_key().enter();
            private_infrastructure::context(&mut page.rt).unwrap()
        };
        {
            let _activation = page.rt.activation_key().enter();
            deno_core::scope!(scope, page.rt);
            let infrastructure = v8::Local::new(scope, &infrastructure);
            let scope = &mut v8::ContextScope::new(scope, infrastructure);
            let function = registered(scope, infrastructure);
            for child in &children {
                let child = v8::Local::new(scope, child);
                let window = child.global(scope);
                let blocked = child
                    .get_slot::<FrameSandbox>()
                    .is_some_and(|p| p.scripts_blocked);
                if blocked {
                    rejects(
                        scope,
                        function,
                        window,
                        0,
                        "frame module execution is blocked",
                    );
                } else {
                    for index in [0, u32::MAX] {
                        rejects(
                            scope,
                            function,
                            window,
                            index,
                            "frame module is not authorized by its document",
                        );
                    }
                }
            }
        }
        page.eval("document.getElementById('live').remove() ")
            .await
            .unwrap();
        {
            let _activation = page.rt.activation_key().enter();
            deno_core::scope!(scope, page.rt);
            let infrastructure = v8::Local::new(scope, &infrastructure);
            let scope = &mut v8::ContextScope::new(scope, infrastructure);
            let function = registered(scope, infrastructure);
            let retired = children
                .iter()
                .find_map(|child| {
                    let child = v8::Local::new(scope, child);
                    child.get_slot::<FrameRetired>().map(|_| child)
                })
                .expect("removed frame must retire");
            let window = retired.global(scope);
            rejects(
                scope,
                function,
                window,
                1,
                "frame module execution is blocked",
            );
            let scope = &mut v8::ContextScope::new(scope, retired);
            super::frame_modules::register_frame_modules(scope, "https://frames.test/").unwrap();
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn detached_module_graph_cannot_be_registered_again() {
        let mut page = PageSession::open(
            r#"<iframe srcdoc="<script type=module>globalThis.moduleRuns=1</script>"></iframe>"#,
            "https://frames.test/",
            "",
            "",
            5000,
        )
        .await
        .unwrap();
        let contexts = page
            .rt
            .op_state()
            .borrow()
            .borrow::<FrameContexts>()
            .contexts
            .clone();
        let activation = page.rt.activation_key();
        let _activation = activation.enter();
        deno_core::scope!(scope, page.rt);
        let child = contexts
            .iter()
            .find_map(|context| {
                let context = v8::Local::new(scope, context);
                context.get_slot::<FrameParent>().map(|_| context)
            })
            .expect("real child document");
        assert!(child.get_slot::<NativePageModuleContext>().is_some());
        // The embedder may detach module work before retiring the document.
        // Registration must not revive the detached graph in that interval.
        JsRuntime::detach_module_context(scope, child);
        let scope = &mut v8::ContextScope::new(scope, child);
        let error = super::frame_modules::register_frame_modules(scope, "https://frames.test/")
            .expect_err("detached module graph must stay closed");
        assert_eq!(error.to_string(), "Native Page module context unavailable");
    }
}
