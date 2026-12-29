use super::*;

fn context(deadline: std::time::Instant) -> crate::ProbeContext {
    crate::ProbeContext {
        html: "<body>pre-entry</body>".into(),
        url: "https://pre-entry.test/path".into(),
        cookies: "[]".into(),
        ua: String::new(),
        program: String::new(),
        client_hints: turbo_surf_core::request_context::ClientHints::default(),
        response_headers: Vec::new(),
        storage: BrowserStorage::default(),
        response_metadata: crate::DocumentResponseMetadata::default(),
        options: PageSessionOptions {
            identity: Some(Arc::new(crate::RenderIdentity::default())),
            ..Default::default()
        },
        deadline,
        event_log: None,
    }
}

#[test]
fn pre_entry_gate_rejects_owned_cancellation_and_expiry_before_runtime_construction() {
    let input = context(std::time::Instant::now() + std::time::Duration::from_secs(30));
    let flag = AtomicBool::new(false);
    assert!(ready(&input, &flag).is_ok());
    flag.store(true, Ordering::Release);
    assert!(ready(&input, &flag).unwrap_err().contains("canceled"));
    let expired = context(std::time::Instant::now());
    assert!(ready(&expired, &AtomicBool::new(false))
        .unwrap_err()
        .contains("deadline"));
}
