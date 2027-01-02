//! Host solver contract fixtures; these are not real-vendor clearance proofs.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use turbo_surf_core::challenge::{Challenge, ScopedToken, SolveError, SolvedToken};
use turbo_surf_core::cookies::Cookie;

struct Server {
    url: String,
    requests: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Server {
    async fn start() -> Self {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/allowed/page", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&requests);
        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let captured = Arc::clone(&captured);
                tokio::spawn(async move {
                    let mut bytes = Vec::new();
                    let mut part = [0; 1024];
                    while bytes.len() < 16384 && !bytes.windows(4).any(|value| value == b"\r\n\r\n")
                    {
                        let count = stream.read(&mut part).await.unwrap_or(0);
                        if count == 0 {
                            return;
                        }
                        bytes.extend_from_slice(&part[..count]);
                    }
                    let headers = String::from_utf8_lossy(&bytes).to_ascii_lowercase();
                    captured.lock().unwrap().push(headers.clone());
                    let granted = headers.contains("sid=managed") || headers.contains("sid=flat");
                    let (status, body) = if granted {
                        ("200 OK", "<h1>Granted</h1>")
                    } else {
                        ("403 Forbidden","<h1>Checking your browser</h1><script src='/cdn-cgi/challenge-platform/check.js'></script>")
                    };
                    let response=format!("HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
                    let _ = stream.write_all(response.as_bytes()).await;
                });
            }
        });
        Self {
            url,
            requests,
            task,
        }
    }
}

struct ScopedFixture {
    cookie: Cookie,
    calls: Arc<AtomicUsize>,
}
#[async_trait::async_trait]
impl ChallengeSolver for ScopedFixture {
    fn name(&self) -> &'static str {
        "scoped-contract-fixture"
    }
    async fn solve(&self, _: &Challenge, _: &SolveContext) -> Result<SolvedToken, SolveError> {
        Err(SolveError::Parse(
            "Caller must retain scoped metadata".into(),
        ))
    }
    async fn solve_scoped(
        &self,
        _: &Challenge,
        context: &SolveContext,
    ) -> Result<ScopedToken, SolveError> {
        assert!(!context.user_agent.is_empty());
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(ScopedToken {
            token: SolvedToken {
                cookies: vec![("sid".into(), "wrong-flat-copy".into())],
                headers: vec![],
                ttl: Duration::from_secs(1),
            },
            cookie_records: Some(vec![self.cookie.clone()]),
        })
    }
}

#[tokio::test(flavor = "current_thread")]
async fn native_session_imports_full_solver_flags_path_and_exact_expiry() {
    let server = Server::start().await;
    let expiry = sidecar_tools::now_ms() + 60_000.125;
    let calls = Arc::new(AtomicUsize::new(0));
    let cookie = Cookie {
        name: "sid".into(),
        value: "managed".into(),
        domain: "127.0.0.1".into(),
        host_only: true,
        path: "/allowed".into(),
        secure: false,
        http_only: true,
        same_site: "strict".into(),
        expires_at: expiry,
    };
    let mut session = Session::with_solver(Box::new(ScopedFixture {
        cookie,
        calls: Arc::clone(&calls),
    }));
    session.jar.add(
        "expired",
        "must-not-send",
        "127.0.0.1",
        "/",
        Some((sidecar_tools::now_ms() - 1000.0) / 1000.0),
    );
    let value = session.goto(&server.url).await.unwrap();
    assert_eq!(value["status"], 200);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let stored = session.jar.cookies_for(&server.url, expiry - 1.0);
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].value, "managed");
    assert!(stored[0].host_only && stored[0].http_only);
    assert_eq!(stored[0].same_site, "strict");
    assert_eq!(stored[0].path, "/allowed");
    assert_eq!(stored[0].expires_at, expiry);
    assert!(session.jar.cookies_for(&server.url, expiry).is_empty());
    assert!(session
        .jar
        .cookies_for(
            &server.url.replace("/allowed/page", "/elsewhere"),
            expiry - 1.0
        )
        .is_empty());
    let requests = server.requests.lock().unwrap();
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.starts_with("get /allowed/page "))
            .count(),
        2
    );
    assert!(requests
        .iter()
        .all(|request| !request.contains("must-not-send")));
    assert!(requests
        .iter()
        .any(|request| request.contains("sid=managed")));
}

struct FlatFixture;
#[async_trait::async_trait]
impl ChallengeSolver for FlatFixture {
    fn name(&self) -> &'static str {
        "flat-contract-fixture"
    }
    async fn solve(&self, _: &Challenge, _: &SolveContext) -> Result<SolvedToken, SolveError> {
        Ok(SolvedToken {
            cookies: vec![("sid".into(), "flat".into())],
            headers: vec![],
            ttl: Duration::from_millis(60_125),
        })
    }
}

#[tokio::test(flavor = "current_thread")]
async fn old_solver_maps_remain_supported_with_their_bounded_ttl() {
    let server = Server::start().await;
    let before = sidecar_tools::now_ms();
    let mut session = Session::with_solver(Box::new(FlatFixture));
    assert_eq!(session.goto(&server.url).await.unwrap()["status"], 200);
    let after = sidecar_tools::now_ms();
    let cookie = session.jar.cookies_for(&server.url, after).remove(0);
    assert!(cookie.host_only);
    assert_eq!(cookie.path, "/");
    assert!(cookie.expires_at >= before + 60_125.0 && cookie.expires_at <= after + 60_125.0);
    assert!(session
        .jar
        .cookies_for(&server.url, cookie.expires_at)
        .is_empty());
}

struct PendingFixture(Arc<tokio::sync::Notify>);
#[async_trait::async_trait]
impl ChallengeSolver for PendingFixture {
    fn name(&self) -> &'static str {
        "pending-contract-fixture"
    }
    async fn solve(&self, _: &Challenge, _: &SolveContext) -> Result<SolvedToken, SolveError> {
        self.0.notify_one();
        std::future::pending().await
    }
}

#[tokio::test(flavor = "current_thread")]
async fn dropping_navigation_keeps_its_configured_solver() {
    let server = Server::start().await;
    let entered = Arc::new(tokio::sync::Notify::new());
    let mut session = Session::with_solver(Box::new(PendingFixture(Arc::clone(&entered))));
    {
        let operation = session.goto(&server.url);
        tokio::pin!(operation);
        tokio::time::timeout(Duration::from_secs(3), async {
            tokio::select! {
                value=&mut operation=>panic!("Pending solver returned: {value:?}"),
                ()=entered.notified()=>{},
            }
        })
        .await
        .unwrap();
    }
    assert_eq!(
        session.solver.as_ref().unwrap().name(),
        "pending-contract-fixture"
    );
    assert!(session.jar.all().is_empty());
}
