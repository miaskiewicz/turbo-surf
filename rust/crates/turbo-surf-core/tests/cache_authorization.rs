use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use turbo_surf_core::{
    http_cache::{CacheMode, HttpCache},
    net::{self, BeforeRequestFuture, BeforeRequestGuard, FetchOptions},
    request_context::RequestContext,
};

async fn cache_server() -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            socket.read_exact(&mut byte).await.unwrap();
            head.extend(byte);
        }
        socket.write_all(b"HTTP/1.1 200 OK\r\nCache-Control: max-age=3600\r\nContent-Type: text/plain\r\nContent-Length: 4\r\nConnection: close\r\n\r\nbody").await.unwrap();
    });
    (url, server)
}

fn options(cache: &HttpCache, mode: CacheMode) -> FetchOptions<'_> {
    FetchOptions {
        http_cache: Some(cache),
        cache_mode: mode,
        allow_non_html: true,
        ..Default::default()
    }
}

#[tokio::test]
async fn reusable_cache_still_authorizes_and_releases_the_native_guard() {
    let (url, server) = cache_server().await;
    let cache = HttpCache::default();
    assert_eq!(
        net::fetch_bytes(&url, options(&cache, CacheMode::Default))
            .await
            .unwrap()
            .1,
        b"body"
    );
    server.await.unwrap();
    let releases = Arc::new(AtomicUsize::new(0));
    let before = |_, _, _, _| -> BeforeRequestFuture {
        let releases = releases.clone();
        Box::pin(async move {
            tokio::task::yield_now().await;
            Ok(BeforeRequestGuard::new(move || {
                releases.fetch_add(1, Ordering::SeqCst);
            }))
        })
    };
    let mut cached = options(&cache, CacheMode::OnlyIfCached);
    cached.before_request = Some(&before);
    assert_eq!(net::fetch_bytes(&url, cached).await.unwrap().1, b"body");
    assert_eq!(releases.load(Ordering::SeqCst), 1);
    let denied = |_, _, _, _| -> BeforeRequestFuture {
        Box::pin(async {
            Err(net::HttpError {
                message: "native authorization denied".into(),
                code: net::ErrorCode::Network,
            })
        })
    };
    for mode in [CacheMode::Default, CacheMode::OnlyIfCached] {
        let mut cached = options(&cache, mode);
        cached.before_request = Some(&denied);
        assert_eq!(
            net::fetch_stream(&url, cached).await.err().unwrap().message,
            "native authorization denied"
        );
    }
}

#[tokio::test]
async fn cache_lookup_observes_native_effects_after_async_authorization() {
    let (url, server) = cache_server().await;
    let cache = HttpCache::default();
    assert_eq!(
        net::fetch_bytes(&url, options(&cache, CacheMode::Default))
            .await
            .unwrap()
            .1,
        b"body"
    );
    server.await.unwrap();
    let releases = Arc::new(AtomicUsize::new(0));
    let before = |_, target: String, _, _| -> BeforeRequestFuture {
        let cache = cache.clone();
        let releases = releases.clone();
        Box::pin(async move {
            tokio::task::yield_now().await;
            cache.observe_response(
                &RequestContext::default(),
                &target,
                &[("clear-site-data".into(), "\"cache\"".into())],
            );
            Ok(BeforeRequestGuard::new(move || {
                releases.fetch_add(1, Ordering::SeqCst);
            }))
        })
    };
    let mut cached = options(&cache, CacheMode::OnlyIfCached);
    cached.before_request = Some(&before);
    assert_eq!(
        net::fetch_stream(&url, cached).await.err().unwrap().message,
        "HTTP cache miss"
    );
    assert_eq!(releases.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn legacy_validation_and_cookies_survive_native_authorization() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            socket.read_exact(&mut byte).await.unwrap();
            head.extend(byte);
        }
        let head = String::from_utf8(head).unwrap().to_ascii_lowercase();
        assert!(head.contains("if-none-match: \"old\"\r\n"));
        assert!(head.contains("cookie: request=seed\r\n"));
        assert!(head.contains("x-authored: yes\r\n"));
        socket.write_all(b"HTTP/1.1 304 Not Modified\r\nSet-Cookie: response=ok; Path=/\r\nConnection: close\r\n\r\n").await.unwrap();
    });
    let mut legacy = turbo_surf_core::cache::ResponseCache::new();
    legacy.store(&url, Some("\"old\"".into()), None, "cached body");
    let mut jar = turbo_surf_core::cookies::CookieJar::new();
    jar.set_from_response(&url, &["request=seed; Path=/".into()], 1.0);
    let before =
        |_, _, _, headers: std::collections::BTreeMap<String, String>| -> BeforeRequestFuture {
            Box::pin(async move {
                assert_eq!(
                    headers,
                    std::collections::BTreeMap::from([("x-authored".into(), "yes".into())])
                );
                tokio::task::yield_now().await;
                Ok(BeforeRequestGuard::default())
            })
        };
    let response = net::fetch_html(
        &url,
        FetchOptions {
            headers: std::collections::BTreeMap::from([("x-authored".into(), "yes".into())]),
            cache: Some(&mut legacy),
            jar: Some(&mut jar),
            now: 1.0,
            before_request: Some(&before),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(response.status, 304);
    assert_eq!(response.html, "cached body");
    assert!(jar.cookie_header(&url, 1.0).contains("response=ok"));
    server.await.unwrap();
}
