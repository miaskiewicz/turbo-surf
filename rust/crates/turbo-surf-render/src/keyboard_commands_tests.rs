//! Pure admission/resolution branch coverage for the granular keyboard protocol.
//! Event dispatch, defaults and the V8 seam ops are proven behaviorally in
//! `tests/native_keyboard.rs`; this file covers every layout/validation arm.
use super::*;
use serde_json::json;

fn resolve(command: Value) -> Result<Value, String> {
    let parsed: KeyboardCommand =
        serde_json::from_value(command).expect("command parses for this test");
    parsed.resolve()
}

#[test]
fn code_resolution_covers_every_layout_class_and_rejects_unknown() {
    assert!(matches!(
        resolve_code("KeyA"),
        Some(KeyShape::Printable { .. })
    ));
    assert!(matches!(
        resolve_code("Digit5"),
        Some(KeyShape::Printable { .. })
    ));
    assert!(matches!(
        resolve_code("Space"),
        Some(KeyShape::Printable { .. })
    ));
    assert!(matches!(
        resolve_code("Minus"),
        Some(KeyShape::Printable { .. })
    ));
    assert!(matches!(
        resolve_code("Enter"),
        Some(KeyShape::Named { .. })
    ));
    assert!(matches!(
        resolve_code("ShiftRight"),
        Some(KeyShape::Modifier { location: 2, .. })
    ));
    assert!(resolve_code("CapsLock").is_none());
    assert!(resolve_code("Numpad1").is_none());
    assert!(resolve_code("KeyΩ").is_none());
}

#[test]
fn letter_and_digit_code_edge_cases() {
    assert_eq!(letter_code("KeyZ"), Some('z'));
    assert_eq!(letter_code("Key"), None);
    assert_eq!(letter_code("KeyAB"), None);
    assert_eq!(letter_code("Keya"), None);
    assert_eq!(letter_code("Digit1"), None);
    assert_eq!(digit_code("Digit0"), Some('0'));
    assert_eq!(digit_code("Digit"), None);
    assert_eq!(digit_code("Digit12"), None);
    assert_eq!(digit_code("DigitX"), None);
}

#[test]
fn character_resolution_maps_every_admitted_class_and_rejects_unicode() {
    let cases = [
        ('q', "KeyQ", false),
        ('Q', "KeyQ", true),
        ('7', "Digit7", false),
        (' ', "Space", false),
        ('-', "Minus", false),
        ('_', "Minus", true),
        ('!', "Digit1", true),
    ];
    for (ch, code, shift) in cases {
        let mapped = resolve_char(ch).expect("admitted");
        assert_eq!(mapped.code, code, "{ch}");
        assert_eq!(mapped.shift, shift, "{ch}");
        assert_eq!(mapped.key, ch);
    }
    assert!(resolve_char('ß').is_none());
    assert!(resolve_char('€').is_none());
    assert!(resolve_symbol('a').is_none());
}

#[test]
fn down_resolves_assertions_and_optional_repeat() {
    let value = resolve(json!({"op":"down","code":"KeyA"})).unwrap();
    assert_eq!(value["op"], "down");
    assert_eq!(value["kd"]["code"], "KeyA");
    assert_eq!(value["kd"]["unshifted"], "a");
    assert_eq!(value["kd"]["shifted"], "A");
    assert_eq!(value["kd"]["keyCode"], 65);
    assert!(value.get("repeat").is_none());

    let repeated = resolve(json!({"op":"down","code":"KeyA","repeat":true})).unwrap();
    assert_eq!(repeated["repeat"], true);

    assert!(resolve(json!({"op":"down","code":"KeyA","key":"a","location":0})).is_ok());
    assert!(resolve(json!({"op":"down","code":"KeyA","key":"b"}))
        .unwrap_err()
        .contains("key assertion"));
    assert!(resolve(json!({"op":"down","code":"KeyA","location":2}))
        .unwrap_err()
        .contains("location assertion"));
    assert!(resolve(json!({"op":"down","code":"Nope"}))
        .unwrap_err()
        .contains("not in the layout"));
}

#[test]
fn modifier_and_named_descriptors_carry_their_fields() {
    let up = resolve(json!({"op":"up","code":"ShiftLeft"})).unwrap();
    assert_eq!(up["op"], "up");
    assert_eq!(up["kd"]["modifier"], true);
    assert_eq!(up["kd"]["name"], "Shift");
    assert_eq!(up["kd"]["location"], 1);

    let named = resolve(json!({"op":"down","code":"Backspace"})).unwrap();
    assert_eq!(named["kd"]["key"], "Backspace");
    assert_eq!(named["kd"]["edit"], "deleteBackward");

    // Named-key assertion path.
    assert!(resolve(json!({"op":"up","code":"Enter","key":"Enter"})).is_ok());
    // Modifier assertion path.
    assert!(resolve(json!({"op":"up","code":"MetaRight","key":"Meta","location":2})).is_ok());
}

