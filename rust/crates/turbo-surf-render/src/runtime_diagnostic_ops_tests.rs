use super::*;

fn started() -> ReadCollector {
    let collector = ReadCollector::default();
    collector.begin(BTreeSet::from([1, 2])).unwrap();
    collector
}
fn site(script: i32, native: Option<&str>, hint: Option<&str>) -> Callsite {
    Callsite {
        frame: Some(FrameKey {
            script: Some(script),
            native: native.map(str::to_owned),
            hint: hint.map(str::to_owned),
            ..Default::default()
        }),
        line: 9,
        column: 7,
    }
}
fn record(collector: &ReadCollector, prop: &str, callsite: Callsite) {
    collector
        .record(
            "navigator",
            prop.encode_utf16().collect(),
            "get",
            true,
            callsite,
        )
        .unwrap();
}

#[test]
fn native_ids_only_join_real_compile_ledger_and_repeated_frames_reuse_source() {
    let collector = started();
    record(
        &collector,
        "userAgent",
        site(10, Some("https://a.test/entry.js"), None),
    );
    record(
        &collector,
        "platform",
        site(10, Some("https://a.test/entry.js"), None),
    );
    record(
        &collector,
        "hardwareConcurrency",
        site(11, None, Some("https://a.test/entry.js")),
    );
    let report = collector.snapshot(|id| (id == 10).then_some(4)).unwrap();
    assert_eq!(report.records.len(), 3);
    assert_eq!(report.sources.len(), 2);
    assert_eq!(report.records[0].source_id, report.records[1].source_id);
    assert_eq!(report.records[0].line, 9);
    assert_eq!(report.records[0].column, 7);
    assert_eq!(report.sources[0].ledger_source_id, Some(4));
    assert_eq!(report.sources[0].attribution, "trusted-compile-id");
    assert_eq!(report.sources[1].ledger_source_id, None);
    assert_eq!(report.sources[1].attribution, "unverified-source-hint");
    assert_eq!(report.unattributed_reads, 0);
    let unbound = collector.snapshot(|_| None).unwrap();
    assert_eq!(unbound.sources[0].attribution, "native-callsite-unbound");
    assert_eq!(unbound.sources[0].ledger_source_id, None);
    let json = serde_json::to_value(report).unwrap();
    assert_eq!(json["records"][0]["prop"], "userAgent");
    assert!(json["records"][0].get("propUnits").is_none());
}

#[test]
fn absent_native_frame_is_an_explicit_unattributed_read() {
    let collector = started();
    record(&collector, "missing", Callsite::default());
    let report = collector
        .snapshot(|_| panic!("No absent ScriptId lookup"))
        .unwrap();
    assert_eq!(report.unattributed_reads, 1);
    assert!(report.sources.is_empty());
    assert_eq!(report.records[0].source_id, None);
    assert_eq!(report.records[0].line, 0);
}

#[test]
fn utf16_boundary_and_unpaired_surrogate_are_preserved() {
    let collector = started();
    let prop = "😀".repeat(256);
    record(&collector, &prop, Callsite::default());
    collector
        .record(
            "window",
            vec![0xd800, 65, 0xdc00],
            "set",
            false,
            Callsite::default(),
        )
        .unwrap();
    let report = collector.snapshot(|_| None).unwrap();
    assert_eq!(report.records[0].prop, prop);
    assert_eq!(report.records[0].prop_units, None);
    assert_eq!(report.records[1].prop_units, Some(vec![0xd800, 65, 0xdc00]));
    assert_eq!(report.records[1].prop, "�A�");
    assert!(!report.records[1].defined);
    let error = collector
        .record("window", vec![65; 513], "get", true, Callsite::default())
        .unwrap_err();
    assert!(error.contains("512 UTF-16"));
    assert_eq!(collector.snapshot(|_| None).unwrap_err(), error);
}

