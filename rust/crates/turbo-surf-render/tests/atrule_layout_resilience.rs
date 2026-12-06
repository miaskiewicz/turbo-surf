//! Live-layout resilience to modern CSS at-rules. A single unrecognized at-rule
//! must never zero the whole document's geometry (regression: wikipedia's
//! @layer/@counter-style collapsed every element to a 0x0 box), and @layer/@scope
//! blocks must contribute their child rules to layout.
use turbo_surf_render::run_with_dom;

fn box_width(extra_css: &str) -> Result<i32, String> {
    let html = format!(
        "<!doctype html><html><head><style>#b{{width:120px;height:30px}} {extra_css}</style></head>\
         <body><button id=b>x</button></body></html>"
    );
    let text = run_with_dom(
        &html,
        "String(Math.round(document.getElementById('b').getBoundingClientRect().width))",
    )?;
    text.parse().map_err(|_| text)
}

#[test]
fn modern_at_rules_do_not_collapse_layout() {
    // Each of these is a type-0 CSSOM rule that previously aborted the whole sheet.
    for (name, css) in [
        (
            "@counter-style",
            "@counter-style t{system:cyclic;symbols:\"x\"}",
        ),
        (
            "@font-feature-values",
            "@font-feature-values Font{@styleset{nice:1;}}",
        ),
        (
            "@property",
            "@property --x{syntax:'<length>';inherits:false;initial-value:0px;}",
        ),
        ("@layer-statement", "@layer base,theme;"),
        ("@page", "@page{margin:1cm;}"),
        ("@view-transition", "@view-transition{types:slide;}"),
        ("unknown-at-rule", "@totallyunknown foo{bar:baz}"),
    ] {
        assert_eq!(box_width(css), Ok(120), "{name} must not collapse layout");
    }
}

#[test]
fn resolution_media_queries_do_not_abort_layout() {
    // Retina / resolution media queries (the wikipedia breaker) must produce a
    // valid laid-out box, never an error or a zeroed geometry. Whether the inner
    // rule wins depends on the device pixel ratio; either way the box is positive.
    for css in [
        "@media (-webkit-min-device-pixel-ratio:1.5){#b{width:5px}}",
        "@media (min-resolution:2dppx){#b{width:5px}}",
        "@media (resolution:1dppx){#b{width:7px}}",
    ] {
        let width = box_width(css).unwrap_or_else(|e| panic!("{css}: {e}"));
        assert!(width > 0, "{css} must not zero the box (got {width})");
    }
}

#[test]
fn layer_and_scope_blocks_apply_their_child_rules() {
    assert_eq!(
        box_width("@layer base{#b{width:201px}}"),
        Ok(201),
        "@layer child applies"
    );
    assert_eq!(
        box_width("@scope(body){#b{width:202px}}"),
        Ok(202),
        "@scope child applies"
    );
    assert_eq!(
        box_width("@layer base{@media screen{#b{width:203px}}}"),
        Ok(203),
        "@media nested in @layer applies"
    );
}
