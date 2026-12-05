use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use turbo_surf_render::{ModifierCommand, MouseModifier, PageSession};

const PROBE: &str = include_str!("../../../../harness/detection/held-modifiers-probe.js");

fn control() -> Value {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../harness/detection/fixtures/held-modifiers-chrome156.json"
    ))
    .unwrap();
    assert_eq!(fixture["browser"]["product"], "Chrome/156.0.8078.47");
    assert_eq!(fixture["activation"]["before"], json!([false, false]));
    for key in ["Alt", "Control", "Meta", "Shift"] {
        assert_eq!(
            fixture["activation"]["modifiers"][key],
            json!([false, false])
        );
    }
    assert_eq!(
        fixture["probeSha256"],
        format!("{:x}", Sha256::digest(PROBE))
    );
    assert_eq!(
        fixture["collectorSha256"],
        format!(
            "{:x}",
            Sha256::digest(include_bytes!(
                "../../../../harness/detection/held-modifiers-chrome-control.mjs"
            ))
        )
    );
    fixture
}

async fn open_page() -> PageSession {
    let fixture = control();
    let mut page = PageSession::open(
        fixture["html"].as_str().unwrap(),
        "https://input.test/",
        "",
        "",
        60_000,
    )
    .await
    .unwrap();
    page.eval(PROBE).await.unwrap();
    page.input(&json!([{"focus":"#t"},{"mouse":{"kind":"move","x":25,"y":25}}]))
        .await
        .unwrap();
    page.eval("modifierRows=[]").await.unwrap();
    page
}

