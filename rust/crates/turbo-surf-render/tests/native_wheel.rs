//! Trusted native `wheel` dispatch with cancellable default scrolling (#535). A wheel
//! commits its `deltaMode=0` CSS-pixel deltas through the one canonical scroll model
//! driven off the #544 shared pointer boundary/host geometry: real `scrollTop` /
//! `scrollLeft` / window offsets, scroll-container chaining with per-axis
//! `overscroll-behavior` containment, and honest behavior on cancel, missing target,
//! Ctrl/Meta browser zoom and child-frame ownership. Deterministic, offline, no browser.
use serde_json::json;
use turbo_surf_render::{MouseCommand, MouseModifier, PageSession};

async fn open(html: &str) -> PageSession {
    PageSession::open(html, "https://input.test/", "", "", 60000)
        .await
        .unwrap()
}

async fn text(page: &mut PageSession, expression: &str) -> String {
    page.eval(&format!("globalThis.__RESULT={expression}"))
        .await
        .unwrap()
}

/// Move the cursor over `(x, y)` then dispatch one wheel there.
async fn wheel(page: &mut PageSession, x: f64, y: f64, delta_x: f64, delta_y: f64) {
    page.input(&json!([
        {"mouse":{"kind":"move","x":x,"y":y}},
        {"mouse":{"kind":"wheel","delta_x":delta_x,"delta_y":delta_y}}
    ]))
    .await
    .unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn wheel_scrolls_the_viewport_and_moves_hit_testing() {
    // A wheel over the page scrolls the viewport (the body addresses the viewport, so
    // the chain is the viewport alone) and the committed offset is what a later
    // elementFromPoint and scrollY both see.
    let mut page = open("<style>body{margin:0}#a{position:absolute;left:0;top:0;width:100px;height:40px}#b{position:absolute;left:0;top:120px;width:100px;height:40px}#pad{height:3000px}</style><div id=a>a</div><div id=b>b</div><div id=pad></div>").await;
    wheel(&mut page, 50., 20., 0., 120.).await;
    assert_eq!(text(&mut page, "String(window.scrollY)").await, "120");
    assert_eq!(text(&mut page, "String(window.scrollX)").await, "0");
    // #b started at y=120; after a 120px scroll it sits under y=0.
    assert_eq!(
        text(&mut page, "String(document.elementFromPoint(10,2)?.id)").await,
        "b"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn wheel_over_a_scroll_container_itself_scrolls_that_container() {
    // The cursor hits the scroll container directly (its own box, not a child), so the
    // container is the innermost member of its own wheel chain.
    let mut page = open("<style>body{margin:0}#box{position:absolute;left:0;top:0;width:100px;height:100px;overflow:auto}#pad{width:10px;height:1000px}</style><div id=box><div id=pad></div></div>").await;
    wheel(&mut page, 50., 10., 0., 120.).await;
    assert_eq!(
        text(
            &mut page,
            "JSON.stringify([document.elementFromPoint(50,10)?.id,box.scrollTop])"
        )
        .await,
        "[\"box\",120]"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn nested_wheel_chains_residual_to_the_ancestor_scroller() {
    // The inner scroller saturates (max 900), and the residual chains to the outer
    // scroller under the default auto overscroll-behavior.
    let mut page = open(NESTED).await;
    wheel(&mut page, 10., 10., 0., 4000.).await;
    assert_eq!(
        text(
            &mut page,
            "JSON.stringify([inner.scrollTop,outer.scrollTop])"
        )
        .await,
        "[900,900]"
    );
}

const NESTED: &str = "<style>body{margin:0}#outer{position:absolute;left:0;top:0;width:200px;height:200px;overflow:auto}#inner{width:100px;height:100px;overflow:auto}#innerpad{height:1000px}#outerpad{height:1000px}</style><div id=outer><div id=inner><div id=innerpad></div></div><div id=outerpad></div></div>";

#[tokio::test(flavor = "current_thread")]
async fn overscroll_behavior_contain_and_none_stop_the_chain() {
    // The inner box always saturates at 900; `overscroll-behavior` decides whether the
    // residual chains to the outer scroller. contain/none contain it, auto (including an
    // unrecognized value) chains, and the axis-specific shorthand/longhand apply per axis.
    for (inner_style, expected) in [
        ("overscroll-behavior:contain", "[900,0]"),
        ("overscroll-behavior:none", "[900,0]"),
        ("overscroll-behavior:auto", "[900,900]"),
        // Shorthand "auto contain": x auto, y contain; a vertical wheel is contained.
        ("overscroll-behavior:auto contain", "[900,0]"),
        // The y longhand alone contains the vertical chain.
        ("overscroll-behavior-y:contain", "[900,0]"),
        // An unrecognized value falls back to auto, so the chain reaches the ancestor.
        ("overscroll-behavior:bogus", "[900,900]"),
    ] {
        let html = format!("<style>body{{margin:0}}#outer{{position:absolute;left:0;top:0;width:200px;height:200px;overflow:auto}}#inner{{width:100px;height:100px;overflow:auto;{inner_style}}}#innerpad{{height:1000px}}#outerpad{{height:1000px}}</style><div id=outer><div id=inner><div id=innerpad></div></div><div id=outerpad></div></div>");
        let mut page = open(&html).await;
        wheel(&mut page, 10., 10., 0., 4000.).await;
        assert_eq!(
            text(
                &mut page,
                "JSON.stringify([inner.scrollTop,outer.scrollTop])"
            )
            .await,
            expected,
            "{inner_style}"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn overflow_hidden_and_clip_pass_the_wheel_to_the_ancestor() {
    // hidden and clip establish a scrolling box but are not wheel-scrollable, so the
    // wheel passes through to the scrollable ancestor; the inner box never moves.
    for overflow in ["hidden", "clip"] {
        let mut page = open(&format!("<style>body{{margin:0}}#outer{{position:absolute;left:0;top:0;width:200px;height:200px;overflow:auto}}#inner{{width:100px;height:100px;overflow:{overflow}}}#innerpad{{height:1000px}}#outerpad{{height:1000px}}</style><div id=outer><div id=inner><div id=innerpad></div></div><div id=outerpad></div></div>")).await;
        wheel(&mut page, 10., 10., 0., 300.).await;
        assert_eq!(
            text(
                &mut page,
                "JSON.stringify([inner.scrollTop,outer.scrollTop])"
            )
            .await,
            "[0,300]",
            "overflow:{overflow}"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_canceled_non_passive_wheel_blocks_default_scroll_but_passive_does_not() {
    // A non-passive listener's preventDefault vetoes the default scroll; a passive
    // listener cannot, so the default scroll still commits.
    let mut page = open(BOX).await;
    page.eval("box.addEventListener('wheel',(event)=>event.preventDefault(),{passive:false})")
        .await
        .unwrap();
    wheel(&mut page, 10., 10., 0., 200.).await;
    assert_eq!(text(&mut page, "String(box.scrollTop)").await, "0");

    let mut page = open(BOX).await;
    page.eval("box.addEventListener('wheel',(event)=>event.preventDefault(),{passive:true})")
        .await
        .unwrap();
    wheel(&mut page, 10., 10., 0., 200.).await;
    assert_eq!(text(&mut page, "String(box.scrollTop)").await, "200");
}

const BOX: &str = "<style>body{margin:0}#box{position:absolute;left:0;top:0;width:100px;height:100px;overflow:auto}#pad{height:1000px;width:1000px}</style><div id=box><div id=pad></div></div>";

#[tokio::test(flavor = "current_thread")]
async fn wheel_dispatches_both_axes_and_preserves_fractional_deltas() {
    // The trusted WheelEvent carries exact fractional deltaMode=0 deltas; both axes
    // scroll their own scroller box.
    let mut page = open(BOX).await;
    page.eval("globalThis.seen=[];box.addEventListener('wheel',(event)=>{seen=[event.deltaX,event.deltaY,event.deltaZ,event.deltaMode,event.isTrusted]})")
        .await
        .unwrap();
    wheel(&mut page, 10., 10., 30.5, 20.25).await;
    assert_eq!(
        text(&mut page, "JSON.stringify(seen)").await,
        "[30.5,20.25,0,0,true]"
    );
    // devicePixelRatio is 2, so offsets snap to the half device pixel like the
    // canonical scroll model: 30.5 stays fractional, 20.25 snaps to 20.
    assert_eq!(
        text(&mut page, "JSON.stringify([box.scrollLeft,box.scrollTop])").await,
        "[30.5,20.5]"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn wheel_schedules_scroll_and_scrollend_events_for_moved_scrollers() {
    // The default scroll schedules the moved element scroller's scroll/scrollend on the
    // next frame, sharing the one Chrome-ordered scroll-event queue.
    let mut page = open(BOX).await;
    page.eval("globalThis.log=[];box.addEventListener('scroll',()=>log.push('scroll'));box.addEventListener('scrollend',()=>log.push('scrollend'))")
        .await
        .unwrap();
    wheel(&mut page, 10., 10., 0., 50.).await;
    let flushed = page
        .eval_json_expression("(async()=>{await new Promise((done)=>requestAnimationFrame(()=>requestAnimationFrame(done)));return globalThis.log})()")
        .await
        .unwrap();
    assert_eq!(flushed, "[\"scroll\",\"scrollend\"]");
    assert_eq!(text(&mut page, "String(box.scrollTop)").await, "50");
}

#[tokio::test(flavor = "current_thread")]
async fn a_handler_that_detaches_the_target_commits_no_scroll() {
    // A wheel handler that removes the hit target ends the default action: the stale
    // plan is never applied, so the ancestor scroller does not move.
    let mut page = open("<style>body{margin:0}#outer{position:absolute;left:0;top:0;width:200px;height:200px;overflow:auto}#inner{width:50px;height:50px}#outerpad{height:1000px}</style><div id=outer><div id=inner>x</div><div id=outerpad></div></div>").await;
    page.eval("inner.addEventListener('wheel',()=>inner.remove())")
        .await
        .unwrap();
    wheel(&mut page, 10., 10., 0., 200.).await;
    assert_eq!(text(&mut page, "String(outer.scrollTop)").await, "0");
}

#[tokio::test(flavor = "current_thread")]
async fn a_non_scrollable_page_dispatches_the_wheel_but_moves_nothing() {
    // A wheel on a page with nothing to scroll still dispatches a trusted WheelEvent and
    // commits no offsets. The typed MouseCommand::Wheel path drives it.
    let mut page = open("<style>body{margin:0}</style><body>native</body>").await;
    page.eval("globalThis.hits=0;addEventListener('wheel',()=>hits++)")
        .await
        .unwrap();
    page.input(&json!([{"mouse":{"kind":"move","x":5.,"y":5.}}]))
        .await
        .unwrap();
    page.mouse_input(&[MouseCommand::Wheel {
        delta_x: 0.,
        delta_y: 200.,
        modifiers: None,
    }])
    .await
    .unwrap();
    assert_eq!(text(&mut page, "String(hits)").await, "1");
    assert_eq!(text(&mut page, "String(window.scrollY)").await, "0");
}

#[tokio::test(flavor = "current_thread")]
async fn wheel_in_a_child_frame_scrolls_that_frame_not_the_parent() {
    // A wheel over the child frame obeys #537 ownership: it scrolls the child's own
    // viewport and cannot scroll the parent Page.
    let mut page = open("<style>body{margin:0}iframe{position:absolute;left:0;top:0;width:150px;height:150px;border:0}</style><iframe srcdoc='<style>body{margin:0;height:2000px}</style><div>child</div>'></iframe>").await;
    wheel(&mut page, 40., 40., 0., 100.).await;
    assert_eq!(
        text(
            &mut page,
            "String(document.querySelector('iframe').contentWindow.scrollY)"
        )
        .await,
        "100"
    );
    assert_eq!(text(&mut page, "String(window.scrollY)").await, "0");
}

#[tokio::test(flavor = "current_thread")]
async fn a_missing_wheel_target_is_a_typed_error_and_never_falls_back_to_body() {
    // An off-screen cursor hits nothing. A missing target is a typed error, never a
    // silent body fallback.
    let mut page = open(BOX).await;
    let error = page
        .input(&json!([
            {"mouse":{"kind":"move","x":-20.,"y":-20.}},
            {"mouse":{"kind":"wheel","delta_x":0.,"delta_y":40.}}
        ]))
        .await
        .unwrap_err();
    assert!(error.contains("element under the cursor"), "{error}");
}

#[tokio::test(flavor = "current_thread")]
async fn ctrl_and_meta_wheel_zoom_combinations_are_rejected_before_dispatch() {
    // Ctrl/Meta wheel is browser zoom, not scrolling: reject before dispatch and fire no
    // WheelEvent, rather than silently scrolling.
    for modifier in ["Control", "Meta"] {
        let mut page = open(BOX).await;
        page.eval("globalThis.hits=0;box.addEventListener('wheel',()=>hits++)")
            .await
            .unwrap();
        let error = page
            .input(&json!([
                {"mouse":{"kind":"move","x":10.,"y":10.}},
                {"mouse":{"kind":"wheel","delta_x":0.,"delta_y":40.,"modifiers":[modifier]}}
            ]))
            .await
            .unwrap_err();
        assert!(error.contains("Ctrl/Meta"), "{modifier}: {error}");
        assert_eq!(text(&mut page, "String(hits)").await, "0");
        assert_eq!(text(&mut page, "String(box.scrollTop)").await, "0");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn wheel_schema_rejects_non_finite_deltas_and_malformed_fields() {
    // Admission is before dispatch: non-finite deltas (each side of the finite check),
    // duplicate modifiers and unknown/foreign fields are rejected.
    let mut page = open("<body>native</body>").await;
    let root = page.auxiliary_root_id().unwrap();
    let document = page.documents(root).unwrap().remove(0);
    for (delta_x, delta_y) in [(f64::NAN, 0.), (0., f64::INFINITY)] {
        let error = page
            .mouse_input_in_document(
                &document,
                &[MouseCommand::Wheel {
                    delta_x,
                    delta_y,
                    modifiers: Some(vec![MouseModifier::Alt]),
                }],
            )
            .await
            .unwrap_err();
        assert!(error.contains("finite"), "{error}");
    }
    // Duplicate modifiers, an unknown field and a wheel carrying a click field all fail
    // schema admission.
    for invalid in [
        json!({"kind":"wheel","delta_x":0.,"delta_y":0.,"modifiers":["Shift","Shift"]}),
        json!({"kind":"wheel","delta_x":0.,"delta_y":0.,"nope":true}),
        json!({"kind":"wheel","delta_x":0.,"delta_y":0.,"click_count":2}),
    ] {
        assert!(
            page.input(&json!([{"mouse":invalid}])).await.is_err(),
            "{invalid}"
        );
    }
    // A valid typed wheel with an explicit modifier override round-trips admission.
    page.input(&json!([{"mouse":{"kind":"move","x":5.,"y":5.}}]))
        .await
        .unwrap();
    page.mouse_input(&[MouseCommand::Wheel {
        delta_x: 1.,
        delta_y: 2.,
        modifiers: Some(vec![MouseModifier::Shift]),
    }])
    .await
    .unwrap();
}
