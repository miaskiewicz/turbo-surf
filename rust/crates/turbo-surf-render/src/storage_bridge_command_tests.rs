use super::*;
use serde_json::json;

fn accepted(value: Value) -> Command {
    Command::parse(&value.to_string()).unwrap_or_else(|error| panic!("{error}"))
}
fn rejected(value: Value, reason: &str) {
    rejected_source(&value.to_string(), reason);
}
fn rejected_source(source: &str, reason: &str) {
    match Command::parse(source) {
        Ok(_) => panic!("Unsafe command admitted; expected {reason}"),
        Err(error) => assert!(error.contains(reason), "Expected {reason}, got {error}"),
    }
}
fn web(op: &str) -> Value {
    json!({"op":op,"area":"local"})
}
fn idb(op: &str) -> Value {
    json!({"op":op,"database":"records","store":"items"})
}
fn key(value: Vec<u16>) -> Value {
    json!({"units":value})
}
fn get() -> Value {
    let mut value = web("storage_get");
    value["key"] = key(vec![107]);
    value
}
fn put() -> Value {
    let mut value = idb("indexeddb_set");
    value["value"] = Value::Null;
    value
}

#[test]
fn native_command_envelope_rejects_malformed_unknown_and_oversized_input() {
    for source in [
        "{",
        "null",
        "[]",
        "{}",
        r#"{"op":5}"#,
        r#"{"op":"storage_clear","op":"storage_export","area":"local"}"#,
    ] {
        rejected_source(source, "Invalid storage command");
    }
    rejected(
        json!({"op":"eval_js","script":"arbitrary source"}),
        "Invalid storage command",
    );
    rejected(json!({"op":"unknown"}), "Unknown storage operation");
    let source = web("storage_clear").to_string();
    let exact = format!("{source}{}", " ".repeat(1048576 - source.len()));
    assert!(Command::parse(&exact).is_ok());
    rejected_source(&(exact + " "), "exceeds 1 MiB");
}
#[test]
fn native_output_budget_accepts_exact_bounds_and_preserves_default() {
    assert_eq!(accepted(web("storage_clear")).max_bytes, 32768);
    for limit in [512, 1048576] {
        let mut v = web("storage_export");
        v["max_bytes"] = json!(limit);
        assert_eq!(accepted(v).max_bytes, limit);
    }
    for limit in [511, 1048577] {
        let mut v = web("storage_export");
        v["max_bytes"] = json!(limit);
        rejected(v, "max_bytes must");
    }
    for limit in [
        json!(-1),
        json!(null),
        json!("512"),
        json!(1.5),
        json!(true),
    ] {
        let mut v = web("storage_clear");
        v["max_bytes"] = limit;
        rejected(v, "Invalid storage command");
    }
}
#[test]
fn web_area_and_backend_arguments_cannot_cross_native_tool_boundaries() {
    for area in [Value::Null, json!("other")] {
        let mut v = web("storage_clear");
        v["area"] = area;
        rejected(v, "area must");
    }
    rejected(json!({"op":"storage_clear"}), "area must");
    for area in ["local", "session"] {
        let mut v = web("storage_clear");
        v["area"] = json!(area);
        assert!(accepted(v).web());
    }
    for field in ["database", "store"] {
        let mut v = web("storage_clear");
        v[field] = json!("records");
        rejected(v, "does not accept database/store");
    }
    for field in ["key", "value"] {
        let mut v = web("storage_clear");
        v[field] = key(vec![]);
        rejected(v, "does not accept key/value");
    }
    for field in ["entries", "mode"] {
        let mut v = get();
        v[field] = if field == "entries" {
            json!([])
        } else {
            json!("merge")
        };
        rejected(v, "Only storage_import");
    }
}
#[test]
fn native_web_scalars_preserve_lone_surrogates_and_reject_wrong_shapes() {
    let mut v = get();
    v["key"] = key(vec![0, 0xd800, 0xdc00, 65535]);
    assert_eq!(accepted(v).key_units().unwrap(), [0, 0xd800, 0xdc00, 65535]);
    let mut v = get();
    v["key"] = key(vec![1; 65536]);
    assert_eq!(accepted(v).key_units().unwrap().len(), 65536);
    let mut v = get();
    v["key"] = key(vec![1; 65537]);
    rejected(v, "65536 UTF-16");
    for value in [
        json!(null),
        json!("key"),
        json!([]),
        json!({"units":[-1]}),
        json!({"units":[65536]}),
        json!({"units":[1.5]}),
        json!({"units":null}),
        json!({"units":[],"extra":true}),
    ] {
        let mut v = get();
        v["key"] = value;
        rejected(v, "requires {units");
    }
    rejected(web("storage_get"), "key is required");
    let mut v = get();
    v["value"] = Value::Null;
    rejected(v, "does not accept value");
    let mut v = web("storage_set");
    v["key"] = key(vec![]);
    rejected(v.clone(), "value is required");
    v["value"] = key(vec![]);
    assert!(accepted(v.clone()).value_units().unwrap().is_empty());
    v["value"] = key(vec![1; 65537]);
    rejected(v, "65536 UTF-16");
}
#[test]
fn native_import_modes_counts_and_decoded_duplicates_are_checked_before_staging() {
    let mut value = web("storage_import");
    rejected(value.clone(), "entries are required");
    value["entries"] = json!([]);
    for mode in [Value::Null, json!("merge"), json!("replace")] {
        value["mode"] = mode;
        assert!(accepted(value.clone()).web());
    }
    value["mode"] = json!("append");
    rejected(value.clone(), "mode must");
    value["mode"] = json!("merge");
    let entries = (0..256)
        .map(|n| json!({"key":{"units":[n]},"value":{"units":[]}}))
        .collect::<Vec<_>>();
    value["entries"] = json!(entries);
    accepted(value.clone());
    value["entries"]
        .as_array_mut()
        .unwrap()
        .push(json!({"key":{"units":[256]},"value":{"units":[]}}));
    rejected(value, "256 entries");
    rejected_source(
        r#"{"op":"storage_import","area":"local","entries":[{"key":{"units":[65]},"value":{"units":[]}},{"\u006bey":{"units":[65]},"value":{"units":[]}}]}"#,
        "duplicate keys",
    );
}
#[test]
fn native_import_checks_individual_and_total_utf16_bounds() {
    let mut value = web("storage_import");
    value["entries"] = json!([
        {"key":{"units":[1]},"value":{"units":vec![0;65535]}},
        {"key":{"units":[2]},"value":{"units":vec![0;65535]}}
    ]);
    accepted(value.clone());
    value["entries"][1]["value"] = key(vec![0; 65536]);
    rejected(value, "131072 UTF-16");
    for field in ["key", "value"] {
        let mut row = json!({"key":{"units":[1]},"value":{"units":[]}});
        row[field] = key(vec![0; 65537]);
        let mut v = web("storage_import");
        v["entries"] = json!([row]);
        rejected(v, "65536 UTF-16");
    }
}
#[test]
fn idb_native_arguments_require_existing_names_and_reject_web_fields() {
    for field in ["area", "entries", "mode"] {
        let mut v = idb("indexeddb_clear");
        v[field] = match field {
            "area" => json!("local"),
            "entries" => json!([]),
            _ => json!("merge"),
        };
        rejected(v, "does not accept area/entries/mode");
    }
    for field in ["database", "store"] {
        let mut v = idb("indexeddb_clear");
        v.as_object_mut().unwrap().remove(field);
        rejected(v, "database and store are required");
        let mut v = idb("indexeddb_clear");
        v[field] = json!("💬".repeat(512));
        assert!(!accepted(v.clone()).web());
        v[field] = json!(format!("{}x", "💬".repeat(512)));
        rejected(v, "1024 UTF-16");
    }
    let mut v = idb("indexeddb_clear");
    v["database"] = json!("");
    v["store"] = json!("");
    accepted(v);
    for field in ["key", "value"] {
        let mut v = idb("indexeddb_clear");
        v[field] = json!(null);
        rejected(v, "does not accept key/value");
    }
}
#[test]
fn idb_native_actions_distinguish_missing_null_and_real_key_types() {
    rejected(idb("indexeddb_get"), "key is required");
    let mut v = idb("indexeddb_get");
    v["key"] = json!([]);
    accepted(v.clone());
    v["value"] = Value::Null;
    rejected(v, "does not accept value");
    rejected(idb("indexeddb_set"), "value is required");
    accepted(put());
    for k in [
        json!(""),
        json!(1),
        json!(-1),
        json!(0.5),
        json!([]),
        json!([1, "x", []]),
    ] {
        let mut v = idb("indexeddb_get");
        v["key"] = k;
        accepted(v);
    }
    for k in [
        json!(null),
        json!(true),
        json!({}),
        json!([null]),
        json!([{}]),
    ] {
        let mut v = idb("indexeddb_get");
        v["key"] = k;
        rejected(v, "key requires");
    }
    let mut v = put();
    v["key"] = json!([true]);
    rejected(v, "key requires");
}
#[test]
fn idb_native_numeric_admission_rejects_lossy_integers_and_overflow() {
    for n in [
        json!(9007199254740991i64),
        json!(-9007199254740991i64),
        json!(0.25),
    ] {
        let mut v = put();
        v["value"] = n;
        accepted(v);
    }
    for n in [json!(9007199254740992u64), json!(u64::MAX), json!(i64::MIN)] {
        let mut v = put();
        v["value"] = n;
        rejected(v, "integers exact");
    }
    assert!(
        Command::parse(r#"{"op":"indexeddb_set","database":"a","store":"b","value":1e999}"#)
            .is_err()
    );
}
fn nested(depth: usize) -> Value {
    let mut value = json!(1);
    for _ in 0..depth {
        value = json!([value]);
    }
    value
}
#[test]
fn idb_native_depth_and_node_limits_cover_keys_arrays_and_objects() {
    for field in ["key", "value"] {
        let mut v = put();
        v[field] = nested(32);
        accepted(v.clone());
        v[field] = nested(33);
        rejected(v.clone(), "depth/node");
        v[field] = json!(vec![0; 4095]);
        accepted(v.clone());
        v[field] = json!(vec![0; 4096]);
        rejected(v, "depth/node");
    }
    let values = (0..4095)
        .map(|n| (n.to_string(), Value::Null))
        .collect::<serde_json::Map<_, _>>();
    let mut v = put();
    v["value"] = Value::Object(values);
    accepted(v.clone());
    v["value"]["extra"] = Value::Null;
    rejected(v, "depth/node");
    let mut v = put();
    v["value"] =
        json!({"bool":true,"null":null,"array":[],"object":{},"number":3,"nested":{"items":[1,2]}});
    accepted(v);
}
#[test]
fn idb_native_json_byte_ceiling_is_exact_for_keys_and_values() {
    for field in ["key", "value"] {
        let mut v = put();
        v[field] = json!("x".repeat(262142));
        accepted(v.clone());
        v[field] = json!("x".repeat(262143));
        rejected(v, "262144 bytes");
    }
}
