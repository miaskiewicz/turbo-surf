use super::*;
use std::sync::Mutex;
use std::time::Duration;

fn stored_cookie(name: &str, value: &str) -> Value {
    json!({"name":name,"value":value,"domain":"example.test","path":"/",
        "host_only":true,"secure":true,"http_only":true,"same_site":"strict","expires_at":123456789.125})
}

#[test]
fn cookie_delta_keeps_unrelated_native_writes_and_applies_only_changed_keys() {
    let before = json!([
        stored_cookie("keep", "old"),
        stored_cookie("changed", "old"),
        stored_cookie("deleted", "old")
    ])
    .to_string();
    let after = json!([
        stored_cookie("keep", "old"),
        stored_cookie("changed", "bulk"),
        stored_cookie("new", "bulk")
    ])
    .to_string();
    let current = json!([
        stored_cookie("keep", "native"),
        stored_cookie("changed", "native"),
        stored_cookie("deleted", "native"),
        stored_cookie("concurrent", "native")
    ])
    .to_string();
    let merged = merge_cookie_delta(&current, &CookieDelta { before, after }).unwrap();
    let merged = cookie_state(&merged).unwrap();
    assert_eq!(merged.len(), 4);
    let key = |name: &str| ("example.test".into(), "/".into(), name.into());
    assert_eq!(merged[&key("keep")]["value"], "native");
    assert_eq!(merged[&key("concurrent")]["value"], "native");
    assert_eq!(merged[&key("changed")], stored_cookie("changed", "bulk"));
    assert_eq!(merged[&key("new")], stored_cookie("new", "bulk"));
    assert!(!merged.contains_key(&key("deleted")));
}

