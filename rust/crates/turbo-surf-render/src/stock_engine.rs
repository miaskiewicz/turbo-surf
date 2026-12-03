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
        if !JsRuntime::register_module_context(scope, Rc::new(loader)) {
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
