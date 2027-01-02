//! Shared bounds and topology are checked before committing a multi-frame capture.
use super::*;
use serde_json::json;

fn edge(token: u64, parent: Option<u64>) -> Edge {
    Edge { token, parent }
}
fn shape(nodes: usize, units: usize, controls: usize) -> Value {
    json!({"visited_nodes":nodes,"source_units":units,"source_controls":controls,"nodes":vec![json!({});nodes],"controls":vec![json!({});controls]})
}
#[test]
fn native_source_limits_reject_types_and_each_overflow_before_collection() {
    let defaults = Limits::parse(&json!({})).unwrap();
    assert_eq!(
        defaults,
        Limits {
            nodes: 4096,
            units: 65536,
            controls: 1024,
            bytes: 16 * 1024 * 1024,
            depth: 4
        }
    );
    for value in [Value::Null, json!([]), json!(true)] {
        assert!(Limits::parse(&value).is_err());
    }
    for (name, max) in [
        ("source_max_nodes", 4096),
        ("source_max_units", 65536),
        ("source_max_controls", 1024),
        ("source_max_bytes", 16 * 1024 * 1024),
        ("frame_depth", 4),
    ] {
        for value in [
            json!(-1),
            json!(1.5),
            json!("1"),
            Value::Null,
            json!(max + 1),
        ] {
            assert!(Limits::parse(&json!({(name):value}))
                .unwrap_err()
                .contains(name));
        }
    }
    let empty=Limits::parse(&json!({"source_max_nodes":0,"source_max_units":0,"source_max_controls":0,"source_max_bytes":0,"frame_depth":0})).unwrap();
    assert_eq!(
        empty.nodes + empty.units + empty.controls + empty.bytes + empty.depth,
        0
    );
    let options = defaults.options(
        &json!({"compact":true,"selector":"#kept","source_max_nodes":1}),
        true,
    );
    assert_eq!(options["compact"], true);
    assert_eq!(options["selector"], "#kept");
    assert_eq!(options["source_max_nodes"], 4096);
    assert_eq!(options["source_max_units"], 65536);
    assert_eq!(options["source_max_controls"], 1024);
    assert_eq!(
        defaults.options(&json!({}), true).get("selector"),
        Some(&Value::Null)
    );
    assert_eq!(
        defaults.options(&json!({"selector":"#parent"}), false)["selector"],
        Value::Null
    );
}
#[test]
fn selected_selector_and_native_embedding_membership_control_child_admission() {
    let limits = Limits::parse(&json!({})).unwrap();
    let options =
        json!({"selector":"#only-frame","compact":true,"forms_only":true,"include_urls":true});
    assert_eq!(limits.options(&options, true)["selector"], "#only-frame");
    let child = limits.options(&options, false);
    assert!(child["selector"].is_null());
    for field in ["compact", "forms_only", "include_urls"] {
        assert_eq!(child[field], true);
    }
    let sources = BTreeMap::from([(7, BTreeSet::from(["4294967297".into()]))]);
    assert!(embedding_captured(Some(7), Some("4294967297"), &sources));
    for (parent, source) in [
        (None, Some("4294967297")),
        (Some(7), None),
        (Some(8), Some("4294967297")),
        (Some(7), Some("4294967298")),
    ] {
        assert!(!embedding_captured(parent, source, &sources));
    }
}

#[test]
fn charging_shared_limits_accounts_for_prior_documents_and_rejects_inconsistent_native_rows() {
    let initial = Limits {
        nodes: 5,
        units: 7,
        controls: 3,
        bytes: 30,
        depth: 4,
    };
    let mut remaining = initial;
    remaining.charge(&shape(2, 3, 1), 10).unwrap();
    assert_eq!(
        remaining,
        Limits {
            nodes: 3,
            units: 4,
            controls: 2,
            bytes: 20,
            depth: 4
        }
    );
    remaining.charge(&shape(3, 4, 2), 20).unwrap();
    assert_eq!(
        remaining,
        Limits {
            nodes: 0,
            units: 0,
            controls: 0,
            bytes: 0,
            depth: 4
        }
    );
    for invalid in [
        shape(6, 0, 0),
        shape(0, 8, 0),
        shape(0, 0, 4),
        json!({"visited_nodes":0,"source_units":0,"source_controls":0,"nodes":[{}],"controls":[]}),
        json!({"visited_nodes":0,"source_units":0,"source_controls":1,"nodes":[],"controls":[]}),
    ] {
        let mut remaining = initial;
        assert!(remaining.charge(&invalid, 1).is_err());
        assert_eq!(remaining, initial);
    }
    let mut remaining = initial;
    assert!(remaining.charge(&shape(0, 0, 0), 31).is_err());
    assert_eq!(remaining, initial);
    for field in [
        "visited_nodes",
        "source_units",
        "source_controls",
        "nodes",
        "controls",
    ] {
        let mut invalid = shape(1, 1, 1);
        invalid[field] = Value::Null;
        let mut remaining = initial;
        assert!(remaining.charge(&invalid, 1).is_err(), "{field}");
    }
}
#[test]
fn frame_plan_keeps_real_parent_order_and_bounds_selected_descendants() {
    let edges = [
        edge(9, Some(3)),
        edge(1, None),
        edge(4, Some(1)),
        edge(3, Some(1)),
        edge(10, Some(9)),
    ];
    let tokens = |indices: Vec<usize>| {
        indices
            .into_iter()
            .map(|index| edges[index].token)
            .collect::<Vec<_>>()
    };
    let (all, truncated) = plan(&edges, 1, 4).unwrap();
    assert_eq!(tokens(all), vec![1, 3, 4, 9, 10]);
    assert!(!truncated);
    let (selected, truncated) = plan(&edges, 3, 1).unwrap();
    assert_eq!(tokens(selected), vec![3, 9]);
    assert!(truncated);
    let (selected, truncated) = plan(&edges, 3, 0).unwrap();
    assert_eq!(tokens(selected), vec![3]);
    assert!(truncated);
    let (leaf, truncated) = plan(&edges, 4, 0).unwrap();
    assert_eq!(tokens(leaf), vec![4]);
    assert!(!truncated);
    let mut wide = vec![edge(1, None)];
    wide.extend((2..=66).map(|token| edge(token, Some(1))));
    let (limited, truncated) = plan(&wide, 1, 4).unwrap();
    assert_eq!(limited.len(), 64);
    assert!(truncated);
}
#[test]
fn frame_plan_rejects_missing_duplicate_cyclic_or_broken_document_graphs() {
    for edges in [
        vec![],
        vec![edge(1, None), edge(1, Some(1))],
        vec![edge(2, None)],
        vec![edge(1, None), edge(2, None)],
        vec![edge(1, None), edge(2, Some(99))],
        vec![edge(1, None), edge(2, Some(2))],
    ] {
        assert!(plan(&edges, 1, 4).is_err(), "{edges:?}");
    }
    assert!(plan(&vec![edge(1, None); 1025], 1, 4).is_err());
    let mut deep = vec![edge(1, None)];
    deep.extend((2..=65).map(|token| edge(token, Some(token - 1))));
    assert!(plan(&deep, 1, 4).unwrap_err().contains("too deep"));
}

