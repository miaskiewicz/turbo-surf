//! Public input behavior for control guards, detached targets and cancellation.
use serde_json::json;
use turbo_surf_render::PageSession;

#[tokio::test(flavor = "current_thread")]
async fn retained_typing_rejects_uncertain_caret_results_and_missing_guard_targets() {
    let mut page = PageSession::open(
        "<input id=q type=number value=4>",
        "https://input.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    let mismatch = page.input(
        &json!([{"focus":"#q"},{"inputGuard":{"begin":"2"}},{"type":"2"},{"inputGuard":"verify"}]),
    )
    .await
    .unwrap_err();
    assert!(mismatch.contains("Trusted typing did not produce the expected focused query"));
    assert_eq!(
        page.eval("globalThis.__RESULT=document.querySelector('#q').value")
            .await
            .unwrap(),
        "24"
    );
    let missing = page
        .input(&json!([{"inputGuard":{"begin":"x","selector":"#missing"}}]))
        .await
        .unwrap_err();
    assert!(missing
        .to_string()
        .contains("intended connected editable control"));
    let unknown = page
        .input(&json!([{"inputGuard":"invalid"}]))
        .await
        .unwrap_err();
    assert!(unknown
        .to_string()
        .contains("Unsupported input guard request"));
    page.eval("document.querySelector('#q').value=''")
        .await
        .unwrap();
    page.input(&json!([{"focus":"#q"},{"type":"3"}]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=document.querySelector('#q').value")
            .await
            .unwrap(),
        "3"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn moving_a_pressed_node_into_a_fragment_does_not_click_an_unrelated_release_target() {
    let mut page=PageSession::open("<style>body{margin:0}button{width:50px;height:50px}#a{position:absolute;left:0;top:0}#b{position:absolute;left:100px;top:0}</style><button id=a>a</button><button id=b>b</button>","https://input.test/","","",60000).await.unwrap();
    page.eval("globalThis.clicks=[];globalThis.fragment=document.createDocumentFragment();document.querySelector('#a').addEventListener('pointerdown',e=>fragment.appendChild(e.target));document.addEventListener('click',e=>clicks.push(e.target.id))").await.unwrap();
    page.input(&json!([{"mouse":{"kind":"move","x":20.,"y":20.}},{"mouse":{"kind":"down"}},{"mouse":{"kind":"move","x":120.,"y":20.}},{"mouse":{"kind":"up"}}])).await.unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify([clicks,fragment.firstChild.id])")
            .await
            .unwrap(),
        "[[],\"a\"]"
    );
    page.input(&json!([{"click":"#b"}])).await.unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(clicks)")
            .await
            .unwrap(),
        "[\"b\"]"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn enter_on_a_textarea_does_not_trigger_implicit_form_submission() {
    let mut page = PageSession::open(
        "<form><textarea id=q></textarea><button>send</button></form>",
        "https://input.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    page.eval("globalThis.submissions=0;globalThis.keys=[];document.addEventListener('submit',e=>{e.preventDefault();submissions++});document.addEventListener('keydown',e=>keys.push([e.key,e.isTrusted]))").await.unwrap();
    page.input(&json!([{"focus":"#q"},{"press":"Enter"}]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify([submissions,keys])")
            .await
            .unwrap(),
        "[0,[[\"Enter\",true]]]"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn timed_out_click_delay_cannot_deliver_a_late_release_or_click() {
    let mut page = PageSession::open_with_document_response_and_options(
        "<style>button{width:100px;height:100px}</style><button id=q>hit</button>",
        "https://input.test/",
        "",
        "",
        60000,
        "",
        Default::default(),
        &[],
        Default::default(),
        Default::default(),
        None,
        turbo_surf_render::PageSessionOptions {
            window_timer_mode: turbo_surf_render::WindowTimerMode::RealTime,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    page.eval("globalThis.events=[];for(const kind of ['pointerdown','pointerup','click'])document.addEventListener(kind,e=>events.push(kind))").await.unwrap();
    page.set_command_budget_ms(100).unwrap();
    assert!(page
        .input(&json!([{"mouse":{"kind":"click","x":30.,"y":30.,"delay_ms":300}}]))
        .await
        .is_err());
    page.set_command_budget_ms(1000).unwrap();
    page.input(&json!([{"wait":350}])).await.unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(events)")
            .await
            .unwrap(),
        "[\"pointerdown\"]"
    );
    page.input(&json!([{"click":"#q"}])).await.unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(events)")
            .await
            .unwrap(),
        "[\"pointerdown\",\"pointerdown\",\"pointerup\",\"click\"]"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn changing_to_a_non_text_control_during_beforeinput_cannot_fabricate_an_edit() {
    let mut page = PageSession::open(
        "<input id=q value=seed>",
        "https://input.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    page.eval("globalThis.inputs=0;const q=document.querySelector('#q');q.addEventListener('beforeinput',()=>{q.type='checkbox'},{once:true});q.addEventListener('input',()=>inputs++)").await.unwrap();
    let result = page.input(&json!([{"focus":"#q"},{"type":"X"}])).await;
    assert!(result.unwrap_err().contains("native text control editing"));
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify([q.value,inputs])")
            .await
            .unwrap(),
        "[\"seed\",0]"
    );
    page.eval("q.type='text';q.value=''").await.unwrap();
    page.input(&json!([{"focus":"#q"},{"type":"Z"}]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify([q.value,inputs])")
            .await
            .unwrap(),
        "[\"Z\",1]"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn interrupted_dialog_close_cannot_deliver_the_old_escape_keyup() {
    let mut page = PageSession::open(
        "<dialog id=q><button>inside</button></dialog>",
        "https://input.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    page.eval("globalThis.keys=[];document.addEventListener('keydown',e=>keys.push(e.type));document.addEventListener('keyup',e=>keys.push(e.type));q.showModal();q.onclose=()=>{while(true){}};").await.unwrap();
    page.set_command_budget_ms(100).unwrap();
    assert!(page.input(&json!([{"press":"Escape"}])).await.is_err());
    page.set_command_budget_ms(1000).unwrap();
    page.eval("q.onclose=null").await.unwrap();
    page.input(&json!([{"wait":10}])).await.unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(keys)")
            .await
            .unwrap(),
        "[\"keydown\"]"
    );
    page.input(&json!([{"press":"Escape"}])).await.unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(keys)")
            .await
            .unwrap(),
        "[\"keydown\",\"keydown\",\"keyup\"]"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn child_timeout_cancels_child_typing_without_erasing_the_root_input_guard() {
    let mut page = PageSession::open_with_document_response_and_options(
        "<input id=root><iframe srcdoc='<input id=child>'></iframe>",
        "https://input.test/",
        "",
        "",
        60000,
        "",
        Default::default(),
        &[],
        Default::default(),
        Default::default(),
        None,
        turbo_surf_render::PageSessionOptions {
            window_timer_mode: turbo_surf_render::WindowTimerMode::RealTime,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let child = page.documents(root).unwrap().remove(1);
    page.input(&json!([{"focus":"#root"},{"inputGuard":{"begin":"safe"}},{"type":"safe"}]))
        .await
        .unwrap();
    page.set_command_budget_ms(100).unwrap();
    assert!(page
        .input_in_document(&child, &json!([{"focus":"#child"},{"type":"ABCD"}]))
        .await
        .is_err());
    page.set_command_budget_ms(2000).unwrap();
    page.input_in_document(&child, &json!([{"wait":450}]))
        .await
        .unwrap();
    assert_eq!(
        page.read_in_document(&child, "return document.querySelector('#child').value;")
            .unwrap(),
        "\"A\""
    );
    page.input(&json!([{"focus":"#root"},{"inputGuard":"verify"}]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=document.querySelector('#root').value")
            .await
            .unwrap(),
        "safe"
    );
}
