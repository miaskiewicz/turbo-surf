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
    page.eval("const child=document.querySelector('iframe').contentWindow;child.buttons=[];child.clicks=0;child.document.addEventListener('click',()=>child.clicks++);child.document.querySelector('#q').addEventListener('pointermove',e=>child.buttons.push(e.buttons))").await.unwrap();
    page.input_in_document(&handles[0], &json!([{"down":"#q"}]))
        .await
        .unwrap();
    page.input_in_document(&handles[1], &json!([{"move":{"selector":"#q"}}]))
        .await
        .unwrap();
    assert_eq!(page.eval("globalThis.__RESULT=JSON.stringify(document.querySelector('iframe').contentWindow.buttons)").await.unwrap(), "[1]");
    page.input_in_document(
        &handles[1],
        &json!([{"up":"#q"},{"move":{"selector":"#q"}}]),
    )
    .await
    .unwrap();
    assert_eq!(page.eval("globalThis.__RESULT=JSON.stringify([document.querySelector('iframe').contentWindow.buttons,document.querySelector('iframe').contentWindow.clicks])").await.unwrap(), "[[1,0],0]");
    page.input_in_document(&handles[1], &json!([{"click":"#q"}]))
        .await
        .unwrap();
    assert_eq!(
        page.eval(
            "globalThis.__RESULT=String(document.querySelector('iframe').contentWindow.clicks)"
        )
        .await
        .unwrap(),
        "1"
    );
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
    page.eval("globalThis.moves=[];document.addEventListener('pointermove',e=>moves.push([e.clientX,e.clientY,e.movementX,e.movementY]))").await.unwrap();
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
    page.input_in_document(
        &handle,
        &json!([{"mouse":{"kind":"move","x":32.25,"y":28.75,"steps":2}}]),
    )
    .await
    .unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(moves)")
            .await
            .unwrap(),
        "[[22.25,18.75,10,10],[32.25,28.75,10,10]]"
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
    page.eval("document.body.innerHTML='<button id=q>new</button>';globalThis.moves=[];document.addEventListener('pointermove',e=>moves.push([e.clientX,e.clientY,e.movementX,e.movementY]))").await.unwrap();
    let new = page.documents(root).unwrap().remove(0);
    assert_ne!(old.token(), new.token());
    page.input_in_document(
        &new,
        &json!([{"mouse":{"kind":"move","x":23.25,"y":24.75,"steps":2}}]),
    )
    .await
    .unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=JSON.stringify(moves)")
            .await
            .unwrap(),
        "[[13.25,14.75,10,10],[23.25,24.75,10,10]]"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn document_lists_do_not_leak_other_pages_child_realms() {
    let mut page = PageSession::open(
        "<iframe srcdoc='<input id=q>'></iframe>",
        "https://same.test/",
        "",
        "",
        60000,
    )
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
        "document.body.innerHTML=\"<iframe srcdoc='<input id=q>'></iframe>\";void 0",
        false,
        false,
    )
    .await
    .unwrap();
    let first = page.documents(root).unwrap();
    let second = page.documents(peer).unwrap();
    assert_eq!(first.len(), 2);
    assert_eq!(second.len(), 2);
    assert!(first.iter().all(|handle| handle.page_id() == root));
    assert!(second.iter().all(|handle| handle.page_id() == peer));
    assert!(first
        .iter()
        .all(|left| second.iter().all(|right| left.token() != right.token())));
    page.input_in_document(&second[1], &json!([{"focus":"#q"},{"type":"peer"}]))
        .await
        .unwrap();
    assert_eq!(page.eval("globalThis.__RESULT=document.querySelector('iframe').contentDocument.querySelector('#q').value").await.unwrap(),"");
    assert_eq!(
        page.eval_target_expression(
            peer,
            "document.querySelector('iframe').contentDocument.querySelector('#q').value",
            false,
            false
        )
        .await
        .unwrap(),
        "peer"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn popup_form_input_commits_its_post_response_once_without_root_navigation() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(10)))
            .unwrap();
        let mut bytes = Vec::new();
        let end = loop {
            if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
                break end + 4;
            }
            let mut chunk = [0; 1024];
            let count = stream.read(&mut chunk).unwrap();
            assert_ne!(count, 0);
            bytes.extend_from_slice(&chunk[..count]);
            assert!(bytes.len() < 65536);
        };
        let head = String::from_utf8(bytes[..end].to_vec()).unwrap();
        assert!(head.starts_with("POST /submit HTTP/1.1"));
        let length = head
            .lines()
            .find_map(|line| {
                line.to_ascii_lowercase()
                    .strip_prefix("content-length:")
                    .map(|value| value.trim().parse::<usize>().unwrap())
            })
            .unwrap();
        while bytes.len() < end + length {
            let mut chunk = [0; 1024];
            let count = stream.read(&mut chunk).unwrap();
            assert_ne!(count, 0);
            bytes.extend_from_slice(&chunk[..count]);
        }
        assert_eq!(&bytes[end..end + length], b"q=owned");
        let body = "<!doctype html><h1 id=result>saved response</h1>";
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
    });
    let root_url = format!("{origin}/root");
    let mut page = PageSession::open("<h1>root stays</h1>", &root_url, "", "", 60000)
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
    let html=format!("<form method=post action='{origin}/submit'><input id=q name=q><button>send</button></form>");
    page.eval_target_expression(
        peer,
        &format!(
            "document.body.innerHTML={};void 0",
            serde_json::to_string(&html).unwrap()
        ),
        false,
        false,
    )
    .await
    .unwrap();
    let document = page.documents(peer).unwrap().remove(0);
    page.input_in_document(
        &document,
        &json!([{"focus":"#q"},{"type":"owned"},{"press":"Enter"}]),
    )
    .await
    .unwrap();
    server.join().unwrap();
    assert!(page
        .serialize_target(peer)
        .unwrap()
        .contains("saved response"));
    assert_eq!(
        page.eval_target_expression(root, "location.href", false, false)
            .await
            .unwrap(),
        root_url
    );
    assert!(page.serialize_target(root).unwrap().contains("root stays"));
    assert!(page.input_in_document(&document, &json!([])).await.is_err());
}

