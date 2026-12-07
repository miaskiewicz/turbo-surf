//! Branch coverage for the #543 keyboard/gestures/input_profile facade. Every parse,
//! profile-merge, step-building and schema branch is exercised with a concrete
//! assertion; errors never carry key text.
use super::*;
use crate::Session;
use serde_json::json;

const VIEWPORT: [f64; 2] = [800.0, 600.0];

// --------------------------------------------------------------------------- keyboard

#[test]
fn keyboard_edges_presses_and_type_resolve_to_native_ops() {
    assert_eq!(
        keyboard_steps(&json!({"action":"down","code":"KeyA"})).unwrap(),
        json!([{"keyboard":{"op":"down","code":"KeyA"}}])
    );
    assert_eq!(
        keyboard_steps(
            &json!({"action":"down","code":"KeyA","key":"a","location":0,"repeat":true})
        )
        .unwrap(),
        json!([{"keyboard":{"op":"down","code":"KeyA","key":"a","location":0,"repeat":true}}])
    );
    assert_eq!(
        keyboard_steps(&json!({"action":"up","code":"ShiftLeft","location":1})).unwrap(),
        json!([{"keyboard":{"op":"up","code":"ShiftLeft","location":1}}])
    );
    assert_eq!(
        keyboard_steps(
            &json!({"action":"press","code":"KeyC","modifiers":["Control"],"hold_ms":40})
        )
        .unwrap(),
        json!([{"keyboard":{"op":"press","code":"KeyC","modifiers":["Control"],"hold_ms":40}}])
    );
    assert_eq!(
        keyboard_steps(&json!({"action":"press","code":"Enter","key":"Enter","location":0}))
            .unwrap(),
        json!([{"keyboard":{"op":"press","code":"Enter","key":"Enter","location":0,"modifiers":[],"hold_ms":0}}])
    );
    assert_eq!(
        keyboard_steps(&json!({"action":"type","text":"hi","hold_ms":5,"interval_ms":9})).unwrap(),
        json!([{"keyboard":{"op":"type","text":"hi","hold_ms":5,"interval_ms":9}}])
    );
    assert_eq!(
        keyboard_steps(&json!({"action":"type","text":"x"})).unwrap(),
        json!([{"keyboard":{"op":"type","text":"x","hold_ms":0,"interval_ms":0}}])
    );
}

#[test]
fn keyboard_rejects_bad_actions_fields_and_insert_text_without_leaking_text() {
    assert!(keyboard_steps(&json!({})).unwrap_err().contains("action"));
    assert!(keyboard_steps(&json!({"action":2}))
        .unwrap_err()
        .contains("action"));
    let unsupported = keyboard_steps(&json!({"action":"insert_text","text":"secret"})).unwrap_err();
    assert!(unsupported.contains("not an admitted native capability"));
    assert!(!unsupported.contains("secret"));
    assert!(keyboard_steps(&json!({"action":"spin"}))
        .unwrap_err()
        .contains("down, up, press"));
    assert!(keyboard_steps(&json!({"action":"down"}))
        .unwrap_err()
        .contains("code"));
    assert!(keyboard_steps(&json!({"action":"type"}))
        .unwrap_err()
        .contains("text"));
    // repeat only applies to down.
    assert!(
        keyboard_steps(&json!({"action":"up","code":"KeyA","repeat":true}))
            .unwrap_err()
            .contains("down action")
    );
    // field-type rejections.
    assert!(
        keyboard_steps(&json!({"action":"down","code":"KeyA","key":1}))
            .unwrap_err()
            .contains("'key'")
    );
    assert!(
        keyboard_steps(&json!({"action":"down","code":"KeyA","location":3}))
            .unwrap_err()
            .contains("location")
    );
    assert!(
        keyboard_steps(&json!({"action":"down","code":"KeyA","location":"x"}))
            .unwrap_err()
            .contains("location")
    );
    assert!(
        keyboard_steps(&json!({"action":"down","code":"KeyA","repeat":1}))
            .unwrap_err()
            .contains("boolean")
    );
    assert!(
        keyboard_steps(&json!({"action":"press","code":"KeyC","modifiers":"Control"}))
            .unwrap_err()
            .contains("array")
    );
    assert!(
        keyboard_steps(&json!({"action":"press","code":"KeyC","modifiers":[1]}))
            .unwrap_err()
            .contains("strings")
    );
    assert!(
        keyboard_steps(&json!({"action":"press","code":"KeyC","hold_ms":20000}))
            .unwrap_err()
            .contains("hold_ms")
    );
}

