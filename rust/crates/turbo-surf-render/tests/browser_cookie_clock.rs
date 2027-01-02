//! Browser-issued cookie clocks stay real across native render resource paths.
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use turbo_surf_core::cookies::CookieJar;
use turbo_surf_render::PageSession;

fn epoch_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
        * 1000.0
}

#[derive(Clone)]
struct Hit {
    target: String,
    headers: String,
}

struct Server {
    base: String,
    hits: Arc<Mutex<Vec<Hit>>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn response(target: &str) -> Vec<u8> {
    let (mime, name, body) = match target {
        "/fetch" => ("text/plain", "fetch_earned", b"fetched".as_slice()),
        "/xhr" => ("text/plain", "xhr_earned", b"loaded".as_slice()),
        "/script.js" => (
            "text/javascript",
            "script_earned",
            b"globalThis.scriptRan=(globalThis.scriptRan||0)+1;".as_slice(),
        ),
        "/image.png" => (
            "image/png",
            "image_earned",
            include_bytes!("../../turbo-surf-page/src/favicon-fixture.png").as_slice(),
        ),
        _ => ("text/plain", "other_earned", b"other".as_slice()),
    };
    let mut response = format!("HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nSet-Cookie: {name}=yes; Max-Age=60; HttpOnly; Path=/\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
    response.extend_from_slice(body);
    response
}

async fn server() -> Server {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let hits = Arc::new(Mutex::new(Vec::new()));
    let observed = hits.clone();
    let task = tokio::spawn(async move {
        let mut children = tokio::task::JoinSet::new();
        while let Ok((mut socket, _)) = listener.accept().await {
            let observed = observed.clone();
            children.spawn(async move {
                let mut request = Vec::new();
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    let mut chunk = [0; 2048];
                    let read = socket.read(&mut chunk).await.unwrap_or(0);
                    if read == 0 {
                        return;
                    }
                    assert!(request.len() + read <= 32768);
                    request.extend_from_slice(&chunk[..read]);
                }
                let headers = String::from_utf8(request).unwrap();
                let target = headers.split_whitespace().nth(1).unwrap().to_owned();
                observed.lock().unwrap().push(Hit {
                    target: target.clone(),
                    headers,
                });
                socket.write_all(&response(&target)).await.unwrap();
            });
        }
    });
    Server { base, hits, task }
}

#[tokio::test(flavor = "current_thread")]
async fn fetch_xhr_script_and_image_use_absolute_cookie_time_and_real_max_age() {
    let server = server().await;
    let before = epoch_ms();
    let mut cookies = CookieJar::new();
    cookies.set_from_response(
        &server.base,
        &["expired=never; Max-Age=1; Path=/".into()],
        before - 5000.0,
    );
    cookies.set_from_response(
        &server.base,
        &["live=send; Max-Age=120; Path=/".into()],
        before,
    );
    let mut page = PageSession::open(
        "<html><body></body></html>",
        &format!("{}/", server.base),
        &cookies.storage_state(),
        "",
        30_000,
    )
    .await
    .unwrap();
    let result: Value = serde_json::from_str(&page.eval_json_expression(r#"(async()=>{
        const fetchText=await (await fetch('/fetch')).text();
        const xhrText=await new Promise((resolve,reject)=>{
            const xhr=new XMLHttpRequest();xhr.open('GET','/xhr');
            xhr.onload=()=>resolve(xhr.responseText);xhr.onerror=()=>reject(new Error('XHR failed'));xhr.send();
        });
        const image=new Image();
        const imageReady=new Promise((resolve,reject)=>{image.onload=resolve;image.onerror=()=>reject(new Error('Image failed'));});
        document.body.append(image);image.src='/image.png';await imageReady;
        await new Promise((resolve,reject)=>{
            const script=document.createElement('script');script.onload=resolve;
            script.onerror=()=>reject(new Error('Script failed'));script.src='/script.js';document.head.append(script);
        });
        return {fetchText,xhrText,imageWidth:image.naturalWidth,scriptRan:globalThis.scriptRan};
    })()"#).await.unwrap()).unwrap();
    assert_eq!(
        result,
        json!({"fetchText":"fetched","xhrText":"loaded","imageWidth":1,"scriptRan":1})
    );
    let after = epoch_ms();
    let returned = CookieJar::from_storage_state(&page.cookies());
    page.close();
    let hits = server.hits.lock().unwrap();
    for target in ["/fetch", "/xhr", "/image.png", "/script.js"] {
        let matching: Vec<_> = hits.iter().filter(|hit| hit.target == target).collect();
        assert_eq!(matching.len(), 1, "{target}");
        let headers = &matching[0].headers;
        assert!(headers.contains("live=send"), "{target}: {headers}");
        assert!(!headers.contains("expired=never"), "{target}: {headers}");
    }
    assert!(hits
        .iter()
        .find(|hit| hit.target == "/xhr")
        .unwrap()
        .headers
        .contains("fetch_earned=yes"));
    for name in [
        "fetch_earned",
        "xhr_earned",
        "image_earned",
        "script_earned",
    ] {
        let cookie = returned
            .all()
            .into_iter()
            .find(|cookie| cookie.name == name)
            .unwrap();
        assert!(
            cookie.expires_at >= before + 60000.0,
            "{name}: {}",
            cookie.expires_at
        );
        assert!(
            cookie.expires_at <= after + 60000.0,
            "{name}: {}",
            cookie.expires_at
        );
        assert!(cookie.http_only, "{name}");
    }
    assert!(!returned
        .cookie_header(&server.base, after)
        .contains("expired=never"));
}
