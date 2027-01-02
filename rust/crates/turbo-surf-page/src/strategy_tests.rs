use super::*;

fn response<'a>(html: &'a str) -> Response<'a> {
    Response {
        url: "https://example.test/final",
        status: 200,
        headers: &[],
        cookie_names: &[],
        html,
    }
}

fn signal(html: &str) -> Signals {
    inspect(response(html)).unwrap()
}

fn article() -> String {
    format!(
        "<article>{}</article>",
        "A real article with useful content. ".repeat(5)
    )
}

#[test]
fn static_content_uses_the_cheapest_successful_tier() {
    let fetched = signal(&article());
    let rendered = signal("<body>ignored render</body>");
    let decision = recommend(&fetched, Some(&rendered));
    assert_eq!(decision.mode, Mode::Fetch);
    assert_eq!(decision.solver, None);
    assert_eq!(decision.fingerprint, None);
    assert!(!decision.signals.js_required);
    assert!(!decision.signals.render_probe_needed);
    assert!(decision.reason.contains("fetch"));
    assert_eq!(decision.signals.rendered, Some(rendered));
}

#[test]
fn short_static_text_does_not_require_js() {
    let fetched = signal("<h1>Hello</h1>");
    assert!(fetched.usable());
    assert_eq!(recommend(&fetched, None).mode, Mode::Fetch);
    assert_eq!(fetched.meaningful_text_chars, 5);
    assert!(fetched.geometry_free);
    assert_eq!(fetched.url, "https://example.test/final");
}

#[test]
fn scripts_and_styles_cannot_make_an_empty_shell_look_useful() {
    let html = format!(
        "<head><title>Not content</title><style>{0}</style></head><body><div id=root></div><script src='/app.js'>{0}</script><style>{0}</style><noscript>{0}</noscript><template>{0}<script src='/inert.js'></script></template></body>",
        "fake visible words ".repeat(300)
    );
    let fetched = signal(&html);
    assert_eq!(fetched.meaningful_text_chars, 0);
    assert_eq!(fetched.scripts, 1);
    assert_eq!(fetched.external_scripts, 1);
    assert_eq!(
        fetched.script_bytes,
        "fake visible words ".repeat(300).len()
    );
    assert!(fetched.empty_spa_mount);
    let decision = recommend(&fetched, None);
    assert_eq!(decision.mode, Mode::Undetermined);
    assert!(decision.signals.render_probe_needed);
    assert!(!decision.signals.js_required);
}

#[test]
fn only_an_actual_render_fill_proves_a_js_requirement() {
    let fetched = signal("<div id='app'></div><script src='/app.js'></script>");
    let filled = signal(&format!("{}<script src='/app.js'></script>", article()));
    let decision = recommend(&fetched, Some(&filled));
    assert_eq!(decision.mode, Mode::Render);
    assert!(decision.signals.js_required);
    assert!(!decision.signals.render_probe_needed);
    assert!(decision.reason.contains("actual render"));
    assert_eq!(decision.confidence, 0.95);
    let empty = recommend(&fetched, Some(&fetched));
    assert_eq!(empty.mode, Mode::Undetermined);
    assert!(!empty.signals.js_required);
    assert!(!empty.signals.render_probe_needed);
    assert!(empty.reason.contains("did not establish"));
}

#[test]
fn hydration_and_an_empty_unrelated_mount_do_not_override_ssr_content() {
    let html = format!(
        "{}<div id='root'></div><script id='__NEXT_DATA__' type='application/json'>{{\"props\":{{}}}}</script>",
        article()
    );
    let fetched = signal(&html);
    assert!(fetched.hydration_state);
    assert!(fetched.empty_spa_mount);
    assert_eq!(fetched.external_scripts, 0);
    assert_eq!(recommend(&fetched, None).mode, Mode::Fetch);
}

