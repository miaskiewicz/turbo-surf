//! Driver reads and evaluation share the same physical document reference as input.
use super::*;
use input_documents::DocumentHandle;

fn execute(
    rt: &mut JsRuntime,
    handle: &DocumentHandle,
    source: &str,
    engine: bool,
) -> Result<v8::Global<v8::Value>, String> {
    let selected = input_documents::resolve(rt, handle)?;
    deno_core::scope!(scope, rt);
    let context = v8::Local::new(scope, selected);
    let scope = &mut v8::ContextScope::new(scope, context);
    v8::tc_scope!(let scope, scope);
    let origin = if engine {
        None
    } else {
        Some(private_infrastructure::authored_script_origin(
            scope, context,
        )?)
    };
    let value = async_owner::with_document(scope, context, |scope| {
        if engine {
            crate::browser_env::run_engine_script(scope, source)
        } else {
            v8::String::new(scope, source).and_then(|code| {
                v8::Script::compile(scope, code, origin.as_ref())
                    .and_then(|script| script.run(scope))
            })
        }
    })?;
    value
        .map(|value| v8::Global::new(scope, value))
        .ok_or_else(|| {
            if scope.is_execution_terminating() {
                return "Document execution exceeded its budget".into();
            }
            scope
                .exception()
                .map(|error| error.to_rust_string_lossy(scope))
                .unwrap_or_else(|| "Document script failed".into())
        })
}

// The cache is active only while this fixed synchronous collector executes.
pub(super) fn execute_collection(
    rt: &mut JsRuntime,
    handle: &DocumentHandle,
    source: &str,
) -> Result<v8::Global<v8::Value>, String> {
    let selected = input_documents::resolve(rt, handle)?;
    let document = {
        deno_core::scope!(scope, rt);
        let context = v8::Local::new(scope, selected);
        let document = context
            .get_slot::<ActiveDocument>()
            .and_then(|active| active.0.to_local(scope))
            .ok_or("Shape document is unavailable")?;
        turbo_dom_browser_env::host_internals::document_id_of(scope, document)
    };
    let _collection = crate::live_layout_backend::McpCollection::enter(document);
    execute(rt, handle, source, true)
}

pub(super) fn result(
    rt: &mut JsRuntime,
    handle: &DocumentHandle,
    value: v8::Global<v8::Value>,
) -> Result<String, String> {
    let selected = input_documents::resolve(rt, handle)?;
    deno_core::scope!(scope, rt);
    let context = v8::Local::new(scope, selected);
    let scope = &mut v8::ContextScope::new(scope, context);
    v8::tc_scope!(let scope,scope);
    let value = v8::Local::new(scope, value);
    if value.is_undefined() {
        return Ok("null".into());
    }
    if value.is_promise() {
        return Err("Document read must return a synchronous value".into());
    }
    v8::json::stringify(scope, value)
        .map(|value| value.to_rust_string_lossy(scope))
        .filter(|value| value != "undefined")
        .ok_or_else(|| {
            scope
                .exception()
                .map(|error| error.to_rust_string_lossy(scope))
                .unwrap_or_else(|| "Document result is not JSON serializable".into())
        })
}

impl PageSession {
    /// A finite owner-supplied budget for the next command's native execution.
    pub fn set_command_budget_ms(&mut self, milliseconds: u64) -> Result<(), String> {
        if milliseconds == 0 {
            return Err("Command budget must be positive".into());
        }
        self.budget_ms = milliseconds;
        Ok(())
    }

    /// Advance ready native work once, without waiting for unrelated pending IO.
    pub async fn poll_document_work(&mut self, handle: &DocumentHandle) -> Result<(), String> {
        let key = self.rt.activation_key();
        key.during(async {
            input_documents::resolve(&mut self.rt, handle)?;
            let budget = self.budget_ms;
            // The caller may have just set the host cancel flag to true to
            // cancel a different in-flight operation whose propagation this
            // poll is meant to drive. The Watchdog's default cancel-flag
            // honor would otherwise fire terminate_execution and this poll
            // would return "Document progress exceeded its execution
            // budget" before the canceled op observed the flag.
            let execution = PollExecutionBudget::without_cancellation(self.rt.v8_isolate(), budget);
            let outcome = tokio::time::timeout(
                std::time::Duration::from_millis(budget),
                execution.run(poll_driver_turn(&mut self.rt)),
            )
            .await;
            let exceeded = execution.interrupted() || execution.expired();
            drop(execution);
            self.rt.v8_isolate().cancel_terminate_execution();
            auxiliary_navigation::retire_interrupted_frames(&mut self.rt);
            if exceeded {
                return Err("Document progress exceeded its execution budget".into());
            }
            self.finish_history_command(
                outcome.unwrap_or_else(|_| Err("Document progress timed out".into())),
            )?;
            self.poll_target_navigation_once(handle.page_id()).await
        })
        .await
    }

    /// A host-only read in exactly the document named by the issued handle.
    pub fn read_in_document(
        &mut self,
        handle: &DocumentHandle,
        source: &str,
    ) -> Result<String, String> {
        self.read_document_command(handle, source, false)
    }

    /// Fixed captured-intrinsic shaping; cache ends before JSON serialization.
    pub fn collect_mcp_shape(
        &mut self,
        handle: &DocumentHandle,
        options: &serde_json::Value,
    ) -> Result<String, String> {
        self.read_document_command(
            handle,
            &format!("return __tsNs.mcp.shape({options});"),
            true,
        )
    }

