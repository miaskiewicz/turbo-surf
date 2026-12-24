use super::*;
fn div(tree: &Tree) -> Handle {
    tree.get_elements_by_tag_name("div")[0]
}
#[test]
fn layer_source_preflight_limits_text_attributes_nodes_shadow_and_depth() {
    let tree = Tree::parse("<div data-long='attribute text'>a &amp; b</div>");
    let mut nodes = 100;
    let mut bytes = 10000;
    walk_source(&tree, tree.root(), &mut nodes, &mut bytes, true).unwrap();
    assert!(nodes < 100 && bytes < 10000);
    for (mut nodes, mut bytes) in [(0, 10000), (100, 0), (1, 10000)] {
        assert!(walk_source(&tree, tree.root(), &mut nodes, &mut bytes, true).is_err());
    }
    let mut tree = Tree::parse("<div></div>");
    let host = div(&tree);
    let shadow = tree.attach_shadow(host);
    let text = tree.create_text_node(&"x".repeat(2048));
    tree.append_child(shadow, text);
    let mut nodes = 100;
    let mut bytes = 1024;
    assert!(walk_source(&tree, tree.root(), &mut nodes, &mut bytes, true).is_err());
    let deep = format!("{}x{}", "<div>".repeat(260), "</div>".repeat(260));
    let tree = Tree::parse(&deep);
    assert!(
        walk_source(&tree, tree.root(), &mut 10000, &mut 100000, true)
            .unwrap_err()
            .contains("depth")
    );
}
#[test]
fn layer_raw_content_is_preflighted_escaped_and_charged_even_on_omission() {
    let tree = Tree::parse("<div title='a &amp; b'>safe &lt; text</div>");
    let node = div(&tree);
    let mut units = 10000;
    let raw = raw_content(&tree, node, &mut units);
    assert_eq!(raw["content_status"], "captured");
    assert_eq!(raw["html"], "<div title=\"a &amp; b\">safe &lt; text</div>");
    assert_eq!(raw["text"], "safe < text");
    assert!(units < 10000);
    let mut units = 0;
    assert_eq!(
        raw_content(&tree, node, &mut units)["content_status"],
        "omitted_budget"
    );
    let tree = Tree::parse(&format!("<div>{}</div>", "x".repeat(10000)));
    let mut units = 100;
    let raw = raw_content(&tree, div(&tree), &mut units);
    assert_eq!(raw["content_status"], "omitted_budget");
    assert!(raw["html"].is_null());
    assert!(units < 100);
}
#[test]
fn layer_source_ids_keep_u64_precision_in_nested_records() {
    let mut value = json!({"source_id":9007199254740993u64,"source_ancestors":[9007199254740993u64],"nested":{"source_id":null},"fragment_id":3,"identity":{"snapshot_id":5,"revision":7},"raw":[{"marker_owner_source_id":12}]});
    stringify_ids(&mut value, None);
    assert_eq!(value["source_id"], "9007199254740993");
    assert_eq!(value["source_ancestors"][0], "9007199254740993");
    assert_eq!(value["fragment_id"], "3");
    assert!(value["nested"]["source_id"].is_null());
    assert_eq!(value["identity"]["snapshot_id"], "5");
    assert_eq!(value["raw"][0]["marker_owner_source_id"], "12");
}
#[test]
fn layer_projection_retains_local_coordinates_and_explicit_unavailable() {
    let mut frame = json!({"layers":{"items":[{"viewport_quad":[[1.,2.],[3.,2.],[3.,4.],[1.,4.]],"document_quad":[[1.,2.],[3.,2.],[3.,4.],[1.,4.]]},{"viewport_quad":null}]}});
    project(&mut frame, [2., 0., 0., 3., 11., 17.], [5., 7.]).unwrap();
    assert_eq!(
        frame["layers"]["items"][0]["root_viewport_quad"][0],
        json!([13., 23.])
    );
    assert_eq!(
        frame["layers"]["items"][0]["root_document_quad"][0],
        json!([18., 30.])
    );
    assert_eq!(
        frame["layers"]["items"][0]["document_quad"][0],
        json!([1., 2.])
    );
    assert!(frame["layers"]["items"][1]["root_viewport_quad"].is_null());
    assert!(project(&mut json!({}), [1., 0., 0., 1., 0., 0.], [0., 0.]).is_err());
}
#[test]
fn layer_cover_candidates_never_claim_hit_or_pixel_occlusion() {
    let layers = json!({"items":[{"fragment_id":1,"source_id":5,"viewport_quad":[[0.,0.],[20.,0.],[20.,20.],[0.,20.]]},{"fragment_id":2,"source_id":6,"viewport_quad":[[10.,10.],[30.,10.],[30.,30.],[10.,30.]]},{"fragment_id":3,"source_id":7,"viewport_quad":[[21.,0.],[30.,0.],[30.,10.],[21.,10.]]}]});
    let covers = potential_covers(&layers, Some("5"));
    assert_eq!(covers.len(), 1);
    assert_eq!(covers[0]["source_id"], "6");
    assert_eq!(covers[0]["occlusion"], "not_established");
    assert!(potential_covers(&layers, None).is_empty());
    assert!(potential_covers(&layers, Some("missing")).is_empty());
    assert!(potential_covers(&Value::Null, Some("5")).is_empty());
    assert!(quad_bounds(&Value::Null).is_none());
}