// ----------------------------------------------------------------------- input_profile

#[test]
fn input_profile_get_set_reset_round_trips_and_validates() {
    let mut session = Session::default();
    // get with no default → library baseline (human-v1: curved/eased/speed/range).
    let base = run_input_profile(&mut session, &json!({})).unwrap();
    assert_eq!(base["has_session_default"], false);
    assert_eq!(base["version"], GESTURE_PROFILE_VERSION);
    assert_eq!(base["profile"]["path"], "curved");
    assert_eq!(base["profile"]["velocity"], "eased");
    assert!(base["profile"]["motion_budget"]["speed"].is_object());
    assert!(base["profile"]["temporal_factor"]["lo"].is_number());

    // explicit get operation covers the default-less get arm again.
    run_input_profile(&mut session, &json!({"operation":"get"})).unwrap();

    // set a direct profile → duration budget + fixed factor + linear path.
    let set = run_input_profile(
        &mut session,
        &json!({"operation":"set","profile":{"mode":"direct"}}),
    )
    .unwrap();
    assert_eq!(set["has_session_default"], true);
    assert_eq!(set["profile"]["path"], "linear");
    assert_eq!(set["profile"]["velocity"], "linear");
    assert!(set["profile"]["motion_budget"]["duration_ms"].is_number());
    assert_eq!(set["profile"]["temporal_factor"], "fixed");
    assert!(session.gesture_profile.is_some());

    // a logarithmic velocity override exercises that summary arm.
    let logn = run_input_profile(
        &mut session,
        &json!({"operation":"set","profile":{"velocity":"logarithmic"}}),
    )
    .unwrap();
    assert_eq!(logn["profile"]["velocity"], "logarithmic");

    // reset drops the default.
    let reset = run_input_profile(&mut session, &json!({"operation":"reset"})).unwrap();
    assert_eq!(reset["has_session_default"], false);
    assert!(session.gesture_profile.is_none());
}

#[test]
fn input_profile_rejects_missing_profile_bad_operation_and_contradiction() {
    let mut session = Session::default();
    assert!(run_input_profile(&mut session, &json!({"operation":"set"}))
        .unwrap_err()
        .contains("requires a 'profile'"));
    assert!(
        run_input_profile(&mut session, &json!({"operation":"spin"}))
            .unwrap_err()
            .contains("get, set or reset")
    );
    // duration budget + varying factor is a resolve-time contradiction; nothing stored.
    let conflict = run_input_profile(
        &mut session,
        &json!({"operation":"set","profile":{"motion_budget":{"duration_ms":100},"temporal_factor":{"lo":0.9,"hi":1.1}}}),
    )
    .unwrap_err();
    assert!(conflict.contains("duration"));
    assert!(session.gesture_profile.is_none());
}

// --------------------------------------------------------------------------- parse_patch

#[test]
fn parse_patch_accepts_every_field_and_rejects_unknown() {
    let full = json!({
        "mode":"human-v1","path":"curved","curvature":0.2,"velocity":"eased",
        "ease":{"attack":0.2,"cruise":0.6,"decay":0.2},
        "motion_budget":{"speed":{"min":0.5,"max":1.5}},
        "temporal_factor":{"lo":0.9,"hi":1.1},
        "cadence_ms":16,"max_samples":500,"jitter_amplitude":0.25,"correlation_length":4,
        "overshoot_px":2,"max_speed":8,"max_accel":1,"distribution":"uniform",
        "reaction":{"lo":80,"hi":180},"pre_pause":5,"post_pause":{"lo":0,"hi":10},
        "click_hold":40,"inter_click":{"lo":100,"hi":180},"inter_key":30
    });
    let patch = parse_patch(&full).unwrap();
    resolve_profile(&[patch]).unwrap();
    assert!(parse_patch(&json!({"nope":1}))
        .unwrap_err()
        .contains("unknown profile field"));
    assert!(parse_patch(&json!(7)).unwrap_err().contains("JSON object"));
    // direct-mode budget/factor summary is exercised by resolving it.
    resolve_profile(&[parse_patch(
        &json!({"motion_budget":{"duration_ms":250},"temporal_factor":"fixed"}),
    )
    .unwrap()])
    .unwrap();
    resolve_profile(&[
        parse_patch(&json!({"velocity":"logarithmic","distribution":"uniform"})).unwrap(),
    ])
    .unwrap();
}