#[test]
fn all_known_mount_forms_track_their_own_subtrees() {
    for mount in ["id=root", "id=app", "id=__next", "data-reactroot"] {
        let populated = signal(&format!("<div {mount}><p>Some real words</p></div>"));
        assert!(!populated.empty_spa_mount, "{mount}");
        let empty = signal(&format!("<div {mount}> \n <script>let x=1</script></div>"));
        assert!(empty.empty_spa_mount, "{mount}");
        assert_eq!(empty.meaningful_text_chars, 0);
    }
    let nested = signal("<div id=root><div id=app><button>Go</button></div></div>");
    assert!(!nested.empty_spa_mount);
    let unrelated = signal("<div id=app></div><p>Outside</p>");
    assert!(unrelated.empty_spa_mount);
    assert_eq!(unrelated.meaningful_text_chars, 7);
}

#[test]
fn unicode_whitespace_is_counted_without_byte_or_word_vector_inflation() {
    let fetched = signal("<p>  你好\u{2003}世界 \n привет\tмир </p><p>  fin </p>");
    assert_eq!(fetched.meaningful_text_chars, 20);
    let empty = signal("<p>\u{2003} \t\n</p><!-- ignored comment -->");
    assert_eq!(empty.meaningful_text_chars, 0);
    assert_eq!(recommend(&empty, None).mode, Mode::Undetermined);
}

#[test]
fn excluded_subtrees_cannot_supply_semantic_content() {
    let html = format!(
        "<div hidden>{0}<button>Hidden</button></div><div aria-hidden='TRUE'>{0}</div><div style='DISPLAY: none !important'>{0}</div><div style='visibility:collapse'>{0}</div><div style='visibility:HIDDEN'>{0}</div><input type=HIDDEN value=secret><p>kept</p>",
        "fake ".repeat(100)
    );
    let fetched = signal(&html);
    assert_eq!(fetched.meaningful_text_chars, 4);
    assert_eq!(fetched.content_elements, 0);
    assert_eq!(recommend(&fetched, None).mode, Mode::Fetch);
}

#[test]
fn ordinary_style_and_aria_values_do_not_hide_content() {
    let fetched = signal("<div aria-hidden=false style='color:red;ignored;display:block;visibility:visible'>text</div>");
    assert_eq!(fetched.meaningful_text_chars, 4);
    assert!(!hidden_style("display"));
    assert!(!hidden_style("display:"));
    assert!(!hidden_style("visibility:"));
    assert!(!hidden_style("display:none-ish;visibility:hidden-ish"));
    assert!(hidden_style(" display: NONE !important; color: red"));
}

#[test]
fn genuine_static_controls_and_media_are_useful_without_text() {
    let fetched = signal("<input><a href=/next></a><img src=/image><audio controls></audio><video controls></video><button></button><select></select><textarea></textarea>");
    assert_eq!(fetched.content_elements, 8);
    assert_eq!(fetched.meaningful_text_chars, 0);
    assert_eq!(recommend(&fetched, None).mode, Mode::Fetch);
    let not_content = signal(
        "<input type=hidden><a></a><img><img src=''><audio></audio><video></video><div></div>",
    );
    assert_eq!(not_content.content_elements, 0);
    assert!(!not_content.usable());
}

#[test]
fn cookie_evidence_on_success_is_not_a_challenge_or_solve_proof() {
    let cookies = [
        "cf_clearance",
        "_abck",
        "aws-waf-token",
        "datadome",
        "_px3",
        "_pxvid",
        "bm_sz",
        "ak_bmsc",
        "__cf_bm",
        "ordinary",
    ]
    .map(str::to_owned);
    let html = article();
    let mut input = response(&html);
    input.cookie_names = &cookies;
    let fetched = inspect(input).unwrap();
    assert_eq!(
        fetched.vendors,
        ["cloudflare", "akamai", "awswaf", "datadome", "perimeterx"]
    );
    assert!(!fetched.challenge);
    assert!(fetched.usable());
    assert_eq!(recommend(&fetched, None).mode, Mode::Fetch);
}

