use turbo_surf_render::{
    BrowserStorage, DocumentResponseMetadata, PageSession, PageSessionOptions, WindowTimerMode,
};

async fn page() -> PageSession {
    PageSession::open_with_document_response_and_options(
        "<p>retained</p>",
        "https://owned.test/",
        "",
        "",
        5000,
        "",
        Default::default(),
        &[],
        BrowserStorage::default(),
        DocumentResponseMetadata::default(),
        None,
        PageSessionOptions {
            window_timer_mode: WindowTimerMode::RealTime,
            ..Default::default()
        },
    )
    .await
    .unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn document_reads_reject_promises_and_preserve_authored_errors() {
    let mut page = page().await;
    let root = page.auxiliary_root_id().unwrap();
    let document = page.documents(root).unwrap().remove(0);
    assert!(page
        .set_command_budget_ms(0)
        .unwrap_err()
        .contains("positive"));
    assert!(page
        .read_in_document(&document, "return Promise.resolve(1);")
        .unwrap_err()
        .contains("synchronous"));
    assert!(page
        .read_in_document(&document, "throw new Error('owned failure');")
        .unwrap_err()
        .contains("owned failure"));
    assert!(page
        .read_in_document(&document, "return Symbol('x');")
        .unwrap_err()
        .contains("serializable"));
    assert!(page
        .read_in_document(
            &document,
            "return {toJSON(){throw new Error('serializer failure')}};"
        )
        .unwrap_err()
        .contains("serializer failure"));
    assert_eq!(
        page.read_in_document(&document, "return undefined;")
            .unwrap(),
        "null"
    );
    assert_eq!(
        page.eval_in_document(&document, "document.querySelector('p').textContent")
            .await
            .unwrap(),
        "\"retained\""
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn document_deadlines_stop_host_reads_and_pending_evaluation_without_poisoning_owner() {
    let mut page = page().await;
    let root = page.auxiliary_root_id().unwrap();
    let document = page.documents(root).unwrap().remove(0);
    page.set_command_budget_ms(20).unwrap();
    assert!(page
        .read_in_document(&document, "while(true){}")
        .unwrap_err()
        .contains("budget"));
    assert_eq!(
        page.read_in_document(&document, "return 42;").unwrap(),
        "42"
    );
    let error = page
        .eval_in_document(&document, "new Promise(resolve=>setTimeout(resolve,200))")
        .await
        .unwrap_err();
    assert!(
        error.contains("budget") || error.contains("timed"),
        "{error}"
    );
    page.set_command_budget_ms(1000).unwrap();
    assert_eq!(
        page.eval_in_document(&document, "21*2").await.unwrap(),
        "42"
    );
    page.eval_in_document(&document, "setTimeout(()=>{while(true){}},0);0")
        .await
        .unwrap();
    page.set_command_budget_ms(20).unwrap();
    let error = page.poll_document_work(&document).await.unwrap_err();
    assert!(
        error.contains("budget") || error.contains("interrupted"),
        "{error}"
    );
    page.set_command_budget_ms(1000).unwrap();
    assert!(page
        .serialize_in_document(&document)
        .unwrap()
        .contains("retained"));
    page.close();
}
