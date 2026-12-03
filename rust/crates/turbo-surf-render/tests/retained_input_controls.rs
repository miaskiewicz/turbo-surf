//! Retained control commands preserve native editing and submission behavior.
use serde_json::json;
use turbo_surf_render::PageSession;

#[tokio::test(flavor = "current_thread")]
async fn disabled_select_rejects_without_changing_value_or_emitting_events() {
    let mut page = PageSession::open(
        "<select id=q disabled><option>a</option><option>b</option></select>",
        "https://input.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    page.eval("globalThis.events=[];for(const type of ['input','change'])document.addEventListener(type,e=>events.push(e.type))").await.unwrap();
    let error = page
        .input(&json!([{"select":{"selector":"#q","value":"b"}}]))
        .await
        .unwrap_err();
    assert!(error.contains("Select target is disabled"), "{error}");
    assert_eq!(
        page.eval(
            "globalThis.__RESULT=JSON.stringify([document.querySelector('#q').value,events])"
        )
        .await
        .unwrap(),
        "[\"a\",[]]"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn filling_a_number_control_uses_its_native_value_and_trusted_input_events() {
    let mut page = PageSession::open(
        "<input id=q type=number value=7>",
        "https://input.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    page.eval("globalThis.events=[];for(const type of ['beforeinput','input'])document.addEventListener(type,e=>events.push([e.type,e.inputType,e.data,e.isTrusted]))").await.unwrap();
    page.input(&json!([{"fill":{"selector":"#q","value":"42"}}]))
        .await
        .unwrap();
    assert_eq!(page.eval("globalThis.__RESULT=JSON.stringify([document.querySelector('#q').value,document.querySelector('#q').selectionStart,events])").await.unwrap(), "[\"42\",null,[[\"beforeinput\",\"insertText\",\"42\",true],[\"input\",\"insertText\",\"42\",true]]]");
}

#[tokio::test(flavor = "current_thread")]
async fn a_fill_cannot_follow_a_detached_or_unfocused_beforeinput_target() {
    for change in ["q.remove()", "other.focus()"] {
        let mut page = PageSession::open(
            "<input id=q value=old><input id=other value=peer>",
            "https://input.test/",
            "",
            "",
            60000,
        )
        .await
        .unwrap();
        page.eval(&format!("globalThis.q=document.querySelector('#q');globalThis.other=document.querySelector('#other');globalThis.events=[];q.addEventListener('beforeinput',e=>{{events.push([e.type,e.isTrusted]);{change}}});q.addEventListener('input',e=>events.push([e.type,e.isTrusted]))")).await.unwrap();
        let error = page
            .input(&json!([{"fill":{"selector":"#q","value":"new"}}]))
            .await
            .unwrap_err();
        assert!(
            error.contains("Fill target changed during beforeinput"),
            "{error}"
        );
        assert_eq!(
            page.eval("globalThis.__RESULT=JSON.stringify([q.value,other.value,events])")
                .await
                .unwrap(),
            "[\"old\",\"peer\",[[\"beforeinput\",true]]]"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn explicit_form_submission_runs_native_constraint_validation_and_cancellation() {
    let mut page = PageSession::open(
        "<form id=f><input id=q name=q required></form>",
        "https://input.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    page.eval("globalThis.submits=[];document.querySelector('#f').addEventListener('submit',e=>{e.preventDefault();submits.push([e.submitter===null,new FormData(e.target).get('q')])})").await.unwrap();
    page.input(&json!([{"submit":"#f"}])).await.unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(submits)")
            .await
            .unwrap(),
        "[]"
    );
    page.input(&json!([{"fill":{"selector":"#q","value":"ready"}},{"submit":"#f"}]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify([submits,location.href])")
            .await
            .unwrap(),
        "[[[true,\"ready\"]],\"https://input.test/\"]"
    );
}