#[test]
fn parse_patch_enums_numbers_and_nested_objects_are_strict() {
    assert!(parse_patch(&json!({"mode":"robot"}))
        .unwrap_err()
        .contains("human-v1"));
    assert!(parse_patch(&json!({"path":"squiggle"}))
        .unwrap_err()
        .contains("linear"));
    assert!(parse_patch(&json!({"velocity":"zoom"}))
        .unwrap_err()
        .contains("linear"));
    assert!(parse_patch(&json!({"distribution":"normal"}))
        .unwrap_err()
        .contains("uniform"));
    assert!(parse_patch(&json!({"distribution":1}))
        .unwrap_err()
        .contains("string"));
    assert!(parse_patch(&json!({"curvature":"x"}))
        .unwrap_err()
        .contains("curvature"));
    assert!(parse_patch(&json!({"curvature":0.9}))
        .unwrap_err()
        .contains("range"));
    assert!(parse_patch(&json!({"cadence_ms":0.5}))
        .unwrap_err()
        .contains("range"));
    assert!(parse_patch(&json!({"max_samples":-1}))
        .unwrap_err()
        .contains("max_samples"));
    assert!(parse_patch(&json!({"max_samples":99999999999u64}))
        .unwrap_err()
        .contains("32-bit"));
    assert!(parse_patch(&json!({"jitter_amplitude":5}))
        .unwrap_err()
        .contains("range"));
    assert!(parse_patch(&json!({"correlation_length":0}))
        .unwrap_err()
        .contains("range"));
    assert!(parse_patch(&json!({"overshoot_px":50}))
        .unwrap_err()
        .contains("range"));
    assert!(parse_patch(&json!({"max_speed":-1}))
        .unwrap_err()
        .contains("range"));
    assert!(parse_patch(&json!({"max_accel":-1}))
        .unwrap_err()
        .contains("range"));
    // ease.
    assert!(parse_patch(&json!({"ease":3}))
        .unwrap_err()
        .contains("ease must be an object"));
    assert!(
        parse_patch(&json!({"ease":{"attack":0.2,"cruise":0.6,"decay":0.2,"x":1}}))
            .unwrap_err()
            .contains("unknown ease field")
    );
    assert!(parse_patch(&json!({"ease":{"attack":0.2,"cruise":0.6}}))
        .unwrap_err()
        .contains("decay is required"));
    assert!(
        parse_patch(&json!({"ease":{"attack":0.5,"cruise":0.6,"decay":0.2}}))
            .unwrap_err()
            .contains("sum")
    );
    // motion_budget.
    assert!(parse_patch(&json!({"motion_budget":3}))
        .unwrap_err()
        .contains("must be an object"));
    assert!(parse_patch(&json!({"motion_budget":{}}))
        .unwrap_err()
        .contains("exactly one"));
    assert!(
        parse_patch(&json!({"motion_budget":{"duration_ms":1,"speed":{}}}))
            .unwrap_err()
            .contains("exactly one")
    );
    assert!(
        parse_patch(&json!({"motion_budget":{"duration_ms":1,"x":2}}))
            .unwrap_err()
            .contains("unknown motion_budget field")
    );
    assert!(parse_patch(&json!({"motion_budget":{"duration_ms":99999}}))
        .unwrap_err()
        .contains("range"));
    assert!(parse_patch(&json!({"motion_budget":{"speed":5}}))
        .unwrap_err()
        .contains("speed must be an object"));
    assert!(
        parse_patch(&json!({"motion_budget":{"speed":{"min":0.5,"max":1.0,"x":1}}}))
            .unwrap_err()
            .contains("unknown motion_budget.speed field")
    );
    assert!(parse_patch(&json!({"motion_budget":{"speed":{"min":0.5}}}))
        .unwrap_err()
        .contains("max is required"));
    assert!(
        parse_patch(&json!({"motion_budget":{"speed":{"min":2.0,"max":1.0}}}))
            .unwrap_err()
            .contains("speed range")
    );
    // temporal_factor.
    assert!(parse_patch(&json!({"temporal_factor":"wobble"}))
        .unwrap_err()
        .contains("'fixed' or an object"));
    assert!(
        parse_patch(&json!({"temporal_factor":{"lo":1.0,"hi":1.1,"x":1}}))
            .unwrap_err()
            .contains("unknown temporal_factor field")
    );
    assert!(parse_patch(&json!({"temporal_factor":{"lo":1.0}}))
        .unwrap_err()
        .contains("hi is required"));
    assert!(parse_patch(&json!({"temporal_factor":{"lo":2.0,"hi":1.0}}))
        .unwrap_err()
        .contains("high bound"));
    // delay ranges.
    assert!(parse_patch(&json!({"reaction":"x"}))
        .unwrap_err()
        .contains("number or a {lo,hi}"));
    assert!(parse_patch(&json!({"reaction":{"lo":0,"hi":0,"x":1}}))
        .unwrap_err()
        .contains("unknown reaction field"));
    assert!(parse_patch(&json!({"reaction":{"lo":0}}))
        .unwrap_err()
        .contains("hi is required"));
    assert!(parse_patch(&json!({"reaction":{"lo":10,"hi":5}}))
        .unwrap_err()
        .contains("high bound"));
    assert!(parse_patch(&json!({"reaction":99999}))
        .unwrap_err()
        .contains("range"));
    // each delay-range leaf setter.
    for field in [
        "pre_pause",
        "post_pause",
        "click_hold",
        "inter_click",
        "inter_key",
    ] {
        parse_patch(&json!({ field: 10 })).unwrap();
    }
}