#[test]
fn vendor_widget_and_quoted_markers_on_a_real_page_stay_weak_evidence() {
    let html = format!("{}<pre>__cf_chl /cdn-cgi/challenge-platform/</pre><div class='g-recaptcha' data-sitekey='sample'></div>", article());
    let fetched = signal(&html);
    assert!(!fetched.challenge);
    assert_eq!(fetched.challenge_assets, Vec::<String>::new());
    assert_eq!(fetched.vendors, ["cloudflare"]);
    assert_eq!(recommend(&fetched, None).mode, Mode::Fetch);
}

#[test]
fn http_denials_remain_denials_without_inventing_a_vendor() {
    for status in [403, 429, 503] {
        let html = article();
        let mut input = response(&html);
        input.status = status;
        let fetched = inspect(input).unwrap();
        assert!(fetched.denied);
        assert!(!fetched.challenge);
        let decision = recommend(&fetched, None);
        assert_eq!(decision.mode, Mode::Blocked);
        assert_eq!(decision.solver, None);
        assert_eq!(decision.fingerprint, None);
        assert!(!decision.signals.render_probe_needed);
    }
}

#[test]
fn explicit_header_challenges_override_content_and_weak_vendor_order() {
    let headers = [("CF-MITIGATED".into(), " Challenge ".into())];
    let cookies = ["_abck".into()];
    let html = article();
    let mut input = response(&html);
    input.headers = &headers;
    input.cookie_names = &cookies;
    let fetched = inspect(input).unwrap();
    assert!(fetched.challenge);
    assert_eq!(fetched.vendors, ["cloudflare", "akamai"]);
    let decision = recommend(&fetched, None);
    assert_eq!(decision.solver.as_deref(), Some("cloudflare"));
    assert_eq!(
        decision.fingerprint.as_deref(),
        Some("chrome-native-baseline")
    );
    for value in ["challenge", "CAPTCHA"] {
        let headers = [("X-Amzn-Waf-Action".into(), value.into())];
        let mut input = response("<p>Still gated</p>");
        input.headers = &headers;
        let fetched = inspect(input).unwrap();
        assert!(fetched.challenge);
        let decision = recommend(&fetched, None);
        assert_eq!(decision.solver.as_deref(), Some("awswaf"));
        assert_eq!(
            decision.fingerprint.as_deref(),
            Some("chrome-native-baseline")
        );
    }
}

#[test]
fn blocked_without_known_vendor_offers_no_fingerprint_hint() {
    // Datadome maps to the browser sidecar, so a datadome asset picks up the
    // baseline hint...
    let fetched = signal("<script src='https://geo.captcha-delivery.com/a.js'></script>");
    let decision = recommend(&fetched, None);
    assert_eq!(decision.mode, Mode::Blocked);
    assert_eq!(decision.solver.as_deref(), Some("browser"));
    assert_eq!(
        decision.fingerprint.as_deref(),
        Some("chrome-native-baseline")
    );
    // ...while an unmapped vendor leaves fingerprint None so a caller never
    // reads an invented identity.
    let mut synthetic = fetched.clone();
    synthetic.vendors = vec!["unknown-vendor".into()];
    let decision = recommend(&synthetic, None);
    assert_eq!(decision.mode, Mode::Blocked);
    assert_eq!(decision.solver, None);
    assert_eq!(decision.fingerprint, None);
}

#[test]
fn ordinary_vendor_headers_and_cookie_headers_do_not_certify_a_wall() {
    let headers = [
        ("server".into(), "cloudflare".into()),
        ("cf-mitigated".into(), "none".into()),
        ("x-amzn-waf-action".into(), "allow".into()),
        (
            "set-cookie".into(),
            "cf_clearance=server-issued; Secure".into(),
        ),
    ];
    let html = article();
    let mut input = response(&html);
    input.headers = &headers;
    let fetched = inspect(input).unwrap();
    assert!(!fetched.challenge);
    assert_eq!(recommend(&fetched, None).mode, Mode::Fetch);
}

