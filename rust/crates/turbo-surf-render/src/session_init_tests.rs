use super::*;

#[test]
fn syntax_validation_compiles_classic_code_without_running_it() {
    for code in [
        "throw Error('must not run');",
        "while(true){}",
        "let token=1;",
        "",
    ] {
        validate_init_script(code).unwrap();
    }
    for code in ["let =;", "return true;", "export const token=1;"] {
        assert!(validate_init_script(code).unwrap_err().contains("syntax"));
    }
    assert!(validate_init_script(&";".repeat(32769))
        .unwrap_err()
        .contains("32 KiB"));
}

#[test]
fn renderer_admission_keeps_exact_count_source_and_aggregate_boundaries() {
    let script = InitScript {
        id: "init-test".into(),
        source: ";".into(),
        all_frames: false,
    };
    assert!(validate_bounds(&[]).is_ok());
    assert!(validate_bounds(&vec![script.clone(); 32]).is_ok());
    assert!(validate_bounds(&vec![script.clone(); 33]).is_err());
    let large = InitScript {
        source: ";".repeat(32768),
        ..script.clone()
    };
    assert!(validate_bounds(&vec![large.clone(); 4]).is_ok());
    assert!(validate_bounds(&vec![large.clone(); 5]).is_err());
    assert!(validate_bounds(&[InitScript {
        source: ";".repeat(32769),
        ..script
    }])
    .is_err());
}

async fn open_init_fixture(
    source: &str,
    html: &str,
    log: Option<crate::NetworkEventLog>,
) -> Result<PageSession, String> {
    const ENGINE: &str = "__tsNs.runSessionInitScripts();";
    let bootstrap = AuxiliaryBootstrap {
        engine_init_script: ENGINE.into(),
        ..Default::default()
    };
    PageSession::open_with_document_response_and_auxiliary_services(
        html,
        "https://init-budget.test/",
        "",
        "",
        10000,
        "",
        ClientHints::default(),
        &[],
        BrowserStorage::default(),
        crate::DocumentResponseMetadata::default(),
        None,
        PageSessionOptions {
            init_scripts: vec![InitScript {
                id: "init-bounded-child".into(),
                source: source.into(),
                all_frames: true,
            }],
            window_timer_mode: WindowTimerMode::RealTime,
            ..Default::default()
        },
        ENGINE,
        log,
        AuxiliaryHostServices {
            bootstrap: bootstrap.clone(),
            root_bootstrap: bootstrap,
            ..Default::default()
        },
    )
    .await
}

#[test]
fn initial_parsed_frame_init_is_watchdog_bounded_in_a_fresh_process() {
    const CHILD: &str = "TURBO_SURF_INIT_BUDGET_CHILD";
    const NAME: &str = "runtime::session_init::tests::initial_parsed_frame_init_is_watchdog_bounded_in_a_fresh_process";
    if std::env::var_os(CHILD).is_some() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let log = crate::NetworkEventLog::default();
            let result = open_init_fixture(
                "if(window!==window.top){console.warn('init-child-entered');while(true){}}",
                "<iframe srcdoc='<p>Child</p>'></iframe><script>window.pageCodeRan=true</script>",
                Some(log.clone()),
            )
            .await;
            let error = match result {
                Ok(page) => {
                    page.close();
                    panic!("runaway child hook returned success")
                }
                Err(error) => error,
            };
            let rows: serde_json::Value = serde_json::from_str(&log.drain()).unwrap();
            assert!(
                rows.as_array()
                    .unwrap()
                    .iter()
                    .any(|row| row["event"] == "console" && row["text"] == "init-child-entered"),
                "child hook must actually enter before budget failure: {rows}"
            );
            assert!(
                error.contains("budget") || error.contains("interrupted"),
                "{error}"
            );
            let mut next = PageSession::open(
                "<script>window.recovered=42</script>",
                "https://init-budget.test/",
                "",
                "",
                30000,
            )
            .await
            .unwrap();
            assert_eq!(
                next.eval_expression("window.recovered").await.unwrap(),
                "42"
            );
            next.close();
        });
        return;
    }
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", NAME, "--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let output = child.wait_with_output().unwrap();
            panic!(
                "init watchdog child exceeded 120s: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1 passed; 0 failed"),
        "exact child test did not run"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn ordinary_initial_hook_error_rejects_and_does_not_poison_next_open() {
    let error = match open_init_fixture("throw Error('ordinary-init-fixture')", "<p>Root</p>", None)
        .await
    {
        Ok(page) => {
            page.close();
            panic!("throwing init hook returned success")
        }
        Err(error) => error,
    };
    assert!(
        error.contains("Init script") || error.contains("init"),
        "{error}"
    );
    let mut next = open_init_fixture(
        "window.fromInit=17",
        "<script>window.fromPage=fromInit+1</script>",
        None,
    )
    .await
    .unwrap();
    assert_eq!(next.eval_expression("window.fromPage").await.unwrap(), "18");
    next.close();
}
