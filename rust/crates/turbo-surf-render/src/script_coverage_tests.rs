use super::*;

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "surf-precise-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn source_records(directory: &Path) -> Records {
    let mut records = Records {
        coverage_requested: true,
        ..Records::default()
    };
    record_script_event(
        &mut records,
        &json!({"method":"Debugger.scriptParsed",
        "params":{"scriptId":"7","url":"private:driver"}}),
    );
    apply_script_source(
        &mut records,
        "7".into(),
        &json!({"result":{
        "scriptSource":"//😀\n(()=>1)()"}}),
        directory,
    );
    records
}
fn response() -> Value {
    json!({"id":9,"result":{"timestamp":1.25,"result":[{
        "scriptId":"7","url":"private:driver","functions":[{
            "functionName":"","isBlockCoverage":true,
            "ranges":[{"startOffset":0,"endOffset":14,"count":1}]},
            {"functionName":"uncalled","isBlockCoverage":false,
            "ranges":[{"startOffset":6,"endOffset":11,"count":0}]}]}]}})
}
fn script(value: &mut Value) -> &mut Value {
    &mut value["result"]["result"][0]
}

#[test]
fn actual_saved_unicode_source_joins_and_uncalled_ranges_survive() {
    let directory = Fixture::new();
    let mut records = source_records(&directory.0);
    assert_eq!(records.scripts["7"]["sourceUtf16Length"], 14);
    assert_eq!(records.scripts["7"]["sourceBytes"], 16);
    records.coverage_request = Some(9);
    let callback_records = RefCell::new(records);
    record(
        InspectorMsg::notification(response()),
        &callback_records,
        &directory.0,
    );
    let records = callback_records.into_inner();
    assert!(records.coverage_saved);
    assert!(records.coverage_request.is_none());
    assert!(records.failures.is_empty());
    let saved: Value =
        serde_json::from_slice(&fs::read(directory.0.join("precise-coverage.json")).unwrap())
            .unwrap();
    assert_eq!(saved["complete"], true);
    assert_eq!(saved["result"], response()["result"]);
    let hash = format!("{:x}", Sha256::digest("//😀\n(()=>1)()".as_bytes()));
    assert_eq!(saved["sources"]["7"]["sourceHash"], hash);
    assert_eq!(saved["sources"]["7"]["functionOnlyFunctions"], 1);
    assert_eq!(saved["sources"]["7"]["uncalledFunctionOnlyFunctions"], 1);
    assert_eq!(saved["sources"]["7"]["blockDetailComplete"], false);
    assert_eq!(
        fs::read_to_string(
            directory
                .0
                .join(saved["sources"]["7"]["sourceFile"].as_str().unwrap())
        )
        .unwrap(),
        "//😀\n(()=>1)()"
    );
    assert_eq!(
        saved["result"]["result"][0]["functions"][1]["ranges"][0]["count"],
        0
    );
}

#[test]
fn precise_setup_errors_unknown_replies_and_failed_collection_are_explicit() {
    let directory = Fixture::new();
    let mut records = source_records(&directory.0);
    records
        .coverage_setup
        .insert(6, ("Profiler.enable".into(), false));
    records
        .coverage_setup
        .insert(8, ("Profiler.startPreciseCoverage".into(), false));
    assert!(!apply_coverage_response(
        &mut records,
        99,
        &json!({"result":{}}),
        &directory.0
    ));
    assert!(apply_coverage_response(
        &mut records,
        6,
        &json!({"result":{}}),
        &directory.0
    ));
    assert!(records.coverage_setup[&6].1);
    assert!(apply_coverage_response(
        &mut records,
        8,
        &json!({"error":{"message":"Unavailable"}}),
        &directory.0
    ));
    assert!(!records.coverage_setup[&8].1);
    assert!(records.failures[0].contains("Profiler.startPreciseCoverage failed"));
    records.coverage_request = Some(9);
    apply_coverage_response(&mut records, 9, &response(), &directory.0);
    assert!(records.failures[1].contains("setup not acknowledged"));
    assert!(!records.coverage_saved);
    let incomplete: Value =
        serde_json::from_slice(&fs::read(directory.0.join("precise-coverage.json")).unwrap())
            .unwrap();
    assert_eq!(incomplete["complete"], false);
    assert_eq!(incomplete["result"], response()["result"]);
    records.coverage_setup.clear();
    records.coverage_request = Some(10);
    apply_coverage_response(
        &mut records,
        10,
        &json!({"error":{"message":"terminated"}}),
        &directory.0,
    );
    assert!(records.failures[2].contains("Missing precise coverage result"));
    assert!(records.coverage_request.is_none());
    let failed: Value =
        serde_json::from_slice(&fs::read(directory.0.join("precise-coverage.json")).unwrap())
            .unwrap();
    assert_eq!(failed["protocolError"]["message"], "terminated");
}