    /// Fixed control collection shares the bounded synchronous geometry scope.
    pub fn collect_mcp_controls(
        &mut self,
        handle: &DocumentHandle,
        forms_only: bool,
    ) -> Result<String, String> {
        self.read_document_command(
            handle,
            &format!("return __tsNs.mcp.controls({forms_only});"),
            true,
        )
    }

    #[cfg(test)]
    pub(crate) fn read_mcp_shape_for_test(
        &mut self,
        handle: &DocumentHandle,
        source: &str,
    ) -> Result<String, String> {
        self.read_document_command(handle, source, true)
    }

    fn read_document_command(
        &mut self,
        handle: &DocumentHandle,
        source: &str,
        shape: bool,
    ) -> Result<String, String> {
        let _activation = self.rt.activation_key().enter();
        // A cancel flag the previous command set does not carry into a fresh
        // read: the Watchdog consults host_cancel::signal on every tick, so
        // leaving a leftover flag true would terminate the read before it
        // starts. Clear it now; a new cancel for this command can be
        // installed via set_command_cancel_flag.
        if let Some(flag) = host_cancel::signal(self.rt.v8_isolate()) {
            flag.store(false, std::sync::atomic::Ordering::Release);
        }
        let watchdog = Watchdog::start(self.rt.v8_isolate(), self.budget_ms);
        let value = if shape {
            execute_collection(&mut self.rt, handle, source)
        } else {
            execute(&mut self.rt, handle, source, true)
        }
        .and_then(|value| result(&mut self.rt, handle, value));
        let exceeded = watchdog.exceeded.load(std::sync::atomic::Ordering::Relaxed);
        drop(watchdog);
        self.rt.v8_isolate().cancel_terminate_execution();
        auxiliary_navigation::retire_interrupted_frames(&mut self.rt);
        if exceeded {
            return Err("Document read exceeded its execution budget".into());
        }
        self.finish_history_command(value)
    }

    /// Evaluate authored source in the selected document and await its own result.
    pub async fn eval_in_document(
        &mut self,
        handle: &DocumentHandle,
        source: &str,
    ) -> Result<String, String> {
        self.eval_document_command(handle, source, false).await
    }

    pub(super) async fn eval_engine_in_document(
        &mut self,
        handle: &DocumentHandle,
        source: &str,
    ) -> Result<String, String> {
        self.eval_document_command(handle, source, true).await
    }

    async fn eval_document_command(
        &mut self,
        handle: &DocumentHandle,
        source: &str,
        engine: bool,
    ) -> Result<String, String> {
        let key = self.rt.activation_key();
        key.during(async {
            auxiliary_navigation::reconcile_expired_source_modules(&mut self.rt, handle.page_id())?;
            let budget = self.budget_ms;
            let execution = PollExecutionBudget::new(self.rt.v8_isolate(), budget);
            let value = tokio::time::timeout(
                std::time::Duration::from_millis(budget),
                execution.run(async {
                    let selected = input_documents::resolve(&mut self.rt, handle)?;
                    let value = execute(&mut self.rt, handle, source, engine)?;
                    let completion = {
                        deno_core::scope!(scope, self.rt);
                        let context = v8::Local::new(scope, selected);
                        let scope = &mut v8::ContextScope::new(scope, context);
                        JsRuntime::scoped_resolve(scope, value.clone())
                    };
                    execute(&mut self.rt, handle, "__tsNs.resetTimerBudget();", true)?;
                    drain_event_loop_until_completion_for(
                        &mut self.rt,
                        None,
                        Some(&value),
                        Some(handle.page_id()),
                    )
                    .await?;
                    let value = self
                        .rt
                        .with_event_loop_promise(completion, Default::default())
                        .await
                        .map_err(|error| error.to_string())?;
                    result(&mut self.rt, handle, value)
                }),
            )
            .await;
            // The supervisor's `exceeded` flag flips for both budget expiry
            // and a host cancel signal. Re-read the cancel flag directly to
            // distinguish a close_actor/cancel-flag interrupt from a plain
            // deadline bust: callers (notably opening_stdio close tests) need
            // the cancel path to say so.
            let was_interrupted = execution.interrupted() || execution.expired();
            let host_canceled = host_cancel::canceled(&host_cancel::signal(self.rt.v8_isolate()));
            drop(execution);
            self.rt.v8_isolate().cancel_terminate_execution();
            auxiliary_navigation::retire_interrupted_frames(&mut self.rt);
            if was_interrupted {
                return Err(if host_canceled {
                    "Document evaluation was interrupted".into()
                } else {
                    "Document evaluation exceeded its execution budget".into()
                });
            }
            self.finish_history_command(
                value.unwrap_or_else(|_| Err("Document evaluation timed out".into())),
            )
        })
        .await
    }

    pub fn serialize_in_document(&mut self, handle: &DocumentHandle) -> Result<String, String> {
        let _activation = self.rt.activation_key().enter();
        let selected = input_documents::resolve(&mut self.rt, handle)?;
        deno_core::scope!(scope, self.rt);
        let context = v8::Local::new(scope, selected);
        let document = context
            .get_slot::<ActiveDocument>()
            .and_then(|document| document.0.to_local(scope))
            .ok_or("Document is unavailable")?;
        let _document = turbo_dom_browser_env::host_internals::enter_document_of(scope, document);
        turbo_dom_browser_env::host_internals::with_tree(|tree| {
            turbo_dom_parser::rtdom::serialize::serialize_inner(tree, tree.root())
        })
        .ok_or_else(|| "Document has retired".into())
    }
}
