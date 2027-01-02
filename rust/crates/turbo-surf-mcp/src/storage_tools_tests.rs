use super::*;

fn web_args() -> Value {
    json!({"area":"local"})
}
fn idb_args() -> Value {
    json!({"database":"db","store":"store"})
}
fn reply() -> Value {
    json!({"origin":"https://storage.test","target":"page-1","frame":"frame-1","document_generation":1})
}

#[test]
fn fixed_tool_names_and_unknown_arguments_never_reach_native_execution() {
    assert_eq!(NAMES.len(), 8);
    for name in NAMES {
        assert!(handles(name));
    }
    assert!(!handles("eval_js"));
    assert!(command("eval_js", &json!({}))
        .unwrap_err()
        .contains("Unknown"));
    for args in [Value::Null, json!(1), json!([]), json!("text")] {
        assert!(command("storage_clear", &args).is_err());
    }
    for field in ["script", "origin", "path", "ref", "op", "key"] {
        let mut args = web_args();
        args[field] = json!("foreign");
        assert!(command("storage_clear", &args)
            .unwrap_err()
            .contains("Unknown"));
    }
    let mut args = web_args();
    args["script"] = json!("x".repeat(COMMAND_BYTES));
    assert!(command("storage_clear", &args)
        .unwrap_err()
        .contains("exceeds"));
}
#[test]
fn owner_scope_and_time_budget_are_strict_but_not_forwarded_as_guest_authority() {
    let mut args = web_args();
    for key in ["session_name", "target", "frame"] {
        for value in [Value::Null, json!(0), json!(""), json!("x".repeat(129))] {
            args[key] = value;
            assert!(command("storage_clear", &args).unwrap_err().contains(key));
        }
        args[key] = json!("x".repeat(128));
    }
    for key in ["document_generation", "timeout_ms"] {
        for value in [
            Value::Null,
            json!(0),
            json!(-1),
            json!(1.5),
            json!(true),
            json!("1"),
        ] {
            args[key] = value;
            assert!(command("storage_clear", &args).unwrap_err().contains(key));
        }
        args[key] = json!(1);
    }
    args["timeout_ms"] = json!(30001);
    assert!(command("storage_clear", &args).is_err());
    args["timeout_ms"] = json!(30000);
    args["document_generation"] = json!(u64::MAX);
    let result = command("storage_clear", &args).unwrap();
    assert_eq!(
        result,
        json!({"op":"storage_clear","area":"local","max_bytes":32768})
    );
}
#[test]
fn every_command_admits_only_its_own_fields_and_real_storage_area() {
    for name in [
        "storage_export",
        "storage_clear",
        "storage_get",
        "storage_set",
        "storage_import",
    ] {
        assert!(command(name, &json!({})).unwrap_err().contains("area"));
        for area in [json!("cookies"), json!(""), json!(null), json!(1)] {
            assert!(command(name, &json!({"area":area}))
                .unwrap_err()
                .contains("area"));
        }
    }
    assert_eq!(
        command("storage_export", &json!({"area":"session"})).unwrap()["area"],
        "session"
    );
    assert!(command("storage_get", &web_args())
        .unwrap_err()
        .contains("key"));
    assert!(command("storage_set", &json!({"area":"local","key":""}))
        .unwrap_err()
        .contains("value"));
    let set = command("storage_set", &json!({"area":"local","key":"","value":""})).unwrap();
    assert_eq!(set["key"], json!({"units":[]}));
    assert_eq!(set["value"], json!({"units":[]}));
}
#[test]
fn utf16_scalars_roundtrip_normal_non_bmp_and_isolated_surrogates_exactly() {
    let inputs = [
        json!("normal"),
        json!("😀"),
        json!({"utf16":[55296]}),
        json!({"utf16":[56320]}),
        json!({"utf16":[]}),
    ];
    for input in inputs {
        let wire = wire_scalar(&input).unwrap();
        let public = readable(&wire).unwrap();
        assert_eq!(wire_scalar(&public).unwrap(), wire);
    }
    assert_eq!(readable(&json!({"units":[55357,56832]})).unwrap(), "😀");
    assert_eq!(
        readable(&json!({"units":[55296]})).unwrap(),
        json!({"utf16":[55296]})
    );
    assert_eq!(
        units(&json!("a".repeat(SCALAR_UNITS))).unwrap().len(),
        SCALAR_UNITS
    );
    assert!(units(&json!("😀".repeat(SCALAR_UNITS / 2 + 1))).is_err());
    assert_eq!(
        units(&json!({"utf16":vec![0;SCALAR_UNITS]})).unwrap().len(),
        SCALAR_UNITS
    );
    assert!(units(&json!({"utf16":vec![0;SCALAR_UNITS+1]})).is_err());
}
#[test]
fn malformed_utf16_containers_and_units_reject_without_lossy_coercion() {
    for value in [
        Value::Null,
        json!(false),
        json!([]),
        json!({}),
        json!({"units":[]}),
        json!({"utf16":[],"extra":1}),
        json!({"utf16":null}),
        json!({"utf16":[65536]}),
        json!({"utf16":[-1]}),
        json!({"utf16":[1.5]}),
        json!({"utf16":["1"]}),
    ] {
        assert!(units(&value).is_err(), "{value}");
    }
    for value in [
        Value::Null,
        json!({}),
        json!({"utf16":[]}),
        json!({"units":[],"extra":1}),
        json!({"units":[65536]}),
    ] {
        assert!(readable(&value).is_err());
    }
}
#[test]
fn import_is_bounded_unique_and_never_a_clear_then_loop_script() {
    let result=command("storage_import",&json!({"area":"session","entries":[{"key":"a","value":"b"},{"key":{"utf16":[55296]},"value":"😀"}]})).unwrap();
    assert_eq!(result["mode"], "merge");
    assert_eq!(
        result["entries"][0],
        json!({"key":{"units":[97]},"value":{"units":[98]}})
    );
    assert_eq!(
        result["entries"][1]["value"],
        json!({"units":[55357,56832]})
    );
    assert_eq!(
        command(
            "storage_import",
            &json!({"area":"local","entries":[],"mode":"replace"})
        )
        .unwrap()["mode"],
        "replace"
    );
    for value in [Value::Null, json!(1), json!("erase")] {
        assert!(command(
            "storage_import",
            &json!({"area":"local","entries":[],"mode":value})
        )
        .is_err());
    }
    assert!(command("storage_import", &web_args())
        .unwrap_err()
        .contains("entries"));
    for entries in [
        Value::Null,
        json!({}),
        json!([{}]),
        json!([{"key":"a"}]),
        json!([{"key":"a","value":"b","extra":1}]),
        json!([{"key":"a","value":1}]),
    ] {
        assert!(command("storage_import", &json!({"area":"local","entries":entries})).is_err());
    }
    let duplicate = json!([{"key":"a","value":"1"},{"key":{"utf16":[97]},"value":"2"}]);
    assert!(command(
        "storage_import",
        &json!({"area":"local","entries":duplicate})
    )
    .unwrap_err()
    .contains("duplicate"));
    let rows: Vec<_> = (0..ENTRIES)
        .map(|index| json!({"key":index.to_string(),"value":"v"}))
        .collect();
    assert!(command("storage_import", &json!({"area":"local","entries":rows})).is_ok());
    assert!(command(
        "storage_import",
        &json!({"area":"local","entries":vec![json!({"key":"a","value":"b"});ENTRIES+1]})
    )
    .is_err());
}
#[test]
fn import_total_units_are_counted_after_true_utf16_decode() {
    let mut entries =
        json!([{"key":"a","value":"v".repeat(65535)},{"key":"b","value":"w".repeat(65535)}]);
    assert!(command("storage_import", &json!({"area":"local","entries":entries})).is_ok());
    entries
        .as_array_mut()
        .unwrap()
        .push(json!({"key":"","value":"x"}));
    assert!(
        command("storage_import", &json!({"area":"local","entries":entries}))
            .unwrap_err()
            .contains("131072")
    );
}
#[test]
fn idb_commands_preserve_empty_names_empty_array_keys_optional_keys_and_null_values() {
    let get = command("indexeddb_get", &json!({"database":"","store":"","key":[]})).unwrap();
    assert_eq!(get["key"], json!([]));
    assert_eq!(get["database"], "");
    assert!(command("indexeddb_get", &idb_args())
        .unwrap_err()
        .contains("key"));
    let set = command(
        "indexeddb_set",
        &json!({"database":"db","store":"s","value":null}),
    )
    .unwrap();
    assert!(set.get("key").is_none());
    assert!(set["value"].is_null());
    let set=command("indexeddb_set",&json!({"database":"db","store":"s","key":[1,"x",[]],"value":{"bool":true,"arr":[null,1.25]}})).unwrap();
    assert_eq!(set["key"], json!([1, "x", []]));
    assert!(command("indexeddb_set", &idb_args())
        .unwrap_err()
        .contains("value"));
    assert!(command("indexeddb_clear", &idb_args()).is_ok());
    assert!(command(
        "indexeddb_clear",
        &json!({"database":"db","store":"s","key":1})
    )
    .is_err());
}
#[test]
fn idb_names_keys_numbers_and_structured_data_reject_bad_admission() {
    assert!(command("indexeddb_clear", &json!({"store":"s"}))
        .unwrap_err()
        .contains("database"));
    assert!(command("indexeddb_clear", &json!({"database":"db"}))
        .unwrap_err()
        .contains("store"));
    for field in ["database", "store"] {
        let mut args = idb_args();
        args[field] = json!(0);
        assert!(command("indexeddb_clear", &args).is_err());
        args[field] = json!("a".repeat(1025));
        assert!(command("indexeddb_clear", &args).is_err());
        args[field] = json!("a".repeat(1024));
        assert!(command("indexeddb_clear", &args).is_ok());
    }
    for key in [
        json!(null),
        json!(true),
        json!({}),
        json!([null]),
        json!(9_007_199_254_740_992u64),
        json!(-9_007_199_254_740_992i64),
        json!(1e100),
    ] {
        assert!(command(
            "indexeddb_get",
            &json!({"database":"db","store":"s","key":key})
        )
        .is_err());
    }
    for value in [
        json!(SAFE_NUMBER),
        json!(-SAFE_NUMBER),
        json!(0),
        json!(""),
        json!([]),
    ] {
        assert!(json_value(&value, true).is_ok());
    }
    assert!(json_value(&json!("v".repeat(JSON_BYTES)), false).is_err());
    assert!(json_value(&json!(vec![0; JSON_NODES]), false).is_err());
    assert!(json_value(&json!(vec![0; JSON_NODES - 1]), false).is_ok());
    let mut nested = json!(0);
    for _ in 0..JSON_DEPTH {
        nested = json!([nested]);
    }
    assert!(json_value(&nested, false).is_ok());
    assert!(json_value(&json!([nested]), false).is_err());
}
#[test]
fn output_ceiling_and_counting_writer_never_accept_a_short_or_oversized_result() {
    assert_eq!(max_bytes(&json!({})).unwrap(), 32768);
    for limit in [512, COMMAND_BYTES] {
        assert_eq!(max_bytes(&json!({"max_bytes":limit})).unwrap(), limit);
    }
    for value in [
        json!(511),
        json!(COMMAND_BYTES + 1),
        json!(-1),
        json!(1.5),
        json!(null),
        json!("512"),
    ] {
        assert!(max_bytes(&json!({"max_bytes":value})).is_err());
    }
    let mut writer = ByteLimit { used: 0, limit: 3 };
    assert_eq!(writer.write(b"123").unwrap(), 3);
    assert!(writer.flush().is_ok());
    assert!(writer.write(b"4").is_err());
    assert_eq!(writer.used, 3);
    assert!(bounded(&json!("é"), 3).is_err());
    assert!(bounded(&json!("é"), 4).is_ok());
}
#[test]
fn native_get_projection_keeps_scope_and_missing_distinct_from_stored_null() {
    let mut native = reply();
    native["found"] = json!(true);
    native["value"] = json!({"units":[97,55296]});
    let out = project("storage_get", &native, 32768).unwrap();
    assert_eq!(out["value"], json!({"utf16":[97,55296]}));
    assert_eq!(out["frame"], "frame-1");
    native["value"] = json!({"units":[97]});
    assert_eq!(
        project("storage_get", &native, 32768).unwrap()["value"],
        "a"
    );
    native["value"] = Value::Null;
    assert!(project("storage_get", &native, 32768).is_err());
    assert!(project("indexeddb_get", &native, 32768).unwrap()["value"].is_null());
    native["found"] = json!(false);
    assert!(project("indexeddb_get", &native, 32768).is_err());
    native.as_object_mut().unwrap().remove("value");
    assert_eq!(
        project("indexeddb_get", &native, 32768).unwrap()["found"],
        false
    );
    native["found"] = json!(true);
    assert!(project("indexeddb_get", &native, 32768).is_err());
    native.as_object_mut().unwrap().remove("found");
    assert!(project("storage_get", &native, 32768).is_err());
}
#[test]
fn native_export_projection_decodes_each_key_and_value_and_rejects_bad_records() {
    let mut native = reply();
    native["entries"] = json!([{"key":{"units":[97]},"value":{"units":[55357,56832]}},{"key":{"units":[55296]},"value":{"units":[]}}]);
    let out = project("storage_export", &native, 32768).unwrap();
    assert_eq!(out["entries"][0], json!({"key":"a","value":"😀"}));
    assert_eq!(
        out["entries"][1],
        json!({"key":{"utf16":[55296]},"value":""})
    );
    for entries in [
        Value::Null,
        json!({}),
        json!([{}]),
        json!([{"key":{"units":[]}}]),
        json!([{"key":{"units":[65536]},"value":{"units":[]}}]),
        json!(vec![json!({}); ENTRIES + 1]),
    ] {
        native["entries"] = entries;
        assert!(project("storage_export", &native, 32768).is_err());
    }
}
#[test]
fn native_write_projection_requires_real_commit_and_bound_json_generated_key() {
    for name in [
        "storage_set",
        "storage_import",
        "storage_clear",
        "indexeddb_set",
        "indexeddb_clear",
    ] {
        let mut native = reply();
        assert!(project(name, &native, 32768)
            .unwrap_err()
            .contains("committed"));
        native["committed"] = json!(false);
        assert!(project(name, &native, 32768).is_err());
        native["committed"] = json!(true);
        assert!(project(name, &native, 32768).is_ok());
    }
    let mut native = reply();
    native["committed"] = json!(true);
    native["key"] = json!([1, "a"]);
    assert_eq!(
        project("indexeddb_set", &native, 32768).unwrap()["key"],
        json!([1, "a"])
    );
    native["key"] = json!(null);
    assert!(project("indexeddb_set", &native, 32768).is_err());
    assert!(project("unknown", &native, 32768).is_err());
    assert!(project("storage_clear", &Value::Null, 32768).is_err());
    native = reply();
    native["committed"] = json!(true);
    native["origin"] = json!("x".repeat(8193));
    assert!(project("storage_clear", &native, 32768).is_err());
    native = reply();
    native["committed"] = json!(true);
    assert!(project("storage_clear", &native, 1).is_err());
    native["extra"] = json!("x".repeat(COMMAND_BYTES));
    assert!(project("storage_clear", &native, 32768).is_err());
}
#[test]
fn schemas_advertise_all_tools_exact_required_fields_and_scoped_real_limits() {
    let mut schemas = vec![];
    super::schemas(&mut schemas);
    assert_eq!(schemas.len(), NAMES.len());
    for schema in &schemas {
        let name = schema["name"].as_str().unwrap();
        assert!(handles(name));
        assert_eq!(schema["inputSchema"]["additionalProperties"], false);
        assert_eq!(
            schema["inputSchema"]["properties"]["timeout_ms"]["maximum"],
            30000
        );
        assert_eq!(
            schema["inputSchema"]["properties"]["max_bytes"]["maximum"],
            COMMAND_BYTES
        );
        assert!(schema["inputSchema"]["properties"].get("origin").is_none());
        for key in schema["inputSchema"]["required"].as_array().unwrap() {
            assert!(schema["inputSchema"]["properties"]
                .get(key.as_str().unwrap())
                .is_some());
        }
    }
    assert_eq!(
        schemas
            .iter()
            .find(|s| s["name"] == "storage_import")
            .unwrap()["inputSchema"]["properties"]["entries"]["maxItems"],
        256
    );
    assert_eq!(
        schemas
            .iter()
            .find(|s| s["name"] == "indexeddb_set")
            .unwrap()["inputSchema"]["required"],
        json!(["database", "store", "value"])
    );
}

#[test]
fn supported_write_receipts_never_expand_after_native_precommit_budget_check() {
    for name in ["storage_set", "storage_import", "storage_clear"] {
        let native = json!({"origin":"https://storage.test","area":"local","committed":true});
        let limit = serde_json::to_vec(&native).unwrap().len();
        assert_eq!(project(name, &native, limit).unwrap(), native);
        let mut with_key = native.clone();
        with_key["key"] = json!({"units":[55296,0]});
        assert_eq!(project(name, &with_key, limit).unwrap(), native);
    }
    let native = json!({"origin":"https://storage.test","database":"db","store":"s","committed":true,"key":[1,"a"]});
    let limit = serde_json::to_vec(&native).unwrap().len();
    assert_eq!(project("indexeddb_set", &native, limit).unwrap(), native);
    let mut invalid = native;
    invalid["origin"] = json!("");
    assert!(project("indexeddb_set", &invalid, 32768).is_err());
}