#[test]
fn inventory_caps_and_missing_sources_never_produce_a_partial_report() {
    let directory = Fixture::new();
    let mut records = source_records(&directory.0);
    for (field, replacement, expected) in [
        ("scriptId", Value::Null, "Missing coverage scriptId"),
        ("scriptId", json!("99"), "Unknown coverage scriptId"),
    ] {
        let mut value = response();
        script(&mut value)[field] = replacement;
        assert_eq!(coverage_sources(&records, &value).unwrap_err(), expected);
    }
    for (field, expected) in [
        ("sourceUtf16Length", "Missing coverage source"),
        ("sourceHash", "Missing coverage source hash/file"),
        ("sourceFile", "Missing coverage source hash/file"),
    ] {
        let old = records.scripts.get_mut("7").unwrap()[field].take();
        assert_eq!(
            coverage_sources(&records, &response()).unwrap_err(),
            expected
        );
        records.scripts.get_mut("7").unwrap()[field] = old;
    }
    records.dropped = 1;
    assert!(coverage_sources(&records, &response())
        .unwrap_err()
        .contains("Incomplete"));
    records.dropped = 0;
    records.requests.insert(11, "8".into());
    assert!(coverage_sources(&records, &response())
        .unwrap_err()
        .contains("Incomplete"));
    records.requests.clear();
    let mut value = response();
    let row = script(&mut value).clone();
    value["result"]["result"] = json!(vec![row.clone(), row.clone()]);
    assert_eq!(
        coverage_sources(&records, &value).unwrap_err(),
        "Duplicate coverage scriptId"
    );
    let source = records.scripts["7"].clone();
    let rows: Vec<_> = (0..SCRIPT_LIMIT)
        .map(|id| {
            let id = id.to_string();
            records.scripts.insert(id.clone(), source.clone());
            let mut row = row.clone();
            row["scriptId"] = json!(id);
            row
        })
        .collect();
    value["result"]["result"] = json!(rows);
    assert_eq!(
        coverage_sources(&records, &value)
            .unwrap()
            .as_object()
            .unwrap()
            .len(),
        SCRIPT_LIMIT
    );
    value["result"]["result"] = json!(vec![row; SCRIPT_LIMIT + 1]);
    assert!(coverage_sources(&records, &value)
        .unwrap_err()
        .contains("over-budget"));
}

#[test]
fn ranges_use_utf16_bounds_and_unsigned_counts_with_exact_work_budget() {
    let base = response()["result"]["result"][0].clone();
    let mut remaining = 4;
    validate_coverage_functions(&base, 14, &mut remaining).unwrap();
    assert_eq!(remaining, 0);
    for remaining in [0, 1, 2, 3] {
        assert_eq!(
            validate_coverage_functions(&base, 14, &mut remaining.clone()).unwrap_err(),
            "Coverage range budget exceeded"
        );
    }
    let mut value = base.clone();
    value["functions"] = Value::Null;
    assert_eq!(
        validate_coverage_functions(&value, 14, &mut 4).unwrap_err(),
        "Missing coverage functions"
    );
    value = base.clone();
    value["functions"][0]["isBlockCoverage"] = Value::Null;
    assert!(validate_coverage_functions(&value, 14, &mut 4)
        .unwrap_err()
        .contains("block coverage flag"));
    for ranges in [Value::Null, json!([])] {
        value = base.clone();
        value["functions"][0]["ranges"] = ranges;
        assert_eq!(
            validate_coverage_functions(&value, 14, &mut 4).unwrap_err(),
            "Missing coverage ranges"
        );
    }
    for (field, bad, expected) in [
        ("startOffset", Value::Null, "Invalid coverage start"),
        ("endOffset", json!(-1), "Invalid coverage end"),
        ("startOffset", json!(15), "Invalid coverage range/count"),
        ("endOffset", json!(15), "Invalid coverage range/count"),
        ("count", json!(-1), "Invalid coverage range/count"),
        ("count", json!(1.5), "Invalid coverage range/count"),
    ] {
        value = base.clone();
        value["functions"][0]["ranges"][0][field] = bad;
        assert_eq!(
            validate_coverage_functions(&value, 14, &mut 4).unwrap_err(),
            expected
        );
    }
    value = json!({"functions":[]});
    validate_coverage_functions(&value, 0, &mut 0).unwrap();
}

