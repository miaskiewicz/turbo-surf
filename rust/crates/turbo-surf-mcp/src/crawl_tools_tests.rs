use super::*;

#[test]
fn defaults_and_all_advertised_options_are_typed_and_bounded() {
    let defaults = options(&json!({})).unwrap();
    assert_eq!(
        (defaults.max_pages, defaults.max_depth, defaults.concurrency),
        (50, 3, 4)
    );
    assert_eq!(defaults.per_host_concurrency, 2);
    assert_eq!(defaults.user_agent, "turbo-surf");
    assert!(defaults.robots.is_none());
    let args = json!({"start":["https://a.test/",7],"maxPages":3,"maxDepth":0,
        "concurrency":5,"perHostConcurrency":1,"politenessMs":27,"retryBudget":3,
        "backoffMs":11,"maxRetryDelayMs":7000,"sameHost":false,
        "robots":"enforce","userAgent":"polite-crawler/1"});
    let value = options(&args).unwrap();
    assert_eq!(value.start, ["https://a.test/"]);
    assert_eq!(
        (
            value.max_pages,
            value.max_depth,
            value.concurrency,
            value.per_host_concurrency
        ),
        (3, 0, 5, 1)
    );
    assert_eq!(
        (
            value.politeness_ms,
            value.retry_budget,
            value.backoff_ms,
            value.max_retry_delay_ms
        ),
        (27, 3, 11, 7000)
    );
    assert!(!value.same_host_only);
    assert_eq!(value.user_agent, "polite-crawler/1");
    assert!(value.robots.is_some());
    assert!(options(&json!({"url":"https://a.test/","robots":"ignore"}))
        .unwrap()
        .robots
        .is_none());
    assert_eq!(
        options(&json!({"url":"https://a.test/"})).unwrap().start,
        ["https://a.test/"]
    );
}

#[test]
fn numeric_admission_covers_each_bound_and_invalid_type() {
    for (key, min, max) in [
        ("maxPages", 0, 100_000),
        ("maxDepth", 0, 100),
        ("concurrency", 1, 256),
        ("perHostConcurrency", 1, 256),
        ("politenessMs", 0, 86_400_000),
        ("retryBudget", 0, 16),
        ("backoffMs", 0, 60_000),
        ("maxRetryDelayMs", 0, 86_400_000),
    ] {
        for value in [json!(min), json!(max)] {
            assert!(options(&json!({key:value})).is_ok(), "{key}");
        }
        for value in [
            json!(max + 1),
            json!(-1),
            json!(1.5),
            json!(true),
            json!("2"),
            Value::Null,
        ] {
            let error = options(&json!({key:value})).err().unwrap();
            assert!(error.contains(key), "{error}");
        }
        if min > 0 {
            assert!(options(&json!({key:0})).is_err());
        }
    }
}

#[test]
fn input_robots_and_user_agent_validation_precede_network_work() {
    for value in [json!(true), json!(0), json!("on"), json!(null)] {
        assert!(options(&json!({"robots":value}))
            .err()
            .unwrap()
            .contains("robots"));
    }
    for value in [json!(1), json!(null), json!("false")] {
        assert!(options(&json!({"sameHost":value}))
            .err()
            .unwrap()
            .contains("sameHost"));
    }
    for value in [
        json!(true),
        json!(""),
        json!("x\r\ny"),
        json!("é"),
        json!("\u{7f}"),
        json!("a".repeat(513)),
    ] {
        assert!(options(&json!({"userAgent":value}))
            .err()
            .unwrap()
            .contains("userAgent"));
    }
    assert!(options(&json!({"userAgent":"a".repeat(512)})).is_ok());
    assert!(options(&json!({"start":"https://a.test/"})).is_err());
    assert!(options(&json!({"start":["file:///tmp/page"]})).is_err());
    assert!(options(&json!({"start":vec!["https://a.test/";10_001]})).is_err());
    assert_eq!(options(&json!({"sameHost":true})).unwrap().start.len(), 0);
}

#[test]
fn batch_does_not_silently_accept_unimplemented_crawl_policy() {
    assert!(reject_batch_policy(&json!({"concurrency":4})).is_ok());
    for key in POLICY_KEYS {
        assert!(reject_batch_policy(&json!({*key:null}))
            .unwrap_err()
            .contains("require crawl"));
    }
}

