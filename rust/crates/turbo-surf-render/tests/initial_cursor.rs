use serde_json::{json, Value};
use turbo_surf_render::{InitialCursorPolicy, PageSession, PageSessionOptions};

async fn open(policy: Option<InitialCursorPolicy>) -> Result<PageSession, String> {
    PageSession::open_with_document_response_and_options(
        "<style>body{margin:0}#q{width:200px;height:200px}</style><div id=q></div><script>globalThis.rows=[];for(const k of ['pointermove','mousemove','pointerover','click'])document.addEventListener(k,e=>rows.push([k,e.clientX,e.clientY,e.movementX,e.movementY,e.target.id]));globalThis.start=[rows.length,navigator.userActivation.isActive,document.activeElement.tagName];</script>",
        "https://input.test/", "", "", 60000, "", Default::default(), &[],
        Default::default(), Default::default(), None,
        PageSessionOptions { viewport: Some([200,200]), initial_cursor: policy, ..Default::default() },
    ).await
}

async fn value(page: &mut PageSession, expression: &str) -> Value {
    serde_json::from_str(&page.eval_json_expression(expression).await.unwrap()).unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn seeded_creation_is_silent_and_first_motion_uses_retained_position() {
    let policy = InitialCursorPolicy::seeded(42, [10.25, 20.5], [90.25, 70.5]).unwrap();
    let [x, y] = policy.resolve([200., 200.]).unwrap();
    let mut page = open(Some(policy)).await.unwrap();
    assert_eq!(value(&mut page, "start").await, json!([0, false, "BODY"]));
    assert_eq!(value(&mut page, "rows").await, json!([]));
    assert_eq!(value(&mut page, "rows").await, json!([]));
    page.input(&json!([{"mouse":{"kind":"move","x":x,"y":y}}]))
        .await
        .unwrap();
    let rows = value(&mut page, "rows").await;
    let moves: Vec<_> = rows
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row[0] == "pointermove")
        .collect();
    assert_eq!(moves.len(), 1);
    assert_eq!(moves[0], &json!(["pointermove", x, y, 0, 0, "q"]));
    page.eval("rows=[]").await.unwrap();
    page.input(&json!([{"mouse":{"kind":"move","x":x+2.75,"y":y-1.25}}]))
        .await
        .unwrap();
    let rows = value(&mut page, "rows").await;
    let movement = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row[0] == "pointermove")
        .unwrap();
    assert_eq!(
        movement[3].as_f64().unwrap(),
        (x + 2.75).floor() - x.floor()
    );
    assert_eq!(
        movement[4].as_f64().unwrap(),
        (y - 1.25).floor() - y.floor()
    );
    assert_eq!(
        value(&mut page, "navigator.userActivation.isActive").await,
        json!(false)
    );
}

#[tokio::test(flavor = "current_thread")]
async fn fixed_new_page_and_invalid_bounds_have_explicit_policy() {
    let mut page = open(Some(InitialCursorPolicy::fixed([12.25, 30.75]).unwrap()))
        .await
        .unwrap();
    page.input(&json!([{"mouse":{"kind":"move","x":14.75,"y":32.25}}]))
        .await
        .unwrap();
    assert_eq!(
        value(&mut page, "rows.find(r=>r[0]==='pointermove')").await,
        json!(["pointermove", 14.75, 32.25, 2, 2, "q"])
    );
    let mut fresh = open(None).await.unwrap();
    fresh
        .input(&json!([{"mouse":{"kind":"move","x":14.75,"y":32.25}}]))
        .await
        .unwrap();
    assert_eq!(
        value(&mut fresh, "rows.find(r=>r[0]==='pointermove')").await,
        json!(["pointermove", 14.75, 32.25, 0, 0, "q"])
    );
    let result = open(Some(InitialCursorPolicy::fixed([200., 0.]).unwrap())).await;
    assert!(matches!(result,Err(error) if error.contains("outside the Page viewport")));
}

#[tokio::test(flavor = "current_thread")]
async fn seeded_position_survives_navigation_without_reseeding() {
    let mut page = open(Some(
        InitialCursorPolicy::seeded(42, [10.25, 20.5], [90.25, 70.5]).unwrap(),
    ))
    .await
    .unwrap();
    page.input(&json!([{"mouse":{"kind":"move","x":100.25,"y":100.75}}]))
        .await
        .unwrap();
    let root = page.auxiliary_root_id().unwrap();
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
        let body="<!doctype html><body style='margin:0'><div id=q style='width:200px;height:200px'></div>";
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
    });
    page.navigate_target(root, &url, "push").await.unwrap();
    server.join().unwrap();
    assert_eq!(
        value(&mut page, "Boolean(document.getElementById('q'))").await,
        json!(true)
    );
    page.eval("globalThis.rows=[];document.addEventListener('pointermove',e=>rows.push([e.clientX,e.clientY,e.movementX,e.movementY,e.target.id]));").await.unwrap();
    assert_eq!(value(&mut page, "rows").await, json!([]));
    page.input(&json!([{"mouse":{"kind":"move","x":102.75,"y":99.25}}]))
        .await
        .unwrap();
    assert_eq!(
        value(&mut page, "rows").await,
        json!([[102.75, 99.25, 2, -1, "q"]])
    );
    page.set_viewport(50, 50).await.unwrap();
    assert!(page.initialize_cursor(root, 50., 10.).is_err());
}
