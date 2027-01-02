use super::*;
use std::io::Write;
#[test]
fn layer_options_reject_unknown_types_limits_and_nonfinite_points() {
    let defaults = LayerCaptureOptions::default();
    assert!(defaults.validate().is_ok());
    assert!(serde_json::from_value::<LayerCaptureOptions>(json!({"surprise":true})).is_err());
    for key in ["max_items", "max_content_units", "max_bytes"] {
        for value in [json!(-1), json!(1.5), json!("3"), Value::Null] {
            assert!(serde_json::from_value::<LayerCaptureOptions>(json!({key:value})).is_err());
        }
    }
    for (key, value) in [
        ("max_items", 10001),
        ("max_content_units", 65537),
        ("max_bytes", 16 * 1024 * 1024 + 1),
    ] {
        let value: LayerCaptureOptions = serde_json::from_value(json!({key:value})).unwrap();
        assert!(value.validate().unwrap_err().contains(key));
    }
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for (x, y) in [(value, 1.), (1., value)] {
            let options = LayerCaptureOptions {
                point: Some(LayerPoint {
                    x,
                    y,
                    coordinate_space: LayerCoordinateSpace::RootViewport,
                }),
                ..LayerCaptureOptions::default()
            };
            assert!(options.validate().is_err());
        }
    }
    let empty:LayerCaptureOptions=serde_json::from_value(json!({"max_items":0,"max_content_units":0,"max_bytes":0,"include_descendant_frames":false,"detail":"structural"})).unwrap();
    assert!(empty.validate().is_err());
    for value in [json!({"max_items":0}), json!({"max_bytes":0})] {
        assert!(serde_json::from_value::<LayerCaptureOptions>(value)
            .unwrap()
            .validate()
            .is_err());
    }
    assert!(
        serde_json::from_value::<LayerCaptureOptions>(json!({"max_content_units":0}))
            .unwrap()
            .validate()
            .is_ok()
    );
    for detail in [
        LayerDetail::Structural,
        LayerDetail::Geometry,
        LayerDetail::Content,
    ] {
        assert_eq!(
            serde_json::from_value::<LayerDetail>(serde_json::to_value(detail).unwrap()).unwrap(),
            detail
        );
    }
}
#[test]
fn layer_coordinate_composition_inverse_and_spaces_use_actual_affines() {
    let a = [2., 0., 0., 3., 11., 17.];
    let b = [1., 0., 0., 1., 13., 19.];
    let p = [7., 5.];
    assert_eq!(map(compose(a, b), p), map(a, map(b, p)));
    let restored = map(inverse(a).unwrap(), map(a, p));
    assert!((restored[0] - p[0]).abs() < 1e-9 && (restored[1] - p[1]).abs() < 1e-9);
    for matrix in [
        [0.; 6],
        [f64::NAN, 0., 0., 1., 0., 0.],
        [f64::INFINITY, 0., 0., 1., 0., 0.],
    ] {
        assert!(inverse(matrix).is_err());
    }
    let point = |coordinate_space| LayerPoint {
        x: 31.,
        y: 47.,
        coordinate_space,
    };
    assert_eq!(
        point_in_frame(
            &point(LayerCoordinateSpace::RootViewport),
            a,
            [4., 8.],
            true
        )
        .unwrap(),
        Some([10., 10.])
    );
    assert_eq!(
        point_in_frame(
            &point(LayerCoordinateSpace::RootDocument),
            a,
            [4., 6.],
            true
        )
        .unwrap(),
        Some([8., 8.])
    );
    assert_eq!(
        point_in_frame(
            &point(LayerCoordinateSpace::FrameViewport),
            a,
            [4., 8.],
            true
        )
        .unwrap(),
        Some([31., 47.])
    );
    assert_eq!(
        point_in_frame(
            &point(LayerCoordinateSpace::FrameViewport),
            a,
            [4., 8.],
            false
        )
        .unwrap(),
        None
    );
}
#[test]
fn layer_byte_writer_never_accepts_overflow_or_partial_success() {
    let mut writer = BoundedWriter {
        length: 0,
        maximum: 3,
    };
    assert_eq!(writer.write(b"ab").unwrap(), 2);
    assert!(writer.flush().is_ok());
    assert!(writer.write(b"cd").is_err());
    let mut zero = BoundedWriter {
        length: 0,
        maximum: 0,
    };
    assert_eq!(zero.write(b"").unwrap(), 0);
    assert!(zero.write(b"a").is_err());
    let mut overflow = BoundedWriter {
        length: usize::MAX,
        maximum: usize::MAX,
    };
    assert!(overflow.write(b"a").is_err());
}
#[test]
fn layer_target_fragment_join_uses_selected_frame_and_native_source_only() {
    let frames = vec![
        json!({"frame_id":"1","layers":{"items":[{"fragment_id":"2","source_id":"42"},{"fragment_id":"4","source_id":"42"},{"fragment_id":"6","source_id":"43"}]}}),
        json!({"frame_id":"2","layers":{"items":[{"fragment_id":"9","source_id":"42"}]}}),
    ];
    assert_eq!(target_fragments(&frames, 1, Some("42")), ["2", "4"]);
    assert_eq!(target_fragments(&frames, 2, Some("42")), ["9"]);
    assert!(target_fragments(&frames, 3, Some("42")).is_empty());
    assert!(target_fragments(&frames, 1, Some("wrong")).is_empty());
    assert!(target_fragments(&frames, 1, None).is_empty());
}

#[test]
fn frame_access_classification_uses_host_origins_and_preserves_unknown() {
    assert_eq!(
        access_classification(Some("https://a.test"), Some("https://a.test")),
        "same_origin"
    );
    assert_eq!(
        access_classification(Some("https://b.test"), Some("https://a.test")),
        "cross_origin"
    );
    assert_eq!(
        access_classification(None, Some("https://a.test")),
        "unknown"
    );
    assert_eq!(
        access_classification(Some("https://a.test"), None),
        "unknown"
    );
}