#[test]
fn file_budget_is_exact_and_failed_disk_writes_stay_errors() {
    let directory = Fixture::new();
    let records = source_records(&directory.0);
    save_coverage(&records, &response(), &directory.0, SOURCE_LIMIT).unwrap();
    let path = directory.0.join("precise-coverage.json");
    let bytes = fs::read(&path).unwrap();
    save_coverage(&records, &response(), &directory.0, bytes.len()).unwrap();
    assert_eq!(
        save_coverage(&records, &response(), &directory.0, bytes.len() - 1).unwrap_err(),
        "Precise coverage evidence byte budget exceeded"
    );
    let incomplete: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(incomplete["complete"], false);
    assert_eq!(
        incomplete["error"],
        "Precise coverage evidence byte budget exceeded"
    );
    assert!(fs::metadata(&path).unwrap().len() < 256);
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    let mut records = records;
    records.coverage_request = Some(9);
    apply_coverage_response(&mut records, 9, &response(), &directory.0);
    assert!(!records.coverage_saved);
    assert_eq!(records.failures.len(), 1);
    assert!(records.failures[0].contains("Precise coverage failed"));
    assert!(records.coverage_request.is_none());
}

#[test]
fn unset_coverage_leaves_source_inventory_shape_unchanged() {
    let directory = Fixture::new();
    let mut records = Records::default();
    record_script_event(
        &mut records,
        &json!({"method":"Debugger.scriptParsed",
        "params":{"scriptId":"7","url":"private:driver"}}),
    );
    apply_script_source(
        &mut records,
        "7".into(),
        &json!({"result":{"scriptSource":"y"}}),
        &directory.0,
    );
    assert!(records.scripts["7"].get("sourceUtf16Length").is_none());
    assert_eq!(records.scripts["7"]["sourceBytes"], 1);
}

#[test]
fn unknown_source_keeps_raw_ranges_but_marks_evidence_incomplete() {
    let directory = Fixture::new();
    let records = Records::default();
    assert_eq!(
        save_coverage(&records, &response(), &directory.0, SOURCE_LIMIT).unwrap_err(),
        "Unknown coverage scriptId"
    );
    let saved: Value =
        serde_json::from_slice(&fs::read(directory.0.join("precise-coverage.json")).unwrap())
            .unwrap();
    assert_eq!(saved["result"], response()["result"]);
    assert_eq!(saved["complete"], false);
    assert_eq!(saved["error"], "Unknown coverage scriptId");
    assert_eq!(saved["sources"], Value::Null);
}

#[test]
fn function_only_called_and_detailed_scripts_have_separate_branch_status() {
    let directory = Fixture::new();
    let records = source_records(&directory.0);
    let mut value = response();
    script(&mut value)["functions"][1]["ranges"][0]["count"] = json!(1);
    let sources = coverage_sources(&records, &value).unwrap();
    assert_eq!(sources["7"]["functionOnlyFunctions"], 1);
    assert_eq!(sources["7"]["uncalledFunctionOnlyFunctions"], 0);
    assert_eq!(sources["7"]["blockDetailComplete"], false);
    script(&mut value)["functions"][1]["isBlockCoverage"] = json!(true);
    let sources = coverage_sources(&records, &value).unwrap();
    assert_eq!(sources["7"]["functionOnlyFunctions"], 0);
    assert_eq!(sources["7"]["blockDetailComplete"], true);
}

