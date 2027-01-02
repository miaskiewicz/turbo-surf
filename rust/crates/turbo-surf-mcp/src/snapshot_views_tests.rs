use super::*;

fn scope() -> Scope {
    Scope {
        target: "page-1".into(),
        frame: None,
        document_generation: 1,
    }
}
fn control(key: &str, name: &str) -> Control {
    Control {
        key: key.into(),
        role: "button".into(),
        name: name.into(),
        hint: None,
        value: None,
        checked: None,
        disabled: false,
        form: None,
    }
}

#[test]
fn snapshots_are_bounded_and_refs_reject_replaced_documents() {
    let mut store = SnapshotStore::default();
    let controls = vec![control("save", "Save"), control("cancel", "Cancel")];
    let snapshot = store
        .capture(
            scope(),
            "https://example.test/",
            "Example",
            &controls,
            Options::default(),
        )
        .unwrap();
    assert_eq!(snapshot.controls.len(), 2);
    assert!(!snapshot.truncated);
    let reference = &snapshot.controls[0].reference;
    assert_eq!(
        store.resolve(reference, &scope(), &controls).unwrap(),
        "save"
    );
    let mut replacement = scope();
    replacement.document_generation += 1;
    assert_eq!(
        store
            .resolve(reference, &replacement, &controls)
            .unwrap_err(),
        "stale snapshot reference: document scope changed"
    );
    let bounded = store
        .capture(
            scope(),
            "x",
            "",
            &controls,
            Options {
                max_controls: 1,
                ..Options::default()
            },
        )
        .unwrap();
    assert_eq!(bounded.controls.len(), 1);
    assert!(bounded.truncated);
}

#[test]
fn diff_reports_real_semantic_changes_and_removed_controls_in_order() {
    let mut store = SnapshotStore::default();
    let before = store
        .capture(
            scope(),
            "x",
            "",
            &[control("a", "Save"), control("b", "Cancel")],
            Options::default(),
        )
        .unwrap();
    let after = store
        .capture(
            scope(),
            "x",
            "",
            &[control("a", "Saved"), control("c", "Next")],
            Options::default(),
        )
        .unwrap();
    let diff = store.diff(&before.id, &after.id, 65536).unwrap();
    assert_eq!(diff.changed[0].before.name, "Save");
    assert_eq!(diff.changed[0].after.name, "Saved");
    assert_eq!(diff.removed[0].name, "Cancel");
    assert_eq!(diff.added[0].name, "Next");
    assert!(diff.complete);
    assert_eq!(
        serde_json::to_string(&diff).unwrap(),
        serde_json::to_string(&store.diff(&before.id, &after.id, 65536).unwrap()).unwrap()
    );
}

#[test]
fn forms_filter_preserves_real_values_and_state() {
    let mut store = SnapshotStore::default();
    let mut field = control("email", "E-mail");
    field.role = "textbox".into();
    field.value = Some("alice@example.test".into());
    field.form = Some("signup".into());
    field.disabled = true;
    field.checked = Some(false);
    let snapshot = store
        .capture(
            scope(),
            "x",
            "",
            &[control("link", "Home"), field.clone()],
            Options {
                forms_only: true,
                ..Options::default()
            },
        )
        .unwrap();
    assert_eq!(snapshot.controls.len(), 1);
    assert_eq!(snapshot.total, 1);
    assert_eq!(snapshot.controls[0].control, field);
    assert_eq!(
        serde_json::to_value(&snapshot).unwrap()["controls"][0]["value"],
        "alice@example.test"
    );
}

#[test]
fn byte_bounds_count_json_escaping_and_unicode_without_cutting_values() {
    let mut store = SnapshotStore::default();
    let huge = control("huge", &"\"🦀\\".repeat(500));
    let controls = [huge, control("ok", "短い")];
    let snapshot = store
        .capture(
            scope(),
            "x",
            "",
            &controls,
            Options {
                max_bytes: 512,
                ..Options::default()
            },
        )
        .unwrap();
    assert!(serde_json::to_vec(&snapshot).unwrap().len() <= 512);
    assert_eq!(snapshot.controls.len(), 1);
    assert_eq!(snapshot.controls[0].control.name, "短い");
    assert_eq!(snapshot.total, 2);
    assert!(snapshot.truncated);
    assert_eq!(
        store
            .resolve(&snapshot.controls[0].reference, &scope(), &controls)
            .unwrap(),
        "ok"
    );
}

