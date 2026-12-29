use super::*;

fn options() -> Open {
    Open {
        init_scripts: vec![],
        timezone: Default::default(),
        identity: None,
        html: "<script>console.log({payload:'retained'})</script>".into(),
        budget_ms: 5000,
        initial_hydration_budget_ms: None,
        url: "https://cleanup.test/".into(),
        cookies: "[]".into(),
        user_agent: String::new(),
        client_hints: Default::default(),
        headers: vec![],
        storage: Default::default(),
        response: Default::default(),
        viewport: [320, 200],
        initial_cursor: None,
    }
}

#[tokio::test(flavor = "current_thread")]
async fn idle_cleanup_notification_releases_console_values_without_a_guest_job() {
    let log = turbo_surf_render::NetworkEventLog::default();
    let mut owner = Owner::open(
        options(),
        "cleanup-".into(),
        log.clone(),
        Default::default(),
    )
    .await
    .unwrap();
    let rows: Value = serde_json::from_str(&log.drain()).unwrap();
    let id = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["event"] == "console")
        .unwrap()["args"][0]["id"]
        .as_u64()
        .unwrap() as u32;
    let document = owner.page.documents(owner.root).unwrap().remove(0);
    let probe = format!(
        "try {{ __tsNs.remoteHandleGet({id}); return false; }} catch (_) {{ return true; }}"
    );
    assert_eq!(
        owner.page.read_in_document(&document, &probe).unwrap(),
        "false"
    );
    log.discard_handles(vec![id]);
    let cleanup = Arc::new(tokio::sync::Notify::new());
    cleanup.notify_one();
    let (_sender, receiver) = mpsc::channel(1);
    let (_stop, stop) = oneshot::channel();
    assert!(tokio::time::timeout(
        Duration::from_millis(10),
        owner.run(receiver, stop, cleanup)
    )
    .await
    .is_err());
    assert_eq!(
        owner.page.read_in_document(&document, &probe).unwrap(),
        "true"
    );
    owner.page.close();
}
