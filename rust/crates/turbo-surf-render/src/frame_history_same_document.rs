//! Driver traversal uses the selected realm's captured local history task.
use super::*;

impl PageSession {
    pub(super) fn begin_document_local_history(
        &mut self,
        handle: &DocumentHandle,
        delta: i32,
    ) -> Result<Option<DocumentNavigation>, String> {
        let registry = document_navigation::registry(&self.rt)?;
        let owner = self
            .documents(handle.page_id())?
            .into_iter()
            .next()
            .ok_or("Frame owner is unavailable")?;
        let _activation = self.rt.activation_key().enter();
        let selected = input_documents::resolve(&mut self.rt, handle)?;
        deno_core::scope!(scope, self.rt);
        let context = v8::Local::new(scope, selected);
        let scope = &mut v8::ContextScope::new(scope, context);
        let host = context
            .get_slot::<FrameHost>()
            .and_then(|host| host.0.to_local(scope))
            .ok_or("Frame history requires a live child document")?;
        let receipt = document_navigation::retain(scope, &registry, handle, owner, host, None);
        let key = v8::BigInt::new_from_u64(scope, receipt.key);
        let delta = v8::Integer::new(scope, delta);
        v8::tc_scope!(let scope, scope);
        let result = async_owner::with_document(scope, context, |scope| {
            call_frame_helper(scope, "historyTraverseDelta", &[delta.into(), key.into()])
        })?
        .ok_or("Native local frame history could not be admitted")?;
        if result.is_null() {
            return Ok(None);
        }
        let completion = v8::Local::<v8::Promise>::try_from(result)
            .map_err(|_| "Native local frame history returned no completion")?;
        registry
            .borrow_mut()
            .get_mut(&receipt.key)
            .expect("owned navigation receipt")
            .completion = Some(v8::Global::new(scope, completion));
        Ok(Some(receipt))
    }
}
