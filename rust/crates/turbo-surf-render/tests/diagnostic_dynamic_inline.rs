//! Dynamic inline execution re-enters native cookie and diagnostic operations.
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use turbo_surf_core::request_context::ClientHints;
use turbo_surf_render::diagnostic_request::{
    DiagnosticProfileSelection, DiagnosticRequestSnapshot,
};
use turbo_surf_render::{
    probe_document_with_context, BrowserStorage, DocumentProbeContext, DocumentResponseMetadata,
    PageSessionOptions, ProbeContext, RenderIdentity,
};

#[tokio::test(flavor = "current_thread")]
async fn document_probe_dynamic_inline_cookie_reentry_records_the_actual_read_once() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "http://{}/dynamic-inline-fixture",
        listener.local_addr().unwrap()
    );
    const CHILD: &str = "const actual=document.cookie;if(!actual.split(';').some(value=>value.trim()==='inline_owner=present'))throw new Error('dynamic cookie read failed');navigator.userAgent;";
    let html = format!(
        r#"<!doctype html><body><script>
    document.cookie='inline_owner=present; Path=/';
    const child=document.createElement('script');
    child.textContent={};
    document.body.appendChild(child);
    </script></body>"#,
        serde_json::to_string(CHILD).unwrap()
    );
    let requests = DiagnosticRequestSnapshot::new(
        BTreeMap::new(),
        BTreeMap::new(),
        DiagnosticProfileSelection::RegistryDefault,
        0.,
    )
    .unwrap();
    let context = ProbeContext {
        html,
        url,
        cookies: "[]".into(),
        ua: "Inline diagnostic fixture".into(),
        program: String::new(),
        client_hints: ClientHints::default(),
        response_headers: Vec::new(),
        storage: BrowserStorage::default(),
        response_metadata: DocumentResponseMetadata::default(),
        options: PageSessionOptions {
            identity: Some(Arc::new(
                RenderIdentity::new(Some("Inline diagnostic fixture"), None).unwrap(),
            )),
            ..Default::default()
        },
        deadline: Instant::now() + Duration::from_secs(10),
        event_log: None,
    };
    let report = probe_document_with_context(DocumentProbeContext { context, requests })
        .await
        .unwrap();
    assert_eq!(report["execution"], "native-document");
    let reads = report["reads"]["records"].as_array().unwrap();
    // The child's UA read happens only after the actual native cookie getter
    // returned the expected value. Direct document getter tracing is not promised.
    assert_eq!(
        reads
            .iter()
            .filter(|row| row["target"] == "navigator"
                && row["prop"] == "userAgent"
                && row["kind"] == "get")
            .count(),
        1,
        "only the inserted script reads navigator.userAgent, once: {report}"
    );
    let read = reads
        .iter()
        .find(|row| {
            row["target"] == "navigator" && row["prop"] == "userAgent" && row["kind"] == "get"
        })
        .unwrap();
    let source = report["reads"]["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|source| source["id"] == read["sourceId"])
        .unwrap();
    assert_eq!(source["attribution"], "trusted-compile-id");
    let ledger = report["sources"].as_array().unwrap();
    assert_eq!(
        ledger.len(),
        2,
        "one outer classic and one dynamically inserted child: {report}"
    );
    let child = ledger
        .iter()
        .find(|entry| entry["id"] == source["ledgerSourceId"])
        .unwrap();
    assert_eq!(child["kind"], "classic");
    assert_eq!(
        child["script_id"], source["scriptId"],
        "join uses actual native compiler IDs"
    );
    assert_eq!(child["decoded_bytes"], CHILD.len());
    assert_eq!(child["compiled"], true);
    assert_eq!(
        child["evaluated"], true,
        "the child really returned after the getter and UA read"
    );
    assert!(report["errors"].as_array().unwrap().is_empty(), "{report}");
}
