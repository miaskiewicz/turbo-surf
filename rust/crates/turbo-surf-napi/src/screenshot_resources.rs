use crate::image_metadata::parse_metadata;
use napi::{Error, Result};
use napi_derive::napi;
use turbo_dom_raster::capture_resources;

/// Plan pixel body fetches independently from already-known intrinsic headers.
#[napi]
pub fn screenshot_capture_resources(
    html: String,
    css: String,
    width: u32,
    height: u32,
    metadata_json: String,
    options_json: String,
) -> Result<String> {
    let metadata = parse_metadata(&metadata_json)?;
    let options = crate::screenshot_options::CaptureOptions::from_json(&options_json)?;
    let viewport = crate::viewport(Some(width), Some(height));
    let source_options = options.source_options(&html, &css, viewport, Some(&metadata))?;
    let plan = capture_resources(&html, &css, viewport, &metadata, &source_options);
    serde_json::to_string(&serde_json::json!({
        "pixelUrls": plan.pixel_urls, "fragmentsExamined": plan.fragments_examined,
    }))
    .map_err(|error| Error::from_reason(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resource_plan_uses_the_same_forced_color_branch_as_capture() {
        let html = "<style>html,body{margin:0}div{width:20px;height:20px;background-image:url(none.png)}@media(forced-colors:active){div{background-image:url(active.png)}}</style><div></div>";
        let metadata = r#"{"active.png":{"width":1,"height":1},"none.png":{"width":1,"height":1}}"#;
        for (setting, want) in [("none", "none.png"), ("active", "active.png")] {
            let result = screenshot_capture_resources(
                html.into(),
                String::new(),
                120,
                60,
                metadata.into(),
                format!(r#"{{"forcedColors":"{setting}"}}"#),
            )
            .unwrap();
            let result: serde_json::Value = serde_json::from_str(&result).unwrap();
            assert_eq!(result["pixelUrls"], serde_json::json!([want]));
        }
    }
}