// --------------------------------------------------------------------------- gestures

fn steps_of(actions: Value) -> Vec<Value> {
    gesture_steps(None, &json!({ "actions": actions }), VIEWPORT)
        .unwrap()
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn gestures_direct_profile_builds_single_moves_and_clicks() {
    let direct = json!([
        {"action":"move_to","x":100,"y":120,"profile":{"mode":"direct"}},
        {"action":"click","profile":{"mode":"direct"}},
        {"action":"click","x":200,"y":220,"button":"right","click_count":2,"profile":{"mode":"direct"}},
        {"action":"click","x":150,"y":160,"button":"left","profile":{"mode":"direct"}},
        {"action":"click","x":150,"y":160,"button":"middle","profile":{"mode":"direct"}},
        {"action":"hover","x":100,"y":120,"profile":{"mode":"direct"}}
    ]);
    let steps = steps_of(direct);
    // direct motion is instantaneous: one move per motion action, no wait steps.
    assert!(steps.iter().all(|step| step.get("wait").is_none()));
    assert_eq!(steps[0]["mouse"]["kind"], "move");
    assert_eq!(steps[0]["mouse"]["x"], 100.0);
    // first click is at the logical cursor (100,120), right click with count 2.
    let click = steps
        .iter()
        .find(|s| s["mouse"]["kind"] == "click")
        .unwrap();
    assert_eq!(click["mouse"]["x"], 100.0);
    assert_eq!(click["mouse"]["click_count"], 1);
}

#[test]
fn gestures_human_motion_emits_timed_samples_and_updates_cursor() {
    let steps = gesture_steps(
        None,
        &json!({"actions":[{"action":"move_to","x":500,"y":400}],"seed":7,"cursor":{"x":100,"y":100}}),
        VIEWPORT,
    )
    .unwrap();
    let steps = steps.as_array().unwrap();
    assert!(
        steps.iter().any(|s| s.get("wait").is_some()),
        "human motion waits"
    );
    let last_move = steps
        .iter()
        .rev()
        .find(|s| s["mouse"]["kind"] == "move")
        .unwrap();
    assert_eq!(last_move["mouse"]["x"], 500.0);
    assert_eq!(last_move["mouse"]["y"], 400.0);
}

#[test]
fn gestures_zero_distance_move_emits_no_sample() {
    // cursor default is the viewport center; moving there is a zero-distance plan.
    let steps = steps_of(json!([{"action":"move_to","x":400,"y":300,"profile":{"mode":"direct"}}]));
    // direct zero-distance: no reaction, no sample — nothing to dispatch.
    assert!(steps.is_empty());
    // a non-direct zero-distance move emits its reaction dwell but no motion sample.
    let human = steps_of(json!([{"action":"move_to","x":400,"y":300}]));
    assert!(human.iter().all(|s| s["mouse"]["kind"] != "move"));
    assert!(human.iter().any(|s| s.get("wait").is_some()));
}

#[test]
fn gestures_mixed_pointer_keyboard_and_wait_actions() {
    let steps = steps_of(json!([
        {"action":"pointer_drag","x":200,"y":250,"profile":{"mode":"direct"}},
        {"action":"wheel","delta_x":0,"delta_y":120},
        {"action":"focus","selector":"#field"},
        {"action":"type","text":"ab"},
        {"action":"type","text":"c","interval_ms":12,"hold_ms":5},
        {"action":"key_down","code":"ShiftLeft"},
        {"action":"key_up","code":"ShiftLeft"},
        {"action":"press","code":"Enter"},
        {"action":"wait","ms":50}
    ]));
    assert_eq!(steps[0]["mouse"]["kind"], "down");
    assert!(steps.iter().any(|s| s["mouse"]["kind"] == "up"));
    assert!(steps.iter().any(|s| s["mouse"]["kind"] == "wheel"));
    assert!(steps.iter().any(|s| s["focus"] == "#field"));
    assert!(steps.iter().any(|s| s["keyboard"]["op"] == "type"));
    assert!(steps
        .iter()
        .any(|s| s["keyboard"]["op"] == "down" && s["keyboard"]["code"] == "ShiftLeft"));
    assert!(steps.iter().any(|s| s["keyboard"]["op"] == "up"));
    assert!(steps.iter().any(|s| s["keyboard"]["op"] == "press"));
    assert!(steps.iter().any(|s| s["wait"] == 50));
}

#[test]
fn gestures_profile_precedence_layers_page_request_and_action() {
    let page = GestureProfilePatch::new().with_mode(GestureMode::Direct);
    // Page says direct (instantaneous); request and action re-enable human curves.
    let request = json!({"mode":"human-v1"});
    let args = json!({"actions":[{"action":"move_to","x":500,"y":400}],"profile":request,"cursor":{"x":50,"y":50},"seed":3});
    let steps = gesture_steps(Some(&page), &args, VIEWPORT).unwrap();
    assert!(steps
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s.get("wait").is_some()));
    // action override wins over the request.
    let overridden = json!({"actions":[{"action":"move_to","x":500,"y":400,"profile":{"mode":"direct"}}],"profile":request});
    let steps = gesture_steps(Some(&page), &overridden, VIEWPORT).unwrap();
    assert!(steps
        .as_array()
        .unwrap()
        .iter()
        .all(|s| s.get("wait").is_none()));
}