#[test]
fn rejects_bad_limits_scopes_and_ambiguous_controls_without_saving() {
    let mut store = SnapshotStore::default();
    for max_bytes in [0, 511, 65537, usize::MAX] {
        assert_eq!(
            store
                .capture(
                    scope(),
                    "x",
                    "",
                    &[],
                    Options {
                        max_bytes,
                        ..Options::default()
                    }
                )
                .unwrap_err(),
            "max_bytes must be between 512 and 65536"
        );
    }
    for max_controls in [0, 257, usize::MAX] {
        assert_eq!(
            store
                .capture(
                    scope(),
                    "x",
                    "",
                    &[],
                    Options {
                        max_controls,
                        ..Options::default()
                    }
                )
                .unwrap_err(),
            "max_controls must be between 1 and 256"
        );
    }
    for target in [String::new(), "a".repeat(129)] {
        let mut bad = scope();
        bad.target = target;
        assert_eq!(
            store
                .capture(bad, "x", "", &[], Options::default())
                .unwrap_err(),
            "snapshot target must contain 1 to 128 bytes"
        );
    }
    for frame in [String::new(), "a".repeat(129)] {
        let mut bad = scope();
        bad.frame = Some(frame);
        assert_eq!(
            store
                .capture(bad, "x", "", &[], Options::default())
                .unwrap_err(),
            "snapshot frame must contain 1 to 128 bytes"
        );
    }
    assert_eq!(
        store
            .capture(
                scope(),
                "x",
                "",
                &[control("dup", "One"), control("dup", "Two")],
                Options::default()
            )
            .unwrap_err(),
        "snapshot controls have duplicate identity keys"
    );
    assert!(store.snapshots.is_empty());
    assert_eq!(store.next, 0);
    let mut valid = scope();
    valid.frame = Some("frame-1".into());
    assert!(store
        .capture(
            valid,
            "x",
            "",
            &[],
            Options {
                max_controls: 256,
                max_bytes: 65536,
                forms_only: false,
                observed_total: None
            }
        )
        .is_ok());
}

#[test]
fn refs_are_scoped_to_target_frame_document_and_existing_control() {
    let mut store = SnapshotStore::default();
    let controls = [control("save", "Save")];
    let captured = store
        .capture(scope(), "x", "", &controls, Options::default())
        .unwrap();
    let reference = &captured.controls[0].reference;
    for wrong in [
        Scope {
            target: "peer".into(),
            ..scope()
        },
        Scope {
            frame: Some("child".into()),
            ..scope()
        },
    ] {
        assert_eq!(
            store.resolve(reference, &wrong, &controls).unwrap_err(),
            "stale snapshot reference: document scope changed"
        );
    }
    assert_eq!(
        store
            .resolve(reference, &scope(), &[control("new", "Save")])
            .unwrap_err(),
        "stale snapshot reference: control was removed"
    );
    assert_eq!(
        store.resolve("made-up", &scope(), &controls).unwrap_err(),
        "unknown or expired snapshot reference"
    );
    for _ in 0..8 {
        store
            .capture(scope(), "x", "", &controls, Options::default())
            .unwrap();
    }
    assert_eq!(store.snapshots.len(), 8);
    assert!(store.resolve(reference, &scope(), &controls).is_err());
    assert!(store.get(&captured.id).is_err());
}

#[test]
fn partial_snapshots_never_claim_uncaptured_controls_were_added_or_removed() {
    let mut store = SnapshotStore::default();
    let controls = [control("a", "A"), control("b", "B")];
    let full = store
        .capture(scope(), "x", "", &controls, Options::default())
        .unwrap();
    let partial = store
        .capture(
            scope(),
            "x",
            "",
            &controls,
            Options {
                max_controls: 1,
                ..Options::default()
            },
        )
        .unwrap();
    let forward = store.diff(&full.id, &partial.id, 512).unwrap();
    let backward = store.diff(&partial.id, &full.id, 512).unwrap();
    for diff in [forward, backward] {
        assert!(!diff.complete);
        assert!(diff.removed.is_empty());
        assert!(diff.added.is_empty());
        assert!(diff.changed.is_empty());
    }
    assert!(store.diff("absent", &full.id, 512).is_err());
    assert!(store.diff(&full.id, "absent", 512).is_err());
    assert!(store.diff(&full.id, &partial.id, 511).is_err());
}

