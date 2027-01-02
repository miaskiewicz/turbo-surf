//! Bounded owner metadata; history state and response bodies never leave the isolate.
use super::*;
use serde_json::{json, Value};

fn response_metadata(history: &History) -> Result<Value, String> {
    let bytes = history.entries.iter().try_fold(0usize, |total, entry| {
        if entry.url.len() > 65536 {
            return Err("Frame history URL exceeds 64 KiB");
        }
        total
            .checked_add(entry.url.len())
            .filter(|bytes| *bytes <= 1024 * 1024)
            .ok_or("Frame history URL metadata exceeds 1 MiB")
    })?;
    if history.entries.len() > MAX_ENTRIES {
        return Err("Frame response history exceeds 32 entries".into());
    }
    Ok(
        json!({"entries":history.entries.iter().map(|entry|json!({"url":entry.url})).collect::<Vec<_>>(),"index":history.cursor,"url_bytes":bytes}),
    )
}
impl PageSession {
    /// Read native committed history metadata for the exact authenticated document.
    pub fn document_history_metadata(&mut self, handle: &DocumentHandle) -> Result<Value, String> {
        let _activation = self.rt.activation_key().enter();
        let selected = input_documents::resolve(&mut self.rt, handle)?;
        if handle.is_main_frame() {
            return self
                .rt
                .op_state()
                .borrow()
                .borrow::<auxiliary_pages::Pages>()
                .history_log
                .snapshot(&handle.page_id().to_string());
        }
        deno_core::scope!(scope, self.rt);
        let context = v8::Local::new(scope, selected);
        let responses = match context.get_slot::<HistorySlot>() {
            Some(history) => response_metadata(&history.0.borrow())?,
            None => json!({"entries":[],"index":0,"url_bytes":0}),
        };
        let scope = &mut v8::ContextScope::new(scope, context);
        let callback = host_capability(scope, context, "historyMetadata")
            .ok_or("Native frame history metadata unavailable")?;
        let receiver = v8::undefined(scope);
        v8::tc_scope!(let scope,scope);
        let value = callback.call(scope, receiver.into(), &[]).ok_or_else(|| {
            scope
                .exception()
                .map(|error| error.to_rust_string_lossy(scope))
                .unwrap_or_else(|| "Frame history metadata failed".into())
        })?;
        let local: Value =
            deno_core::serde_v8::from_v8(scope, value).map_err(|error| error.to_string())?;
        Ok(json!({"kind":"addressed-frame","responses":responses,"local":local}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn response(url: String) -> Rc<FrameDocument> {
        Rc::new(FrameDocument {
            history_state: None,
            local: None,
            history_action: None,
            request: None,
            response_metadata: Default::default(),
            partition: None,
            url,
            html: String::new(),
            headers: vec![],
        })
    }
    fn history(count: usize, url: &str) -> History {
        History {
            entries: vec![response(url.into()); count],
            cursor: 0,
            bytes: 0,
        }
    }
    #[test]
    fn response_projection_is_payload_free_and_checks_all_metadata_bounds() {
        assert_eq!(
            response_metadata(&history(0, "")).unwrap()["entries"],
            json!([])
        );
        assert_eq!(
            response_metadata(&history(32, "x")).unwrap()["entries"]
                .as_array()
                .unwrap()
                .len(),
            32
        );
        assert!(response_metadata(&history(33, ""))
            .unwrap_err()
            .contains("32 entries"));
        assert_eq!(
            response_metadata(&history(1, &"x".repeat(65536))).unwrap()["url_bytes"],
            65536
        );
        assert!(response_metadata(&history(1, &"x".repeat(65537)))
            .unwrap_err()
            .contains("64 KiB"));
        assert_eq!(
            response_metadata(&history(16, &"x".repeat(65536))).unwrap()["url_bytes"],
            1048576
        );
        assert!(response_metadata(&history(17, &"x".repeat(65536)))
            .unwrap_err()
            .contains("1 MiB"));
    }
}