#[test]
fn snapshot_metadata_capacity_is_checked_before_registry_cloning() {
    for count in [0, 1, 1023] {
        assert!(input_documents::snapshot_capacity(count).is_ok());
    }
    for count in [1024, 1025, usize::MAX] {
        assert!(input_documents::snapshot_capacity(count)
            .unwrap_err()
            .contains("metadata exceeds"));
    }
}

#[test]
fn native_frame_source_ids_match_actual_embeddings_and_zero_work_is_bounded() {
    const CASE:&str="runtime::frame_snapshots::tests::native_frame_source_ids_match_actual_embeddings_and_zero_work_is_bounded";
    if std::env::args().any(|argument| argument == CASE) {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(native_source_control());
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", CASE, "--test-threads=1"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("test result: ok. 1 passed; 0 failed;"),
        "{stdout}"
    );
    assert!(
        output.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
async fn native_source_control() {
    let mut page=PageSession::open("<iframe id=a srcdoc='<button>Save</button>'></iframe><iframe id=b srcdoc='<button>Save</button>'></iframe><iframe id=c sandbox srcdoc='<p>opaque</p>'></iframe>","https://same.test/","","",60000).await.unwrap();
    let target = page.auxiliary_root_id().unwrap();
    let documents = page.documents(target).unwrap();
    assert_eq!(documents.len(), 4);
    let main = documents
        .iter()
        .find(|document| document.is_main_frame())
        .unwrap()
        .clone();
    assert_eq!(main.embedding_source_id(), None);
    let ids: Vec<String> = serde_json::from_str(
        &page
            .read_in_document(
                &main,
                "return ['a','b','c'].map(id=>__tsNs.remoteNodeSourceId(document.getElementById(id)));",
            )
            .unwrap(),
    )
    .unwrap();
    assert_ne!(ids[0], ids[1]);
    assert_eq!(
        documents
            .iter()
            .filter(|document| !document.is_main_frame() && document.origin().is_none())
            .count(),
        1
    );
    let actual: BTreeSet<_> = documents
        .iter()
        .filter_map(|document| document.embedding_source_id().map(str::to_owned))
        .collect();
    assert_eq!(actual, ids.iter().cloned().collect());
    assert!(page
        .read_in_document(
            &main,
            "return __tsNs.remoteNodeSourceId(document.createElement('div'));"
        )
        .unwrap_err()
        .contains("detached"));
    assert!(page
        .read_in_document(&main, "return __tsNs.remoteNodeSourceId({});")
        .unwrap_err()
        .contains("unavailable"));
    {
        let _activation = page.rt.activation_key().enter();
        let canceled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        page.set_command_cancel_flag(canceled.clone());
        let mut steps = 0;
        let deadline = Instant::now() + Duration::from_secs(1);
        let error = input_documents::snapshot_documents(&mut page.rt, target, &mut |rt| {
            steps += 1;
            if steps == 2 {
                canceled.store(true, std::sync::atomic::Ordering::Release);
            }
            check_budget(rt, deadline)
        })
        .unwrap_err();
        assert_eq!(steps, 2);
        assert!(error.contains("canceled"));
        canceled.store(false, std::sync::atomic::Ordering::Release);
        assert_eq!(
            input_documents::snapshot_documents(&mut page.rt, target, &mut |rt| check_budget(
                rt, deadline
            ))
            .unwrap()
            .len(),
            4
        );
    }
    for options in [json!({"source_max_nodes":0}), json!({"source_max_bytes":0})] {
        let captured = page.collect_mcp_frame_shapes(&main, &options).unwrap();
        assert!(captured.documents.is_empty());
        assert!(captured.source_truncated);
    }
    {
        let _activation = page.rt.activation_key().enter();
        assert!(check_budget(&mut page.rt, Instant::now() + Duration::from_secs(1)).is_ok());
        assert!(check_budget(&mut page.rt, Instant::now())
            .unwrap_err()
            .contains("execution budget"));
        let canceled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        page.set_command_cancel_flag(canceled.clone());
        assert!(
            check_budget(&mut page.rt, Instant::now() + Duration::from_secs(1))
                .unwrap_err()
                .contains("canceled")
        );
        canceled.store(false, std::sync::atomic::Ordering::Release);
    }
    page.close();
}
