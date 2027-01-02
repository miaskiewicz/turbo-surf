use super::*;
use crate::diagnostic_request::{DiagnosticProfileSelection, DiagnosticRequestSnapshot};
use std::collections::BTreeMap;
fn seed() -> Seed {
    Seed::new(
        DiagnosticRequestSnapshot::new(
            BTreeMap::new(),
            BTreeMap::new(),
            DiagnosticProfileSelection::RegistryDefault,
            0.0,
        )
        .unwrap(),
    )
}
#[test]
fn actual_tree_counts_only_direct_text_and_native_metadata() {
    let mut tree = Tree::parse("<body></body>");
    let script = tree.create_element("script");
    tree.set_attribute(script, "id", "a");
    let ascii = tree.create_text_node("A");
    tree.append_child(script, ascii);
    let astral = tree.create_text_node("😀");
    tree.append_child(script, astral);
    let comment = tree.create_comment("not source");
    tree.append_child(script, comment);
    let nested = tree.create_element("span");
    let nested_text = tree.create_text_node("not direct source");
    tree.append_child(nested, nested_text);
    tree.append_child(script, nested);
    let seed = seed();
    charge(&seed, &tree, script).unwrap();
    // id+a=3; A=3; astral=8. Four direct child visits.
    assert_eq!(
        seed.preparation_remaining(),
        (4 * 1024 * 1024 - 14, 65_536 - 4)
    );
    assert_eq!(seed.budget().snapshot().unwrap().decoded_source_bytes, 0);
}
#[test]
fn actual_tree_stops_empty_child_walk_at_remaining_visit_budget() {
    let mut tree = Tree::parse("<body></body>");
    let script = tree.create_element("script");
    for _ in 0..3 {
        let empty = tree.create_comment("");
        tree.append_child(script, empty);
    }
    let seed = seed();
    seed.charge_preparation_nodes(65_534).unwrap();
    assert!(charge(&seed, &tree, script)
        .unwrap_err()
        .contains("child visits"));
    assert!(seed.budget().is_cancelled());
}
#[test]
fn byte_length_rejects_before_utf16_copy_work_is_scanned_or_added() {
    let mut work = Work {
        bytes: 0,
        nodes: 0,
        byte_limit: 1,
        node_limit: 1,
        error: None,
    };
    assert!(work.text("😀"));
    assert_eq!(work.bytes, 4); // no extra UTF-16 work debit after the first rejection
    assert!(work.error.unwrap().contains("4 MiB"));
}
#[test]
fn actual_tree_rejects_large_attribute_before_child_walk() {
    let mut tree = Tree::parse("<body></body>");
    let script = tree.create_element("script");
    tree.set_attribute(script, "src", &"x".repeat(32));
    let empty = tree.create_comment("");
    tree.append_child(script, empty);
    let seed = seed();
    seed.charge_preparation(4 * 1024 * 1024 - 4).unwrap();
    assert!(charge(&seed, &tree, script)
        .unwrap_err()
        .contains("preparation work"));
    assert_eq!(seed.preparation_remaining().1, 65_536);
}
#[test]
fn exact_preparation_limits_and_existing_fatal_are_preserved() {
    let mut tree = Tree::parse("<body></body>");
    let script = tree.create_element("script");
    let text = tree.create_text_node("a");
    tree.append_child(script, text);
    let seed = seed();
    seed.charge_preparation(4 * 1024 * 1024 - 3).unwrap();
    seed.charge_preparation_nodes(65_535).unwrap();
    charge(&seed, &tree, script).unwrap();
    assert_eq!(seed.preparation_remaining(), (0, 0));
    assert!(charge(&seed, &tree, script)
        .unwrap_err()
        .contains("child visits"));
    assert!(charge(&seed, &tree, script)
        .unwrap_err()
        .contains("child visits"));
}

#[test]
fn actual_tree_rejects_attribute_name_before_value_or_child_work() {
    let mut tree = Tree::parse("<body></body>");
    let script = tree.create_element("script");
    tree.set_attribute(script, &"x".repeat(32), "");
    let child = tree.create_text_node("must not scan");
    tree.append_child(script, child);
    let seed = seed();
    seed.charge_preparation(4 * 1024 * 1024 - 4).unwrap();
    let before = seed.preparation_remaining();
    assert!(charge(&seed, &tree, script)
        .unwrap_err()
        .contains("preparation work"));
    assert!(seed.budget().is_cancelled());
    assert_eq!(seed.preparation_remaining(), before);
    assert_eq!(before.1, 65_536);
    assert_eq!(seed.budget().snapshot().unwrap().decoded_source_bytes, 0);
}
