//! Child history controls retain native request provenance and exact owners.
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use turbo_surf_mcp::{call_tool, Session};

async fn call(session: &mut Session, name: &str, args: Value) -> Value {
    call_tool(session, name, &args)
        .await
        .unwrap_or_else(|error| panic!("{name} failed: {error}; args={args}"))
}

async fn read_request(socket: &mut tokio::net::TcpStream) -> String {
    let mut request = Vec::new();
    loop {
        let mut bytes = [0; 4096];
        let count = socket.read(&mut bytes).await.unwrap();
        assert!(count > 0, "incomplete request");
        request.extend_from_slice(&bytes[..count]);
        assert!(request.len() < 65536, "bounded fixture request");
        if let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
            let headers = String::from_utf8_lossy(&request[..end]);
            let length = headers
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                .map_or(0, |(_, value)| value.trim().parse::<usize>().unwrap());
            if request.len() >= end + 4 + length {
                return String::from_utf8(request).unwrap();
            }
        }
    }
}

fn children(snapshot: &Value) -> Vec<Value> {
    snapshot["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|frame| frame["main"] == false)
        .cloned()
        .collect()
}

#[tokio::test]
async fn frame_reload_repeats_the_committed_post_once_without_touching_same_url_peer() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/same", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let mut requests = Vec::new();
        let mut posts = 0;
        for _ in 0..6 {
            let (mut socket, _) =
                tokio::time::timeout(std::time::Duration::from_secs(10), listener.accept())
                    .await
                    .unwrap()
                    .unwrap();
            let request = read_request(&mut socket).await;
            let body = if request.starts_with("POST ") {
                posts += 1;
                format!("<p id=receipt>post-{posts}</p><script>window.boots=(window.boots||0)+1</script>")
            } else if request.starts_with("GET /later ") {
                "<p id=receipt>later</p><script>window.boots=(window.boots||0)+1</script>".into()
            } else {
                "<p>initial</p><form method=post action=/same><input name=k value=chosen><button id=send>send</button></form><script>window.boots=(window.boots||0)+1</script>".into()
            };
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            requests.push(request);
        }
        requests
    });
    let mut session = Session::new();
    let opened=call(&mut session,"create_page",json!({"url":url,"html":format!("<p id=root>root</p><iframe src='{url}'></iframe><iframe src='{url}'></iframe><script>window.rootOwned=41</script>")})).await;
    let frames = children(&opened);
    assert_eq!(frames.len(), 2);
    let peer = frames[1].clone();
    call(&mut session,"evaluate",json!({"script":"document.querySelector('iframe').addEventListener('load',()=>document.body.dataset.childLoaded='yes');true"})).await;
    call(
        &mut session,
        "click",
        json!({"frame":frames[0]["id"],"selector":"#send"}),
    )
    .await;
    call(
        &mut session,
        "wait_for_selector",
        json!({"selector":"body[data-child-loaded=yes]","timeout_ms":2000}),
    )
    .await;
    let listed = call(&mut session, "list_targets", json!({})).await;
    let posted = children(&listed)
        .into_iter()
        .find(|frame| frame["id"] != peer["id"])
        .unwrap();
    assert_eq!(
        call(
            &mut session,
            "text_content",
            json!({"frame":posted["id"],"selector":"#receipt"})
        )
        .await,
        "post-1"
    );
    let reloaded=call(&mut session,"reload",json!({"target":opened["target"],"frame":posted["id"],"document_generation":posted["document_generation"]})).await;
    assert_eq!(reloaded["target"], opened["target"]);
    assert_ne!(reloaded["frame"], posted["id"]);
    assert_eq!(reloaded["url"], url);
    assert_eq!(
        call(
            &mut session,
            "text_content",
            json!({"frame":reloaded["frame"],"selector":"#receipt"})
        )
        .await,
        "post-2"
    );
    assert_eq!(
        call(
            &mut session,
            "evaluate",
            json!({"frame":reloaded["frame"],"script":"boots"})
        )
        .await,
        1
    );
    assert!(call_tool(
        &mut session,
        "evaluate",
        &json!({"frame":posted["id"],"script":"1"})
    )
    .await
    .is_err());
    assert_eq!(call(&mut session,"evaluate",json!({"frame":peer["id"],"document_generation":peer["document_generation"],"script":"({text:document.querySelector('p').textContent,boots})"})).await,json!({"text":"initial","boots":1}));
    assert_eq!(call(&mut session,"evaluate",json!({"document_generation":opened["document_generation"],"script":"({text:document.querySelector('#root').textContent,rootOwned})"})).await,json!({"text":"root","rootOwned":41}));
    let later = call(
        &mut session,
        "goto",
        json!({"frame":reloaded["frame"],"url":url.replace("/same","/later")}),
    )
    .await;
    assert_eq!(
        call(
            &mut session,
            "text_content",
            json!({"frame":later["frame"],"selector":"#receipt"})
        )
        .await,
        "later"
    );
    let restored = call(&mut session, "go_back", json!({"frame":later["frame"]})).await;
    assert_eq!(restored["url"], url);
    assert_ne!(restored["frame"], reloaded["frame"]);
    assert_eq!(
        call(
            &mut session,
            "text_content",
            json!({"frame":restored["frame"],"selector":"#receipt"})
        )
        .await,
        "post-2"
    );
    let repeated = call(&mut session, "reload", json!({"frame":restored["frame"]})).await;
    assert_eq!(
        call(
            &mut session,
            "text_content",
            json!({"frame":repeated["frame"],"selector":"#receipt"})
        )
        .await,
        "post-3"
    );
    let forwarded = call(
        &mut session,
        "go_forward",
        json!({"frame":repeated["frame"]}),
    )
    .await;
    assert_eq!(
        call(
            &mut session,
            "text_content",
            json!({"frame":forwarded["frame"],"selector":"#receipt"})
        )
        .await,
        "later"
    );
    assert!(call_tool(
        &mut session,
        "go_forward",
        &json!({"frame":forwarded["frame"]})
    )
    .await
    .is_err());
    assert_eq!(call(&mut session,"evaluate",json!({"frame":peer["id"],"document_generation":peer["document_generation"],"script":"({text:document.querySelector('p').textContent,boots})"})).await,json!({"text":"initial","boots":1}));
    let requests = tokio::time::timeout(std::time::Duration::from_secs(2), server)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.starts_with("GET /same "))
            .count(),
        2
    );
    let posts = requests
        .iter()
        .filter(|request| request.starts_with("POST /same "))
        .collect::<Vec<_>>();
    assert_eq!(posts.len(), 3);
    for request in posts {
        assert_eq!(request.split_once("\r\n\r\n").unwrap().1, "k=chosen");
        assert!(request
            .to_ascii_lowercase()
            .contains("content-type: application/x-www-form-urlencoded"));
    }
}

