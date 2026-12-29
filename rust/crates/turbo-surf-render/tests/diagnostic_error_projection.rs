//! Actual native errors stay visible even when normal document loading continues.
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use turbo_surf_core::request_context::ClientHints;
use turbo_surf_render::diagnostic_request::{
    DiagnosticProfileSelection, DiagnosticRequestSnapshot,
};
use turbo_surf_render::{
    probe_document_with_context, BrowserStorage, DocumentProbeContext, PageSessionOptions,
    ProbeContext, RenderIdentity,
};

async fn run(html: &str) -> serde_json::Value {
    // Own the context's loopback endpoint. These fixtures have no external source.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/doc/page", listener.local_addr().unwrap());
    let input = DocumentProbeContext {
        context: ProbeContext {
            html: html.into(),
            url,
            cookies: "[]".into(),
            ua: String::new(),
            program: String::new(),
            client_hints: ClientHints::default(),
            response_headers: Vec::new(),
            storage: BrowserStorage::default(),
            response_metadata: Default::default(),
            options: PageSessionOptions {
                identity: Some(Arc::new(RenderIdentity::default())),
                ..Default::default()
            },
            deadline: Instant::now() + Duration::from_secs(5),
            event_log: None,
        },
        requests: DiagnosticRequestSnapshot::new(
            BTreeMap::new(),
            BTreeMap::new(),
            DiagnosticProfileSelection::RegistryDefault,
            0.0,
        )
        .unwrap(),
    };
    let value = probe_document_with_context(input).await.unwrap();
    drop(listener);
    value
}
fn assert_reported(value: &serde_json::Value, needle: &str) {
    assert_eq!(value["partial"], true, "{value}");
    assert!(
        value["errors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|error| error.as_str().is_some_and(|error| error.contains(needle))),
        "missing {needle}: {value}"
    );
}
#[tokio::test]
async fn queued_classic_exception_keeps_native_message_and_earlier_reads() {
    let value = run(
        "<body><script>navigator.vendor;throw new Error('queued-classic-control');</script></body>",
    )
    .await;
    assert_reported(&value, "queued-classic-control");
    assert!(
        value["reads"]["records"]
            .as_array()
            .unwrap()
            .iter()
            .any(|read| read["target"] == "navigator" && read["prop"] == "vendor"),
        "{value}"
    );
}
#[tokio::test]
async fn dynamic_inline_native_reentry_and_exception_keep_actual_error() {
    let value = run(r#"<body><script>
    const child=document.createElement('script');
    child.textContent="document.cookie;navigator.vendor;throw new Error('dynamic-inline-control')";
    document.body.appendChild(child);
    </script></body>"#)
    .await;
    assert_reported(&value, "dynamic-inline-control");
}
#[tokio::test]
async fn module_parse_exception_is_partial_with_native_error() {
    let value = run("<body><script type='module'>export const = ;</script></body>").await;
    assert_eq!(value["partial"], true, "{value}");
    assert!(!value["errors"].as_array().unwrap().is_empty(), "{value}");
}

#[tokio::test]
async fn module_evaluation_exception_after_graph_readiness_is_reported() {
    let value=run("<body><script type='module'>navigator.language;throw new Error('module-evaluation-control');</script></body>").await;
    assert_reported(&value, "module-evaluation-control");
    assert_eq!(value["completeScriptExecutionVerified"], false);
}
