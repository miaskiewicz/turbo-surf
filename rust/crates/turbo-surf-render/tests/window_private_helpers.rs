//! Chrome does not expose host helpers or worklet-only globals on Window.
use sha2::{Digest, Sha256};
#[tokio::test(flavor = "current_thread")]
async fn window_and_frame_hide_host_helpers_while_trusted_types_still_work() {
    let oracle: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../harness/detection/fixtures/chrome-identity-156.json"
    ))
    .unwrap();
    assert_eq!(
        oracle["collector"]["chrome-identity-probe.js"],
        format!(
            "{:x}",
            Sha256::digest(include_bytes!(
                "../../../../harness/detection/chrome-identity-probe.js"
            ))
        )
    );
    let names = [
        "__name",
        "__installTtEvalShim",
        "__ttEvalShimInstalled",
        "PaintWorkletGlobalScope",
        "webkitAudioContext",
    ];
    for name in names {
        assert!(!oracle["js"]["features"]["globals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == name));
    }
    let mut page = turbo_surf_render::PageSession::open(
        "<!doctype html><iframe id='child' srcdoc='<!doctype html><body>child'></iframe>",
        "https://private-window.test/",
        "",
        "",
        10000,
    )
    .await
    .unwrap();
    let names = serde_json::to_string(&names).unwrap();
    let expression=format!("[window,document.getElementById('child').contentWindow].map(w=>{names}.filter(name=>name in w))");
    assert_eq!(
        page.eval_json_expression(&expression).await.unwrap(),
        "[[],[]]"
    );
    assert_eq!(page.eval_json_expression("(()=>{const meta=document.createElement('meta');meta.httpEquiv='Content-Security-Policy';meta.content=\"require-trusted-types-for 'script'\";document.head.appendChild(meta);trustedTypes.createPolicy('default',{createScript:source=>source});return [eval('40+2'),new Function('return 7')()];})()").await.unwrap(),"[42,7]");
    assert_eq!(
        page.eval_json_expression(&expression).await.unwrap(),
        "[[],[]]"
    );
    page.close();
}
