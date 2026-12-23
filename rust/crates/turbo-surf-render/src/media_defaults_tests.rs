use super::*;
use crate::live_layout_media::{HostMedia, ViewportMedia};

fn matches(snapshot: &CapturedMedia, source: &str) -> bool {
    let media = ViewportMedia {
        width: 400.0,
        height: 220.0,
        initial_font_size: 16.0,
        device_scale: 1.0,
        host: HostMedia::default(),
    };
    media
        .matches_with(source, &mut |feature| Ok(snapshot.feature(feature)))
        .unwrap()
}
fn actual_defaults(query: &str) -> bool {
    matches!(
        query,
        "(display-mode:browser)"
            | "(display-mode)"
            | "(scripting:enabled)"
            | "(scripting)"
            | "(color:8)"
            | "(color-index:0)"
            | "(monochrome:0)"
            | "(grid:0)"
            | "(inverted-colors:none)"
    )
}
#[test]
fn captured_keywords_preserve_actual_values_boolean_and_unknown_logic() {
    let snapshot = CapturedMedia::capture(|query| Ok(actual_defaults(query))).unwrap();
    for (query, expected) in [
        ("(display-mode:browser)", true),
        ("(DISPLAY-MODE:BROWSER)", true),
        ("(display-mode:fullscreen)", false),
        ("(display-mode)", true),
        ("not (display-mode:fullscreen)", true),
        ("(display-mode:made-up)", false),
        ("not (display-mode:made-up)", false),
        ("(inverted-colors)", false),
        ("not (inverted-colors)", true),
        ("(inverted-colors:none)", true),
        ("(scripting:enabled) and (display-mode:browser)", true),
        ("(prefers-reduced-data:reduce)", false),
        ("not (prefers-reduced-data:reduce)", false),
        ("not (made-up:yes)", false),
        ("(--custom:yes)", false),
        ("(scan:progressive)", false),
        ("(display-mode > browser)", false),
        ("(display-mode:3)", false),
    ] {
        assert_eq!(matches(&snapshot, query), expected, "{query}");
    }
}
#[test]
fn captured_numeric_values_cover_plain_boolean_ranges_intervals_and_invalid_types() {
    let snapshot = CapturedMedia::capture(|query| Ok(actual_defaults(query))).unwrap();
    for (query, expected) in [
        ("(color:8)", true),
        ("(color:24)", false),
        ("(color)", true),
        ("(color-index)", false),
        ("(monochrome:0)", true),
        ("(grid:0)", true),
        ("(grid:1)", false),
        ("(min-color:4)", true),
        ("(max-color:16)", true),
        ("(max-color:4)", false),
        ("(color > 7)", true),
        ("(color >= 8)", true),
        ("(color < 8)", false),
        ("(4 < color <= 8)", true),
        ("(8 < color < 16)", false),
        ("(0 < color < 4)", false),
        ("(color:8px)", false),
        ("not (scan:interlace)", false),
    ] {
        assert_eq!(matches(&snapshot, query), expected, "{query}");
    }
    let feature = QueryFeature::Plain {
        name: MediaFeatureName::Standard(Feature::Color),
        value: MediaFeatureValue::Number(8.0),
    };
    assert_eq!(snapshot.feature(&feature), Some(true));
    let feature = QueryFeature::Range {
        name: MediaFeatureName::Standard(Feature::DisplayMode),
        operator: Compare::GreaterThan,
        value: MediaFeatureValue::Integer(1),
    };
    assert_eq!(snapshot.feature(&feature), None);
}
#[test]
fn bounded_capture_keeps_missing_or_out_of_probe_values_unknown() {
    let snapshot = CapturedMedia::capture(|query| Ok(query == "(color:1024)")).unwrap();
    for query in [
        "(color)",
        "(color:0)",
        "not (color:8)",
        "(color >= 0)",
        "(0 <= color <= 2048)",
    ] {
        assert!(!matches(&snapshot, query), "{query}");
    }
    let snapshot = CapturedMedia::capture(|_| Ok(false)).unwrap();
    assert!(snapshot.0.is_empty());
}
#[test]
fn capture_failures_are_atomic_and_keep_the_exact_cause() {
    for failed in [
        "(prefers-reduced-data:reduce)",
        "(display-mode)",
        "(color:4)",
    ] {
        let result = CapturedMedia::capture(|query| {
            if query == failed {
                return Err(format!("fixture {failed}"));
            }
            Ok(actual_defaults(query))
        });
        assert_eq!(result.err().unwrap(), format!("fixture {failed}"));
    }
}
