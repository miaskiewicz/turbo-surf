//! Real native changes after capture must invalidate the owned transaction.
use super::*;

fn read_hook(rt: &mut JsRuntime, document: &DocumentHandle, source: &str) -> Result<Value, String> {
    let value = document_reads::execute_collection(rt, document, source)?;
    let encoded = document_reads::result(rt, document, value)?;
    serde_json::from_str(&encoded).map_err(|error| error.to_string())
}
fn tree_version(rt: &mut JsRuntime, document: &DocumentHandle) -> Result<u64, String> {
    let selected = input_documents::resolve_layer(rt, document)?;
    deno_core::scope!(scope, rt);
    let context = v8::Local::new(scope, selected);
    let object = context
        .get_slot::<ActiveDocument>()
        .and_then(|active| active.0.to_local(scope))
        .ok_or("coherence fixture document unavailable")?;
    let _owner = host::enter_document_of(scope, object);
    host::with_tree(|tree| tree.version).ok_or("coherence fixture native tree unavailable".into())
}
fn mutate_dom(rt: &mut JsRuntime, document: &DocumentHandle) -> Result<(), String> {
    let before = tree_version(rt, document)?;
    let value=read_hook(rt,document,"document.getElementById('target').textContent='changed after capture';return document.getElementById('target').textContent;")?;
    assert_eq!(value, "changed after capture");
    assert_ne!(tree_version(rt, document)?, before);
    Ok(())
}
fn mutate_cssom(rt: &mut JsRuntime, document: &DocumentHandle) -> Result<(), String> {
    let before_tree = tree_version(rt, document)?;
    let before_styles = host::style_revisions();
    let value=read_hook(rt,document,"const sheet=document.getElementById('rules').sheet;sheet.insertRule('#target { width:177px }',sheet.cssRules.length);return sheet.cssRules[sheet.cssRules.length-1].style.width;")?;
    assert_eq!(value, "177px");
    assert_eq!(
        tree_version(rt, document)?,
        before_tree,
        "CSSOM control must not rely on a DOM tree mutation"
    );
    assert!(
        host::style_revisions() != before_styles,
        "CSSOM control must change the native style revision"
    );
    Ok(())
}
fn mutate_root_scroll(rt: &mut JsRuntime, document: &DocumentHandle) -> Result<(), String> {
    let before = read_hook(rt, document, "return scrollY;")?;
    let after = read_hook(rt, document, "scrollTo(0,120);return scrollY;")?;
    assert_ne!(before, after);
    assert_eq!(after, 120);
    Ok(())
}
fn mutate_nested_scroll(rt: &mut JsRuntime, document: &DocumentHandle) -> Result<(), String> {
    let before = read_hook(
        rt,
        document,
        "return document.getElementById('scroller').scrollTop;",
    )?;
    let after=read_hook(rt,document,"document.getElementById('scroller').scrollTop=20;return document.getElementById('scroller').scrollTop;")?;
    assert_ne!(before, after);
    assert_eq!(after, 20);
    Ok(())
}
fn mutate_popover(rt: &mut JsRuntime, document: &DocumentHandle) -> Result<(), String> {
    let value = read_hook(rt,document,"document.getElementById('popover').showPopover();return document.getElementById('popover').matches(':popover-open');")?;
    assert_eq!(value, true);
    Ok(())
}
const FIXTURE:&str="<style id=rules>body{margin:0}#target{width:80px;height:20px;background:red}#scroller{width:100px;height:80px;overflow:scroll}</style><div id=target>Target</div><div id=scroller><div style='height:400px'>Scrollable child</div></div><div style='height:2000px'>Root scroll content</div><div id=popover popover>Popover</div>";

#[tokio::test(flavor = "current_thread")]
async fn layer_capture_rejects_real_mid_capture_dom_cssom_root_and_nested_scroll_changes() {
    for (name, hook) in [
        ("DOM", mutate_dom as CaptureHook),
        ("CSSOM", mutate_cssom as CaptureHook),
        ("root scroll", mutate_root_scroll as CaptureHook),
        ("nested scroll", mutate_nested_scroll as CaptureHook),
        ("popover membership", mutate_popover as CaptureHook),
    ] {
        let mut page = PageSession::open(FIXTURE, "https://layers.test/", "", "", 60000)
            .await
            .unwrap();
        let root = page.auxiliary_root_id().unwrap();
        let document = page.documents(root).unwrap().remove(0);
        CAPTURE_HOOK.with(|slot| {
            assert!(slot.get().is_none());
            slot.set(Some(hook));
        });
        let error = page
            .capture_layer_stack(&document, &LayerCaptureOptions::default())
            .unwrap_err();
        assert!(error.contains("changed before commit"), "{name}: {error}");
        CAPTURE_HOOK.with(|slot| assert!(slot.get().is_none(), "hook must be consumed once"));
        assert!(
            !Watchdog::any_active(page.rt.v8_isolate()),
            "{name}: capture guard leaked"
        );
        let recovered = page
            .capture_layer_stack(&document, &LayerCaptureOptions::default())
            .unwrap();
        assert_eq!(recovered["complete"], true, "{name}");
        page.close();
    }
}

#[tokio::test(flavor = "current_thread")]
async fn layer_capture_rejects_a_connected_target_adopted_by_another_physical_document() {
    let mut page = PageSession::open(
        "<button id=target>Target</button><iframe id=child srcdoc='<p>Child</p>'></iframe>",
        "https://layers.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let document = page
        .documents(root)
        .unwrap()
        .into_iter()
        .find(|document| document.is_main_frame())
        .unwrap();
    let handle: u32 = serde_json::from_str(
        &page
            .read_in_document(
                &document,
                "return __tsNs.remoteHandleRetain(window,document.getElementById('target'));",
            )
            .unwrap(),
    )
    .unwrap();
    let before = page
        .capture_layer_stack_for_handle(&document, &LayerCaptureOptions::default(), Some(handle))
        .unwrap();
    assert!(before["target_source_id"].is_string());
    let adopted=page.read_in_document(&document,&format!("const target=__tsNs.remoteHandleGet({handle},window);const child=document.getElementById('child').contentDocument;child.body.appendChild(child.adoptNode(target));return target.isConnected && target.ownerDocument===child && child.querySelector('button')===target;")).unwrap();
    assert_eq!(
        adopted, "true",
        "the actual retained target must remain connected after adoption"
    );
    let error = page
        .capture_layer_stack_for_handle(&document, &LayerCaptureOptions::default(), Some(handle))
        .unwrap_err();
    assert!(
        error.contains("document") || error.contains("owner") || error.contains("context"),
        "{error}"
    );
    page.close();
}
