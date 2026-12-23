use super::*;
const HTML: &str = "<style>html,body{margin:0;background:white}button{border:0;background:white;width:100px;height:36px}@media(forced-colors:active){button{border:1px solid black}}</style><button></button>";

#[test]
fn media_options_validate_typed_overrides_and_explicit_host_resets() {
    for json in [
        r#"{"forcedColors":"active","colorScheme":"dark"}"#,
        r#"{"forcedColors":"none","colorScheme":"light"}"#,
        r#"{"forcedColors":null,"colorScheme":null}"#,
        r#"{"colorScheme":"no-preference"}"#,
    ] {
        assert!(CaptureOptions::from_json(json).is_ok(), "{json}");
    }
    for json in [
        r#"{"forcedColors":"unknown"}"#,
        r#"{"forcedColors":false}"#,
        r#"{"forcedColors":42}"#,
        r#"{"colorScheme":"bad"}"#,
        r#"{"colorScheme":false}"#,
    ] {
        assert!(CaptureOptions::from_json(json).is_err(), "{json}");
    }
}

#[test]
fn explicit_media_controls_actual_border_pixels_without_os_palette_emulation() {
    let viewport = Viewport {
        width: 120,
        height: 60,
    };
    for (value, edge) in [
        ("none", [255, 255, 255]),
        ("active", [0, 0, 0]),
        ("none", [255, 255, 255]),
    ] {
        let config = CaptureOptions::from_json(&format!(
            r#"{{"forcedColors":"{value}","colorScheme":"light"}}"#
        ))
        .unwrap();
        let assets = ImageAssets::new();
        let png = config
            .with_options(HTML, "", viewport, &assets, None, |options| {
                assert_eq!(options.media.forced_colors, value == "active");
                turbo_dom_raster::screenshot_png_with_options(HTML, "", viewport, &assets, options)
            })
            .unwrap();
        let pixels = image::load_from_memory(&png).unwrap().to_rgb8();
        assert_eq!(pixels.get_pixel(0, 18).0, edge);
        assert_eq!(pixels.get_pixel(2, 18).0, [255, 255, 255]);
        assert_eq!(pixels.get_pixel(100, 18).0, [255, 255, 255]);
    }
}

#[test]
fn actual_host_unknown_is_rejected_only_when_source_cascade_depends_on_it() {
    let viewport = Viewport {
        width: 120,
        height: 60,
    };
    let config = CaptureOptions::default();
    let host = config
        .media_storage()
        .unwrap()
        .effective_media_environment();
    for query in [
        "(forced-colors:active)",
        "(forced-colors:none)",
        "not (forced-colors:active)",
    ] {
        let css = format!("@media {query} {{button{{border:1px solid black}}}}");
        let result = config.source_options("<button></button>", &css, viewport, None);
        if let Some(forced_colors) = host.forced_colors {
            assert_eq!(result.unwrap().media.forced_colors, forced_colors);
        } else {
            assert!(result.err().unwrap().to_string().contains("Forced-colors"));
        }
    }
    for css in [
        "",
        "@media print and (forced-colors:active){button{border:1px solid black}}",
    ] {
        assert!(config
            .source_options("<button></button>", css, viewport, None)
            .is_ok());
    }
}
#[test]
fn source_options_reject_invalid_internal_media_before_raster_preparation() {
    let viewport = Viewport {
        width: 120,
        height: 60,
    };
    for config in [
        CaptureOptions {
            forced_colors: Some("bad".into()),
            ..Default::default()
        },
        CaptureOptions {
            color_scheme: Some("bad".into()),
            ..Default::default()
        },
    ] {
        assert!(config
            .source_options("<button></button>", "", viewport, None)
            .is_err());
    }
}