async fn rows(page: &mut PageSession) -> Value {
    serde_json::from_str(&page.eval_json_expression("modifierRows").await.unwrap()).unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn held_modifiers_match_chrome_across_calls_and_pointer_overrides() {
    let mut page = open_page().await;
    for step in [
        json!({"modifier":{"kind":"up","key":"Shift"}}),
        json!({"modifier":{"kind":"down","key":"Shift"}}),
        json!({"modifier":{"kind":"down","key":"Shift"}}),
        json!({"modifier":{"kind":"down","key":"Control"}}),
        json!({"mouse":{"kind":"move","x":25,"y":25}}),
        json!({"mouse":{"kind":"down"}}),
        json!({"mouse":{"kind":"up"}}),
        json!({"mouse":{"kind":"move","x":30,"y":25,"modifiers":[]}}),
        json!({"mouse":{"kind":"move","x":35,"y":25}}),
        json!({"modifier":{"kind":"up","key":"Shift"}}),
        json!({"modifier":{"kind":"up","key":"Control"}}),
        json!({"modifier":{"kind":"down","key":"Alt"}}),
        json!({"modifier":{"kind":"down","key":"Meta"}}),
        json!({"modifier":{"kind":"up","key":"Alt"}}),
        json!({"modifier":{"kind":"up","key":"Meta"}}),
    ] {
        page.input(&json!([step])).await.unwrap();
    }
    assert_eq!(rows(&mut page).await, control()["rows"]);
}

#[tokio::test(flavor = "current_thread")]
async fn cancelled_modifier_down_remains_held_and_release_uses_current_focus() {
    let page = open_page().await;
    check_cancelled_modifier_down_remains_held_and_release_uses_current_focus(page).await;
}

fn check_cancelled_modifier_down_remains_held_and_release_uses_current_focus(
    mut page: PageSession,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()>>> {
    Box::pin(async move {
        page.eval("cancelModifier='Shift'").await.unwrap();
        page.modifier_input(&[ModifierCommand::Down {
            key: MouseModifier::Shift,
        }])
        .await
        .unwrap();
        page.input(&json!([{"mouse":{"kind":"move","x":40,"y":25}},{"focus":"#q"}]))
            .await
            .unwrap();
        page.modifier_input(&[ModifierCommand::Up {
            key: MouseModifier::Shift,
        }])
        .await
        .unwrap();
        assert_eq!(rows(&mut page).await, control()["canceled"]);
    })
}

#[tokio::test(flavor = "current_thread")]
async fn modifier_admission_is_atomic_and_failed_operation_restores_prior_holds() {
    let page = open_page().await;
    check_modifier_admission_is_atomic_and_failed_operation_restores_prior_holds(page).await;
}

fn check_modifier_admission_is_atomic_and_failed_operation_restores_prior_holds(
    mut page: PageSession,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()>>> {
    Box::pin(async move {
        let error = page
            .input(&json!([
                {"modifier":{"kind":"down","key":"Shift"}},
                {"modifier":{"kind":"down","key":"CapsLock"}}
            ]))
            .await
            .unwrap_err();
        assert!(error.contains("modifier"), "{error}");
        assert_eq!(rows(&mut page).await, json!([]));
        page.modifier_input(&[ModifierCommand::Down {
            key: MouseModifier::Shift,
        }])
        .await
        .unwrap();
        let error = page
            .input(&json!([
                {"modifier":{"kind":"up","key":"Shift"}},
                {"modifier":{"kind":"down","key":"Control"}},
                {"focus":"#missing"}
            ]))
            .await
            .unwrap_err();
        assert!(error.contains("missing"), "{error}");
        page.eval("modifierRows=[]").await.unwrap();
        page.input(&json!([{"mouse":{"kind":"move","x":45,"y":25}}]))
            .await
            .unwrap();
        let rows = rows(&mut page).await;
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(rows[0]["shift"], true);
        assert_eq!(rows[0]["control"], false);
    })
}

#[tokio::test(flavor = "current_thread")]
async fn timed_out_modifier_operation_has_no_late_events_or_stuck_owned_keys() {
    let page = open_page().await;
    check_timed_out_modifier_operation_has_no_late_events_or_stuck_owned_keys(page).await;
}

fn check_timed_out_modifier_operation_has_no_late_events_or_stuck_owned_keys(
    mut page: PageSession,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()>>> {
    Box::pin(async move {
        page.modifier_input(&[ModifierCommand::Down {
            key: MouseModifier::Shift,
        }])
        .await
        .unwrap();
        page.eval("document.addEventListener('keydown',function block(event){if(event.key==='Alt'){document.removeEventListener('keydown',block);while(true){}}})").await.unwrap();
        page.set_execution_budget_for_testing(100);
        assert!(page
            .input(&json!([
                {"modifier":{"kind":"down","key":"Alt"}},
                {"modifier":{"kind":"down","key":"Meta"}}
            ]))
            .await
            .is_err());
        page.set_execution_budget_for_testing(60_000);
        let stopped_rows = rows(&mut page).await;
        assert!(
            !stopped_rows
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["key"] == "Meta"),
            "late modifier event: {stopped_rows}"
        );
        page.eval("modifierRows=[]").await.unwrap();
        page.input(&json!([{"wait":200},{"mouse":{"kind":"move","x":45,"y":25}}]))
            .await
            .unwrap();
        let rows = rows(&mut page).await;
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(
            (
                rows[0]["shift"].clone(),
                rows[0]["alt"].clone(),
                rows[0]["meta"].clone()
            ),
            (json!(true), json!(false), json!(false))
        );
    })
}

#[tokio::test(flavor = "current_thread")]
async fn modifiers_share_page_frames_but_not_other_pages_or_guest_prototypes() {
    let page=PageSession::open("<style>body{margin:0}iframe{position:absolute;left:40px;top:60px;border:0;width:100px;height:100px}</style><button id=t>root</button><iframe srcdoc='<style>body{margin:0}button{width:50px;height:50px}</style><button id=q>child</button>'></iframe>","https://input.test/","","",60000).await.unwrap();
    let page =
        check_modifiers_share_page_frames_but_not_other_pages_or_guest_prototypes(page).await;
    let mut other = open_page().await;
    other
        .input(&json!([{"mouse":{"kind":"move","x":45,"y":25}}]))
        .await
        .unwrap();
    let other_rows = rows(&mut other).await;
    assert_eq!(other_rows[0]["shift"], false);
    assert_eq!(other_rows[0]["control"], false);
    drop(page);
}

fn check_modifiers_share_page_frames_but_not_other_pages_or_guest_prototypes(
    mut page: PageSession,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = PageSession>>> {
    Box::pin(async move {
        let root = page.auxiliary_root_id().unwrap();
        let handles = page.documents(root).unwrap();
        let frame = &handles[1];
        page.eval("globalThis.KeyboardEvent=function(){throw Error('replaced')};Object.defineProperty(Object.prototype,'keyboardModifiers',{get(){throw Error('guest state')},set(){throw Error('guest state')},configurable:true});const child=document.querySelector('iframe').contentWindow;child.seen=[];child.document.addEventListener('mousemove',e=>child.seen.push([e.shiftKey,e.ctrlKey,e.isTrusted]));").await.unwrap();
        page.modifier_input(&[ModifierCommand::Down {
            key: MouseModifier::Shift,
        }])
        .await
        .unwrap();
        page.input_in_document(
            frame,
            &json!([{"mouse":{"kind":"move","x":45.25,"y":65.75}}]),
        )
        .await
        .unwrap();
        page.modifier_input_in_document(
            frame,
            &[ModifierCommand::Up {
                key: MouseModifier::Shift,
            }],
        )
        .await
        .unwrap();
        page.input_in_document(
            frame,
            &json!([{"mouse":{"kind":"move","x":46.25,"y":65.75}}]),
        )
        .await
        .unwrap();
        assert_eq!(page.eval("globalThis.__RESULT=JSON.stringify(document.querySelector('iframe').contentWindow.seen)").await.unwrap(), "[[true,false,true],[false,false,true]]");
        page.modifier_input(&[ModifierCommand::Down {
            key: MouseModifier::Control,
        }])
        .await
        .unwrap();
        page
    })
}

#[tokio::test(flavor = "current_thread")]
async fn held_modifier_keys_do_not_grant_user_activation() {
    let page = open_page().await;
    check_held_modifier_keys_do_not_grant_user_activation(page).await;
}

fn check_held_modifier_keys_do_not_grant_user_activation(
    mut page: PageSession,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()>>> {
    Box::pin(async move {
        assert_eq!(
            page.eval_json_expression(
                "[navigator.userActivation.isActive,navigator.userActivation.hasBeenActive]"
            )
            .await
            .unwrap(),
            "[false,false]"
        );
        for key in [
            MouseModifier::Alt,
            MouseModifier::Control,
            MouseModifier::Meta,
            MouseModifier::Shift,
        ] {
            page.modifier_input(&[ModifierCommand::Down { key }, ModifierCommand::Up { key }])
                .await
                .unwrap();
            assert_eq!(
                page.eval_json_expression(
                    "[navigator.userActivation.isActive,navigator.userActivation.hasBeenActive]"
                )
                .await
                .unwrap(),
                "[false,false]"
            );
        }
        page.input(&json!([{"press":"Enter"}])).await.unwrap();
        assert_eq!(
            page.eval_json_expression("navigator.userActivation.hasBeenActive")
                .await
                .unwrap(),
            "true"
        );
    })
}

#[tokio::test(flavor = "current_thread")]
async fn main_document_navigation_retires_holds_and_stale_modifier_handles() {
    let mut page = open_page().await;
    let root = page.auxiliary_root_id().unwrap();
    let old = page.documents(root).unwrap().remove(0);
    page.modifier_input(&[ModifierCommand::Down {
        key: MouseModifier::Shift,
    }])
    .await
    .unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/new", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(10)))
            .unwrap();
        let mut bytes = [0; 4096];
        let size = stream.read(&mut bytes).unwrap();
        assert!(std::str::from_utf8(&bytes[..size])
            .unwrap()
            .starts_with("GET /new HTTP/1.1"));
        let body = "<!doctype html><body style='margin:0'><button id=t style='width:100px;height:100px'>replacement</button>";
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
    });
    page.navigate_target(root, &url, "push").await.unwrap();
    server.join().unwrap();
    assert!(page
        .modifier_input_in_document(
            &old,
            &[ModifierCommand::Down {
                key: MouseModifier::Control
            }]
        )
        .await
        .is_err());
    page.eval(PROBE).await.unwrap();
    page.input(&json!([{"mouse":{"kind":"move","x":25,"y":25}}]))
        .await
        .unwrap();
    let observed = rows(&mut page).await;
    assert_eq!(observed.as_array().unwrap().len(), 1);
    assert_eq!(observed[0]["shift"], false);
    assert_eq!(observed[0]["control"], false);
}
