use super::*;
use serde_json::json;

async fn open(html: &str) -> (PageSession, DocumentHandle) {
    let mut page = PageSession::open(html, "https://performance.test/", "", "", 5000)
        .await
        .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let document = page
        .documents(root)
        .unwrap()
        .into_iter()
        .find(|doc| doc.is_main_frame())
        .unwrap();
    (page, document)
}

#[tokio::test(flavor = "current_thread")]
async fn real_parser_resource_and_navigation_are_bounded_nondestructive_and_trusted() {
    let (mut page, document) =
        open("<script src='data:text/javascript,window.booted%3D1'></script><p>Ready</p>").await;
    let first = page.performance_in_document(&document, 256).unwrap();
    assert_eq!(first["model"], "turbo-surf-observed-v1");
    assert!(
        first["navigation"]["domContentLoadedEventEnd"].is_number(),
        "{first}"
    );
    assert!(first["navigation"]["loadEventEnd"].is_number(), "{first}");
    assert!(first["resources_seen"].as_u64().unwrap() > 0, "{first}");
    assert_eq!(first["resources"][0]["initiatorType"], "script");
    assert!(first["resources"][0]["duration"].as_f64().unwrap() >= 0.0);
    assert!(first["resources"][0]["encodedBodySize"].is_null());
    assert_eq!(page.performance_in_document(&document, 256).unwrap(), first);
    page.eval_in_document(&document,"performance.clearResourceTimings();performance.getEntriesByType=()=>{throw Error('guest')};Object.defineProperty(PerformanceEntry.prototype,'duration',{get(){throw Error('guest')}});JSON.stringify=()=>{throw Error('guest')};Object.prototype.toJSON=()=>{throw Error('guest')};Array.prototype.toJSON=()=>{throw Error('guest')};true").await.unwrap();
    assert_eq!(page.performance_in_document(&document, 256).unwrap(), first);
    let none = page.performance_in_document(&document, 0).unwrap();
    assert_eq!(none["resources"], json!([]));
    assert_eq!(none["resources_seen"], first["resources_seen"]);
    assert_eq!(none["resources_truncated"], true);
    assert!(page
        .performance_in_document(&document, 257)
        .unwrap_err()
        .contains("256"));
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn child_frames_keep_own_observations_and_closed_documents_reject() {
    let (mut page, document) = open(r#"<script src="data:text/javascript,window.rootOnly%3D1"></script><iframe srcdoc="<p>Child</p>"></iframe>"#).await;
    let root = page.auxiliary_root_id().unwrap();
    let child = page
        .documents(root)
        .unwrap()
        .into_iter()
        .find(|doc| !doc.is_main_frame())
        .unwrap();
    assert_eq!(
        page.performance_in_document(&child, 100).unwrap()["resources_seen"],
        0
    );
    assert!(
        page.performance_in_document(&document, 100).unwrap()["resources_seen"]
            .as_u64()
            .unwrap()
            > 0
    );
    page.close_target(root).unwrap();
    assert!(page.performance_in_document(&document, 100).is_err());
    assert!(page.performance_in_document(&child, 100).is_err());
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn malformed_private_snapshot_errors_never_return_fake_success() {
    let (mut page, document) = open("<p>Fixture</p>").await;
    for (source, expected) in [
        (
            "__tsNs.performanceSnapshot=()=>false;return true;",
            "envelope",
        ),
        (
            "__tsNs.performanceSnapshot=()=>'{';return true;",
            "Invalid performance snapshot:",
        ),
        (
            "__tsNs.performanceSnapshot=()=> 'x'.repeat(2200001);return true;",
            "byte budget",
        ),
        (
            "__tsNs.performanceSnapshot=()=>{throw Error('fixture rejected')};return true;",
            "fixture rejected",
        ),
    ] {
        page.read_in_document(&document, source).unwrap();
        let error = page.performance_in_document(&document, 100).unwrap_err();
        assert!(error.contains(expected), "{error}");
    }
    page.close();
}