#[test]
fn discovery_exposes_the_actual_crawl_policy() {
    let mut tools = vec![
        json!({"name":"crawl","inputSchema":{"properties":{}}}),
        json!({"name":"batch","inputSchema":{"properties":{}}}),
    ];
    schemas(&mut tools);
    for key in POLICY_KEYS {
        assert!(
            !tools[0]["inputSchema"]["properties"][key].is_null(),
            "{key}"
        );
    }
    assert!(tools[0]["description"]
        .as_str()
        .unwrap()
        .contains("deduplicates"));
    assert_eq!(tools[1]["inputSchema"]["properties"], json!({}));
    let actual = crate::tools();
    let advertised = actual["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "crawl")
        .unwrap();
    for key in POLICY_KEYS {
        assert!(
            !advertised["inputSchema"]["properties"][key].is_null(),
            "{key}"
        );
    }
}

struct Server {
    base: String,
    hits: Arc<std::sync::Mutex<Vec<(String, String, std::time::Instant)>>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}
async fn server() -> Server {
    server_with_robots_status(200).await
}

async fn server_with_robots_status(robots_status: u16) -> Server {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let hits = Arc::new(std::sync::Mutex::new(Vec::new()));
    let observed = hits.clone();
    let task = tokio::spawn(async move {
        let mut children = tokio::task::JoinSet::new();
        while let Ok((mut socket, _)) = listener.accept().await {
            let observed = observed.clone();
            children.spawn(async move {
                let mut buf=[0;8192];let mut used=0;
                loop {
                    let n=socket.read(&mut buf[used..]).await.unwrap();if n==0 {return;}used+=n;
                    if buf[..used].windows(4).any(|v|v==b"\r\n\r\n") {break;}
                    assert!(used<buf.len());
                }
                let text=String::from_utf8_lossy(&buf[..used]);
                let path=text.lines().next().unwrap().split_whitespace().nth(1).unwrap().to_owned();
                let ua=text.lines().find_map(|line|line.split_once(':').filter(|(key,_)|key.eq_ignore_ascii_case("user-agent")).map(|(_,v)|v.trim().to_owned())).unwrap_or_default();
                let attempt={let mut hits=observed.lock().unwrap();let count=hits.iter().filter(|(p,_,_)|p==&path).count();hits.push((path.clone(),ua,std::time::Instant::now()));count};
                let (status,extra,body)=match path.as_str() {
                    "/robots.txt"=>(robots_status,"","User-agent: polite-crawler\nDisallow: /blocked\nCrawl-delay: 0.03\n"),
                    "/retry" if attempt==0=>(503,"Retry-After: 0\r\n","<title>Busy</title>"),
                    "/too-long"=>(429,"Retry-After: 120\r\n","<title>Busy</title>"),
                    _=>(200,"","<title>Ready</title>"),
                };
                let response=format!("HTTP/1.1 {status} Test\r\nContent-Type: text/html\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n{body}",body.len());
                socket.write_all(response.as_bytes()).await.unwrap();
            });
        }
    });
    Server { base, hits, task }
}

#[tokio::test]
async fn localhost_crawl_enforces_robots_real_ua_delay_and_retries() {
    let server = server().await;
    let args = json!({"start":[format!("{}/blocked",server.base),format!("{}/retry",server.base),format!("{}/ok",server.base)],
        "maxDepth":0,"concurrency":3,"perHostConcurrency":1,"politenessMs":10,"backoffMs":0,
        "robots":"enforce","userAgent":"polite-crawler/1"});
    let rows = crate::tool_crawl(&args).await.unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 2);
    assert!(rows
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["status"] == 200));
    let hits = server.hits.lock().unwrap();
    assert_eq!(
        hits.iter().filter(|(p, _, _)| p == "/robots.txt").count(),
        1
    );
    assert!(!hits.iter().any(|(p, _, _)| p == "/blocked"));
    assert_eq!(hits.iter().filter(|(p, _, _)| p == "/retry").count(), 2);
    assert!(hits.iter().all(|(_, ua, _)| ua == "polite-crawler/1"));
    // The real robots request participates in the same host-start policy.
    for pair in hits.windows(2) {
        assert!(pair[1].2.duration_since(pair[0].2) >= std::time::Duration::from_millis(20));
    }
}

#[tokio::test]
async fn localhost_robots_override_and_retry_after_budget_are_explicit() {
    let server = server().await;
    let rows = crate::tool_crawl(
        &json!({"url":format!("{}/blocked",server.base),"maxDepth":0,"robots":"ignore"}),
    )
    .await
    .unwrap();
    assert_eq!(rows[0]["status"], 200);
    let rows=crate::tool_crawl(&json!({"url":format!("{}/too-long",server.base),"maxDepth":0,"backoffMs":0,"maxRetryDelayMs":10})).await.unwrap();
    assert_eq!(rows[0]["status"], 429);
    assert!(rows[0]["error"]
        .as_str()
        .unwrap()
        .contains("no early retry"));
    assert_eq!(
        server
            .hits
            .lock()
            .unwrap()
            .iter()
            .filter(|(path, _, _)| path == "/too-long")
            .count(),
        1
    );
    let failed = CrawlRobotsFetcher("polite-crawler".into())
        .fetch_text("http://127.0.0.1:1/")
        .await;
    assert!(failed.is_err());
}

#[tokio::test]
async fn actual_robots_server_failure_blocks_enforced_crawl_but_missing_policy_does_not() {
    for (status, expected_pages) in [(503, 0), (404, 1)] {
        let server = server_with_robots_status(status).await;
        let rows = crate::tool_crawl(
            &json!({"url":format!("{}/ok",server.base),"maxDepth":0,"robots":"enforce"}),
        )
        .await
        .unwrap();
        assert_eq!(
            rows.as_array().unwrap().len(),
            expected_pages,
            "robots status {status}"
        );
        let hits = server.hits.lock().unwrap();
        assert_eq!(
            hits.iter().filter(|(path, _, _)| path == "/ok").count(),
            expected_pages
        );
        assert_eq!(
            hits.iter()
                .filter(|(path, _, _)| path == "/robots.txt")
                .count(),
            1
        );
    }
}

#[tokio::test]
async fn batch_dispatch_rejects_crawl_only_policy_before_urls_or_network() {
    let error = crate::tool_batch(&json!({"politenessMs": 1}))
        .await
        .unwrap_err();
    assert!(error.contains("require crawl"), "{error}");
    assert_eq!(
        crate::tool_batch(&json!({"urls": []})).await.unwrap(),
        json!([])
    );
}