#[test]
fn oversized_metadata_and_diff_fail_explicitly() {
    let mut store = SnapshotStore::default();
    assert_eq!(
        store
            .capture(scope(), &"x".repeat(65536), "", &[], Options::default())
            .unwrap_err(),
        "snapshot metadata exceeds max_bytes"
    );
    let a = store
        .capture(
            scope(),
            "x",
            "",
            &[control("a", &"A".repeat(500))],
            Options::default(),
        )
        .unwrap();
    let b = store
        .capture(
            scope(),
            "x",
            "",
            &[control("a", &"B".repeat(500))],
            Options::default(),
        )
        .unwrap();
    assert_eq!(
        store.diff(&a.id, &b.id, 512).unwrap_err(),
        "snapshot diff exceeds max_bytes; request a smaller view"
    );
    store.next = u64::MAX;
    assert_eq!(
        store
            .capture(scope(), "x", "", &[], Options::default())
            .unwrap_err(),
        "snapshot ID space exhausted"
    );
}

#[test]
fn final_total_digits_never_exceed_the_byte_budget() {
    let mut snapshot = Snapshot {
        view: "interactive",
        id: "snapshot-1".into(),
        scope: scope(),
        url: "x".into(),
        title: String::new(),
        controls: vec![Entry {
            scope: None,
            reference: "snapshot-1:e1".into(),
            control: control("a", "A"),
        }],
        total: 1,
        truncated: false,
    };
    let initial = encoded_len(&snapshot);
    snapshot.total = 100000;
    trim_snapshot(&mut snapshot, initial).unwrap();
    assert!(snapshot.controls.is_empty());
    assert!(snapshot.truncated);
    assert!(encoded_len(&snapshot) <= initial);
    assert_eq!(
        trim_snapshot(&mut snapshot, 1).unwrap_err(),
        "snapshot metadata exceeds max_bytes"
    );
}

#[test]
fn comparing_different_views_cannot_report_filtered_controls_as_removed() {
    let mut store = SnapshotStore::default();
    let interactive = store
        .capture(
            scope(),
            "x",
            "",
            &[control("link", "Home")],
            Options::default(),
        )
        .unwrap();
    let forms = store
        .capture(
            scope(),
            "x",
            "",
            &[],
            Options {
                forms_only: true,
                ..Options::default()
            },
        )
        .unwrap();
    assert_eq!(
        store.diff(&interactive.id, &forms.id, 512).unwrap_err(),
        "snapshot baselines use different views"
    );
}

#[test]
fn partial_native_capture_keeps_total_and_never_claims_removed_controls() {
    let mut store = SnapshotStore::default();
    let before = store
        .capture(
            scope(),
            "x",
            "",
            &[control("a", "A"), control("b", "B")],
            Options::default(),
        )
        .unwrap();
    let after = store
        .capture(
            scope(),
            "x",
            "",
            &[control("a", "A")],
            Options {
                observed_total: Some(2000),
                ..Options::default()
            },
        )
        .unwrap();
    assert_eq!(after.total, 2000);
    assert!(after.truncated);
    let diff = store.diff(&before.id, &after.id, 512).unwrap();
    assert!(!diff.complete);
    assert!(diff.removed.is_empty());
    let full = store
        .capture(
            scope(),
            "x",
            "",
            &[control("a", "A")],
            Options {
                observed_total: Some(1),
                ..Options::default()
            },
        )
        .unwrap();
    assert!(!full.truncated);
}

#[test]
fn refs_from_another_session_never_resolve_to_a_lookalike_control() {
    let mut first = SnapshotStore::default();
    let mut second = SnapshotStore::default();
    let controls = [control("same", "Same")];
    let a = first
        .capture(scope(), "x", "", &controls, Options::default())
        .unwrap();
    let b = second
        .capture(scope(), "x", "", &controls, Options::default())
        .unwrap();
    assert_ne!(a.id, b.id);
    assert_eq!(
        second
            .resolve(&a.controls[0].reference, &scope(), &controls)
            .unwrap_err(),
        "unknown or expired snapshot reference"
    );
}

#[test]
fn native_keys_include_only_admitted_controls_in_the_exact_scope() {
    let mut store = SnapshotStore::default();
    assert!(store.native_keys_in_scope(&scope()).unwrap().is_empty());
    for key in ["1", "2", "1"] {
        store
            .capture(
                scope(),
                "x",
                "",
                &[control(key, "Keep")],
                Options::default(),
            )
            .unwrap();
    }
    let mut foreign = scope();
    foreign.frame = Some("child".into());
    store
        .capture(
            foreign.clone(),
            "x",
            "",
            &[control("bad", "Other")],
            Options::default(),
        )
        .unwrap();
    assert_eq!(store.native_keys_in_scope(&scope()).unwrap(), [1, 2].into());
    assert!(store
        .native_keys_in_scope(&foreign)
        .unwrap_err()
        .contains("Invalid native locator key"));
    let mut newer = scope();
    newer.document_generation += 1;
    assert!(store.native_keys_in_scope(&newer).unwrap().is_empty());
}