#[test]
fn actual_challenge_assets_on_an_empty_page_are_evidence() {
    for (asset, vendor) in [
        ("/cdn-cgi/challenge-platform/a.js", "cloudflare"),
        ("https://geo.captcha-delivery.com/captcha/", "datadome"),
        ("https://captcha.awswaf.com/a.js", "awswaf"),
        ("https://token.awswaf.com/a.js", "awswaf"),
        ("https://captcha.px-cdn.net/a.js", "perimeterx"),
    ] {
        let fetched = signal(&format!("<script src='{asset}'></script>"));
        assert!(fetched.challenge, "{asset}");
        assert_eq!(fetched.challenge_assets, [vendor]);
        assert_eq!(fetched.vendors[0], vendor);
        assert_eq!(recommend(&fetched, None).mode, Mode::Blocked);
    }
    let inline = signal("<script>window.__cf_chl_opts={};</script>");
    assert_eq!(inline.challenge_assets, ["cloudflare"]);
    assert!(inline.challenge);
}

#[test]
fn iframe_challenge_sources_and_duplicates_are_recorded_once() {
    let fetched = signal("<iframe src='https://geo.captcha-delivery.com/captcha/'></iframe><script src='https://geo.captcha-delivery.com/a.js'></script><iframe></iframe>");
    assert!(fetched.challenge);
    assert_eq!(fetched.challenge_assets, ["datadome"]);
    let ordinary = signal("<iframe src='/ordinary'></iframe><script src=''></script>");
    assert!(ordinary.challenge_assets.is_empty());
    assert_eq!(ordinary.scripts, 1);
    assert_eq!(ordinary.external_scripts, 0);
}

#[test]
fn interstitial_titles_add_context_but_do_not_overrule_a_real_article() {
    let cookies = ["cf_clearance".into()];
    let mut input = response("<title>Just a Moment...</title><p>Please wait</p>");
    input.cookie_names = &cookies;
    let fetched = inspect(input).unwrap();
    assert!(fetched.challenge);
    let html = format!("<title>Just a moment in history</title>{}", article());
    let mut input = response(&html);
    input.cookie_names = &cookies;
    assert!(!inspect(input).unwrap().challenge);
    let normal_title = signal("<title>A normal title</title><script src='/app.js'></script>");
    assert!(!normal_title.challenge);
}

#[test]
fn a_denial_and_a_vendor_signal_map_without_claiming_clearance() {
    for (cookie, solver) in [
        ("_abck", "hyper"),
        ("datadome", "browser"),
        ("_px3", "browser"),
    ] {
        let cookies = [cookie.into()];
        let mut input = response("<p>Denied</p>");
        input.status = 403;
        input.cookie_names = &cookies;
        let fetched = inspect(input).unwrap();
        let decision = recommend(&fetched, None);
        assert!(fetched.challenge);
        assert_eq!(decision.solver.as_deref(), Some(solver));
        assert!(!decision.signals.js_required);
        assert!(decision.reason.contains("evidence"));
    }
    let headers = [("x-kpsdk-ct".into(), "present".into())];
    let mut input = response("<p>Denied</p>");
    input.status = 403;
    input.headers = &headers;
    assert_eq!(
        recommend(&inspect(input).unwrap(), None).solver.as_deref(),
        Some("browser")
    );
    let mut input = response("<p>Our systems have detected unusual traffic</p>");
    input.url = "https://www.google.com/sorry/index";
    input.status = 429;
    let fetched = inspect(input).unwrap();
    assert_eq!(fetched.vendors, ["recaptcha"]);
    assert_eq!(
        recommend(&fetched, None).solver.as_deref(),
        Some("recaptcha")
    );
    assert_eq!(mapped_solver("unknown"), None);
}