#[test]
fn read_limit_is_exact_and_failure_cannot_turn_into_empty_success() {
    let collector = started();
    for _ in 0..MAX_READS {
        record(&collector, "x", Callsite::default());
    }
    assert_eq!(
        collector.snapshot(|_| None).unwrap().records.len(),
        MAX_READS
    );
    let error = collector
        .record("window", vec![], "call", true, Callsite::default())
        .unwrap_err();
    assert!(error.contains("4096"));
    assert_eq!(collector.internal().unwrap_err(), error);
    assert_eq!(collector.snapshot(|_| None).unwrap_err(), error);
}

#[test]
fn source_limit_is_exact_even_for_eval_with_no_ledger_binding() {
    let collector = started();
    for id in 1..=MAX_SOURCES as i32 {
        let mut callsite = site(id, None, Some("forged-source-url"));
        callsite.frame.as_mut().unwrap().eval = true;
        record(&collector, "x", callsite);
    }
    let report = collector.snapshot(|_| None).unwrap();
    assert_eq!(report.sources.len(), MAX_SOURCES);
    assert!(report
        .sources
        .iter()
        .all(|source| source.is_eval && source.ledger_source_id.is_none()));
    let error = collector
        .record("window", vec![], "construct", true, site(33, None, None))
        .unwrap_err();
    assert!(error.contains("32 sources"));
    assert_eq!(collector.snapshot(|_| None).unwrap_err(), error);
}

#[test]
fn serialized_output_is_bounded_even_when_json_escapes_expand_names() {
    let collector = started();
    let mut accepted = 0;
    let mut last_valid = None;
    loop {
        match collector.record(
            "window",
            vec![1; MAX_NAME_UNITS],
            "get",
            true,
            Callsite::default(),
        ) {
            Ok(()) => {
                accepted += 1;
                if accepted % 128 == 0 {
                    let report = collector.snapshot(|_| None).unwrap();
                    last_valid = Some((accepted, serde_json::to_vec(&report).unwrap()));
                }
            }
            Err(error) => {
                assert!(error.contains("4 MiB"));
                break;
            }
        }
    }
    assert!(accepted > 1000 && accepted < MAX_READS);
    let (records, encoded) = last_valid.unwrap();
    assert!(encoded.len() > MAX_OUTPUT * 3 / 4 && encoded.len() <= MAX_OUTPUT);
    let report: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(report["records"].as_array().unwrap().len(), records);
    assert_eq!(report["records"][0]["prop"], "\u{1}".repeat(MAX_NAME_UNITS));
    assert!(report["sources"].as_array().unwrap().is_empty());
    assert!(collector.snapshot(|_| None).unwrap_err().contains("4 MiB"));
}

#[test]
fn helper_start_is_required_and_cannot_restart_across_realms() {
    let unstarted = ReadCollector::default();
    assert!(unstarted
        .snapshot(|_| None)
        .unwrap_err()
        .contains("not started"));
    let unstarted = ReadCollector::default();
    assert!(unstarted.internal().unwrap_err().contains("not started"));
    let unstarted = ReadCollector::default();
    assert!(unstarted
        .record("window", vec![], "get", true, Callsite::default())
        .unwrap_err()
        .contains("not started"));
    let no_ids = ReadCollector::default();
    assert!(no_ids
        .begin(BTreeSet::new())
        .unwrap_err()
        .contains("identity unavailable"));
    let collector = started();
    assert_eq!(collector.internal().unwrap(), BTreeSet::from([1, 2]));
    assert!(collector
        .begin(BTreeSet::from([3]))
        .unwrap_err()
        .contains("new realms"));
    assert!(collector.snapshot(|_| None).is_err());
}