#[test]
fn gestures_reject_bad_shapes_bounds_and_profiles() {
    assert!(gesture_steps(None, &json!({}), VIEWPORT)
        .unwrap_err()
        .contains("'actions' array"));
    assert!(gesture_steps(None, &json!({"actions":[]}), VIEWPORT)
        .unwrap_err()
        .contains("not be empty"));
    let many: Vec<Value> = (0..65).map(|_| json!({"action":"wait","ms":0})).collect();
    assert!(gesture_steps(None, &json!({"actions":many}), VIEWPORT)
        .unwrap_err()
        .contains("at most"));
    assert!(
        gesture_steps(None, &json!({"actions":[{"action":"nope"}]}), VIEWPORT)
            .unwrap_err()
            .contains("unknown gesture action")
    );
    assert!(gesture_steps(None, &json!({"actions":[{}]}), VIEWPORT)
        .unwrap_err()
        .contains("action"));
    assert!(gesture_steps(
        None,
        &json!({"actions":[{"action":"move_to","y":1}]}),
        VIEWPORT
    )
    .unwrap_err()
    .contains("'x'"));
    assert!(gesture_steps(
        None,
        &json!({"actions":[{"action":"move_to","x":1}]}),
        VIEWPORT
    )
    .unwrap_err()
    .contains("'y'"));
    assert!(gesture_steps(
        None,
        &json!({"actions":[{"action":"move_to","x":9000,"y":1,"profile":{"mode":"direct"}}]}),
        VIEWPORT
    )
    .unwrap_err()
    .contains("viewport"));
    assert!(gesture_steps(
        None,
        &json!({"actions":[{"action":"wheel","delta_y":1}]}),
        VIEWPORT
    )
    .unwrap_err()
    .contains("delta_x"));
    assert!(gesture_steps(
        None,
        &json!({"actions":[{"action":"wheel","delta_x":1}]}),
        VIEWPORT
    )
    .unwrap_err()
    .contains("delta_y"));
    assert!(gesture_steps(None, &json!({"actions":[{"action":"click","x":1,"y":1,"button":"up","profile":{"mode":"direct"}}]}), VIEWPORT)
        .unwrap_err()
        .contains("button"));
    assert!(gesture_steps(
        None,
        &json!({"actions":[{"action":"click","click_count":9,"profile":{"mode":"direct"}}]}),
        VIEWPORT
    )
    .unwrap_err()
    .contains("click_count"));
    assert!(
        gesture_steps(None, &json!({"actions":[{"action":"wait"}]}), VIEWPORT)
            .unwrap_err()
            .contains("'ms'")
    );
    assert!(
        gesture_steps(None, &json!({"actions":[{"action":"focus"}]}), VIEWPORT)
            .unwrap_err()
            .contains("selector")
    );
    // request-level and action-level bad profiles.
    assert!(gesture_steps(
        None,
        &json!({"actions":[{"action":"wait","ms":0}],"profile":{"mode":"x"}}),
        VIEWPORT
    )
    .unwrap_err()
    .contains("human-v1"));
    assert!(gesture_steps(None, &json!({"actions":[{"action":"wait","ms":0,"profile":{"motion_budget":{"duration_ms":1},"temporal_factor":{"lo":0.9,"hi":1.1}}}]}), VIEWPORT)
        .unwrap_err()
        .contains("duration"));
    // bad seed / cursor.
    assert!(gesture_steps(
        None,
        &json!({"actions":[{"action":"wait","ms":0}],"seed":-1}),
        VIEWPORT
    )
    .unwrap_err()
    .contains("seed"));
    assert!(gesture_steps(
        None,
        &json!({"actions":[{"action":"wait","ms":0}],"cursor":5}),
        VIEWPORT
    )
    .unwrap_err()
    .contains("{x,y}"));
    assert!(gesture_steps(
        None,
        &json!({"actions":[{"action":"wait","ms":0}],"cursor":{"x":1,"y":1,"z":1}}),
        VIEWPORT
    )
    .unwrap_err()
    .contains("unknown cursor field"));
    assert!(gesture_steps(
        None,
        &json!({"actions":[{"action":"wait","ms":0}],"cursor":{"y":1}}),
        VIEWPORT
    )
    .unwrap_err()
    .contains("cursor.x"));
    assert!(gesture_steps(
        None,
        &json!({"actions":[{"action":"wait","ms":0}],"cursor":{"x":1}}),
        VIEWPORT
    )
    .unwrap_err()
    .contains("cursor.y"));
}