#[test]
fn render_denial_and_actual_recovery_keep_their_own_evidence() {
    let shell = signal("<div id=root></div><script src='/app.js'></script>");
    let mut denied = response("<p>Denied</p>");
    denied.status = 403;
    let denied = inspect(denied).unwrap();
    let still_blocked = recommend(&shell, Some(&denied));
    assert_eq!(still_blocked.mode, Mode::Blocked);
    assert_eq!(still_blocked.confidence, 0.9);
    assert!(still_blocked.reason.contains("rendered"));
    assert_eq!(still_blocked.solver, None);
    let rendered = signal(&article());
    let recovered = recommend(&denied, Some(&rendered));
    assert_eq!(recovered.mode, Mode::Render);
    assert!(recovered.signals.js_required);
    assert!(recovered.signals.fetched.denied);
    assert_eq!(recovered.signals.rendered, Some(rendered));
}

#[test]
fn empty_success_and_other_http_errors_stay_undetermined() {
    for status in [204, 302, 401, 404, 500] {
        let mut input = response("");
        input.status = status;
        let fetched = inspect(input).unwrap();
        assert!(!fetched.denied);
        let decision = recommend(&fetched, None);
        assert_eq!(decision.mode, Mode::Undetermined);
        assert!(!decision.signals.render_probe_needed);
        assert_eq!(decision.confidence, 0.2);
    }
}

#[test]
fn all_hydration_markers_are_evidence_not_content() {
    for marker in ["__NEXT_DATA__", "__NUXT_DATA__", "__APOLLO_STATE__"] {
        let fetched = signal(&format!("<script id='{marker}'>{{}}</script>"));
        assert!(fetched.hydration_state);
        assert!(!fetched.usable());
    }
    for marker in [
        "window.__NUXT__",
        "window.__INITIAL_STATE__",
        "window.__APOLLO_STATE__",
    ] {
        let fetched = signal(&format!("<script>{marker}={{}};</script>"));
        assert!(fetched.hydration_state);
    }
    assert!(!signal("<script>const ordinary=1</script>").hydration_state);
}

#[test]
fn final_url_and_status_are_checked_without_network_work() {
    for url in ["file:///tmp/page", "data:text/html,hello", "not a URL"] {
        let mut input = response("<p>content</p>");
        input.url = url;
        assert!(inspect(input).unwrap_err().contains("http or https"));
    }
    for status in [0, 99, 600, u16::MAX] {
        let mut input = response("<p>content</p>");
        input.status = status;
        assert!(inspect(input).unwrap_err().contains("status"));
    }
    let mut input = response("<p>redirect destination</p>");
    input.url = "https://destination.test/after-redirect?q=ok";
    assert_eq!(
        inspect(input).unwrap().url,
        "https://destination.test/after-redirect?q=ok"
    );
}

#[test]
fn bounded_inputs_reject_oversize_nodes_and_depth_honestly() {
    let html = "x".repeat(MAX_HTML_BYTES + 1);
    assert!(inspect(response(&html)).unwrap_err().contains("4 MiB"));
    let html = "<i></i>".repeat(MAX_NODES as usize);
    assert!(inspect(response(&html))
        .unwrap_err()
        .contains("100000 nodes"));
    let html = format!(
        "{}x{}",
        "<div>".repeat(MAX_DEPTH + 1),
        "</div>".repeat(MAX_DEPTH + 1)
    );
    assert!(inspect(response(&html)).unwrap_err().contains("depth"));
}

#[test]
fn many_small_words_use_linear_normalized_counts() {
    let html = format!("<p>{}</p>", "word\t".repeat(10_000));
    let fetched = signal(&html);
    assert_eq!(fetched.meaningful_text_chars, 49_999);
    assert!(fetched.usable());
    assert_eq!(fetched.html_bytes, html.len());
}

#[test]
fn sparse_untitled_shell_with_vendor_cookie_is_not_automatically_a_wall() {
    let names = ["_abck".to_owned()];
    let fetched = inspect(Response {
        cookie_names: &names,
        ..response("<div id=root></div><script src='/app.js'></script>")
    })
    .unwrap();
    assert!(!fetched.challenge);
    assert!(!fetched.denied);
    assert!(!fetched.vendors.is_empty());
    let decision = recommend(&fetched, None);
    assert_eq!(decision.mode, Mode::Undetermined);
    assert!(decision.signals.render_probe_needed);
}