#[tokio::test]
async fn frame_reload_uses_the_final_get_after_post_redirect() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/form", listener.local_addr().unwrap());
    let final_url = url.replace("/form", "/final");
    let server = tokio::spawn(async move {
        let mut requests = Vec::new();
        for index in 0..4 {
            let (mut socket, _) =
                tokio::time::timeout(std::time::Duration::from_secs(10), listener.accept())
                    .await
                    .unwrap()
                    .unwrap();
            let request = read_request(&mut socket).await;
            let response = match index {
                0 => {
                    assert!(request.starts_with("GET /form "));
                    let body = "<form method=post action=/submit><input name=k value=chosen><button id=send>send</button></form>";
                    format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                }
                1 => {
                    assert!(request.starts_with("POST /submit "));
                    assert_eq!(request.split_once("\r\n\r\n").unwrap().1, "k=chosen");
                    "HTTP/1.1 303 See Other\r\nLocation: /final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
                }
                _ => {
                    assert!(request.starts_with("GET /final "));
                    assert_eq!(request.split_once("\r\n\r\n").unwrap().1, "");
                    let body = format!("<p id=receipt>final-{index}</p>");
                    format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                }
            };
            socket.write_all(response.as_bytes()).await.unwrap();
            requests.push(request);
        }
        requests
    });
    let mut session = Session::new();
    let opened = call(
        &mut session,
        "create_page",
        json!({"url":url,"html":format!("<iframe src='{url}'></iframe>")}),
    )
    .await;
    let initial = children(&opened).remove(0);
    call(&mut session, "evaluate", json!({"script":"document.querySelector('iframe').addEventListener('load',()=>document.body.dataset.loaded='yes');true"})).await;
    call(
        &mut session,
        "click",
        json!({"frame":initial["id"],"selector":"#send"}),
    )
    .await;
    call(
        &mut session,
        "wait_for_selector",
        json!({"selector":"body[data-loaded=yes]","timeout_ms":2000}),
    )
    .await;
    let listed = call(&mut session, "list_targets", json!({})).await;
    let posted = children(&listed).remove(0);
    assert_eq!(
        call(
            &mut session,
            "evaluate",
            json!({"frame":posted["id"],"script":"location.href"})
        )
        .await,
        final_url
    );
    assert_eq!(
        call(
            &mut session,
            "text_content",
            json!({"frame":posted["id"],"selector":"#receipt"})
        )
        .await,
        "final-2"
    );
    let reloaded = call(&mut session, "reload", json!({"frame":posted["id"]})).await;
    assert_eq!(reloaded["url"], final_url);
    assert_ne!(reloaded["frame"], posted["id"]);
    assert_eq!(
        call(
            &mut session,
            "text_content",
            json!({"frame":reloaded["frame"],"selector":"#receipt"})
        )
        .await,
        "final-3"
    );
    let requests = tokio::time::timeout(std::time::Duration::from_secs(2), server)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(requests.len(), 4);
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.starts_with("POST "))
            .count(),
        1
    );
}

