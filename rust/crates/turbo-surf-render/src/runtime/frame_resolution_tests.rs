use super::*;
#[test]
fn admission_limits_are_exact_and_cancellation_precedes_native_work() {
    for query in [
        FrameLookup::Selector("iframe".into()),
        FrameLookup::Name("child".into()),
        FrameLookup::Url("about:srcdoc".into()),
        FrameLookup::Handle(1),
        FrameLookup::Selector("x".repeat(8192)),
    ] {
        validate(&query).unwrap();
    }
    for query in [
        FrameLookup::Selector(String::new()),
        FrameLookup::Name("x".repeat(8193)),
        FrameLookup::Handle(0),
    ] {
        assert!(validate(&query).is_err());
    }
    let future = std::time::Instant::now() + std::time::Duration::from_secs(1);
    let canceled = std::sync::atomic::AtomicBool::new(false);
    check(future, &canceled).unwrap();
    assert!(check(std::time::Instant::now(), &canceled)
        .unwrap_err()
        .contains("timed out"));
    canceled.store(true, std::sync::atomic::Ordering::Release);
    assert!(check(future, &canceled).unwrap_err().contains("canceled"));
}
#[tokio::test(flavor = "current_thread")]
async fn native_frame_queries_reject_bad_scope_missing_ambiguous_and_retired_frames() {
    let mut page=PageSession::open("<h1>Root</h1><iframe id=a name=one srcdoc='<h1>One</h1>'></iframe><iframe name=dup srcdoc='<h1>Two</h1>'></iframe><iframe name=dup srcdoc='<h1>Three</h1>'></iframe>","https://frame-scope.test/","","",5000).await.unwrap();
    let owner = page.auxiliary_root_id().unwrap();
    let root = page
        .documents(owner)
        .unwrap()
        .into_iter()
        .find(|document| document.is_main_frame())
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let child = page
        .resolve_frame_document(&root, &FrameLookup::Selector("#a".into()), deadline)
        .unwrap();
    assert_eq!(child.parent_token(), Some(root.token()));
    assert_eq!(
        page.resolve_frame_document(&root, &FrameLookup::Name("one".into()), deadline)
            .unwrap()
            .token(),
        child.token()
    );
    for query in [
        FrameLookup::Selector("#missing".into()),
        FrameLookup::Selector("iframe".into()),
        FrameLookup::Selector("h1".into()),
        FrameLookup::Selector("[".into()),
        FrameLookup::Name("dup".into()),
        FrameLookup::Url("about:srcdoc".into()),
        FrameLookup::Handle(u32::MAX),
    ] {
        assert!(page
            .resolve_frame_document(&root, &query, deadline)
            .is_err());
    }
    assert!(page
        .resolve_frame_document(
            &root,
            &FrameLookup::Name("one".into()),
            std::time::Instant::now()
        )
        .is_err());
    page.eval_in_document(&root, "document.getElementById('a').remove();true")
        .await
        .unwrap();
    assert!(page
        .resolve_frame_document(&child, &FrameLookup::Name("dup".into()), deadline)
        .is_err());
    assert!(page
        .resolve_frame_document(&root, &FrameLookup::Selector("#a".into()), deadline)
        .is_err());
    // False means the last owned Page retired; it does not mean close failed.
    assert!(
        !page.close_target(owner).unwrap(),
        "closing the only Page must leave no live Page owner"
    );
    assert!(page
        .resolve_frame_document(&root, &FrameLookup::Name("one".into()), deadline)
        .is_err());
    page.close();
}