#[tokio::test(flavor = "current_thread")]
async fn failed_owned_navigation_is_reported_without_replacing_the_live_document() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(10)))
            .unwrap();
        let mut bytes = [0; 4096];
        let count = stream.read(&mut bytes).unwrap();
        assert!(std::str::from_utf8(&bytes[..count])
            .unwrap()
            .starts_with("POST /fail HTTP/1.1"));
        stream.write_all(b"invalid HTTP response\r\n\r\n").unwrap();
    });
    let mut page=PageSession::open(&format!("<form method=post action='{origin}/fail'><input id=q name=q value=keep><button>send</button></form><script>globalThis.kept={{value:7}}</script>"),&format!("{origin}/root"),"","",60000).await.unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let document = page.documents(root).unwrap().remove(0);
    let error = page
        .input_in_document(&document, &json!([{"focus":"#q"},{"press":"Enter"}]))
        .await
        .unwrap_err();
    server.join().unwrap();
    assert!(!error.is_empty());
    assert!(!error.contains("budget"), "{error}");
    assert_eq!(page.eval("globalThis.__RESULT=JSON.stringify([kept.value,document.querySelector('#q').value,location.pathname])").await.unwrap(),"[7,\"keep\",\"/root\"]");
    page.input_in_document(&document, &json!([{"focus":"#q"},{"type":"!"}]))
        .await
        .unwrap();
    assert!(page
        .eval("globalThis.__RESULT=document.querySelector('#q').value")
        .await
        .unwrap()
        .contains('!'));
}

#[tokio::test(flavor = "current_thread")]
async fn child_input_activates_its_page_without_activating_a_peer_page() {
    let mut page = PageSession::open(
        "<iframe srcdoc='<button id=q>child</button>'></iframe>",
        "https://input.test/",
        "",
        "",
        60000,
    )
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
    let frame = page.documents(root).unwrap().remove(1);
    let peer_document = page.documents(peer).unwrap().remove(0);
    page.input_in_document(&frame, &json!([{"click":"#q"}]))
        .await
        .unwrap();
    assert_eq!(
        page.read_in_document(&frame, "return navigator.userActivation.hasBeenActive;")
            .unwrap(),
        "true"
    );
    assert_eq!(
        page.eval("globalThis.__RESULT=String(navigator.userActivation.hasBeenActive)")
            .await
            .unwrap(),
        "true"
    );
    assert_eq!(
        page.read_in_document(
            &peer_document,
            "return navigator.userActivation.hasBeenActive;"
        )
        .unwrap(),
        "false"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn document_open_keeps_the_same_physical_document_handle() {
    let mut page = PageSession::open("<input id=old>", "https://input.test/", "", "", 60000)
        .await
        .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let old = page.documents(root).unwrap().remove(0);
    page.eval_expression(
        "document.open();document.write('<input id=new>');document.close();void 0",
    )
    .await
    .unwrap();
    let current = page.documents(root).unwrap().remove(0);
    assert_eq!(old.generation(), current.generation());
    assert_eq!(old.token(), current.token());
    page.input_in_document(&old, &json!([{"focus":"#new"},{"type":"live"}]))
        .await
        .unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=document.querySelector('#new').value")
            .await
            .unwrap(),
        "live"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn reinserting_the_same_frame_node_does_not_revive_its_old_input_handle() {
    let mut page = PageSession::open(
        "<iframe srcdoc='<input id=q>'></iframe>",
        "https://same.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let old = page.documents(root).unwrap().remove(1);
    page.input_in_document(&old, &json!([{"focus":"#q"},{"type":"old"}]))
        .await
        .unwrap();
    page.eval(
        "const frame=document.querySelector('iframe');frame.remove();document.body.append(frame)",
    )
    .await
    .unwrap();
    let documents = page.documents(root).unwrap();
    assert_eq!(documents.len(), 2);
    let current = &documents[1];
    assert_eq!(old.parent_token(), current.parent_token());
    assert_ne!(old.token(), current.token());
    assert_ne!(old.generation(), current.generation());
    assert!(page
        .input_in_document(&old, &json!([{"focus":"#q"},{"type":"wrong"}]))
        .await
        .is_err());
    assert_eq!(
        page.read_in_document(current, "return document.querySelector('#q').value;")
            .unwrap(),
        "\"\""
    );
    page.input_in_document(current, &json!([{"focus":"#q"},{"type":"new"}]))
        .await
        .unwrap();
    assert_eq!(
        page.read_in_document(current, "return document.querySelector('#q').value;")
            .unwrap(),
        r#""new""#
    );
}
