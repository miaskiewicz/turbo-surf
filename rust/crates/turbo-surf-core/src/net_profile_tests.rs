use super::*;
use crate::request_context::{ProfileOverrides, ProfileSelection};

fn owner(origin: &str) -> ClientHints {
    let mut profiles = ProfileOverrides::default();
    profiles.select_baseline(origin).unwrap();
    ClientHints::default().with_profile_overrides(profiles, ProfileSelection::HostSelected)
}

#[test]
fn each_hop_selects_its_profile_and_explicit_headers_still_win() {
    let hints = owner("https://one.test/");
    let original = crate::fingerprint::profile_at(311);
    let mut opts = FetchOptions {
        profile: Some(&original),
        client_hints: Some(&hints),
        ..Default::default()
    };
    let first = build_headers("https://one.test/start", "GET", &opts);
    let second = build_headers("https://two.test/end", "GET", &opts);
    let baseline = crate::fingerprint::default_profile();
    assert_eq!(first["user-agent"], baseline.user_agent);
    #[cfg(not(feature = "impersonate"))]
    let expected = crate::fingerprint::select("two.test");
    #[cfg(feature = "impersonate")]
    let expected = baseline;
    assert_eq!(second["user-agent"], expected.user_agent);
    assert_eq!(second["sec-ch-ua"], expected.sec_ch_ua);
    opts.headers.insert("User-Agent".into(), "Caller/1".into());
    opts.headers.insert("Accept-Language".into(), "fr".into());
    let explicit = build_headers("https://one.test/", "GET", &opts);
    assert_eq!(explicit["user-agent"], "Caller/1");
    assert_eq!(explicit["accept-language"], "fr");
}

#[cfg(not(feature = "impersonate"))]
async fn serve_once(listener: tokio::net::TcpListener, response: String) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (mut stream, _) =
        tokio::time::timeout(std::time::Duration::from_secs(3), listener.accept())
            .await
            .unwrap()
            .unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        assert_eq!(stream.read(&mut byte).await.unwrap(), 1);
        head.push(byte[0]);
        assert!(head.len() < 32 * 1024);
    }
    stream.write_all(response.as_bytes()).await.unwrap();
    String::from_utf8(head).unwrap()
}

#[cfg(not(feature = "impersonate"))]
async fn distinct_target(
    baseline: &crate::fingerprint::Profile,
) -> (tokio::net::TcpListener, String, crate::fingerprint::Profile) {
    for _ in 0..32 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = format!("http://{}/end", listener.local_addr().unwrap());
        let profile = ProfileSelection::HostSelected.profile_for(&target);
        if profile.user_agent != baseline.user_agent {
            return (listener, target, profile);
        }
    }
    panic!("32 loopback ports did not yield a target UA distinct from the baseline");
}

#[cfg(not(feature = "impersonate"))]
#[tokio::test]
async fn actual_redirect_does_not_carry_first_origin_profile_to_second_port() {
    let a = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let source = format!("http://{}/start", a.local_addr().unwrap());
    let baseline = crate::fingerprint::default_profile();
    let (b, target, target_profile) = distinct_target(&baseline).await;
    assert_ne!(
        baseline.user_agent, target_profile.user_agent,
        "fixture must distinguish leaked baseline"
    );
    let first = tokio::spawn(serve_once(a, format!("HTTP/1.1 302 Found\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")));
    let second = tokio::spawn(serve_once(b, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".into()));
    let hints = owner(&source);
    let response = tokio::time::timeout(
        std::time::Duration::from_secs(4),
        fetch_html(
            &source,
            FetchOptions {
                client_hints: Some(&hints),
                profile: Some(&baseline),
                ..Default::default()
            },
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(response.final_url, target);
    assert_eq!(response.status, 200);
    let first_head = first.await.unwrap();
    let target_head = second.await.unwrap();
    assert!(
        first_head.to_ascii_lowercase().contains(&format!(
            "user-agent: {}\r\n",
            baseline.user_agent.to_ascii_lowercase()
        )),
        "source {source} expected baseline UA {:?}; actual request:\n{first_head}",
        baseline.user_agent
    );
    assert!(
        target_head.to_ascii_lowercase().contains(&format!(
            "user-agent: {}\r\n",
            target_profile.user_agent.to_ascii_lowercase()
        )),
        "target {target} expected selected UA {:?}; actual request:\n{target_head}",
        target_profile.user_agent
    );
}
