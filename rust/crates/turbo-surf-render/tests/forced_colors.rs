//! Effective media controls use native owners, not page-replaced matchMedia.
use serde_json::{json, Value};
use turbo_surf_core::request_context::ClientHints;
use turbo_surf_render::{BrowserStorage, PageSession};

async fn page(storage: &BrowserStorage, html: &str) -> PageSession {
    PageSession::open_with_browsing_state(
        html,
        "https://media.test/",
        "",
        "",
        60000,
        "",
        ClientHints::default(),
        &[],
        storage.clone(),
    )
    .await
    .unwrap()
}
async fn value(page: &mut PageSession, source: &str) -> Value {
    let text = page
        .read_engine(&format!("return ({source});"))
        .unwrap_or_else(|error| {
            let diagnostic = page.read_engine("return {reads:globalThis.guestReads,kind:globalThis.tamperKind,stack:globalThis.tamperStack};");
            panic!("native media read failed: {error}; source: {source}; diagnostic: {diagnostic:?}")
        });
    serde_json::from_str(&text).unwrap()
}
const CSS:&str="body{margin:0}#button{border:0;background:white;width:100px;height:36px}#box{display:none;width:77px;height:10px}@media(forced-colors:active){#button{border:1px solid black}#box{display:block}}";
#[tokio::test(flavor = "current_thread")]
async fn forced_colors_none_active_none_refresh_private_styles_and_warm_geometry() {
    let storage = BrowserStorage::default();
    storage
        .configure_emulation(r#"{"forcedColors":"none"}"#)
        .unwrap();
    let mut page = page(
        &storage,
        &format!("<style>{CSS}</style><button id=button></button><div id=box></div>"),
    )
    .await;
    // An over-limit query must reject without breaking later valid media reads.
    assert_eq!(value(&mut page, "(()=>{try{matchMedia(' '.repeat(65537)).matches;return 'accepted'}catch(error){return [error.name,error.message]}})()").await, json!(["RangeError", "Media query exceeds 64 KiB"]));
    // Warm the producer's display:none geometry proof before changing preferences.
    assert_eq!(value(&mut page,"[getComputedStyle(document.querySelector('#box')).display,document.querySelector('#box').getBoundingClientRect().width]").await,json!(["none",0]));
    // Style-only reads must refresh before any geometry or matchMedia access.
    for (setting, border, display) in [("active", "1px", "block"), ("none", "0px", "none")] {
        storage
            .configure_emulation(&format!(r#"{{"forcedColors":"{setting}"}}"#))
            .unwrap();
        assert_eq!(value(&mut page,"[getComputedStyle(document.querySelector('#button')).borderTopWidth,getComputedStyle(document.querySelector('#box')).display]").await,json!([border,display]),"style-first {setting}");
    }
    for (setting, width, border, active) in [
        ("none", 0, "0px", false),
        ("active", 77, "1px", true),
        ("none", 0, "0px", false),
    ] {
        storage
            .configure_emulation(&format!(r#"{{"forcedColors":"{setting}"}}"#))
            .unwrap();
        // Geometry goes first: it must not rely on a preceding matchMedia read to invalidate.

        assert_eq!(value(&mut page,"[document.querySelector('#box').getBoundingClientRect().width,getComputedStyle(document.querySelector('#button')).borderTopWidth,matchMedia('(forced-colors:active)').matches,matchMedia('(forced-colors:none)').matches,matchMedia('(forced-colors)').matches,matchMedia('(made-up:yes)').matches,matchMedia('not (made-up:yes)').matches]").await,json!([width,border,active,!active,active,false,false]),"{setting}");
        assert_eq!(value(&mut page,r#"[matchMedia('(FORCED-COLORS:active)').matches,matchMedia('(forced\\2d colors:active)').matches,matchMedia('(forced-colors:/* comment */active)').matches,matchMedia('(forced-colors:active) and (display-mode:browser)').matches,matchMedia('(display-mode:browser)').matches,matchMedia('not (display-mode:invalid)').matches,matchMedia('not (forced-colors:invalid)').matches]"#).await,json!([active,active,active,active,true,false,false]),"parsed identifiers {setting}");
    }
    page.close();
}
#[tokio::test(flavor = "current_thread")]
async fn forced_colors_child_view_and_captured_primordials_keep_actual_context_authority() {
    const CHILD: &str = "<style>#probe{width:10px;height:5px}@media(forced-colors:active) and (max-width:50px){#probe{width:18px}}</style><div id=probe></div>";
    let profile = BrowserStorage::default();
    profile
        .configure_emulation(r#"{"forcedColors":"none"}"#)
        .unwrap();
    let first = profile.new_tab().unwrap();
    let other = profile.new_tab().unwrap();
    let html = format!("<style>#probe{{width:10px;height:5px}}@media(forced-colors:active) and (max-width:50px){{#probe{{width:18px}}}}</style><div id=probe></div><iframe id=f style='width:40px;height:20px;border:0' srcdoc=\"{CHILD}\"></iframe>");
    let mut current = page(&first, &html).await;
    let mut peer = page(&other, "<p>Other owner</p>").await;
    // First prove actual child geometry and private styles through both transitions.
    for (setting, child_width, active) in [("active", 18, true), ("none", 10, false)] {
        first
            .configure_emulation(&format!(r#"{{"forcedColors":"{setting}"}}"#))
            .unwrap();
        assert_eq!(value(&mut current,"[document.querySelector('#f').contentDocument.querySelector('#probe').getBoundingClientRect().width,getComputedStyle(document.querySelector('#f').contentDocument.querySelector('#probe')).width,document.querySelector('#probe').getBoundingClientRect().width,matchMedia('(forced-colors:active)').matches]").await,json!([child_width,format!("{child_width}px"),10,active]),"child {setting}");
        assert_eq!(
            value(&mut peer, "matchMedia('(forced-colors:active)').matches").await,
            false
        );
    }
    // Then isolate the provider from guest replacements. Published CSS export's
    // separate global-String dependency is retained in the failed R10 evidence.
    value(&mut current,"(()=>{window.savedMedia=matchMedia;window.savedList=matchMedia('(forced-colors:active)');window.guestReads=0;matchMedia=()=>{guestReads++;return {matches:true}};String=()=>{guestReads++;throw Error('guest String')};RegExp.prototype.test=()=>{guestReads++;return true};Reflect.apply=()=>{guestReads++;throw Error('guest apply')};return true})()").await;
    for (setting, active) in [("active", true), ("none", false)] {
        first
            .configure_emulation(&format!(r#"{{"forcedColors":"{setting}"}}"#))
            .unwrap();
        assert_eq!(value(&mut current,"[savedList.matches,savedMedia('(forced-colors:active)').matches,savedMedia('(made-up:yes)').matches,guestReads]").await,json!([active,active,false,0]),"provider {setting}");
        assert_eq!(value(&mut current,r#"[savedMedia('(min-\\77 idth:1px)').matches,savedMedia('(forced\\2d colors:active)').matches]"#).await,json!([true,active]));
        assert_eq!(value(&mut current,"[savedMedia('(color:24)').matches,savedMedia('(color:8)').matches,savedMedia('(display-mode:browser)').matches,savedMedia('(forced-colors:active) and (display-mode:browser)').matches,guestReads]").await,json!([false,true,true,active,0]));
        assert_eq!(
            value(&mut peer, "matchMedia('(forced-colors:active)').matches").await,
            false
        );
    }
    current.close();
    peer.close();
}