#[test]
fn gestures_reject_overflowing_step_budget() {
    // A long slow human move expands past the 256-step input ceiling.
    let error = gesture_steps(
        None,
        &json!({"actions":[{"action":"move_to","x":760,"y":560,"profile":{"motion_budget":{"duration_ms":2600}}}],"cursor":{"x":20,"y":20}}),
        VIEWPORT,
    )
    .unwrap_err();
    assert!(error.contains("256 native input steps"), "{error}");
}

// --------------------------------------------------------------------------- helpers

#[test]
fn sample_delay_zero_band_and_positive_band() {
    let mut rng = SplitMix64::new(1);
    assert_eq!(sample_delay(DelayRange { lo: 0.0, hi: 0.0 }, &mut rng), 0);
    let value = sample_delay(
        DelayRange {
            lo: 40.0,
            hi: 100.0,
        },
        &mut rng,
    );
    assert!((40..=100).contains(&value), "{value}");
}

#[test]
fn numeric_and_optional_helpers_reject_wrong_json_types() {
    assert_eq!(require_str(&json!({"k":"v"}), "k").unwrap(), "v");
    assert!(require_str(&json!({}), "k").is_err());
    assert_eq!(optional_str(&json!({"k":"v"}), "k").unwrap(), Some("v"));
    assert_eq!(optional_str(&json!({}), "k").unwrap(), None);
    assert_eq!(optional_str(&json!({"k":null}), "k").unwrap(), None);
    assert!(optional_str(&json!({"k":1}), "k").is_err());
    assert!(number(&json!("x"), "f").is_err());
    assert_eq!(number(&json!(3), "f").unwrap(), 3.0);
    assert!(integer(&json!(-1), "f").is_err());
    assert_eq!(optional_u64(&json!({"s":4}), "s").unwrap(), Some(4));
    assert_eq!(optional_u64(&json!({}), "s").unwrap(), None);
    assert!(optional_u64(&json!({"s":"x"}), "s").is_err());
    assert_eq!(optional_delay(&json!({"d":null}), "d").unwrap(), None);
    assert!(optional_delay(&json!({"d":"x"}), "d").is_err());
    assert_eq!(optional_delay(&json!({"d":7}), "d").unwrap(), Some(7));
    assert!(require_delay(&json!({}), "d").is_err());
}