#[test]
fn input_budget_is_checked_before_parsing_and_keeps_a_small_failure_receipt() {
    let directory = Fixture::new();
    let records = RefCell::new(Records {
        coverage_requested: true,
        coverage_saved: true,
        coverage_request: Some(9),
        ..Records::default()
    });
    // This would be malformed JSON, but the input cap must reject it first.
    let text = "[".repeat(16);
    assert!(!reject_oversize(&text, &records, &directory.0, text.len()));
    record_bounded(
        InspectorMsg {
            kind: deno_core::InspectorMsgKind::Notification,
            content: text.clone(),
        },
        &records,
        &directory.0,
        text.len() - 1,
    );
    assert!(!records.borrow().coverage_saved);
    assert_eq!(records.borrow().dropped, 1);
    assert_eq!(records.borrow().coverage_request, Some(9));
    assert!(records.borrow().failures[0].contains("before parsing"));
    let saved: Value =
        serde_json::from_slice(&fs::read(directory.0.join("precise-coverage.json")).unwrap())
            .unwrap();
    assert_eq!(saved["complete"], false);
    assert_eq!(saved["rejectedBytes"], text.len());
    assert!(saved.get("result").is_none());
    records.borrow_mut().coverage_requested = false;
    assert!(!reject_oversize(&text, &records, &directory.0, 0));
    records.borrow_mut().coverage_requested = true;
    fs::remove_file(directory.0.join("precise-coverage.json")).unwrap();
    fs::create_dir(directory.0.join("precise-coverage.json")).unwrap();
    assert!(reject_oversize(&text, &records, &directory.0, 0));
    assert_eq!(records.borrow().failures.len(), 3);
}

#[test]
fn bounded_writer_rejects_before_extending_the_buffer_and_flushes() {
    let mut buffer = CoverageBuffer {
        bytes: Vec::new(),
        limit: 4,
    };
    assert_eq!(buffer.write(b"1234").unwrap(), 4);
    assert!(buffer.write(b"5").is_err());
    assert_eq!(buffer.bytes, b"1234");
    buffer.flush().unwrap();
    assert_eq!(buffer.write(b"").unwrap(), 0);
    let directory = Fixture::new();
    let records = source_records(&directory.0);
    // This error response is also large. It uses the same bounded borrowed path.
    let response = json!({"error":{"message":"x".repeat(1024)}});
    assert!(save_coverage(&records, &response, &directory.0, 128)
        .unwrap_err()
        .contains("byte budget"));
    assert!(
        fs::metadata(directory.0.join("precise-coverage.json"))
            .unwrap()
            .len()
            < 256
    );
}

#[test]
fn a_failed_small_receipt_preserves_the_disk_error_after_output_rejection() {
    let directory = Fixture::new();
    let records = source_records(&directory.0);
    let destination = directory.0.join("precise-coverage.json");
    fs::create_dir(&destination).unwrap();
    let error = save_coverage(&records, &response(), &directory.0, 1).unwrap_err();
    assert!(
        !error.contains("byte budget"),
        "disk failure was masked: {error}"
    );
    assert!(destination.is_dir());
}

