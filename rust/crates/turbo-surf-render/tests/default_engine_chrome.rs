//! The published default engine must expose its real native proxy capability.
#![cfg(not(turbo_surf_native_proxy))]
use serde_json::Value;
use sha2::{Digest, Sha256};
use turbo_surf_render::{stable_window_proxy, v8_version, PageSession};

#[tokio::test(flavor = "current_thread")]
async fn default_engine_matches_chrome156_language_errors_and_navigation_proxy() {
    assert!(
        stable_window_proxy(),
        "default native proxies must be reported"
    );
    assert!(v8_version().starts_with("15.8."), "{}", v8_version());
    let source = include_str!("../../../../harness/detection/engine-default-probe.js");
    let control: Value = serde_json::from_str(include_str!(
        "../../../../harness/detection/fixtures/engine_default_chrome156.json"
    ))
    .unwrap();
    assert_eq!(control["browser"], "Chrome/156.0.8078.47");
    assert_eq!(control["v8"], "15.6.75.19");
    assert_eq!(control["errors"], serde_json::json!([]));
    assert_eq!(
        control["probeSha256"],
        format!("{:x}", Sha256::digest(source.as_bytes()))
    );
    let mut page = PageSession::open(
        "<!doctype html><body>",
        "http://127.0.0.1:8080/",
        "",
        "",
        10000,
    )
    .await
    .unwrap();
    let expression = format!(
        "(async()=>JSON.stringify(await ({})))()",
        source.trim().trim_end_matches(';')
    );
    let actual: Value =
        serde_json::from_str(&page.eval_expression(&expression).await.unwrap()).unwrap();
    assert_eq!(actual, control["result"]);
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn default_engine_matches_the_engine_rows_of_the_reversion_battery() {
    let source = include_str!("../../../../harness/detection/chrome-identity-probe.js");
    let control: Value = serde_json::from_str(include_str!(
        "../../../../harness/detection/fixtures/chrome-identity-156.json"
    ))
    .unwrap();
    assert!(control["browser"]["product"]
        .as_str()
        .unwrap()
        .starts_with("Chrome/156."));
    assert_eq!(
        control["collector"]["chrome-identity-probe.js"],
        format!("{:x}", Sha256::digest(source.as_bytes()))
    );
    let mut page = PageSession::open(
        "<!doctype html><body>",
        "http://127.0.0.1:8080/",
        "",
        "",
        10000,
    )
    .await
    .unwrap();
    let expression = format!(
        "(async()=>JSON.stringify(await ({})))()",
        source.trim().trim_end_matches(';')
    );
    let actual: Value =
        serde_json::from_str(&page.eval_expression(&expression).await.unwrap()).unwrap();
    let expected = &control["js"];
    assert_eq!(actual["engine"], expected["engine"]);
    assert_eq!(
        actual["features"]["builtins"],
        expected["features"]["builtins"]
    );
    for name in [
        "Array", "String", "Object", "Math", "Promise", "Intl", "Iterator",
    ] {
        assert_eq!(
            actual["features"]["prototypes"][name], expected["features"]["prototypes"][name],
            "{name}"
        );
    }
    let mut actual_intl = actual["intl"].clone();
    let mut expected_intl = expected["intl"].clone();
    // The reversion diff treats the machine's default zone as environment noise.
    actual_intl["dateTime"]
        .as_object_mut()
        .unwrap()
        .remove("timeZone");
    expected_intl["dateTime"]
        .as_object_mut()
        .unwrap()
        .remove("timeZone");
    assert_eq!(actual_intl, expected_intl);
    page.close();
}
