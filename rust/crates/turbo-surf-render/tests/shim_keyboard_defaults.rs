//! The real shim defaults call native form/control behavior without trusted input.
use turbo_surf_render::{DocumentHandle, PageSession};

fn shim_key(
    page: &mut PageSession,
    document: &DocumentHandle,
    selector: &str,
    key: &str,
    phase: &str,
) -> String {
    // Only module export syntax changes; the shim's production function bodies stay intact.
    let source = include_str!("../../../playwright-shim/keyboard-defaults.mjs")
        .replace("export function ", "function ");
    let script = format!(
        r#"{source}
        const element=document.querySelector('{selector}');
        element.focus();
        const options={{key:'{key}',ctrlKey:false,metaKey:false,altKey:false,shiftKey:false,bubbles:true,cancelable:true,view:globalThis}};
        let allowed=element.dispatchEvent(new KeyboardEvent('{phase}',options));
        if(allowed&&'{phase}'==='keydown'&&(options.key.length===1||options.key==='Enter')){{
          const charCode=options.key==='Enter'?13:options.key.charCodeAt(0);
          allowed=element.dispatchEvent(new KeyboardEvent('keypress',{{...options,charCode,keyCode:charCode}}));
        }}
        if(allowed)applyKeyboardDefault(element,options,'{phase}',__tsNs.replaceControlSelection,__tsNs.implicitSubmit,__tsNs.keyboardClick);
        return allowed;"#
    );
    page.read_in_document(document, &script).unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn production_shim_defaults_keep_clicks_untrusted_and_honor_native_cancellation() {
    let mut page = PageSession::open(
        "<form id=f><input id=q name=q value=query><button id=send>send</button></form><button id=action type=button>action</button><input id=check type=checkbox>",
        "https://shim.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let document = page.documents(root).unwrap().remove(0);
    page.eval("globalThis.clicks=[];globalThis.submits=[];document.addEventListener('click',e=>clicks.push([e.target.id,e.isTrusted]));document.querySelector('#f').addEventListener('submit',e=>{e.preventDefault();submits.push([e instanceof SubmitEvent,e.submitter.id,new FormData(e.target).get('q')])})").await.unwrap();
    assert_eq!(
        shim_key(&mut page, &document, "#q", "Enter", "keydown"),
        "true"
    );
    assert_eq!(
        page.eval_json_expression("[clicks,submits]").await.unwrap(),
        r#"[[["send",false]],[[true,"send","query"]]]"#
    );
    page.eval("document.querySelector('#q').addEventListener('keydown',e=>e.preventDefault(),{once:true})").await.unwrap();
    assert_eq!(
        shim_key(&mut page, &document, "#q", "Enter", "keydown"),
        "false"
    );
    page.eval("document.querySelector('#send').disabled=true")
        .await
        .unwrap();
    assert_eq!(
        shim_key(&mut page, &document, "#q", "Enter", "keydown"),
        "true"
    );
    assert_eq!(
        page.eval_json_expression("[clicks.length,submits.length]")
            .await
            .unwrap(),
        "[1,1]"
    );
    assert_eq!(
        shim_key(&mut page, &document, "#action", "Enter", "keydown"),
        "true"
    );
    assert_eq!(
        shim_key(&mut page, &document, "#check", " ", "keyup"),
        "true"
    );
    assert_eq!(
        page.eval_json_expression("[clicks,document.querySelector('#check').checked]")
            .await
            .unwrap(),
        r#"[[["send",false],["action",false],["check",false]],true]"#
    );
    page.eval("document.querySelector('#check').addEventListener('click',e=>e.preventDefault(),{once:true})").await.unwrap();
    assert_eq!(
        shim_key(&mut page, &document, "#check", " ", "keyup"),
        "true"
    );
    assert_eq!(page.eval_json_expression("[document.querySelector('#check').checked,clicks.at(-1),submits.length,navigator.userActivation.hasBeenActive,typeof globalThis.__tsNs]").await.unwrap(), r#"[true,["check",false],1,false,"undefined"]"#);
    assert_eq!(page.navigation_snapshot().0, 0);
}