#[test]
fn cookie_keys_preserve_domain_path_scope_metadata_and_fractional_expiry() {
    let root = stored_cookie("same", "root");
    let mut path = root.clone();
    path["path"] = json!("/private");
    path["value"] = json!("old");
    let mut domain = root.clone();
    domain["domain"] = json!("other.test");
    domain["value"] = json!("other");
    let before = json!([root.clone(), path.clone(), domain.clone()]).to_string();
    path["value"] = json!("new");
    path["host_only"] = json!(false);
    path["same_site"] = json!("none");
    path["expires_at"] = Value::Null;
    let after = json!([root.clone(), path.clone(), domain.clone()]).to_string();
    let merged = cookie_state(
        &merge_cookie_delta(
            &before,
            &CookieDelta {
                before: before.clone(),
                after,
            },
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        merged[&("example.test".into(), "/".into(), "same".into())],
        root
    );
    assert_eq!(
        merged[&("example.test".into(), "/private".into(), "same".into())],
        path
    );
    assert_eq!(
        merged[&("other.test".into(), "/".into(), "same".into())],
        domain
    );
    assert_eq!(merged.len(), 3);
}

#[test]
fn cookie_snapshot_validation_rejects_malformed_and_duplicate_metadata() {
    for field in ["domain", "path", "name"] {
        for invalid in [Value::Null, json!(7), json!("")] {
            let mut cookie = stored_cookie("name", "value");
            cookie[field] = invalid;
            assert!(cookie_state(&json!([cookie]).to_string())
                .unwrap_err()
                .contains(field));
        }
    }
    for field in ["value", "same_site"] {
        let mut cookie = stored_cookie("name", "value");
        cookie[field] = Value::Null;
        assert!(cookie_state(&json!([cookie]).to_string())
            .unwrap_err()
            .contains(field));
    }
    for field in ["host_only", "secure", "http_only"] {
        let mut cookie = stored_cookie("name", "value");
        cookie[field] = json!("true");
        assert!(cookie_state(&json!([cookie]).to_string())
            .unwrap_err()
            .contains(field));
    }
    let mut cookie = stored_cookie("name", "value");
    cookie["expires_at"] = json!("later");
    assert!(cookie_state(&json!([cookie]).to_string())
        .unwrap_err()
        .contains("expires_at"));
    let mut cookie = stored_cookie("name", "value");
    cookie.as_object_mut().unwrap().remove("expires_at");
    assert!(cookie_state(&json!([cookie]).to_string())
        .unwrap_err()
        .contains("expires_at"));
    for state in ["null", "{}", "broken"] {
        assert!(cookie_state(state).is_err());
    }
    let duplicate = stored_cookie("name", "value");
    assert!(
        cookie_state(&json!([duplicate.clone(), duplicate]).to_string())
            .unwrap_err()
            .contains("duplicate")
    );
}

#[test]
fn cookie_delta_enforces_each_input_and_merged_output_budget() {
    assert!(cookie_state(&"x".repeat(MAX_COOKIE_STATE + 1))
        .unwrap_err()
        .contains("16 MiB"));
    assert!(
        cookie_state(&json!(vec![Value::Null; MAX_COOKIES + 1]).to_string())
            .unwrap_err()
            .contains("20000")
    );
    let empty = "[]".to_string();
    for (current, before, after) in [
        ("broken", "[]", "[]"),
        ("[]", "broken", "[]"),
        ("[]", "[]", "broken"),
    ] {
        assert!(merge_cookie_delta(
            current,
            &CookieDelta {
                before: before.into(),
                after: after.into()
            }
        )
        .is_err());
    }
    let current = serde_json::to_string(
        &(0..MAX_COOKIES)
            .map(|index| stored_cookie(&format!("cookie{index}"), "v"))
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let after = json!([stored_cookie("additional", "v")]).to_string();
    assert!(merge_cookie_delta(
        &current,
        &CookieDelta {
            before: empty.clone(),
            after
        }
    )
    .unwrap_err()
    .contains("20000"));
    assert_eq!(
        merge_cookie_delta(
            "[]",
            &CookieDelta {
                before: empty.clone(),
                after: empty
            }
        )
        .unwrap(),
        "[]"
    );
}

#[tokio::test]
async fn isolated_work_shares_authority_storage_and_config_without_touching_page_state() {
    let mut original = Session::default();
    original.load("https://example.test/visible", "<title>Visible</title>");
    original.ua = Some("owned-UA".into());
    original.headers.insert("x-kept".into(), "yes".into());
    original
        .client_hints
        .network_conditions()
        .access()
        .set_allowed_hosts(&["example.test".into()])
        .unwrap();
    original.client_hints.set_offline(true);
    original.jar.set_from_response(
        "https://example.test/",
        &["before=yes; Path=/; HttpOnly".into()],
        0.0,
    );
    original.mode = "auto".into();
    original.strategy.allow_browser = true;
    original.strategy.deadline_ms = 193;
    let original_html = serialize_doc(original.tree().unwrap());
    let mut work = working_session(&mut original).await.unwrap();
    assert_eq!(work.session.url, original.url);
    assert_eq!(work.session.ua, original.ua);
    assert_eq!(work.session.headers, original.headers);
    assert_eq!(
        cookie_state(&work.session.jar.storage_state()).unwrap(),
        cookie_state(&original.jar.storage_state()).unwrap()
    );
    assert!(work.session.client_hints.is_offline());
    assert!(work
        .session
        .client_hints
        .network_conditions()
        .access()
        .check("https://other.test/")
        .is_err());
    assert!(work.session.strategy.allow_browser);
    assert_eq!(work.session.strategy.deadline_ms, 193);
    work.session.client_hints.set_offline(false);
    assert!(!original.client_hints.is_offline());
    work.session
        .load("https://example.test/work", "<title>Work</title>");
    work.session.jar.set_from_response(
        "https://example.test/",
        &["earned=yes; Path=/".into()],
        0.0,
    );
    work.session
        .requests
        .push("https://example.test/work".into());
    work.session.strategy.last = Some(json!({"mode":"fetch"}));
    original.jar.set_from_response(
        "https://example.test/",
        &["concurrent=yes; Path=/".into()],
        0.0,
    );
    finish_work(&mut original, work).await.unwrap();
    assert_eq!(original.url, "https://example.test/visible");
    assert_eq!(serialize_doc(original.tree().unwrap()), original_html);
    let cookies = original.jar.cookie_header("https://example.test/", 0.0);
    for value in ["before=yes", "earned=yes", "concurrent=yes"] {
        assert!(cookies.contains(value), "{cookies}");
    }
    assert_eq!(original.strategy.last, Some(json!({"mode":"fetch"})));
    assert_eq!(original.requests, ["https://example.test/work"]);
}

#[tokio::test]
async fn dropped_isolated_work_never_imports_cookie_or_document_changes() {
    let mut original = Session::default();
    original.load("https://example.test/visible", "<title>Visible</title>");
    {
        let mut work = working_session(&mut original).await.unwrap();
        work.session
            .load("https://other.test/work", "<title>Work</title>");
        work.session.jar.set_from_response(
            "https://example.test/",
            &["uncommitted=yes; Path=/".into()],
            0.0,
        );
    }
    assert_eq!(original.url, "https://example.test/visible");
    assert_eq!(original.jar.size(), 0);
    assert_eq!(crate::title_of(original.tree().unwrap()), "Visible");
}

#[test]
fn batch_options_preserve_order_duplicates_and_the_old_nonstring_filter() {
    let (urls, concurrency) = batch_options(&json!({"urls":["a",7,"b","a"]})).unwrap();
    assert_eq!(urls, ["a", "b", "a"]);
    assert_eq!(concurrency, 4);
    assert_eq!(
        batch_options(&json!({"urls":[],"concurrency":1})).unwrap(),
        (vec![], 1)
    );
    assert_eq!(
        batch_options(&json!({"urls":[],"concurrency":256}))
            .unwrap()
            .1,
        256
    );
}

#[test]
fn batch_admission_rejects_every_bound_and_policy_before_work() {
    for value in [
        Value::Null,
        json!(true),
        json!("4"),
        json!(-1),
        json!(0),
        json!(257),
        json!(1.5),
    ] {
        assert!(batch_options(&json!({"urls":[],"concurrency":value}))
            .unwrap_err()
            .contains("concurrency"));
    }
    for value in [Value::Null, json!(7), json!("url")] {
        assert!(batch_options(&json!({"urls":value}))
            .unwrap_err()
            .contains("urls"));
    }
    assert!(batch_options(&json!({})).is_err());
    assert!(batch_options(&json!({"urls":vec!["x";10001]}))
        .unwrap_err()
        .contains("10000"));
    assert!(batch_options(&json!({"urls":vec!["x";10000]})).is_ok());
    assert!(batch_options(&json!({"urls":[],"robots":"enforce"}))
        .unwrap_err()
        .contains("require crawl"));
}

#[test]
fn owner_restores_explicit_and_absent_user_agents() {
    for previous in [None, Some("saved-agent".to_string())] {
        let mut session = Session {
            ua: previous.clone(),
            ..Default::default()
        };
        {
            let owner = Owner::new(&mut session, "run-agent".into());
            assert_eq!(owner.session.ua.as_deref(), Some("run-agent"));
        }
        assert_eq!(session.ua, previous);
    }
}

#[test]
fn default_agent_uses_the_real_profile_and_preserves_custom_identity() {
    let mut session = Session::default();
    assert_eq!(
        user_agent(&session, &[]),
        session.profile_for("about:blank").user_agent
    );
    let urls = vec!["https://example.test/".into()];
    assert_eq!(
        user_agent(&session, &urls),
        session.profile_for(&urls[0]).user_agent
    );
    session.ua = Some("my-agent".into());
    assert_eq!(user_agent(&session, &urls), "my-agent");
}

#[test]
fn projection_uses_final_document_items_and_real_retry_header() {
    let mut session = Session::default();
    session.load(
        "https://x.test/final",
        "<title>Final</title><a href='/next'>Next</a><p>one</p><p>two</p>",
    );
    session.response_headers = vec![("ReTrY-AfTeR".into(), "17".into())];
    let nav = project(&session, &json!({"status":503}), Some("p")).unwrap();
    assert_eq!(nav.url, "https://x.test/final");
    assert_eq!(nav.title, "Final");
    assert_eq!(nav.links, ["https://x.test/next"]);
    assert_eq!(nav.items, 2);
    assert_eq!(nav.retry_after.as_deref(), Some("17"));
    session.response_headers.clear();
    assert!(project(&session, &json!({"status":200}), None)
        .unwrap()
        .retry_after
        .is_none());
    for value in [
        json!({}),
        json!({"status":-1}),
        json!({"status":70000}),
        json!({"status":"200"}),
    ] {
        assert!(project(&session, &value, None)
            .unwrap_err()
            .contains("HTTP status"));
    }
    let empty = Session::default();
    assert!(project(&empty, &json!({"status":200}), None)
        .unwrap_err()
        .contains("no page loaded"));
}

#[tokio::test]
async fn closed_owner_and_lost_reply_are_explicit_navigation_failures() {
    let (sender, receiver) = mpsc::channel(1);
    let navigator = SessionNavigator(sender);
    drop(receiver);
    assert!(navigator
        .goto("https://x.test/")
        .await
        .unwrap_err()
        .contains("owner is closed"));
    let (sender, mut receiver) = mpsc::channel(1);
    let navigator = SessionNavigator(sender);
    let (result, ()) = tokio::join!(navigator.goto("https://x.test/"), async {
        let Some(Request::Navigate { reply, .. }) = receiver.recv().await else {
            panic!("navigation request")
        };
        drop(reply);
    });
    assert!(result.unwrap_err().contains("navigation was canceled"));
}

#[tokio::test]
async fn closed_owner_and_lost_reply_make_robots_unreachable() {
    let (sender, receiver) = mpsc::channel(1);
    let navigator = SessionNavigator(sender);
    drop(receiver);
    assert!(navigator
        .fetch_text("https://x.test/robots.txt")
        .await
        .is_err());
    let (sender, mut receiver) = mpsc::channel(1);
    let navigator = SessionNavigator(sender);
    let (result, ()) = tokio::join!(navigator.fetch_text("https://x.test/robots.txt"), async {
        let Some(Request::Robots { reply, .. }) = receiver.recv().await else {
            panic!("robots request")
        };
        drop(reply);
    });
    assert!(result.is_err());
}

#[tokio::test]
async fn canceled_queued_requests_never_touch_the_session() {
    let mut session = Session::default();
    let (sender, receiver) = mpsc::channel(2);
    let (reply, result) = oneshot::channel();
    drop(result);
    sender
        .send(Request::Navigate {
            url: "https://invalid.test/".into(),
            reply,
        })
        .await
        .unwrap();
    let (reply, result) = oneshot::channel();
    drop(result);
    sender
        .send(Request::Robots {
            url: "https://invalid.test/robots.txt".into(),
            reply,
        })
        .await
        .unwrap();
    drop(sender);
    Owner::new(&mut session, "run".into())
        .serve(receiver, None)
        .await;
    assert!(session.requests.is_empty());
    assert!(session.url.is_empty());
    assert!(session.ua.is_none());
}

#[derive(Clone)]
struct Hit {
    target: String,
    headers: String,
    started: std::time::Instant,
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
impl Server {
    fn hits(&self, target: &str) -> Vec<Hit> {
        self.hits
            .lock()
            .unwrap()
            .iter()
            .filter(|hit| hit.target == target)
            .cloned()
            .collect()
    }
    async fn wait_for(&self, target: &str) {
        tokio::time::timeout(Duration::from_secs(3), async {
            while self.hits(target).is_empty() {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .expect("local request must start");
    }
}

async fn server() -> Server {
    server_with_robots_policy("User-agent: *\nDisallow: /blocked\n").await
}

async fn server_with_robots_policy(robots: &'static str) -> Server {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let hits = Arc::new(Mutex::new(Vec::new()));
    let observed = hits.clone();
    let task = tokio::spawn(async move {
        let mut clients = tokio::task::JoinSet::new();
        while let Ok((mut socket, _)) = listener.accept().await {
            let observed = observed.clone();
            clients.spawn(async move {
                let mut bytes=Vec::new();
                while !bytes.windows(4).any(|window|window==b"\r\n\r\n") {
                    let mut chunk=[0;1024];
                    let read=socket.read(&mut chunk).await.unwrap_or(0);
                    if read==0{return;}
                    bytes.extend_from_slice(&chunk[..read]);
                    assert!(bytes.len()<=32768);
                }
                let headers=String::from_utf8(bytes).unwrap();
                let target=headers.lines().next().unwrap().split_whitespace().nth(1).unwrap().to_owned();
                observed.lock().unwrap().push(Hit{target:target.clone(),headers,started:std::time::Instant::now()});
                if target=="/wait" {std::future::pending::<()>().await;}
                let (status,extra,body)=match target.as_str() {
                    "/robots.txt"=>(200,"Set-Cookie: fromrobots=yes; Path=/\r\n",robots),
                    "/seed"=>(200,"Set-Cookie: fromseed=yes; Path=/\r\n","<title>Seed</title><main>Static content for the local crawl.</main><a href='/next'>Next</a><a href='/blocked'>Blocked</a><p>item</p>"),
                    "/render"=>(200,"","<div id=app></div><script>document.getElementById('app').innerHTML='<main>Real content made by the native script engine.</main><a href=\"/next\">Next</a>';</script>"),
                    "/redirect"=>(302,"Location: /final\r\nSet-Cookie: redirected=yes; Path=/\r\n",""),
                    "/next"=>(200,"","<title>Next</title><main>Next static page content.</main>"),
                    "/final"=>(200,"","<title>Final</title><main>Final static page content.</main>"),
                    "/retry"=>(503,"Retry-After: 0\r\n","<title>Busy</title>"),
                    _=>(200,"","<title>Other</title><main>Other static page content.</main>"),
                };
                let response=format!("HTTP/1.1 {status} Test\r\nContent-Type: text/html\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n{body}",body.len());
                let _=socket.write_all(response.as_bytes()).await;
            });
        }
    });
    Server { base, hits, task }
}

#[tokio::test]
async fn crawl_uses_live_cookie_header_authority_and_robots_state() {
    let server = server().await;
    let mut session = Session {
        ua: Some("saved-UA".into()),
        ..Default::default()
    };
    session
        .headers
        .insert("x-owned".into(), "session-header".into());
    session
        .jar
        .set_from_response(&server.base, &["initial=yes; Path=/".into()], 0.0);
    let args = json!({"url":format!("{}/seed",server.base),"maxPages":4,"maxDepth":1,
        "concurrency":3,"robots":"enforce","userAgent":"bulk-UA","itemSelector":"p"});
    let rows = crawl(&mut session, &args).await.unwrap();
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(
        rows.iter().find(|row| row["title"] == "Seed").unwrap()["items"],
        1
    );
    assert!(server.hits("/blocked").is_empty());
    for target in ["/robots.txt", "/seed", "/next"] {
        let hits = server.hits(target);
        assert_eq!(hits.len(), 1, "{target}");
        let headers = hits[0].headers.to_ascii_lowercase();
        assert!(headers.contains("user-agent: bulk-ua"), "{headers}");
        assert!(headers.contains("x-owned: session-header"), "{headers}");
        assert!(headers.contains("initial=yes"), "{headers}");
    }
    let next = server.hits("/next")[0].headers.clone();
    assert!(next.contains("fromseed=yes"), "{next}");
    assert!(next.contains("fromrobots=yes"), "{next}");
    assert_eq!(session.ua.as_deref(), Some("saved-UA"));
    assert!(session
        .jar
        .cookie_header(&server.base, 0.0)
        .contains("fromseed=yes"));
}

#[tokio::test]
async fn batch_preserves_duplicates_order_redirect_source_and_per_url_errors() {
    let server = server().await;
    let mut session = Session::default();
    let urls = vec![
        format!("{}/redirect", server.base),
        format!("{}/next", server.base),
        "file:///not-network".into(),
        format!("{}/next", server.base),
    ];
    let rows = batch(&mut session, &json!({"urls":urls,"concurrency":3}))
        .await
        .unwrap();
    for (index, url) in urls.iter().enumerate() {
        assert_eq!(rows[index]["url"], *url);
    }
    assert_eq!(rows[0]["title"], "Final");
    assert_eq!(rows[1]["title"], "Next");
    assert!(rows[2]["error"].is_string());
    assert_eq!(rows[3]["title"], "Next");
    assert_eq!(server.hits("/next").len(), 2);
    assert!(session
        .jar
        .cookie_header(&server.base, 0.0)
        .contains("redirected=yes"));
    assert!(session.ua.is_none());
}

#[tokio::test]
async fn empty_bulk_calls_finish_without_navigation_or_identity_changes() {
    let mut session = Session::default();
    assert_eq!(
        crawl(&mut session, &json!({"start":[],"robots":"ignore"}))
            .await
            .unwrap(),
        json!([])
    );
    assert_eq!(
        batch(&mut session, &json!({"urls":[]})).await.unwrap(),
        json!([])
    );
    assert!(session.requests.is_empty());
    assert!(session.ua.is_none());
    assert!(crawl(&mut session, &json!({"start":["file:///bad"]}))
        .await
        .is_err());
    assert!(batch(&mut session, &json!({"urls":[],"concurrency":0}))
        .await
        .is_err());
    assert!(session.ua.is_none());
}

#[tokio::test]
async fn native_network_authority_and_offline_state_cover_robots_and_navigation() {
    let server = server().await;
    for robots in ["ignore", "enforce"] {
        let mut session = Session::default();
        session.client_hints.set_offline(true);
        let rows = crawl(
            &mut session,
            &json!({"url":format!("{}/seed",server.base),"robots":robots,"retryBudget":0}),
        )
        .await
        .unwrap();
        if robots == "ignore" {
            assert!(rows[0]["error"].as_str().unwrap().contains("offline"));
        } else {
            assert_eq!(rows, json!([]));
        }
    }
    let mut session = Session::default();
    session
        .client_hints
        .network_conditions()
        .access()
        .set_allowed_hosts(&["allowed.test".into()])
        .unwrap();
    let rows = batch(
        &mut session,
        &json!({"urls":[format!("{}/seed",server.base)]}),
    )
    .await
    .unwrap();
    assert!(turbo_surf_core::network_policy::is_denial(
        rows[0]["error"].as_str().unwrap()
    ));
    assert!(server.hits.lock().unwrap().is_empty());
}

#[tokio::test]
async fn cancel_drops_the_active_navigation_and_restores_the_user_agent() {
    let server = server().await;
    let mut session = Session {
        ua: Some("before".into()),
        ..Default::default()
    };
    let args = json!({"url":format!("{}/wait",server.base),"userAgent":"during","retryBudget":0});
    {
        let operation = crawl(&mut session, &args);
        tokio::pin!(operation);
        tokio::select! {
            result=&mut operation=>panic!("blocked navigation completed: {result:?}"),
            ()=server.wait_for("/wait")=>{},
        }
    }
    tokio::task::yield_now().await;
    assert_eq!(session.ua.as_deref(), Some("before"));
    let rows = batch(
        &mut session,
        &json!({"urls":[format!("{}/next",server.base)]}),
    )
    .await
    .unwrap();
    assert_eq!(rows[0]["title"], "Next");
    assert_eq!(server.hits("/wait").len(), 1);
}

#[tokio::test]
async fn dropping_the_reply_cancels_an_in_flight_local_request() {
    let server = server().await;
    let mut session = Session::default();
    let mut owner = Owner::new(&mut session, "bulk".into());
    let (reply, result) = oneshot::channel();
    let url = format!("{}/wait", server.base);
    let operation = owner.navigate(&url, reply, None);
    tokio::pin!(operation);
    tokio::select! {
        ()=&mut operation=>panic!("blocked request completed"),
        ()=server.wait_for("/wait")=>{},
    }
    drop(result);
    tokio::time::timeout(Duration::from_secs(1), operation)
        .await
        .expect("closed reply must cancel request");
}

#[tokio::test]
async fn automatic_render_adds_real_script_links_to_the_crawl_frontier() {
    let server = server().await;
    let mut session = Session::new();
    session.mode = "auto".into();
    let rows = crawl(
        &mut session,
        &json!({"url":format!("{}/render",server.base),"maxDepth":1,"maxPages":2,"retryBudget":0}),
    )
    .await
    .unwrap();
    let rows = rows.as_array().unwrap();
    assert!(
        rows.iter().any(|row| row["title"] == "Next"),
        "actual native JS must expose the /next link: {rows:?}"
    );
    assert_eq!(server.hits("/next").len(), 1);
}

#[tokio::test]
async fn retained_bulk_keeps_native_page_and_imports_actual_earned_cookies() {
    let server = server().await;
    let mut session = Session::new();
    let visible = format!("{}/visible", server.base);
    crate::call_tool(
        &mut session,
        "create_page",
        &json!({
            "url":visible,"html":"<title>Visible</title><main id=kept>Keep this native page</main>"
        }),
    )
    .await
    .unwrap();
    session.mode = "auto".into();
    let before = session
        .live_command(&json!({}), crate::retained::LiveCommand::Snapshot)
        .await
        .unwrap();
    let rows = crawl(
        &mut session,
        &json!({"url":format!("{}/seed",server.base),
        "maxDepth":1,"maxPages":2,"robots":"enforce","retryBudget":0}),
    )
    .await
    .unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 2);
    let after = session
        .live_command(&json!({}), crate::retained::LiveCommand::Snapshot)
        .await
        .unwrap();
    assert_eq!(after["url"], before["url"]);
    assert_eq!(after["html"], before["html"]);
    assert_eq!(session.url, visible);
    let cookies = CookieJar::from_storage_state(after["cookies"].as_str().unwrap());
    let line = cookies.cookie_header(&server.base, 0.0);
    assert!(line.contains("fromseed=yes"), "{line}");
    assert!(line.contains("fromrobots=yes"), "{line}");
    assert_eq!(
        cookie_state(&session.jar.storage_state()).unwrap(),
        cookie_state(&cookies.storage_state()).unwrap()
    );
    let rows = batch(
        &mut session,
        &json!({"urls":[format!("{}/redirect",server.base)]}),
    )
    .await
    .unwrap();
    assert_eq!(rows[0]["title"], "Final");
    let after_batch = session
        .live_command(&json!({}), crate::retained::LiveCommand::Snapshot)
        .await
        .unwrap();
    assert_eq!(after_batch["html"], before["html"]);
    let cookies = CookieJar::from_storage_state(after_batch["cookies"].as_str().unwrap());
    assert!(cookies
        .cookie_header(&server.base, 0.0)
        .contains("redirected=yes"));
}

#[tokio::test]
async fn canceling_retained_bulk_never_replaces_its_native_document_or_cookie_jar() {
    let server = server().await;
    let mut session = Session::new();
    crate::call_tool(
        &mut session,
        "create_page",
        &json!({"url":format!("{}/visible",server.base),
        "html":"<title>Visible</title>"}),
    )
    .await
    .unwrap();
    session.mode = "auto".into();
    let before = session
        .live_command(&json!({}), crate::retained::LiveCommand::Snapshot)
        .await
        .unwrap();
    let args = json!({"url":format!("{}/wait",server.base),"retryBudget":0});
    {
        let operation = crawl(&mut session, &args);
        tokio::pin!(operation);
        tokio::select! {
            result=&mut operation=>panic!("blocked native work completed: {result:?}"),
            ()=server.wait_for("/wait")=>{},
        }
    }
    let after = session
        .live_command(&json!({}), crate::retained::LiveCommand::Snapshot)
        .await
        .unwrap();
    assert_eq!(after["url"], before["url"]);
    assert_eq!(after["html"], before["html"]);
    assert_eq!(
        cookie_state(after["cookies"].as_str().unwrap()).unwrap(),
        cookie_state(before["cookies"].as_str().unwrap()).unwrap()
    );
}

#[tokio::test]
async fn named_auto_bulk_uses_only_the_selected_session_jar_and_authority() {
    let server = server().await;
    let mut root = Session::default();
    root.jar
        .set_from_response(&server.base, &["root_secret=keep; Path=/".into()], 0.0);
    let mut named = Session {
        mode: "auto".into(),
        ..Default::default()
    };
    named
        .jar
        .set_from_response(&server.base, &["named_secret=send; Path=/".into()], 0.0);
    named
        .client_hints
        .network_conditions()
        .access()
        .set_allowed_hosts(&["127.0.0.1".into()])
        .unwrap();
    root.named_sessions.insert("worker".into(), named);
    let rows = crate::call_tool(
        &mut root,
        "batch",
        &json!({"session_name":"worker",
        "urls":[format!("{}/seed",server.base)]}),
    )
    .await
    .unwrap();
    assert_eq!(rows[0]["title"], "Seed");
    let request = server.hits("/seed")[0].headers.clone();
    assert!(request.contains("named_secret=send"), "{request}");
    assert!(!request.contains("root_secret"), "{request}");
    assert!(root.url.is_empty());
    assert!(!root
        .jar
        .cookie_header(&server.base, 0.0)
        .contains("fromseed"));
    assert!(root.named_sessions["worker"]
        .jar
        .cookie_header(&server.base, 0.0)
        .contains("fromseed=yes"));
    assert!(root.named_sessions["worker"]
        .client_hints
        .network_conditions()
        .access()
        .check("https://other.test/")
        .is_err());
}

#[tokio::test]
async fn retained_merge_preserves_an_actual_native_cookie_written_after_work_started() {
    let mut session = Session::new();
    crate::call_tool(
        &mut session,
        "create_page",
        &json!({"url":"https://example.test/visible",
        "html":"<title>Visible</title>"}),
    )
    .await
    .unwrap();
    let mut work = working_session(&mut session).await.unwrap();
    work.session.jar.set_from_response(
        "https://example.test/",
        &["bulk=yes; Path=/; Secure; HttpOnly".into()],
        0.0,
    );
    session
        .live_command(
            &json!({}),
            crate::retained::LiveCommand::Cookie(json!({
                "name":"native","value":"yes","domain":"example.test","path":"/"
            })),
        )
        .await
        .unwrap();
    finish_work(&mut session, work).await.unwrap();
    let snapshot = session
        .live_command(&json!({}), crate::retained::LiveCommand::Snapshot)
        .await
        .unwrap();
    let jar = CookieJar::from_storage_state(snapshot["cookies"].as_str().unwrap());
    let cookies = jar.cookie_header("https://example.test/", 0.0);
    assert!(cookies.contains("bulk=yes"), "{cookies}");
    assert!(cookies.contains("native=yes"), "{cookies}");
    assert!(
        jar.all()
            .iter()
            .find(|cookie| cookie.name == "bulk")
            .unwrap()
            .http_only
    );
    assert_eq!(snapshot["url"], "https://example.test/visible");
}

#[tokio::test]
async fn service_pacing_is_at_the_actual_queued_navigation_boundary() {
    let server = server().await;
    let mut session = Session::default();
    let mut owner = Owner::new(&mut session, "paced-UA".into());
    owner.pacing = Pacing::new(100);
    let (sender, receiver) = mpsc::channel(2);
    let (first, first_result) = oneshot::channel();
    let (second, second_result) = oneshot::channel();
    sender
        .send(Request::Navigate {
            url: format!("{}/seed", server.base),
            reply: first,
        })
        .await
        .unwrap();
    sender
        .send(Request::Navigate {
            url: format!("{}/next", server.base),
            reply: second,
        })
        .await
        .unwrap();
    // Both admissions already sit in the queue before the owner can start them.
    drop(sender);
    owner.serve(receiver, None).await;
    assert_eq!(first_result.await.unwrap().unwrap().title, "Seed");
    assert_eq!(second_result.await.unwrap().unwrap().title, "Next");
    let first = server.hits("/seed")[0].started;
    let second = server.hits("/next")[0].started;
    assert!(second.duration_since(first) >= Duration::from_millis(80));
}

#[tokio::test]
async fn host_robots_lookup_uses_cookie_authority_even_when_the_ui_origin_differs() {
    let server = server().await;
    let mut session = Session::default();
    session.load(
        "https://unrelated-ui.test/visible",
        "<title>Visible</title>",
    );
    session.jar.set_from_response(
        &server.base,
        &["auth=kept; Path=/; SameSite=Strict".into()],
        0.0,
    );
    session.headers.insert("x-owned".into(), "present".into());
    let mut owner = Owner::new(&mut session, "robots-UA".into());
    let response = owner
        .fetch_robots(&format!("{}/robots.txt", server.base))
        .await
        .unwrap();
    assert_eq!(response.0, 200);
    assert_eq!(owner.session.url, "https://unrelated-ui.test/visible");
    let request = server.hits("/robots.txt")[0].headers.clone();
    assert!(request.contains("auth=kept"), "{request}");
    assert!(
        request.to_ascii_lowercase().contains("x-owned: present"),
        "{request}"
    );
    assert!(owner
        .session
        .jar
        .cookie_header(&server.base, 0.0)
        .contains("fromrobots=yes"));
}

#[tokio::test]
async fn learned_robots_delay_uses_the_actual_ua_and_only_paces_its_host() {
    let text = "User-agent: paced-agent\nCrawl-delay: 0.08\nUser-agent: *\nCrawl-delay: 0.001\n";
    let primary = server_with_robots_policy(text).await;
    let other = server().await;
    let mut session = Session::default();
    let mut owner = Owner::new(&mut session, "paced-agent/1".into());
    owner
        .fetch_robots(&format!("{}/robots.txt", primary.base))
        .await
        .unwrap();
    let headers = primary.hits("/robots.txt")[0].headers.to_ascii_lowercase();
    assert!(headers.contains("user-agent: paced-agent/1"), "{headers}");
    let learned = owner.pacing.hosts[&turbo_surf_core::url::host_of(&primary.base).unwrap()]
        .last_started
        .unwrap();
    let unrelated = tokio::time::Instant::now();
    let (reply, result) = oneshot::channel();
    owner
        .navigate(&format!("{}/next", other.base), reply, None)
        .await;
    assert!(result.await.unwrap().is_ok());
    let other_key = turbo_surf_core::url::host_of(&other.base).unwrap();
    assert_eq!(owner.pacing.hosts[&other_key].robots_delay, Duration::ZERO);
    assert!(owner.pacing.hosts[&other_key].last_started.unwrap() >= unrelated);
    let (reply, result) = oneshot::channel();
    owner
        .navigate(&format!("{}/next", primary.base), reply, None)
        .await;
    assert!(result.await.unwrap().is_ok());
    let key = turbo_surf_core::url::host_of(&primary.base).unwrap();
    assert_eq!(
        owner.pacing.hosts[&key].robots_delay,
        Duration::from_millis(80)
    );
    assert!(
        owner.pacing.hosts[&key]
            .last_started
            .unwrap()
            .duration_since(learned)
            >= Duration::from_millis(80)
    );
}

#[tokio::test]
async fn pacing_retains_the_strictest_host_delay_and_rejects_invalid_policy_values() {
    let mut pacing = Pacing::new(7);
    pacing.before("not-a-url").await;
    pacing
        .observe_robots(
            "not-a-url",
            "ua",
            &(200, "User-agent: *\nCrawl-delay: 1".into()),
        )
        .await;
    pacing
        .observe_robots(
            "data:robots",
            "ua",
            &(200, "User-agent: *\nCrawl-delay: 1".into()),
        )
        .await;
    assert!(pacing.hosts.is_empty());
    let url = "https://example.test/robots.txt";
    for (status, body) in [
        (404, "User-agent: *\nCrawl-delay: 10"),
        (200, "User-agent: *\nCrawl-delay: 0.003"),
        (200, "User-agent: *\nCrawl-delay: 0.001"),
        (200, "User-agent: *\nCrawl-delay: NaN"),
        (200, "User-agent: *\nCrawl-delay: 999999999"),
        (200, "User-agent: *\nCrawl-delay: -1"),
    ] {
        pacing
            .observe_robots(url, "ua", &(status, body.into()))
            .await;
    }
    assert_eq!(pacing.minimum, Duration::from_millis(7));
    assert_eq!(
        pacing.hosts["example.test"].robots_delay,
        Duration::from_millis(3)
    );
    let before = pacing.hosts["example.test"].last_started.unwrap();
    pacing.before("https://example.test/page").await;
    assert!(
        pacing.hosts["example.test"]
            .last_started
            .unwrap()
            .duration_since(before)
            >= Duration::from_millis(7)
    );
}

#[tokio::test]
async fn a_canceled_reply_also_cancels_a_pending_politeness_wait() {
    let server = server().await;
    let mut session = Session::default();
    let mut owner = Owner::new(&mut session, "paced".into());
    owner.pacing = Pacing::new(60_000);
    owner.pacing.before(&server.base).await;
    let (reply, result) = oneshot::channel();
    let url = format!("{}/next", server.base);
    {
        let operation = owner.navigate(&url, reply, None);
        tokio::pin!(operation);
        tokio::select! {
            ()=&mut operation=>panic!("politeness wait finished early"),
            ()=tokio::task::yield_now()=>{},
        }
        drop(result);
        tokio::time::timeout(Duration::from_secs(1), operation)
            .await
            .expect("closed reply must cancel pending policy wait");
    }
    assert!(server.hits("/next").is_empty());
    assert!(owner.session.requests.is_empty());
}

#[test]
fn projection_reports_required_render_failure_with_the_actual_error() {
    let mut session = Session::default();
    session.load(
        "https://example.test/spa",
        "<div id=app></div><script>globalThis.failed=true</script>",
    );
    let response = json!({"status":200,"strategy":{"mode":"undetermined",
        "reason":"sparse script-bearing page needs an actual render probe",
        "signals":{"render_probe_needed":true},"attempts":[{"via":"render","ok":false,
        "error":"Uncaught RangeError: Maximum call stack size exceeded"}]}});
    let nav = project(&session, &response, None).unwrap();
    assert_eq!(nav.status, 200);
    assert!(nav.links.is_empty());
    let error = nav.error.unwrap();
    assert!(error.contains("undetermined"), "{error}");
    assert!(
        error.contains("Maximum call stack size exceeded"),
        "{error}"
    );
}

#[test]
fn successful_final_strategy_keeps_a_recovered_prior_error_out_of_rows() {
    for mode in ["fetch", "render"] {
        let response = json!({"strategy":{"mode":mode,"reason":"actual content established",
            "attempts":[{"via":"render","ok":false,"error":"old failure"},
            {"via":"browser","ok":true}]}});
        assert!(strategy_error(&response).is_none());
    }
    assert!(strategy_error(&json!({"status":200})).is_none());
    assert!(strategy_error(&json!({"strategy":{}})).is_none());
}

#[test]
fn blocked_or_undetermined_strategy_has_an_explicit_bounded_reason() {
    let denied = json!({"strategy":{"mode":"blocked","reason":"actual server denied access",
        "attempts":[{"via":"fetch","ok":false,"status":403}]}});
    assert_eq!(
        strategy_error(&denied).as_deref(),
        Some("Automatic crawl is blocked: actual server denied access")
    );
    let unproven = json!({"strategy":{"mode":"undetermined","reason":null,"attempts":null}});
    assert_eq!(
        strategy_error(&unproven).as_deref(),
        Some("Automatic crawl is undetermined: usable content was not established")
    );
    let large = json!({"strategy":{"mode":"undetermined","reason":"é".repeat(2000),
        "attempts":[{"error":"old"},{"error":"🙂".repeat(2000)}]}});
    let error = strategy_error(&large).unwrap();
    assert_eq!(error.matches('é').count(), 512);
    assert_eq!(error.matches('🙂').count(), 512);
    assert!(!error.contains("old"));
}

#[test]
fn batch_projection_preserves_real_status_and_failure_metadata() {
    let nav = Nav {
        status: 200,
        title: "Shell".into(),
        error: Some("real render error".into()),
        ..Default::default()
    };
    assert_eq!(
        batch_row("https://example.test/spa", &Ok(nav)),
        json!({
        "url":"https://example.test/spa","status":200,"title":"Shell","error":"real render error"})
    );
    let nav = Nav {
        status: 200,
        title: "Ready".into(),
        ..Default::default()
    };
    assert_eq!(
        batch_row("https://example.test/ready", &Ok(nav)),
        json!({
        "url":"https://example.test/ready","status":200,"title":"Ready"})
    );
    assert_eq!(
        batch_row("https://example.test/bad", &Err("network error".into())),
        json!({
        "url":"https://example.test/bad","error":"network error"})
    );
}

#[test]
fn fallback_bulk_ua_is_not_caller_identity_and_does_not_mutate_session() {
    for previous in [None, Some(String::new()), Some("Caller/1".into())] {
        let mut session = Session {
            ua: previous.clone(),
            ..Default::default()
        };
        {
            let owner = Owner::fallback(&mut session, "robots-only/1".into());
            assert_eq!(owner.session.ua, previous);
            assert_eq!(owner.robots_user_agent, "robots-only/1");
            assert!(owner.previous_user_agent.is_none());
        }
        assert_eq!(session.ua, previous);
    }
}

#[tokio::test]
async fn asset_and_resource_fetches_keep_profile_cookies_headers_and_caller_ua() {
    let server = server().await;
    let baseline = turbo_surf_core::fingerprint::default_profile();
    for explicit_ua in [None, Some("CallerAsset/1".to_owned())] {
        let mut session = Session {
            ua: explicit_ua.clone(),
            ..Default::default()
        };
        session.load(
            &format!("{}/visible", server.base),
            "<title>Visible</title>",
        );
        session
            .strategy
            .profiles
            .select_baseline(&server.base)
            .unwrap();
        session
            .headers
            .insert("x-owned".into(), "asset-context".into());
        session.jar.set_from_response(
            &server.base,
            &["initial=kept; Path=/".into()],
            crate::sidecar_tools::now_ms(),
        );
        session
            .client_hints
            .observe(&server.base, Some("Sec-CH-UA-Arch"), false);
        let before = server.hits("/seed").len();
        let bytes = session
            .fetch_asset_bytes(&format!("{}/seed", server.base), Destination::Image)
            .await
            .unwrap();
        assert!(bytes.starts_with(b"<title>Seed</title>"));
        let resource = session
            .fetch_resource(&format!("{}/next", server.base), Destination::Style)
            .await
            .unwrap();
        assert_eq!(resource.status, 200);
        assert_eq!(
            resource.html,
            "<title>Next</title><main>Next static page content.</main>"
        );
        let ua = explicit_ua
            .as_deref()
            .unwrap_or(&baseline.user_agent)
            .to_ascii_lowercase();
        for path in ["/seed", "/next"] {
            let hits = server.hits(path);
            let head = hits[before].headers.to_ascii_lowercase();
            assert!(head.contains(&format!("user-agent: {ua}\r\n")), "{head}");
            assert!(head.contains("x-owned: asset-context\r\n"), "{head}");
            assert!(head.contains("initial=kept"), "{head}");
            assert!(head.contains("sec-ch-ua-arch:"), "{head}");
        }
        assert!(server.hits("/next")[before]
            .headers
            .contains("fromseed=yes"));
        assert_eq!(session.ua, explicit_ua);
        assert_eq!(session.url, format!("{}/visible", server.base));
        assert_eq!(
            session
                .tree()
                .unwrap()
                .query_selector("title")
                .map(|node| session.tree().unwrap().text_content(node)),
            Some("Visible".into())
        );
        assert!(session
            .jar
            .cookie_header(&server.base, crate::sidecar_tools::now_ms())
            .contains("fromseed=yes"));
    }
}