#[test]
fn malformed_labels_and_helper_fault_are_sticky() {
    for (target, kind) in [
        ("", "get"),
        ("é", "get"),
        (&"x".repeat(129), "get"),
        ("window", "forge"),
    ] {
        let collector = started();
        let error = collector
            .record(target, vec![], kind, true, Callsite::default())
            .unwrap_err();
        assert_eq!(error, "Invalid diagnostic read label");
        assert_eq!(collector.snapshot(|_| None).unwrap_err(), error);
    }
    let collector = started();
    assert_eq!(
        collector.fail().unwrap_err(),
        "Diagnostic read recording failed"
    );
    assert_eq!(
        collector.snapshot(|_| None).unwrap_err(),
        "Diagnostic read recording failed"
    );
}

#[test]
fn poisoned_host_state_is_an_error_not_an_empty_report() {
    let collector = started();
    let owned = collector.clone();
    assert!(std::thread::spawn(move || {
        let _guard = owned.0.lock().unwrap();
        panic!("owned test failure");
    })
    .join()
    .is_err());
    assert_eq!(
        collector.snapshot(|_| None).unwrap_err(),
        "Diagnostic read collector unavailable"
    );
}

#[test]
fn resource_names_redact_url_secrets_and_inline_source_payloads() {
    let clean = "https://example.test/entry.js".to_owned();
    assert_eq!(display_name(clean.clone()), (Some(clean), false, false));
    assert_eq!(
        display_name("https://user:secret@example.test/a.js?token=secret#hidden".into()),
        (Some("https://example.test/a.js".into()), true, false)
    );
    assert_eq!(
        display_name("data:text/javascript,secret()".into()),
        (Some("data:".into()), true, false)
    );
    assert_eq!(
        display_name("blob:https://example.test/secret".into()),
        (Some("blob:".into()), true, false)
    );
    assert_eq!(
        display_name("host-script".into()),
        (Some("host-script".into()), false, false)
    );
    assert_eq!(
        display_name("é".repeat(MAX_RESOURCE_UNITS)),
        (None, false, true)
    );
}

#[test]
fn first_collector_failure_cancels_shared_work_after_releasing_collector_lock() {
    let reasons = Arc::new(Mutex::new(Vec::new()));
    let output = reasons.clone();
    type WeakState = std::sync::Weak<Mutex<State>>;
    let state: Arc<std::sync::OnceLock<WeakState>> = Arc::default();
    let observed = state.clone();
    let collector = ReadCollector::with_failure_signal(move |reason| {
        let state = observed.get().unwrap().upgrade().unwrap();
        assert!(
            state.try_lock().is_ok(),
            "Do not notify work under the collector lock"
        );
        output.lock().unwrap().push(reason.to_owned());
    });
    assert!(state.set(Arc::downgrade(&collector.0)).is_ok());
    collector.begin(BTreeSet::from([1])).unwrap();
    assert!(reasons.lock().unwrap().is_empty());
    let error = collector
        .record("window", vec![65; 513], "get", true, Callsite::default())
        .unwrap_err();
    assert_eq!(*reasons.lock().unwrap(), vec![error.clone()]);
    assert_eq!(collector.fail().unwrap_err(), error);
    assert_eq!(collector.snapshot(|_| None).unwrap_err(), error);
    assert_eq!(reasons.lock().unwrap().len(), 1);
}

#[test]
fn host_op_state_owns_one_private_inventory_and_releases_it_with_its_owner() {
    let mut selected = OpState::new(None);
    let other = OpState::new(None);
    assert!(collector(&selected).is_err());
    let reads = started();
    let owned = Arc::downgrade(&reads.0);
    attach(&mut selected, reads.clone());
    drop(reads);
    let selected_reads = collector(&selected).unwrap();
    record(&selected_reads, "userAgent", Callsite::default());
    assert_eq!(selected_reads.snapshot(|_| None).unwrap().records.len(), 1);
    assert_eq!(
        collector(&other).err().unwrap().to_string(),
        "Diagnostic read collector unavailable"
    );
    drop(selected_reads);
    assert!(owned.upgrade().is_some());
    drop(selected);
    assert!(owned.upgrade().is_none());
}
