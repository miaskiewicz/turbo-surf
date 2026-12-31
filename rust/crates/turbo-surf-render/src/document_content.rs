use super::*;

#[op2(reentrant)]
pub(super) fn op_replace_document_content<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    html: v8::Local<'s, v8::String>,
) -> Result<v8::Local<'s, v8::Array>, JsErrorBox> {
    let units = crate::browser_env::string_code_units(scope, html);
    crate::live_layout_backend::clear_document_images(scope, document);
    let scripts = crate::browser_env::replace_document_content(scope, document, &units)
        .map_err(JsErrorBox::generic)?;
    if let Some(context) = document.get_creation_context(scope) {
        initial_hydration::replaced_content(context);
        if let Some(policy) = context.get_slot::<CspHandle>() {
            policy.module_preloads.replace_document();
        }
    }
    let values = scripts
        .into_iter()
        .map(Into::into)
        .collect::<Vec<v8::Local<v8::Value>>>();
    Ok(v8::Array::new_with_elements(scope, &values))
}

impl PageSession {
    /// Replace the active document contents while keeping its Window and native document.
    pub async fn set_content(
        &mut self,
        html: &str,
        wait_until: &str,
        timeout_ms: Option<u64>,
    ) -> Result<String, String> {
        if self.closed {
            return Err("Page session is closed".into());
        }
        if !matches!(wait_until, "load" | "domcontentloaded" | "networkidle") {
            return Err(format!("Unsupported setContent waitUntil: {wait_until}"));
        }
        let budget = timeout_ms
            .filter(|value| *value > 0)
            .unwrap_or(self.budget_ms);
        let caller = timeout_ms
            .filter(|value| *value > 0)
            .map(|value| std::time::Instant::now() + std::time::Duration::from_millis(value));
        let execution = AsyncEntryBudget::new(self.rt.v8_isolate(), self.budget_ms, caller);
        let key = self.rt.activation_key();
        let result = key
            .during(execution.run(true, Box::pin(self.set_content_active(html, wait_until))))
            .await;
        let outcome = execution.finish();
        self.rt.v8_isolate().cancel_terminate_execution();
        auxiliary_navigation::retire_interrupted_frames(&mut self.rt);
        let error = if outcome.caller_expired {
            format!("setContent timeout after {budget}ms")
        } else {
            outcome.error(format!("setContent timeout after {}ms", self.budget_ms))
        };
        let result = if outcome.exceeded {
            Err(error.clone())
        } else {
            result
        };
        let result = self.finish_history_command(result);
        if outcome.interrupted {
            return Err(error);
        }
        result?;
        self.follow_form_navigation().await?;
        self.serialize_checked()
    }

    async fn set_content_active(&mut self, html: &str, wait_until: &str) -> Result<(), String> {
        self.apply_set_content_html(html).await?;
        self.finish_set_content(wait_until).await
    }

    /// Replace the document body and drive the parser + initial hydrate + any
    /// module scripts through to DOMContentLoaded-ready state.
    async fn apply_set_content_html(&mut self, html: &str) -> Result<(), String> {
        let content = {
            deno_core::scope!(scope, self.rt);
            let value: v8::Local<v8::Value> = v8::String::new(scope, html)
                .ok_or("Document content allocation failed")?
                .into();
            v8::Global::new(scope, value)
        };
        namespace_call(&mut self.rt, "resetTimerBudget", &[])?;
        run_lifecycle(&mut self.rt, "documentLoading")?;
        namespace_call(
            &mut self.rt,
            "replaceDocumentContent",
            &[HostArg::Value(content)],
        )?;
        namespace_call(&mut self.rt, "startInitialHydrate", &[])?;
        drain_event_loop_until(&mut self.rt, Some("initialHydrateDone")).await?;
        let base = self.rt.op_state().borrow().borrow::<Base>().0.clone();
        drain_module_scripts(&mut self.rt, &base).await
    }

    /// Dispatch DOMContentLoaded + load as the chosen waitUntil requires.
    /// For `load`/`networkidle` the follow-up drain drives the full event
    /// loop (DCL-listener microtasks, document resources, load listeners).
    /// For `domcontentloaded` we intentionally return without running a
    /// full drain: unrelated `<script async src>` resources are allowed to
    /// stay in flight, and the sync DOM listeners that
    /// dispatchDocumentInteractive invokes have already pushed their side
    /// effects during the lifecycle call itself.
    async fn finish_set_content(&mut self, wait_until: &str) -> Result<(), String> {
        run_lifecycle(&mut self.rt, "dispatchDocumentInteractive")?;
        if wait_until == "domcontentloaded" {
            namespace_call(&mut self.rt, "scheduleContentLoad", &[])?;
            return Ok(());
        }
        drain_event_loop_until(&mut self.rt, Some("documentLoadReady")).await?;
        run_lifecycle(&mut self.rt, "dispatchDocumentComplete")?;
        // Give load-listener microtasks (and anything they queue) a chance
        // to settle before the caller observes side effects; the drain is
        // safe on this branch because the "load" milestone implies every
        // blocking resource has already completed.
        drain_event_loop(&mut self.rt).await?;
        if wait_until == "networkidle" {
            drain_to_quiescence(&mut self.rt).await?;
        }
        Ok(())
    }
}