#[test]
fn press_resolves_chords_and_rejects_bad_shapes() {
    let value = resolve(
        json!({"op":"press","code":"KeyA","modifiers":["Shift","ControlRight"],"hold_ms":40}),
    )
    .unwrap();
    assert_eq!(value["op"], "press");
    assert_eq!(value["holdMs"], 40);
    assert_eq!(value["main"]["code"], "KeyA");
    assert_eq!(value["chord"][0]["code"], "ShiftLeft");
    assert_eq!(value["chord"][1]["code"], "ControlRight");

    assert!(resolve(json!({"op":"press","code":"ShiftLeft"}))
        .unwrap_err()
        .contains("must not be a modifier"));
    assert!(
        resolve(json!({"op":"press","code":"KeyA","modifiers":["Shift","ShiftLeft"]}))
            .unwrap_err()
            .contains("unique")
    );
    assert!(
        resolve(json!({"op":"press","code":"KeyA","modifiers":["KeyB"]}))
            .unwrap_err()
            .contains("modifier keys")
    );
    assert!(
        resolve(json!({"op":"press","code":"KeyA","modifiers":["Nope"]}))
            .unwrap_err()
            .contains("known key")
    );
    assert!(resolve(json!({"op":"press","code":"KeyA","hold_ms":10001}))
        .unwrap_err()
        .contains("hold_ms"));
    assert!(resolve(json!({"op":"press","code":"Nope"}))
        .unwrap_err()
        .contains("not in the layout"));
    assert!(resolve(json!({"op":"press","code":"KeyA","key":"z"}))
        .unwrap_err()
        .contains("key assertion"));
}

#[test]
fn type_resolves_mixed_text_and_enforces_bounds() {
    let value = resolve(json!({"op":"type","text":"aB!","hold_ms":30,"interval_ms":20})).unwrap();
    assert_eq!(value["op"], "type");
    assert_eq!(value["holdMs"], 30);
    assert_eq!(value["intervalMs"], 20);
    assert_eq!(
        value["keys"][0],
        json!({"code":"KeyA","keyCode":65,"location":0,"key":"a","shift":false})
    );
    assert_eq!(value["keys"][1]["shift"], true);
    assert_eq!(value["keys"][2]["code"], "Digit1");

    assert!(resolve(json!({"op":"type","text":"aßc"}))
        .unwrap_err()
        .contains("position 1"));
    assert!(resolve(json!({"op":"type","text":"a","hold_ms":10001}))
        .unwrap_err()
        .contains("hold_ms"));
    assert!(resolve(json!({"op":"type","text":"a","interval_ms":10001}))
        .unwrap_err()
        .contains("interval_ms"));

    let long = "a".repeat(MAX_TEXT_BYTES + 1);
    assert!(resolve(json!({"op":"type","text":long}))
        .unwrap_err()
        .contains("UTF-8 bytes"));
    // Exactly MAX_TYPED_KEYS passes; one more mapped key rejects before the byte cap.
    assert!(resolve(json!({"op":"type","text":"a".repeat(MAX_TYPED_KEYS)})).is_ok());
    assert!(
        resolve(json!({"op":"type","text":"a".repeat(MAX_TYPED_KEYS + 1)}))
            .unwrap_err()
            .contains("mapped keys")
    );
    assert!(resolve(json!({"op":"type","text":""})).unwrap()["keys"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
fn validated_steps_passes_through_and_rejects() {
    let steps = json!([
        {"focus":"#a"},
        {"keyboard":{"op":"down","code":"KeyA"}},
        {"mouse":{"kind":"down"}}
    ]);
    let out = validated_steps(&steps).unwrap();
    assert_eq!(out[0], json!({"focus":"#a"}));
    assert_eq!(out[1]["keyboard"]["op"], "down");
    assert_eq!(out[2], json!({"mouse":{"kind":"down"}}));

    assert!(validated_steps(&json!({})).unwrap_err().contains("array"));
    assert!(validated_steps(&json!([{"keyboard":{"op":"spin"}}]))
        .unwrap_err()
        .contains("Invalid keyboard command"));
    assert!(validated_steps(&json!([{"keyboard":{"op":"down","code":"Nope"}}])).is_err());
}

#[test]
fn command_steps_builds_and_propagates_errors() {
    let ok = command_steps(&[KeyboardCommand::Down {
        code: "KeyA".into(),
        key: None,
        location: None,
        repeat: None,
    }])
    .unwrap();
    assert_eq!(ok[0]["keyboard"]["op"], "down");
    assert!(command_steps(&[KeyboardCommand::Type {
        text: "ß".into(),
        hold_ms: 0,
        interval_ms: 0,
    }])
    .is_err());
}

#[test]
fn caret_key_names_map_and_reject() {
    for name in [
        "caretLeft",
        "caretRight",
        "caretUp",
        "caretDown",
        "home",
        "end",
    ] {
        assert!(caret_key(name).is_some(), "{name}");
    }
    assert!(caret_key("deleteBackward").is_none());
}