fn child_scope(frame: &str, generation: u64) -> Scope {
    Scope {
        frame: Some(frame.into()),
        document_generation: generation,
        ..scope()
    }
}
fn scoped(scope: Scope, key: &str, name: &str) -> ScopedControl {
    ScopedControl {
        scope,
        control: control(key, name),
    }
}

#[test]
fn composite_refs_keep_physical_scope_and_native_key_separate() {
    let root = scope();
    let child = child_scope("same-url-child", 7);
    let mut store = SnapshotStore::default();
    let snapshot = store
        .capture_scoped(
            root.clone(),
            "https://same.test/",
            "",
            &[
                scoped(root.clone(), "7", "Save"),
                scoped(child.clone(), "7", "Save"),
            ],
            Options::default(),
        )
        .unwrap();
    let first = &snapshot.controls[0];
    let second = &snapshot.controls[1];
    assert_ne!(first.reference, second.reference);
    assert!(first.scope.is_none());
    assert_eq!(second.scope.as_ref(), Some(&child));
    let encoded = serde_json::to_value(&snapshot).unwrap();
    assert!(encoded["controls"][0].get("scope").is_none());
    assert_eq!(encoded["controls"][1]["scope"]["frame"], "same-url-child");
    assert_eq!(store.scope_for_ref(&first.reference).unwrap(), root);
    assert_eq!(store.entry_for_ref(&second.reference).unwrap().0, child);
    assert_eq!(store.native_keys_in_scope(&root).unwrap(), [7].into());
    assert_eq!(store.native_keys_in_scope(&child).unwrap(), [7].into());
    assert_eq!(
        store
            .resolve(&second.reference, &child, &[control("7", "new state")])
            .unwrap(),
        "7"
    );
    assert_eq!(
        store
            .resolve(&second.reference, &root, &[control("7", "Save")])
            .unwrap_err(),
        "stale snapshot reference: document scope changed"
    );
    assert_eq!(
        store
            .resolve(
                &second.reference,
                &child_scope("same-url-child", 8),
                &[control("7", "Save")]
            )
            .unwrap_err(),
        "stale snapshot reference: document scope changed"
    );
    assert_eq!(
        store.resolve(&second.reference, &child, &[]).unwrap_err(),
        "stale snapshot reference: control was removed"
    );
    assert!(store
        .native_keys_in_scope(&child_scope("same-url-child", 8))
        .unwrap()
        .is_empty());
}

#[test]
fn scoped_ref_commit_is_atomic_for_duplicate_invalid_scope_and_transform_errors() {
    let mut store = SnapshotStore::default();
    let root = scope();
    let child = child_scope("child", 2);
    let saved = store
        .capture(
            root.clone(),
            "x",
            "",
            &[control("1", "saved")],
            Options::default(),
        )
        .unwrap();
    let next = store.next;
    let duplicate = [
        scoped(child.clone(), "2", "A"),
        scoped(child.clone(), "2", "B"),
    ];
    assert_eq!(
        store
            .capture_scoped(root.clone(), "x", "", &duplicate, Options::default())
            .unwrap_err(),
        "snapshot controls have duplicate identity keys"
    );
    let invalid = Scope {
        target: String::new(),
        ..child.clone()
    };
    assert_eq!(
        store
            .capture_scoped(
                root.clone(),
                "x",
                "",
                &[scoped(invalid, "2", "A")],
                Options::default()
            )
            .unwrap_err(),
        "snapshot target must contain 1 to 128 bytes"
    );
    let invalid_frame = Scope {
        frame: Some(String::new()),
        ..child.clone()
    };
    assert!(store
        .capture_scoped(
            root.clone(),
            "x",
            "",
            &[scoped(invalid_frame, "2", "A")],
            Options::default()
        )
        .is_err());
    assert_eq!(
        store
            .capture_scoped_transform(
                root.clone(),
                "x",
                "",
                &[scoped(child, "2", "A")],
                Options::default(),
                |_| Err("projection rejected".into())
            )
            .unwrap_err(),
        "projection rejected"
    );
    assert_eq!(store.next, next);
    assert_eq!(store.snapshots.len(), 1);
    assert_eq!(
        store.scope_for_ref(&saved.controls[0].reference).unwrap(),
        root
    );
}

