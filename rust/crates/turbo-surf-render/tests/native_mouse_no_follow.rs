//! Dispatch-only native mouse timing (#576): a navigation-causing click returns after
//! the trusted events dispatch and leaves the admitted navigation for the background
//! actor loop to drain, while the follow-navigation default and a plain no-nav click are
//! both preserved.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};
use turbo_surf_render::{MouseButton, MouseCommand, PageSession};

fn serve_destination(listener: TcpListener) -> std::thread::JoinHandle<u32> {
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(
                Instant::now() < deadline,
                "native navigation was not admitted"
            );
            let Ok((mut stream, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut buffer = [0; 4096];
            let size = stream.read(&mut buffer).unwrap();
            let wire = String::from_utf8_lossy(&buffer[..size]);
            assert!(wire.starts_with("POST /result HTTP/1.1\r\n"), "{wire}");
            let body = "<p id='done'>destination</p>";
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            stream.flush().unwrap();
            return 1;
        }
    })
}

#[tokio::test(flavor = "current_thread")]
async fn no_follow_mouse_click_returns_before_commit_and_the_actor_loop_drains_navigation() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = serve_destination(listener);
    let mut page = PageSession::open(
        "<form method=post action='/result'><input name=q value=once><button style='position:absolute;left:10px;top:10px;width:120px;height:40px'>go</button></form>",
        &origin,
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    let target = page.auxiliary_root_id().unwrap();
    let document = page.documents(target).unwrap().remove(0);

    // Dispatch-only: the click submits the form (admitting a navigation) and returns
    // without following it to commit.
    page.mouse_input_in_document_no_follow(
        &document,
        &[MouseCommand::Click {
            x: 60.0,
            y: 30.0,
            button: MouseButton::Left,
            click_count: 1,
            delay_ms: 0,
            steps: 1,
            modifiers: None,
        }],
    )
    .await
    .unwrap();

    // The navigation is admitted but not yet started or committed: a dispatch-only click
    // never follows it, so the live document is unchanged and nothing has reached the
    // server (the admitted form only starts when the actor loop admits it below).
    assert_eq!(
        page.read_target_engine(target, "return location.pathname;")
            .unwrap(),
        "\"/\""
    );

    // The background actor loop drains the admitted navigation: the first turn admits
    // the queued form (issuing the request), later turns commit the replacement.
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            page.poll_background_work().await.unwrap();
            if page
                .read_target_engine(target, "return location.pathname;")
                .unwrap()
                == "\"/result\""
            {
                break;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(
        page.read_target_engine(
            target,
            "return document.getElementById('done').textContent;"
        )
        .unwrap(),
        "\"destination\""
    );
    assert_eq!(
        page.read_target_engine(target, "return location.pathname;")
            .unwrap(),
        "\"/result\""
    );
    page.close();
    assert_eq!(server.join().unwrap(), 1, "exactly one admitted request");
}

#[tokio::test(flavor = "current_thread")]
async fn no_follow_mouse_move_without_navigation_dispatches_and_leaves_no_pending_work() {
    let mut page = PageSession::open(
        "<button id=q style='position:absolute;left:10px;top:10px;width:120px;height:40px'>go</button>",
        "https://input.test/",
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    page.eval("globalThis.moved=false;document.addEventListener('mousemove',e=>{globalThis.moved=e.isTrusted;})")
        .await
        .unwrap();
    let target = page.auxiliary_root_id().unwrap();
    let document = page.documents(target).unwrap().remove(0);
    page.mouse_input_in_document_no_follow(
        &document,
        &[MouseCommand::Move {
            x: 60.0,
            y: 30.0,
            steps: 1,
            modifiers: None,
        }],
    )
    .await
    .unwrap();
    assert_eq!(
        page.eval("globalThis.__RESULT=globalThis.moved")
            .await
            .unwrap(),
        "true"
    );
    assert!(
        !page.has_pending_auxiliary_work(),
        "a plain pointer move admits no navigation"
    );
}
