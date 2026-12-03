use serde_json::json;
use turbo_surf_render::PageSession;

#[tokio::test(flavor = "current_thread")]
async fn document_handles_reject_foreign_sessions_before_input() {
    let mut first = PageSession::open("<input id=q>", "https://same.test/", "", "", 60000)
        .await
        .unwrap();
    let mut second = PageSession::open("<input id=q>", "https://same.test/", "", "", 60000)
        .await
        .unwrap();
    let target = first.auxiliary_root_id().unwrap();
    let handle = first.documents(target).unwrap().remove(0);
    assert!(handle.is_main_frame());
    assert!(second
        .input_in_document(&handle, &json!([{"focus":"#q"},{"type":"bad"}]))
        .await
        .is_err());
    first
        .input_in_document(&handle, &json!([{"focus":"#q"},{"type":"good"}]))
        .await
        .unwrap();
    assert_eq!(
        first
            .eval("globalThis.__RESULT=document.querySelector('#q').value")
            .await
            .unwrap(),
        "good"
    );
    assert_eq!(
        second
            .eval("globalThis.__RESULT=document.querySelector('#q').value")
            .await
            .unwrap(),
        ""
    );
}

#[tokio::test(flavor = "current_thread")]
async fn frame_handles_route_to_the_actual_document_and_reject_detachment() {
    let mut page = PageSession::open("<input id=q><iframe srcdoc='<input id=q>'></iframe><iframe srcdoc='<input id=q>'></iframe>", "https://same.test/", "", "", 60000).await.unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let handles = page.documents(root).unwrap();
    assert_eq!(handles.len(), 3);
    assert_ne!(handles[1].token(), handles[2].token());
    assert_ne!(handles[1].generation(), handles[2].generation());
    page.input_in_document(&handles[1], &json!([{"focus":"#q"},{"type":"child"}]))
        .await
        .unwrap();
    assert_eq!(page.eval("globalThis.__RESULT=JSON.stringify([document.querySelector('#q').value,...Array.from(document.querySelectorAll('iframe'),f=>f.contentDocument.querySelector('#q').value)])").await.unwrap(), r#"["","child",""]"#);
    page.eval("document.querySelector('iframe').remove()")
        .await
        .unwrap();
    assert!(page
        .input_in_document(&handles[1], &json!([{"focus":"#q"}]))
        .await
        .is_err());
    assert_eq!(page.documents(root).unwrap().len(), 2);
    page.close_target(root).unwrap();
    assert!(page
        .input_in_document(&handles[0], &json!([]))
        .await
        .is_err());
}

#[tokio::test(flavor = "current_thread")]
async fn held_mouse_button_belongs_to_the_page_across_frames() {
    let mut page = PageSession::open(
        "<button id=q>root</button><iframe srcdoc='<button id=q>child</button>'></iframe>",
        "https://same.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let handles = page.documents(root).unwrap();
    page.eval("const child=document.querySelector('iframe').contentWindow;child.buttons=[];child.document.querySelector('#q').addEventListener('pointermove',e=>child.buttons.push(e.buttons))").await.unwrap();
    page.input_in_document(&handles[0], &json!([{"down":"#q"}]))
        .await
        .unwrap();
    page.input_in_document(&handles[1], &json!([{"move":{"selector":"#q"}}]))
        .await
        .unwrap();
    assert_eq!(page.eval("globalThis.__RESULT=JSON.stringify(document.querySelector('iframe').contentWindow.buttons)").await.unwrap(), "[1]");
}

#[tokio::test(flavor = "current_thread")]
async fn popup_input_survives_closed_opener() {
    let mut page = PageSession::open("<input id=q>", "https://same.test/", "", "", 60000)
        .await
        .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    page.eval_expression("window.open('about:blank','peer');void 0")
        .await
        .unwrap();
    let peer = page
        .auxiliary_event_log()
        .pages()
        .into_iter()
        .find(|entry| entry.source_page.as_deref() == Some(&root.to_string()))
        .unwrap()
        .target
        .parse()
        .unwrap();
    page.eval_target_expression(
        peer,
        "document.body.innerHTML='<input id=q>';void 0",
        false,
        false,
    )
    .await
    .unwrap();
    let handle = page.documents(peer).unwrap().remove(0);
    page.close_target(root).unwrap();
    page.input_in_document(&handle, &json!([{"focus":"#q"},{"type":"alive"}]))
        .await
        .unwrap();
    assert_eq!(
        page.eval_target_expression(peer, "document.querySelector('#q').value", false, false)
            .await
            .unwrap(),
        "alive"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn cursor_initialization_preserves_fractions_without_events() {
    let mut page = PageSession::open(
        "<button id=q>move</button>",
        "https://same.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    page.eval("globalThis.moves=[];document.querySelector('#q').addEventListener('pointermove',e=>moves.push([e.clientX-e.movementX,e.clientY-e.movementY]))").await.unwrap();
    for (x, y) in [
        (f64::NAN, 0.0),
        (0.0, f64::INFINITY),
        (-1.0, 0.0),
        (0.0, -1.0),
    ] {
        assert!(page.initialize_cursor(root, x, y).is_err());
    }
    page.initialize_cursor(root, 12.25, 8.75).unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(moves)")
            .await
            .unwrap(),
        "[]"
    );
    let handle = page.documents(root).unwrap().remove(0);
    page.input_in_document(&handle, &json!([{"move":{"selector":"#q"}}]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(moves)")
            .await
            .unwrap(),
        "[[12.25,8.75]]"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn cursor_survives_navigation_but_old_document_handle_does_not() {
    let mut page = PageSession::open(
        "<button id=q>old</button>",
        "https://same.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let old = page.documents(root).unwrap().remove(0);
    page.initialize_cursor(root, 3.25, 4.75).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/new", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(10)))
            .unwrap();
        let mut bytes = [0; 4096];
        let read = stream.read(&mut bytes).unwrap();
        assert!(std::str::from_utf8(&bytes[..read])
            .unwrap()
            .starts_with("GET /new HTTP/1.1"));
        let body = "<!doctype html><body>replacement</body>";
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
    });
    page.navigate_target(root, &url, "push").await.unwrap();
    server.join().unwrap();
    assert!(page.input_in_document(&old, &json!([])).await.is_err());
    page.eval("document.body.innerHTML='<button id=q>new</button>';globalThis.moves=[];document.querySelector('#q').addEventListener('pointermove',e=>moves.push([e.clientX-e.movementX,e.clientY-e.movementY]))").await.unwrap();
    let new = page.documents(root).unwrap().remove(0);
    assert_ne!(old.token(), new.token());
    page.input_in_document(&new, &json!([{"move":{"selector":"#q"}}]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(moves)")
            .await
            .unwrap(),
        "[[3.25,4.75]]"
    );
}
