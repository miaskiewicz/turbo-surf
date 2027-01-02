use super::*;
#[tokio::test(flavor = "current_thread")]
async fn layer_metadata_never_solves_layout_but_legacy_geometry_stays_available() {
    let mut page = PageSession::open(
        "<iframe style='width:120px;height:80px' srcdoc='<div>Child</div>'></iframe>",
        "https://layers.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let active = page.rt.activation_key().enter();
    let profile = crate::layout_profile::LayoutProfile::install(page.rt.v8_isolate());
    let metadata = snapshot_layer_documents(&mut page.rt, root, &mut |_| Ok(())).unwrap();
    assert_eq!(metadata.len(), 2);
    assert!(metadata.iter().all(|d| d.host_box().is_none()));
    assert!(metadata[1].embedding_source_id().is_some());
    for document in &metadata {
        resolve_layer(&mut page.rt, document).unwrap();
    }
    let observed = profile.stop();
    assert_eq!(observed["stages"], serde_json::json!({}));
    assert_eq!(observed["cacheHits"], 0);
    assert_eq!(observed["cacheMisses"], 0);
    let profile = crate::layout_profile::LayoutProfile::install(page.rt.v8_isolate());
    let legacy = snapshot_documents(&mut page.rt, root, &mut |_| Ok(())).unwrap();
    assert_eq!(legacy.len(), 2);
    assert!(legacy[1].host_box().is_some());
    let observed = profile.stop();
    assert!(observed["stages"]["capture"]["calls"].as_u64().unwrap_or(0) > 0);
    assert_eq!(legacy[1].token(), metadata[1].token());
    assert_eq!(legacy[1].generation(), metadata[1].generation());
    assert_eq!(
        legacy[1].embedding_source_id(),
        metadata[1].embedding_source_id()
    );
    drop(active);
    page.close();
}
#[tokio::test(flavor = "current_thread")]
async fn layer_metadata_admission_checks_capacity_cancel_and_ancestry_before_layout() {
    let mut page = PageSession::open(
        "<iframe srcdoc='<p>Child</p>'></iframe>",
        "https://layers.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let active = page.rt.activation_key().enter();
    let profile = crate::layout_profile::LayoutProfile::install(page.rt.v8_isolate());
    assert_eq!(
        snapshot_layer_documents(&mut page.rt, root, &mut |_| Err("owner canceled".into()))
            .unwrap_err(),
        "owner canceled"
    );
    let saved = {
        let state = page.rt.op_state();
        let mut state = state.borrow_mut();
        let contexts = &mut state.borrow_mut::<FrameContexts>().contexts;
        let saved = std::mem::take(contexts);
        contexts.resize(1024, saved[0].clone());
        saved
    };
    assert!(
        snapshot_layer_documents(&mut page.rt, root, &mut |_| Ok(()))
            .unwrap_err()
            .contains("frame budget")
    );
    {
        let state = page.rt.op_state();
        state.borrow_mut().borrow_mut::<FrameContexts>().contexts = saved;
    }
    let observed = profile.stop();
    assert_eq!(observed["stages"], serde_json::json!({}));
    {
        deno_core::scope!(scope, page.rt);
        let context = auxiliary_pages::context(
            scope,
            turbo_dom_browser_env::host_internals::AuxiliaryContextId(root),
        )
        .unwrap();
        assert!(describe_with_geometry(scope, context, root, false, 65)
            .unwrap_err()
            .contains("ancestry"));
        assert!(describe_with_geometry(scope, context, root, true, 65).is_ok());
    }
    drop(active);
    page.close();
}