static NATIVE_INVENTORY_ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct InventoryEnvironment([(&'static str, Option<std::ffi::OsString>); 2]);
impl InventoryEnvironment {
    fn set(coverage: bool) -> Self {
        let values = ["TURBO_SURF_JS_COVERAGE", "TURBO_SURF_JS_PROFILE"]
            .map(|name| (name, std::env::var_os(name)));
        std::env::set_var("TURBO_SURF_JS_COVERAGE", if coverage { "1" } else { "0" });
        std::env::set_var("TURBO_SURF_JS_PROFILE", "1");
        Self(values)
    }
}
impl Drop for InventoryEnvironment {
    fn drop(&mut self) {
        for (name, value) in &self.0 {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}

fn assert_native_after_cpu_stop(directory: &Path) {
    const NAME: &str = "private:inventory-after-cpu-stop";
    const SOURCE: &str = "function nativeAfterCpuStop(){return 42;} nativeAfterCpuStop()";
    let metadata: Value =
        serde_json::from_slice(&fs::read(directory.join("inventory.json")).unwrap()).unwrap();
    assert_eq!(metadata["preciseCoverage"]["pending"], false);
    assert!(metadata["preciseCoverage"]["commands"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["acknowledged"] == true));
    let coverage: Value =
        serde_json::from_slice(&fs::read(directory.join("precise-coverage.json")).unwrap())
            .unwrap();
    assert!(coverage["protocolError"].is_null());
    // Core extension ids may be unjoinable. Do not claim whole-VM completeness.
    assert!(
        coverage["complete"] == true || coverage["error"] == "Unknown coverage scriptId",
        "{coverage}"
    );
    assert_eq!(metadata["preciseCoverage"]["saved"], coverage["complete"]);
    let script = coverage["result"]["result"]
        .as_array()
        .unwrap()
        .iter()
        .find(|script| script["url"] == NAME)
        .expect("code run after CPU stop must remain in precise coverage");
    assert!(script["functions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|function| function["functionName"] == "nativeAfterCpuStop"
            && function["ranges"]
                .as_array()
                .unwrap()
                .iter()
                .any(|range| range["count"].as_u64().unwrap() > 0)));
    let source = metadata["scripts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["scriptId"] == script["scriptId"])
        .unwrap();
    assert_eq!(
        source["sourceHash"],
        format!("{:x}", Sha256::digest(SOURCE.as_bytes()))
    );
    assert_eq!(
        fs::read_to_string(directory.join(source["sourceFile"].as_str().unwrap())).unwrap(),
        SOURCE
    );
}

#[test]
fn native_cpu_stop_and_inventory_drop_keep_precise_capture_owned_and_optional() {
    let _lock = NATIVE_INVENTORY_ENV
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    crate::runtime::ensure_platform();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = executor.enter();
    // TRACE is never changed. Other untraced Pages do not acquire an inspector.
    for coverage in [false, true] {
        let _environment = InventoryEnvironment::set(coverage);
        let directory = Fixture::new();
        let mut runtime = JsRuntime::new(deno_core::RuntimeOptions {
            inspector: true,
            ..Default::default()
        });
        let mut inventory = ScriptInventory::start(&mut runtime, &directory.0).unwrap();
        let captured = inventory.directory.clone();
        assert_eq!(inventory.coverage, coverage);
        if !coverage {
            assert_eq!(
                captured
                    .file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .matches('-')
                    .count(),
                1
            );
        }
        runtime
            .execute_script(
                "private:inventory-before-cpu-stop",
                "function beforeCpuStop(){return 21;} beforeCpuStop()",
            )
            .unwrap();
        inventory.stop_profile();
        assert!(!inventory.profiling);
        assert!(inventory.layout_profile.is_none());
        assert!(inventory.records.borrow().profile_saved);
        runtime
            .execute_script(
                "private:inventory-after-cpu-stop",
                "function nativeAfterCpuStop(){return 42;} nativeAfterCpuStop()",
            )
            .unwrap();
        inventory.flush();
        assert!(!captured.join("precise-coverage.json").exists());
        drop(inventory);
        let metadata: Value =
            serde_json::from_slice(&fs::read(captured.join("inventory.json")).unwrap()).unwrap();
        assert_eq!(metadata["cpuProfileSaved"], true);
        assert_eq!(metadata["cpuProfilePending"], false);
        let cpu: Value =
            serde_json::from_slice(&fs::read(captured.join("cpu-profile.json")).unwrap()).unwrap();
        assert!(cpu["nodes"].is_array());
        assert!(captured.join("layout-profile.json").is_file());
        if coverage {
            assert_native_after_cpu_stop(&captured);
        } else {
            assert!(metadata.get("preciseCoverage").is_none());
            assert!(!captured.join("precise-coverage.json").exists());
        }
    }
}
