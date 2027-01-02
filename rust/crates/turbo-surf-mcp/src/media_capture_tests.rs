//! Real MCP PNG pixels use the same owner preferences as native live media.
use super::*;
const HTML:&str="<style>body{margin:0}button{border:0;background:white;width:100px;height:36px}@media (forced-colors:active){button{border:1px solid black}}</style><button></button>";
async fn border(session: &mut Session) -> [u8; 4] {
    let value = session
        .screenshot(
            &json!({"width":400,"height":220,"external_css":false,"images":false,"fonts":false}),
        )
        .await
        .unwrap();
    let png = BASE64.decode(value["base64"].as_str().unwrap()).unwrap();
    let image = turbo_dom_layout::image::decode_png_rgba(&png).unwrap();
    image.rgba[(18 * image.width * 4) as usize..(18 * image.width * 4 + 4) as usize]
        .try_into()
        .unwrap()
}
#[tokio::test]
async fn actual_mcp_pixels_follow_active_inactive_warm_changes_and_owner_isolation() {
    let mut first = Session::new();
    first.load("https://media.invalid/", HTML);
    let mut second = Session::new();
    second.load("https://media.invalid/", HTML);
    second
        .browsing_storage
        .configure_emulation(r#"{"forcedColors":"none"}"#)
        .unwrap();
    for (mode, pixel) in [
        ("none", [255, 255, 255, 255]),
        ("active", [0, 0, 0, 255]),
        ("none", [255, 255, 255, 255]),
    ] {
        first
            .browsing_storage
            .configure_emulation(&format!(r#"{{"forcedColors":"{mode}"}}"#))
            .unwrap();
        assert_eq!(border(&mut first).await, pixel, "{mode}");
        assert_eq!(border(&mut second).await, [255, 255, 255, 255]);
    }
}
#[tokio::test]
async fn unknown_and_negated_unknown_media_do_not_create_a_border() {
    for condition in [
        "(not-a-feature:yes)",
        "not (not-a-feature:yes)",
        "(forced-colors:invalid)",
    ] {
        let mut session = Session::new();
        session.load(
            "https://media.invalid/",
            &HTML.replace("(forced-colors:active)", condition),
        );
        session
            .browsing_storage
            .configure_emulation(r#"{"forcedColors":"active"}"#)
            .unwrap();
        assert_eq!(
            border(&mut session).await,
            [255, 255, 255, 255],
            "{condition}"
        );
    }
}
#[cfg(target_os = "macos")]
#[tokio::test]
async fn original_inactive_google_button_reduction_has_no_host_border() {
    let mut session = Session::new();
    session.load("https://media.invalid/", HTML);
    assert_eq!(
        session
            .browsing_storage
            .effective_media_environment()
            .forced_colors,
        Some(false)
    );
    assert_eq!(border(&mut session).await, [255, 255, 255, 255]);
}
