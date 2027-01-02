use super::*;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

struct Responses {
    results: Mutex<VecDeque<Result<(u16, String), ()>>>,
    calls: Arc<AtomicUsize>,
}
#[async_trait]
impl RobotsFetcher for Responses {
    async fn fetch_text(&self, _: &str) -> Result<(u16, String), ()> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.results
            .lock()
            .unwrap()
            .pop_front()
            .expect("fixture response exists")
    }
}
fn cache(results: Vec<Result<(u16, String), ()>>) -> (RobotsCache<Responses>, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    (
        RobotsCache::with_ttl(
            Responses {
                results: Mutex::new(results.into()),
                calls: calls.clone(),
            },
            100,
        ),
        calls,
    )
}
#[tokio::test]
async fn strict_unreachable_policy_denies_server_and_network_errors_but_not_404() {
    for response in [
        Ok((500, "User-agent: *\nAllow: /\n".into())),
        Ok((503, String::new())),
        Ok((599, String::new())),
        Err(()),
    ] {
        let (policy, calls) = cache(vec![response]);
        let mut policy = policy.with_unreachable_disallow();
        assert!(
            !policy
                .allowed("https://x.test/", "different-crawler", 0)
                .await
        );
        assert!(!policy.allowed("https://x.test/private?q=1", "ua", 1).await);
        assert_eq!(policy.crawl_delay("https://x.test", "ua", 2).await, None);
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "deny policy must be memoized"
        );
    }
    for status in [400, 401, 403, 404, 410, 429, 499] {
        let (policy, calls) = cache(vec![Ok((status, "User-agent: *\nDisallow: /\n".into()))]);
        let mut policy = policy.with_unreachable_disallow();
        assert!(
            policy.allowed("https://x.test/public", "ua", 0).await,
            "unavailable{status}"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
#[tokio::test]
async fn strict_cached_failure_expires_and_successful_rules_replace_it() {
    let (policy, calls) = cache(vec![
        Err(()),
        Ok((
            200,
            "User-agent: *\nDisallow: /private\nCrawl-delay: 0.25\n".into(),
        )),
    ]);
    let mut policy = policy.with_unreachable_disallow();
    assert!(!policy.allowed("https://x.test/public", "ua", 0).await);
    assert!(!policy.allowed("https://x.test/other", "ua", 99).await);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(policy.allowed("https://x.test/public", "ua", 100).await);
    assert!(!policy.allowed("https://x.test/private", "ua", 101).await);
    assert_eq!(
        policy.crawl_delay("https://x.test", "ua", 102).await,
        Some(0.25)
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}
#[tokio::test]
async fn legacy_probe_stays_permissive_and_opt_in_clears_its_cached_failure() {
    let (mut policy, calls) = cache(vec![Ok((503, String::new())), Ok((503, String::new()))]);
    assert!(policy.allowed("https://x.test/public", "ua", 0).await);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let mut strict = policy.with_unreachable_disallow();
    assert!(!strict.allowed("https://x.test/public", "ua", 1).await);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "old permissive cache must not survive strict opt-in"
    );
}