// ----------------------------------------------------------------- in-process routing

// Drive the tools through the real `call_tool` dispatch so the retained routing arms,
// the no-live guard and the close_session reset are exercised in one process.
#[tokio::test]
async fn call_tool_routes_keyboard_gestures_and_profile() {
    let mut session = Session::new();
    for name in ["keyboard", "gestures", "input_profile"] {
        let error = crate::call_tool(
            &mut session,
            name,
            &json!({"action":"down","code":"KeyA","actions":[]}),
        )
        .await
        .unwrap_err();
        assert!(error.contains("create_page first"), "{name}: {error}");
    }
    crate::call_tool(
        &mut session,
        "create_page",
        &json!({"html":"<input id=f style='position:absolute;left:0;top:0;width:200px;height:30px'>"}),
    )
    .await
    .unwrap();
    crate::call_tool(&mut session, "click", &json!({"selector":"#f"}))
        .await
        .unwrap();
    crate::call_tool(
        &mut session,
        "keyboard",
        &json!({"action":"type","text":"hi"}),
    )
    .await
    .unwrap();
    assert_eq!(
        crate::call_tool(&mut session, "input_value", &json!({"selector":"#f"}))
            .await
            .unwrap(),
        json!("hi")
    );
    crate::call_tool(
        &mut session,
        "input_profile",
        &json!({"operation":"set","profile":{"mode":"direct"}}),
    )
    .await
    .unwrap();
    assert!(session.gesture_profile.is_some());
    crate::call_tool(
        &mut session,
        "gestures",
        &json!({"actions":[{"action":"wait","ms":0},{"action":"type","text":"x"}]}),
    )
    .await
    .unwrap();
    assert_eq!(
        crate::call_tool(&mut session, "input_value", &json!({"selector":"#f"}))
            .await
            .unwrap(),
        json!("hix")
    );
    crate::call_tool(&mut session, "close_session", &json!({}))
        .await
        .unwrap();
    assert!(session.gesture_profile.is_none());
}

// --------------------------------------------------------------------------- schemas

#[test]
fn schemas_expose_strict_enums_and_conditional_requirements() {
    let mut list = Vec::new();
    schemas(&mut list);
    let find = |name: &str| {
        list.iter()
            .find(|tool| tool["name"] == name)
            .unwrap()
            .clone()
    };

    let keyboard = find("keyboard");
    assert_eq!(keyboard["inputSchema"]["additionalProperties"], false);
    assert_eq!(
        keyboard["inputSchema"]["properties"]["session_name"]["type"],
        "string"
    );
    assert_eq!(
        keyboard["inputSchema"]["properties"]["timeout_ms"]["maximum"],
        MAX_COMMAND_MS
    );
    let actions = keyboard["inputSchema"]["properties"]["action"]["enum"]
        .as_array()
        .unwrap();
    assert!(actions.contains(&json!("insert_text")));
    assert!(keyboard["inputSchema"]["allOf"].is_array());

    let gestures = find("gestures");
    assert_eq!(
        gestures["inputSchema"]["properties"]["actions"]["maxItems"],
        MAX_GESTURE_ACTIONS
    );
    assert_eq!(
        gestures["inputSchema"]["properties"]["actions"]["items"]["additionalProperties"],
        false
    );

    let profile = find("input_profile");
    assert_eq!(
        profile["inputSchema"]["properties"]["operation"]["default"],
        "get"
    );
    assert_eq!(
        profile["inputSchema"]["properties"]["profile"]["additionalProperties"],
        false
    );
}
