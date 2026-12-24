//! Separate process: startup environment must be captured before the first isolate.
use turbo_surf_render::{PageSession, PageSessionOptions};

#[tokio::test(flavor = "current_thread")]
async fn bad_startup_zone_errors_before_guest_but_explicit_valid_zone_is_usable() {
    let host_tz = std::env::var_os("TZ");
    std::env::set_var("TURBO_SURF_TZ", "Invalid/DefinitelyNotAZone");
    let error = PageSession::open(
        "<script>throw Error('guest must not run')</script>",
        "https://timezone.test/",
        "",
        "",
        5000,
    )
    .await
    .err()
    .unwrap();
    assert!(error.contains("Invalid timezone identifier"), "{error}");
    assert!(!error.contains("guest"), "{error}");
    assert!(turbo_surf_render::run_with_dom("<body>", "42").is_err());
    assert!(turbo_surf_render::validate_timezone(None).is_err());
    assert_eq!(
        turbo_surf_render::validate_timezone(Some("UTC"))
            .unwrap()
            .timezone,
        "UTC"
    );
    let mut page = PageSession::open_with_document_response_and_options(
        "<script>globalThis.initialOffset=new Date(0).getTimezoneOffset()</script>",
        "https://timezone.test/",
        "",
        "",
        5000,
        "",
        Default::default(),
        &[],
        Default::default(),
        Default::default(),
        None,
        PageSessionOptions {
            timezone: Some("UTC".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        page.eval_json_expression("initialOffset").await.unwrap(),
        "0"
    );
    let before = page.timezone_status().unwrap();
    assert_eq!(before.timezone, "UTC");
    assert!(page.set_timezone(None).is_err());
    assert_eq!(page.timezone_status().unwrap(), before);
    std::env::set_var("TURBO_SURF_TZ", "Asia/Kolkata");
    assert!(page.set_timezone(None).is_err());
    assert_eq!(page.timezone_status().unwrap(), before);
    assert_eq!(std::env::var_os("TZ"), host_tz);
    page.close();
}

#[cfg(unix)]
#[tokio::test(flavor = "current_thread")]
async fn non_unicode_startup_is_rejected_in_a_fresh_native_owner() {
    const CHILD: &str = "TURBO_SURF_TEST_NON_UNICODE_ZONE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        use std::os::unix::ffi::OsStringExt;
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "non_unicode_startup_is_rejected_in_a_fresh_native_owner",
                "--test-threads=1",
            ])
            .env(CHILD, "1")
            .env(
                "TURBO_SURF_TZ",
                std::ffi::OsString::from_vec(vec![b'U', b'T', b'C', 255]),
            )
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed; 0 failed"));
        return;
    }
    let error = PageSession::open(
        "<script>throw Error('guest must not run')</script>",
        "https://timezone.test/",
        "",
        "",
        5000,
    )
    .await
    .err()
    .unwrap();
    assert!(
        error.contains("Unicode") && !error.contains("guest"),
        "{error}"
    );
    assert_eq!(
        turbo_surf_render::validate_timezone(Some("UTC"))
            .unwrap()
            .timezone,
        "UTC"
    );
    assert!(turbo_surf_render::validate_timezone(None)
        .unwrap_err()
        .contains("Unicode"));
}
