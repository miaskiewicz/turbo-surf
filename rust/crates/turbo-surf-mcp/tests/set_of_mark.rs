//! set_of_mark_screenshot (#561) over a real retained Page: the legend maps each
//! numbered mark to the right ref/role/name/bbox, and the PNG artifact carries a
//! box painted over each actionable element. Offline: an inline page with
//! absolutely-positioned elements at known coordinates, no live network.
use serde_json::{json, Value};
use turbo_dom_layout::image::decode_png_rgba;
use turbo_surf_mcp::{call_tool, Session};

const PAGE: &str = "<style>\
 html,body{margin:0;background:#fff}\
 *{box-sizing:border-box}\
 #a,#b{position:absolute;border:0;padding:0;margin:0}\
 #a{left:10px;top:10px;width:40px;height:20px}\
 #b{left:80px;top:60px;width:50px;height:24px}\
 </style>\
 <a id='a' href='/x'>A</a>\
 <button id='b'>B</button>\
 <script>window.__ready=true</script>";

async fn call(session: &mut Session, name: &str, args: Value) -> Value {
    call_tool(session, name, &args)
        .await
        .unwrap_or_else(|error| panic!("{name} failed: {error}"))
}

async fn ready(session: &mut Session) {
    for _ in 0..60 {
        if call(
            session,
            "evaluate",
            json!({"script":"window.__ready===true"}),
        )
        .await
            == Value::Bool(true)
        {
            return;
        }
        let _ = call_tool(
            session,
            "wait_for_load_state",
            &json!({"state":"networkidle","timeout_ms":500}),
        )
        .await;
    }
    panic!("page script never signalled ready");
}

fn legend_entry<'a>(report: &'a Value, reference: &str) -> &'a Value {
    report["legend"]
        .as_array()
        .expect("legend array")
        .iter()
        .find(|entry| entry["ref"] == json!(reference))
        .unwrap_or_else(|| panic!("no legend entry for {reference}"))
}

#[tokio::test(flavor = "current_thread")]
async fn marks_actionable_elements_with_legend_and_png() {
    let mut session = Session::new();
    call(
        &mut session,
        "create_page",
        json!({"url":"http://site.test/","html":PAGE}),
    )
    .await;
    ready(&mut session).await;

    let report = call(&mut session, "set_of_mark_screenshot", json!({})).await;
    assert_eq!(report["count"], json!(2));
    assert_eq!(report["truncated"], json!(false));
    assert_eq!(report["view"], json!("all"));

    // Legend maps each mark to the right identity + live-layout bbox.
    let link = legend_entry(&report, "id:a");
    assert_eq!(link["mark"], json!(1));
    assert_eq!(link["role"], json!("link"));
    assert_eq!(link["name"], json!("A"));
    assert_eq!(
        link["bbox"],
        json!({"x":10.0,"y":10.0,"width":40.0,"height":20.0})
    );

    let button = legend_entry(&report, "id:b");
    assert_eq!(button["mark"], json!(2));
    assert_eq!(button["role"], json!("button"));
    assert_eq!(
        button["bbox"],
        json!({"x":80.0,"y":60.0,"width":50.0,"height":24.0})
    );

    // The artifact is a decodable PNG with a red box painted at the link corner,
    // where a plain screenshot is white.
    let artifact = call(
        &mut session,
        "artifact_read",
        json!({"id": report["artifact_id"].as_str().unwrap()}),
    )
    .await;
    assert_eq!(artifact["mime"], json!("image/png"));
    let bytes = base64_decode(artifact["bytesBase64"].as_str().unwrap());
    let image = decode_png_rgba(&bytes).expect("artifact is a PNG");
    let idx = ((10 * image.width + 10) * 4) as usize;
    let corner = &image.rgba[idx..idx + 4];
    assert!(
        corner[0] > 200 && corner[1] < 130 && corner[2] < 130,
        "link-box corner should be painted red, got {corner:?}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn forms_view_and_mark_cap_truncate() {
    let mut session = Session::new();
    call(
        &mut session,
        "create_page",
        json!({"url":"http://site.test/","html":PAGE}),
    )
    .await;
    ready(&mut session).await;

    // forms view excludes the link, so only the button-less form set remains → 0.
    let forms = call(
        &mut session,
        "set_of_mark_screenshot",
        json!({"view":"forms"}),
    )
    .await;
    assert_eq!(forms["count"], json!(0));

    // Cap below the markable count reports truncation.
    let capped = call(
        &mut session,
        "set_of_mark_screenshot",
        json!({"max_marks":1}),
    )
    .await;
    assert_eq!(capped["count"], json!(1));
    assert_eq!(capped["truncated"], json!(true));
}

#[tokio::test(flavor = "current_thread")]
async fn static_tier_reports_unsupported() {
    let mut session = Session::new();
    // A parsed static tree (no live Page): the tool is honest that it cannot
    // place boxes without live-layout geometry.
    session.load("http://site.test/", "<a href='/x'>A</a><button>B</button>");
    let error = call_tool(&mut session, "set_of_mark_screenshot", &json!({}))
        .await
        .unwrap_err();
    assert!(error.contains("retained Page"), "got: {error}");
}

fn base64_decode(value: &str) -> Vec<u8> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    STANDARD.decode(value).expect("valid base64")
}