#[tokio::test]
async fn frame_history_keeps_cloneable_local_state_across_cached_document_traversal() {
    let mut session = Session::new();
    let opened = call(&mut session,"create_page",json!({"url":"https://history.example.test/","html":"<p id=root>root</p><iframe srcdoc='<p id=original>original</p>'></iframe>"})).await;
    let initial = children(&opened).remove(0);
    call(&mut session,"evaluate",json!({"frame":initial["id"],"script":"history.pushState({map:new Map([['key',42]]),bytes:new Uint8Array([0,255]),date:new Date(1234)},''); history.state.uncloneable=()=>1; document.querySelector('p').textContent='mutated'; true"})).await;
    let blank = call(
        &mut session,
        "goto",
        json!({"frame":initial["id"],"url":"about:blank"}),
    )
    .await;
    let restored = call(&mut session, "go_back", json!({"frame":blank["frame"]})).await;
    assert_ne!(restored["frame"], initial["id"]);
    assert_eq!(
        call(
            &mut session,
            "text_content",
            json!({"frame":restored["frame"],"selector":"#original"})
        )
        .await,
        "original"
    );
    let state_script = "({map:history.state.map instanceof Map,value:history.state.map.get('key'),bytes:history.state.bytes instanceof Uint8Array,values:[...history.state.bytes],date:history.state.date.getTime(),extra:typeof history.state.uncloneable})";
    let expected = json!({"map":true,"value":42,"bytes":true,"values":[0,255],"date":1234,"extra":"undefined"});
    assert_eq!(
        call(
            &mut session,
            "evaluate",
            json!({"frame":restored["frame"],"script":state_script})
        )
        .await,
        expected
    );
    let local_back = call(&mut session, "go_back", json!({"frame":restored["frame"]})).await;
    assert_eq!(local_back["frame"], restored["frame"]);
    assert_eq!(
        local_back["document_generation"],
        restored["document_generation"]
    );
    assert_eq!(
        call(
            &mut session,
            "evaluate",
            json!({"frame":local_back["frame"],"script":"history.state === null"})
        )
        .await,
        true
    );
    let local_forward = call(
        &mut session,
        "go_forward",
        json!({"frame":local_back["frame"]}),
    )
    .await;
    assert_eq!(local_forward["frame"], restored["frame"]);
    assert_eq!(
        call(
            &mut session,
            "evaluate",
            json!({"frame":local_forward["frame"],"script":state_script})
        )
        .await,
        expected
    );
    let physical_forward = call(
        &mut session,
        "go_forward",
        json!({"frame":local_forward["frame"]}),
    )
    .await;
    assert_ne!(physical_forward["frame"], local_forward["frame"]);
    assert_eq!(physical_forward["url"], "about:blank");
    assert_eq!(
        call(&mut session, "text_content", json!({"selector":"#root"})).await,
        "root"
    );
}

