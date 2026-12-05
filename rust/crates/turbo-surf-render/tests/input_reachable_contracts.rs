//! Real native controls and document commits cover the remaining input boundaries.
use serde_json::{json, Value};
use turbo_surf_render::PageSession;

async fn open(html: &str) -> PageSession {
    PageSession::open(html, "https://input.test/", "", "", 60000)
        .await
        .unwrap()
}

async fn read(page: &mut PageSession, expression: &str) -> Value {
    serde_json::from_str(&page.eval_json_expression(expression).await.unwrap()).unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn checking_real_controls_is_idempotent_and_rejects_disabled_or_wrong_controls() {
    let mut page = open("<input id=c type=checkbox><input id=r type=radio><input id=disabled type=checkbox disabled><input id=text><button id=button>button</button>").await;
    page.eval("globalThis.clicks=[];document.addEventListener('click',e=>clicks.push([e.target.id,e.isTrusted]))").await.unwrap();
    for (selector, checked) in [
        ("#c", true),
        ("#c", true),
        ("#c", false),
        ("#r", true),
        ("#r", true),
    ] {
        page.input(&json!([{"check":{"selector":selector,"checked":checked}}]))
            .await
            .unwrap();
    }
    assert_eq!(
        read(
            &mut page,
            "[document.querySelector('#c').checked,document.querySelector('#r').checked,clicks]"
        )
        .await,
        json!([false, true, [["c", true], ["c", true], ["r", true]]])
    );
    for (selector, expected) in [
        ("#disabled", "disabled"),
        ("#text", "checkbox or radio"),
        ("#button", "checkbox or radio"),
    ] {
        let error = page
            .input(&json!([{"check":{"selector":selector,"checked":true}}]))
            .await
            .unwrap_err();
        assert!(error.contains(expected), "{selector}: {error}");
    }
    assert_eq!(read(&mut page, "clicks.length").await, json!(3));
}

#[tokio::test(flavor = "current_thread")]
async fn select_and_fill_use_real_values_and_preserve_cancellation() {
    let page = open("<select id=s><option value=one>Alpha</option><option value=two label=Beta>Two</option><option value=''>Empty</option></select><select id=disabled disabled><option>a</option><option>b</option></select><input id=q value=old><input id=readonly readonly value=keep><input id=off disabled value=keep><button id=button>button</button>").await;
    check_select_and_fill_use_real_values_and_preserve_cancellation(page).await;
}

fn check_select_and_fill_use_real_values_and_preserve_cancellation(
    mut page: PageSession,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()>>> {
    Box::pin(async move {
        page.eval("globalThis.events=[];for(const kind of ['beforeinput','input','change'])document.addEventListener(kind,e=>events.push([e.target.id,e.type,e.inputType??null,e.data??null,e.isTrusted]));document.querySelector('#q').addEventListener('beforeinput',e=>{if(e.data==='blocked')e.preventDefault()})").await.unwrap();
        page.input(&json!([{"select":{"selector":"#s","value":"Beta"}}]))
            .await
            .unwrap();
        assert_eq!(
            read(&mut page, "[document.querySelector('#s').value,events]").await,
            json!([
                "two",
                [
                    ["s", "input", null, null, true],
                    ["s", "change", null, null, true]
                ]
            ])
        );
        for (selector, value, expected) in [
            ("#s", "missing", "did not match"),
            ("#disabled", "b", "disabled"),
        ] {
            let error = page
                .input(&json!([{"select":{"selector":selector,"value":value}}]))
                .await
                .unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
        assert_eq!(
            read(
                &mut page,
                "[document.querySelector('#s').value,events.length]"
            )
            .await,
            json!(["two", 2])
        );
        page.eval("events=[]").await.unwrap();
        page.input(&json!([{"fill":{"selector":"#q","value":""}},{"fill":{"selector":"#q","value":"blocked"}}])).await.unwrap();
        assert_eq!(
            read(&mut page, "[document.querySelector('#q').value,events]").await,
            json!([
                "",
                [
                    ["q", "beforeinput", "deleteContentBackward", null, true],
                    ["q", "input", "deleteContentBackward", null, true],
                    ["q", "beforeinput", "insertText", "blocked", true]
                ]
            ])
        );
        for selector in ["#readonly", "#off", "#button"] {
            let error = page
                .input(&json!([{"fill":{"selector":selector,"value":"wrong"}}]))
                .await
                .unwrap_err();
            assert!(error.contains("enabled editable text control"), "{error}");
        }
        assert_eq!(read(&mut page, "[document.querySelector('#readonly').value,document.querySelector('#off').value,events.length]").await, json!(["keep","keep",3]));
    })
}

#[tokio::test(flavor = "current_thread")]
async fn modal_backdrop_input_cannot_click_the_blocked_outside_control() {
    let mut page = open("<button id=outside>outside</button><dialog id=d closedby=any><button id=inside>inside</button></dialog>").await;
    page.eval("globalThis.outsideClicks=0;globalThis.pointer=[];document.querySelector('#outside').addEventListener('click',()=>outsideClicks++);for(const kind of ['pointerdown','pointerup'])document.querySelector('#d').addEventListener(kind,e=>pointer.push([e.type,e.target.id,e.isTrusted]));document.querySelector('#d').showModal()").await.unwrap();
    page.input(&json!([{"click":"#outside"}])).await.unwrap();
    assert_eq!(
        read(
            &mut page,
            "[document.querySelector('#d').open,outsideClicks,pointer]"
        )
        .await,
        json!([
            false,
            0,
            [["pointerdown", "d", true], ["pointerup", "d", true]]
        ])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn an_omitted_file_payload_creates_a_real_empty_file_and_trusted_events() {
    let mut page = open("<input id=f type=file>").await;
    page.eval("globalThis.events=[];for(const kind of ['input','change'])document.querySelector('#f').addEventListener(kind,e=>events.push([e.type,e.isTrusted]))").await.unwrap();
    page.input(&json!([{"files":{"selector":"#f","files":[{"name":"empty.txt"}]}}]))
        .await
        .unwrap();
    assert_eq!(read(&mut page, "(async()=>{const f=document.querySelector('#f').files[0];return [f instanceof File,f.name,f.size,f.type,Array.from(new Uint8Array(await f.arrayBuffer())),events]})()").await, json!([true,"empty.txt",0,"",[],[["input",true],["change",true]]]));
}

#[tokio::test(flavor = "current_thread")]
async fn a_real_initial_frame_handle_cannot_address_its_first_srcdoc_document() {
    let mut page = open("<body>root</body>").await;
    let root = page.auxiliary_root_id().unwrap();
    let root_document = page.documents(root).unwrap().remove(0);
    page.read_in_document(&root_document, "const frame=document.createElement('iframe');frame.srcdoc='<input id=q>';document.body.append(frame);return true;").unwrap();
    let initial = page.documents(root).unwrap().remove(1);
    assert_eq!(
        page.read_in_document(&initial, "return document.querySelector('#q')===null;")
            .unwrap(),
        "true"
    );
    page.eval_in_document(&root_document, "void 0")
        .await
        .unwrap();
    let current = page.documents(root).unwrap().remove(1);
    assert_ne!(initial.generation(), current.generation());
    assert!(page
        .input_in_document(&initial, &json!([{"focus":"#q"},{"type":"wrong"}]))
        .await
        .is_err());
    page.input_in_document(&current, &json!([{"focus":"#q"},{"type":"live"}]))
        .await
        .unwrap();
    assert_eq!(
        page.read_in_document(&current, "return document.querySelector('#q').value;")
            .unwrap(),
        "\"live\""
    );
}

#[tokio::test(flavor = "current_thread")]
async fn real_retained_nodes_keep_their_owner_and_reject_detached_controls() {
    let mut page =
        open("<button id=q>root</button><iframe srcdoc='<button id=q>child</button>'></iframe>")
            .await;
    let root = page.auxiliary_root_id().unwrap();
    let documents = page.documents(root).unwrap();
    let handle: u32 = serde_json::from_str(
        &page
            .read_in_document(
                &documents[0],
                "return __tsNs.remoteHandleRetain(document,document.querySelector('#q'));",
            )
            .unwrap(),
    )
    .unwrap();
    page.eval("globalThis.rootClicks=0;globalThis.childClicks=0;document.querySelector('#q').addEventListener('click',e=>{if(e.isTrusted)rootClicks++});document.querySelector('iframe').contentDocument.querySelector('#q').addEventListener('click',()=>childClicks++)").await.unwrap();
    page.input_in_document(&documents[0], &json!([{"click":{"handle":handle}}]))
        .await
        .unwrap();
    let wrong_owner = page
        .input_in_document(&documents[1], &json!([{"click":{"handle":handle}}]))
        .await
        .unwrap_err();
    assert!(
        wrong_owner.contains("different execution context"),
        "{wrong_owner}"
    );
    assert_eq!(
        read(&mut page, "[rootClicks,childClicks]").await,
        json!([1, 0])
    );
    page.eval("document.querySelector('#q').remove();const replacement=document.createElement('button');replacement.id='q';replacement.textContent='replacement';replacement.addEventListener('click',()=>rootClicks++);document.body.prepend(replacement)").await.unwrap();
    let detached = page
        .input_in_document(&documents[0], &json!([{"click":{"handle":handle}}]))
        .await
        .unwrap_err();
    assert!(detached.contains("Input target is detached"), "{detached}");
    assert_eq!(
        read(&mut page, "[rootClicks,childClicks]").await,
        json!([1, 0])
    );
    page.input_in_document(&documents[0], &json!([{"click":"#q"}]))
        .await
        .unwrap();
    assert_eq!(read(&mut page, "rootClicks").await, json!(2));
}
