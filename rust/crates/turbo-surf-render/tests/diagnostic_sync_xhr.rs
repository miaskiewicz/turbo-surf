//! Real held sync XHR must release its socket and diagnostic runtime owner.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use turbo_surf_core::request_context::ClientHints;
use turbo_surf_render::diagnostic_request::{
    DiagnosticProfileSelection, DiagnosticRequestSnapshot,
};
use turbo_surf_render::{
    probe_document_with_context, probe_globals_with_context, BrowserStorage, DocumentProbeContext,
    NetworkEventLog, PageSession, PageSessionOptions, ProbeContext, RenderIdentity,
};

#[derive(Clone, Copy, Debug)]
enum Mode {
    Document,
    Classic,
}
struct Fixture {
    root: String,
    entered: Arc<tokio::sync::Notify>,
    closed: Arc<tokio::sync::Notify>,
    paths: Arc<Mutex<Vec<String>>>,
    owner: tokio::task::JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.owner.abort();
    }
}
async fn path(socket: &mut tokio::net::TcpStream) -> String {
    let mut bytes = Vec::new();
    while !bytes.windows(4).any(|chunk| chunk == b"\r\n\r\n") {
        let mut chunk = [0; 1024];
        let count = tokio::time::timeout(Duration::from_secs(3), socket.read(&mut chunk))
            .await
            .unwrap()
            .unwrap();
        assert_ne!(count, 0, "client closed before HTTP request headers");
        bytes.extend_from_slice(&chunk[..count]);
        assert!(bytes.len() <= 16 * 1024);
    }
    String::from_utf8_lossy(&bytes)
        .split_whitespace()
        .nth(1)
        .unwrap()
        .to_owned()
}
async fn serve(
    mut socket: tokio::net::TcpStream,
    entered: Arc<tokio::sync::Notify>,
    closed: Arc<tokio::sync::Notify>,
    paths: Arc<Mutex<Vec<String>>>,
) {
    let path = path(&mut socket).await;
    paths.lock().unwrap().push(path.clone());
    if path == "/held" {
        entered.notify_one();
        let mut byte = [0; 1];
        let result = tokio::time::timeout(Duration::from_secs(5), socket.read(&mut byte))
            .await
            .unwrap();
        assert!(
            matches!(result, Ok(0)),
            "held sync socket needs actual clean EOF, got {result:?}"
        );
        closed.notify_one();
    } else {
        let body = "unexpected late request";
        let response=format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
        socket.write_all(response.as_bytes()).await.unwrap();
    }
}
impl Fixture {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let root = format!("http://{}", listener.local_addr().unwrap());
        let entered = Arc::new(tokio::sync::Notify::new());
        let closed = Arc::new(tokio::sync::Notify::new());
        let paths = Arc::new(Mutex::new(Vec::new()));
        let entry = entered.clone();
        let closure = closed.clone();
        let observed = paths.clone();
        let owner = tokio::spawn(async move {
            let mut tasks = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    result=listener.accept()=>{
                        let (socket,_)=result.unwrap();
                        tasks.spawn(serve(socket,entry.clone(),closure.clone(),observed.clone()));
                    }
                    Some(result)=tasks.join_next(),if !tasks.is_empty()=>{result.unwrap();}
                }
            }
        });
        Self {
            root,
            entered,
            closed,
            paths,
            owner,
        }
    }
    async fn assert_retired(&self, weak: Weak<()>) {
        // Observe transport closure while fixture and its origin task still live.
        tokio::time::timeout(Duration::from_secs(2), self.closed.notified())
            .await
            .expect("diagnostic did not close held sync socket");
        tokio::time::timeout(Duration::from_secs(2), async {
            while weak.upgrade().is_some() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("diagnostic runtime retained event-log observer after cancel/deadline");
        assert!(!self.owner.is_finished(), "origin fixture owner failed");
        assert_eq!(
            &*self.paths.lock().unwrap(),
            &["/held"],
            "no request may start after deadline/cancel"
        );
    }
}
fn context(fixture: &Fixture, mode: Mode, deadline: Instant) -> (ProbeContext, Weak<()>) {
    let owner = Arc::new(());
    let weak = Arc::downgrade(&owner);
    let log = NetworkEventLog::default();
    log.set_observer(Some(Arc::new(move |_| {
        let _keep = &owner;
    })));
    let code="const x=new XMLHttpRequest();x.open('GET','/held',false);try{x.send()}catch{}fetch('/late').catch(()=>{});";
    let (html, program) = match mode {
        Mode::Document => (
            format!("<body><script>{code}</script></body>"),
            String::new(),
        ),
        Mode::Classic => ("<body></body>".into(), code.into()),
    };
    (
        ProbeContext {
            html,
            url: format!("{}/doc", fixture.root),
            cookies: "[]".into(),
            ua: String::new(),
            program,
            client_hints: ClientHints::default(),
            response_headers: Vec::new(),
            storage: BrowserStorage::default(),
            response_metadata: Default::default(),
            options: PageSessionOptions {
                identity: Some(Arc::new(RenderIdentity::default())),
                ..Default::default()
            },
            deadline,
            event_log: Some(log),
        },
        weak,
    )
}
async fn run(mode: Mode, context: ProbeContext) -> Result<serde_json::Value, String> {
    match mode {
        Mode::Document => {
            probe_document_with_context(DocumentProbeContext {
                context,
                requests: DiagnosticRequestSnapshot::new(
                    BTreeMap::new(),
                    BTreeMap::new(),
                    DiagnosticProfileSelection::RegistryDefault,
                    0.0,
                )
                .unwrap(),
            })
            .await
        }
        Mode::Classic => probe_globals_with_context(context)
            .await
            .map(|report| serde_json::to_value(report).unwrap()),
    }
}
// The pending-I/O control starts its unchanged deadline after process font setup.
async fn warm_process(server: &Fixture) {
    let page = PageSession::open_with_document_response_and_options(
        "<!doctype html><body></body>",
        &format!("{}/warm", server.root),
        "[]",
        "",
        10_000,
        "",
        ClientHints::default(),
        &[],
        BrowserStorage::default(),
        Default::default(),
        None,
        PageSessionOptions {
            fetch_favicons: false,
            identity: Some(Arc::new(RenderIdentity::default())),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    page.close();
    assert!(
        server.paths.lock().unwrap().is_empty(),
        "empty warm page made unexpected network I/O"
    );
}
async fn cancellation(mode: Mode) {
    let fixture = Fixture::start().await;
    warm_process(&fixture).await;
    let (context, weak) = context(&fixture, mode, Instant::now() + Duration::from_secs(20));
    let mut probe = Box::pin(run(mode, context));
    tokio::time::timeout(Duration::from_secs(3), async {
        tokio::select! {
            _=fixture.entered.notified()=>{},
            result=&mut probe=>panic!("{mode:?} ended before real held sync XHR: {result:?}"),
        }
    })
    .await
    .expect("sync XHR did not reach owned origin");
    assert!(
        weak.upgrade().is_some(),
        "owner needs to be alive at actual sync request"
    );
    drop(probe);
    fixture.assert_retired(weak).await;
}
async fn deadline(mode: Mode) {
    let fixture = Fixture::start().await;
    warm_process(&fixture).await;
    let (context, weak) = context(&fixture, mode, Instant::now() + Duration::from_secs(2));
    let mut probe = Box::pin(run(mode, context));
    tokio::time::timeout(Duration::from_secs(3), async {
        tokio::select! {
            _=fixture.entered.notified()=>{},
            result=&mut probe=>panic!("{mode:?} ended before real held sync XHR: {result:?}"),
        }
    })
    .await
    .expect("sync XHR did not reach owned origin");
    let error = tokio::time::timeout(Duration::from_secs(3), &mut probe)
        .await
        .expect("sync diagnostic ignored its absolute deadline")
        .unwrap_err();
    assert!(error.contains("deadline"), "{mode:?}: {error}");
    fixture.assert_retired(weak).await;
}
#[tokio::test]
async fn document_owner_cancel_closes_real_sync_xhr_and_retires_worker() {
    cancellation(Mode::Document).await;
}
#[tokio::test]
async fn classic_owner_cancel_closes_real_sync_xhr_and_retires_worker() {
    cancellation(Mode::Classic).await;
}
#[tokio::test]
async fn document_absolute_deadline_closes_real_sync_xhr_and_retires_worker() {
    deadline(Mode::Document).await;
}
#[tokio::test]
async fn classic_absolute_deadline_closes_real_sync_xhr_and_retires_worker() {
    deadline(Mode::Classic).await;
}

#[tokio::test]
async fn already_expired_diagnostic_never_admits_sync_request_or_retains_owner() {
    for mode in [Mode::Document, Mode::Classic] {
        let fixture = Fixture::start().await;
        let (context, weak) = context(&fixture, mode, Instant::now());
        let error = run(mode, context).await.unwrap_err();
        assert!(error.contains("deadline"), "{mode:?}: {error}");
        assert!(fixture.paths.lock().unwrap().is_empty());
        assert!(weak.upgrade().is_none(), "expired input retained observer");
    }
}