#[test]
fn composite_diff_matches_scope_and_key_and_keeps_child_provenance() {
    let root = scope();
    let a = child_scope("a", 3);
    let b = child_scope("b", 3);
    let mut store = SnapshotStore::default();
    let before = store
        .capture_scoped(
            root.clone(),
            "x",
            "",
            &[scoped(a.clone(), "1", "A"), scoped(b.clone(), "1", "B")],
            Options::default(),
        )
        .unwrap();
    let after = store
        .capture_scoped(
            root.clone(),
            "x",
            "",
            &[
                scoped(a.clone(), "1", "A changed"),
                scoped(b.clone(), "2", "B new"),
            ],
            Options::default(),
        )
        .unwrap();
    let diff = store.diff(&before.id, &after.id, 65536).unwrap();
    assert_eq!(diff.changed.len(), 1);
    assert_eq!(diff.changed[0].scope.as_ref(), Some(&a));
    assert_eq!(diff.changed[0].before.name, "A");
    assert_eq!(diff.changed[0].after.name, "A changed");
    assert_eq!(diff.added[0].name, "B new");
    assert_eq!(diff.added[0].scope.as_ref(), Some(&b));
    assert_eq!(diff.removed[0].name, "B");
    assert_eq!(diff.removed[0].scope.as_ref(), Some(&b));
    let replacement = store
        .capture_scoped(
            root,
            "x",
            "",
            &[scoped(child_scope("a", 4), "1", "A changed")],
            Options::default(),
        )
        .unwrap();
    let replaced = store.diff(&after.id, &replacement.id, 65536).unwrap();
    assert!(replaced.changed.is_empty());
    assert_eq!(replaced.added.len(), 1);
    assert_eq!(replaced.removed.len(), 2);
}

#[test]
fn composite_count_and_byte_trims_commit_only_returned_refs_and_expire_together() {
    let mut store = SnapshotStore::default();
    let root = scope();
    let child = child_scope("child", 2);
    let snapshot = store
        .capture_scoped(
            root.clone(),
            "x",
            "",
            &[
                scoped(root.clone(), "1", "root"),
                scoped(child.clone(), "2", "child"),
            ],
            Options {
                max_controls: 1,
                ..Options::default()
            },
        )
        .unwrap();
    assert_eq!(snapshot.controls.len(), 1);
    assert_eq!(snapshot.total, 2);
    assert!(snapshot.truncated);
    assert!(store.native_keys_in_scope(&child).unwrap().is_empty());
    let reference = snapshot.controls[0].reference.clone();
    let mut large = scoped(child.clone(), "2", &"x".repeat(1024));
    large.control.form = Some("signup".into());
    let trimmed = store
        .capture_scoped(
            root.clone(),
            "x",
            "",
            &[large],
            Options {
                max_bytes: 512,
                ..Options::default()
            },
        )
        .unwrap();
    assert!(trimmed.controls.is_empty() && trimmed.truncated);
    assert!(encoded_len(&trimmed) <= 512);
    for _ in 0..7 {
        store
            .capture(root.clone(), "x", "", &[], Options::default())
            .unwrap();
    }
    assert!(store.scope_for_ref(&reference).is_err());
    let foreign = SnapshotStore::default();
    assert!(foreign.entry_for_ref(&reference).is_err());
}

#[test]
fn legacy_root_diffs_track_value_changes_across_static_tree_rebuilds() {
    let mut store = SnapshotStore::default();
    let root = scope();
    let before = store
        .capture(
            root.clone(),
            "x",
            "",
            &[control("1", "old")],
            Options::default(),
        )
        .unwrap();
    let mut rebuilt = root;
    rebuilt.document_generation += 1;
    let after = store
        .capture(
            rebuilt.clone(),
            "x",
            "",
            &[control("1", "new")],
            Options::default(),
        )
        .unwrap();
    let diff = store.diff(&before.id, &after.id, 65536).unwrap();
    assert_eq!(diff.changed.len(), 1);
    assert_eq!(diff.changed[0].before.name, "old");
    assert_eq!(diff.changed[0].after.name, "new");
    assert!(diff.added.is_empty() && diff.removed.is_empty());
    assert!(store
        .resolve(
            &before.controls[0].reference,
            &rebuilt,
            &[control("1", "new")]
        )
        .is_err());
}