#[tokio::test]
async fn frame_reload_uses_entry_request_provenance_after_state_and_fragment_changes() {
    for (operation, method, path, body, state) in [
        (
            "history.pushState({mark:42},'', '/changed')",
            "GET",
            "/changed",
            "",
            json!({"mark":42}),
        ),
        (
            "history.replaceState({mark:42},'', '/posted')",
            "GET",
            "/posted",
            "",
            json!({"mark":42}),
        ),
        (
            "location.hash='probe'",
            "POST",
            "/posted",
            "k=chosen",
            Value::Null,
        ),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            for index in 0..3 {
                let (mut socket, _) =
                    tokio::time::timeout(std::time::Duration::from_secs(10), listener.accept())
                        .await
                        .unwrap()
                        .unwrap();
                let request = read_request(&mut socket).await;
                if index == 2 {
                    assert!(
                        request.starts_with(&format!("{method} {path} ")),
                        "{request}"
                    );
                    assert_eq!(request.split_once("\r\n\r\n").unwrap().1, body);
                }
                let html = if index == 0 {
                    "<form method=post action=/posted><input name=k value=chosen><button id=send>send</button></form>"
                } else {
                    "<p id=loaded>loaded</p>"
                };
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",html.len()).as_bytes()).await.unwrap();
            }
        });
        let mut session = Session::new();
        let opened = call(
            &mut session,
            "create_page",
            json!({"url":format!("{base}/"),"html":format!("<iframe src='{base}/form'></iframe>")}),
        )
        .await;
        let initial = children(&opened).remove(0);
        call(&mut session,"evaluate",json!({"script":"document.querySelector('iframe').addEventListener('load',()=>document.body.dataset.loaded='yes');true"})).await;
        call(
            &mut session,
            "click",
            json!({"frame":initial["id"],"selector":"#send"}),
        )
        .await;
        call(
            &mut session,
            "wait_for_selector",
            json!({"selector":"body[data-loaded=yes]","timeout_ms":2000}),
        )
        .await;
        let listed = call(&mut session, "list_targets", json!({})).await;
        let posted = children(&listed).remove(0);
        call(
            &mut session,
            "evaluate",
            json!({"frame":posted["id"],"script":format!("{operation}; true")}),
        )
        .await;
        let reloaded = call(&mut session, "reload", json!({"frame":posted["id"]})).await;
        let expected_url = format!(
            "{base}{path}{}",
            if operation.starts_with("location") {
                "#probe"
            } else {
                ""
            }
        );
        assert_eq!(reloaded["url"], expected_url);
        assert_eq!(
            call(
                &mut session,
                "evaluate",
                json!({"frame":reloaded["frame"],"script":"history.state"})
            )
            .await,
            state
        );
        tokio::time::timeout(std::time::Duration::from_secs(2), server)
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn cached_frame_history_cannot_bypass_a_new_parent_frame_src_policy() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/child", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut socket, _) =
            tokio::time::timeout(std::time::Duration::from_secs(10), listener.accept())
                .await
                .unwrap()
                .unwrap();
        assert!(read_request(&mut socket).await.starts_with("GET /child "));
        let html = "<p id=protected>cached response</p>";
        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",html.len()).as_bytes()).await.unwrap();
        listener
    });
    let mut session = Session::new();
    let opened = call(
        &mut session,
        "create_page",
        json!({"url":url,"html":format!("<p id=root>root</p><iframe src='{url}'></iframe>")}),
    )
    .await;
    let original = children(&opened).remove(0);
    let blank = call(
        &mut session,
        "goto",
        json!({"frame":original["id"],"url":"about:blank"}),
    )
    .await;
    let allowed = call(&mut session, "go_back", json!({"frame":blank["frame"]})).await;
    assert_eq!(
        call(
            &mut session,
            "text_content",
            json!({"frame":allowed["frame"],"selector":"#protected"})
        )
        .await,
        "cached response"
    );
    let blank = call(
        &mut session,
        "go_forward",
        json!({"frame":allowed["frame"]}),
    )
    .await;
    call(&mut session,"evaluate",json!({"script":"const policy=document.createElement('meta');policy.httpEquiv='Content-Security-Policy';policy.content=\"frame-src 'none'\";document.head.append(policy);true"})).await;
    assert!(
        call_tool(&mut session, "go_back", &json!({"frame":blank["frame"]}))
            .await
            .is_err()
    );
    assert_eq!(call(&mut session,"evaluate",json!({"frame":blank["frame"],"document_generation":blank["document_generation"],"script":"({url:location.href,protected:!!document.querySelector('#protected')})"})).await,json!({"url":"about:blank","protected":false}));
    assert!(
        call_tool(&mut session, "go_forward", &json!({"frame":blank["frame"]}))
            .await
            .is_err()
    );
    assert_eq!(
        call(&mut session, "text_content", json!({"selector":"#root"})).await,
        "root"
    );
    let listener = server.await.unwrap();
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), listener.accept())
            .await
            .is_err(),
        "cached traversal must not issue an HTTP request"
    );
}