#[test]
fn projected_geometry_rejects_nonfinite_points_without_returning_partial_graph() {
    let mut frame =
        json!({"layers":{"items":[{"viewport_quad":[[2.,2.],[3.,2.],[3.,4.],[2.,4.]]}]}});
    assert!(
        project(&mut frame, [f64::MAX, 0., 0., 1., 0., 0.], [0., 0.])
            .unwrap_err()
            .contains("non-finite")
    );
}

#[test]
fn processing_instruction_targets_are_bounded_before_raw_serialization() {
    let mut tree = Tree::parse("<div>small</div>");
    let instruction = tree.create_processing_instruction(&"x".repeat(4096), "small");
    assert!(node_bytes(&tree, instruction).unwrap() >= 4096);
    assert!(walk_source(&tree, instruction, &mut 100, &mut 1024, false).is_err());
    let raw = raw_content(&tree, instruction, &mut 1024);
    assert_eq!(raw["content_status"], "omitted_budget");
    assert!(raw["html"].is_null());
}

#[test]
fn source_disabled_state_uses_native_selector_and_inert_limits_are_explicit() {
    let tree = Tree::parse(
        "<fieldset disabled><button id=disabled>Disabled</button></fieldset><div inert></div>",
    );
    let handle = tree.get_elements_by_tag_name("button")[0];
    let record = source_record(&tree, 0, u64::from(handle.raw()), None, false, &mut 0);
    assert_eq!(record["disabled_attribute"], false);
    assert_eq!(record["matches_disabled"], true);
    assert_eq!(record["inherited_inert_state"]["status"], "unavailable");
    let handle = div(&tree);
    let record = source_record(&tree, 0, u64::from(handle.raw()), None, false, &mut 0);
    assert_eq!(record["inert_attribute"], true);
    assert_eq!(record["matches_disabled"], false);
}

#[test]
fn top_layer_metadata_keeps_native_sources_and_does_not_invent_paint_proof() {
    assert_eq!(top_layer_record(None, 0)["status"], "unavailable");
    let handles = [
        Handle::from_raw(3),
        Handle::from_raw(4),
        Handle::from_raw(5),
    ];
    let value = host::NativeTopLayerMembership {
        modal_dialogs: vec![handles[0]],
        popovers: vec![handles[1]],
        fullscreen: vec![handles[2]],
        tracked_order: Some(vec![
            (handles[0], host::NativeTopLayerKind::ModalDialog),
            (handles[1], host::NativeTopLayerKind::Popover),
            (handles[2], host::NativeTopLayerKind::Fullscreen),
        ]),
        truncated: false,
        membership_complete: false,
        cross_kind_order_available: true,
        backdrop_evidence_available: false,
        paint_order_available: false,
    };
    let record = top_layer_record(Some(&value), 2097153);
    assert_eq!(record["modal_dialogs"][0], "9007203549708291");
    assert_eq!(record["tracked_lifecycle_order"][0]["kind"], "modal_dialog");
    assert_eq!(record["tracked_lifecycle_order"][1]["kind"], "popover");
    assert_eq!(record["tracked_lifecycle_order"][2]["kind"], "fullscreen");
    assert_eq!(record["paint_order_available"], false);
    assert_eq!(record["membership_complete"], false);
    assert_eq!(record["backdrop_evidence_available"], false);
}
