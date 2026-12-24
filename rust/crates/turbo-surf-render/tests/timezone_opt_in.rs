//! `TURBO_SURF_TZ` is the operator's explicit time-zone opt-in: set before the V8
//! platform starts, page `Date` uses that zone without changing host TZ. Its own binary (one process, one test)
//! so no other test has initialized the platform first.

#[test]
fn turbo_surf_tz_pins_the_page_time_zone() {
    // Asia/Kolkata has no DST: UTC+05:30 at every instant.
    let host_tz = std::env::var_os("TZ");
    std::env::set_var("TURBO_SURF_TZ", "Asia/Kolkata");
    let result = turbo_surf_render::run_with_dom(
        "<body>",
        "[new Date(0).getTimezoneOffset(),new Date(Date.UTC(2026,6,1)).getTimezoneOffset(),['Asia/Kolkata','Asia/Calcutta'].includes(Intl.DateTimeFormat().resolvedOptions().timeZone)].join()",
    )
    .unwrap();
    // ICU reports the zone under either of its two canonical names.
    assert_eq!(result, "-330,-330,true");
    assert_eq!(std::env::var_os("TZ"), host_tz);
    std::env::set_var("TURBO_SURF_TZ", "America/New_York");
    assert_eq!(
        turbo_surf_render::run_with_dom(
            "<body>fresh runtime</body>",
            "String(new Date(0).getTimezoneOffset())"
        )
        .unwrap(),
        "-330"
    );
    assert_eq!(std::env::var_os("TZ"), host_tz);
}
