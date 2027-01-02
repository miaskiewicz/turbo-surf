use super::*;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn options(urls: &[&str]) -> CrawlOptions {
    CrawlOptions {
        start: urls.iter().map(|url| (*url).into()).collect(),
        backoff_ms: 0,
        ..Default::default()
    }
}

#[test]
fn retry_after_uses_delta_seconds_and_real_http_dates_without_overflow() {
    let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    assert_eq!(retry_after_ms(" 12 ", now), Some(12_000));
    assert_eq!(retry_after_ms("0", now), Some(0));
    let date = httpdate::fmt_http_date(now);
    assert_eq!(
        retry_after_ms(&date, now - Duration::from_nanos(500_000)),
        Some(1)
    );
    assert_eq!(
        retry_after_ms(&date, now + Duration::from_nanos(1)),
        Some(0)
    );
    let later = httpdate::fmt_http_date(now + Duration::from_secs(17));
    assert_eq!(retry_after_ms(&later, now), Some(17_000));
    assert_eq!(
        retry_after_ms(&httpdate::fmt_http_date(now - Duration::from_secs(2)), now),
        Some(0)
    );
    for invalid in ["", " ", "-1", "1.5", "soon", "+1", "1, 2"] {
        assert_eq!(retry_after_ms(invalid, now), None, "{invalid}");
    }
    assert_eq!(retry_after_ms("18446744073709551616", now), Some(u64::MAX));
    assert_eq!(retry_after_ms("18446744073709551615", now), Some(u64::MAX));
}

#[test]
fn retry_backoff_is_bounded_and_never_shortens_the_server_delay() {
    let mut opts = options(&[]);
    opts.backoff_ms = 25;
    assert_eq!(retry_delay(&opts, 0, None, SystemTime::now()), Ok(25));
    assert_eq!(
        retry_delay(&opts, 2, Some("invalid"), SystemTime::now()),
        Ok(100)
    );
    assert_eq!(
        retry_delay(&opts, 0, Some("2"), SystemTime::now()),
        Ok(2000)
    );
    opts.max_retry_delay_ms = 100;
    assert!(retry_delay(&opts, 0, Some("2"), SystemTime::now()).is_err());
    assert!(retry_delay(&opts, u32::MAX, None, SystemTime::now()).is_err());
}

#[test]
fn invalid_options_reject_before_spawning_or_fetching() {
    let mut opts = options(&[]);
    assert!(opts.validate().is_ok());
    for value in [0, 257] {
        opts.concurrency = value;
        assert!(opts.validate().unwrap_err().contains("concurrency"));
    }
    opts.concurrency = 1;
    for value in [0, 257] {
        opts.per_host_concurrency = value;
        assert!(opts.validate().unwrap_err().contains("per_host"));
    }
    opts.per_host_concurrency = 1;
    opts.retry_budget = 17;
    assert!(opts.validate().unwrap_err().contains("retry_budget"));
    opts.retry_budget = 16;
    opts.politeness_ms = 86_400_001;
    assert!(opts.validate().unwrap_err().contains("politeness"));
    opts.politeness_ms = 86_400_000;
    opts.backoff_ms = 60_001;
    assert!(opts.validate().unwrap_err().contains("backoff"));
    opts.backoff_ms = 60_000;
    opts.max_retry_delay_ms = 86_400_001;
    assert!(opts.validate().unwrap_err().contains("max_retry"));
    opts.max_retry_delay_ms = 86_400_000;
    assert!(opts.validate().is_ok());
}

struct Active<'a>(&'a AtomicUsize);
impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}
struct Timed {
    starts: Mutex<Vec<(String, tokio::time::Instant)>>,
    outcomes: Mutex<VecDeque<Result<Nav, String>>>,
    active: AtomicUsize,
    peak: AtomicUsize,
    duration: Duration,
}
impl Timed {
    fn new(outcomes: Vec<Result<Nav, String>>, duration: Duration) -> Self {
        Self {
            starts: Mutex::new(vec![]),
            outcomes: Mutex::new(outcomes.into()),
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            duration,
        }
    }
}
#[async_trait]
impl Navigator for Timed {
    async fn goto(&self, url: &str) -> Result<Nav, String> {
        self.starts
            .lock()
            .unwrap()
            .push((url.into(), tokio::time::Instant::now()));
        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        let _active = Active(&self.active);
        self.peak.fetch_max(active, Ordering::SeqCst);
        tokio::time::sleep(self.duration).await;
        self.outcomes
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| {
                Ok(Nav {
                    url: url.into(),
                    status: 200,
                    ..Default::default()
                })
            })
    }
}
fn outcome(status: u16, retry_after: Option<&str>) -> Result<Nav, String> {
    Ok(Nav {
        status,
        retry_after: retry_after.map(str::to_owned),
        ..Default::default()
    })
}

#[tokio::test(start_paused = true)]
async fn strict_start_spacing_covers_parallel_first_attempts_and_retries() {
    let site = Arc::new(Timed::new(
        vec![outcome(503, None), outcome(200, None), outcome(200, None)],
        Duration::from_millis(1),
    ));
    let mut opts = options(&["https://x.test/a", "https://x.test/b"]);
    opts.concurrency = 4;
    opts.per_host_concurrency = 4;
    opts.politeness_ms = 100;
    let records = crawl(opts, site.clone()).await;
    assert_eq!(records.len(), 2);
    assert!(records.iter().all(|record| record.status == 200));
    let starts = site.starts.lock().unwrap();
    assert_eq!(starts.len(), 3);
    for pair in starts.windows(2) {
        assert!(pair[1].1.duration_since(pair[0].1) >= Duration::from_millis(100));
    }
    assert_eq!(site.peak.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn concurrency_caps_apply_before_yielding_robots_admission() {
    struct YieldGate;
    #[async_trait]
    impl RobotsGate for YieldGate {
        async fn allowed(&self, _: &str, _: &str, _: u64) -> bool {
            tokio::task::yield_now().await;
            true
        }
        async fn crawl_delay(&self, _: &str, _: &str, _: u64) -> Option<f64> {
            tokio::task::yield_now().await;
            None
        }
    }
    let site = Arc::new(Timed::new(vec![], Duration::from_millis(40)));
    let mut opts = options(&["https://x.test/a", "https://x.test/b", "https://x.test/c"]);
    opts.concurrency = 8;
    opts.per_host_concurrency = 1;
    opts.robots = Some(Arc::new(YieldGate));
    assert_eq!(crawl(opts, site.clone()).await.len(), 3);
    assert_eq!(
        site.peak.load(Ordering::SeqCst),
        1,
        "robots await must not open a claim race"
    );
    let site = Arc::new(Timed::new(vec![], Duration::from_millis(40)));
    let mut opts = options(&["https://a.test/", "https://b.test/", "https://c.test/"]);
    opts.concurrency = 2;
    assert_eq!(crawl(opts, site.clone()).await.len(), 3);
    assert_eq!(
        site.peak.load(Ordering::SeqCst),
        2,
        "independent hosts may overlap up to the global cap"
    );
}

#[tokio::test(start_paused = true)]
async fn retry_after_and_transport_backoff_hold_for_actual_attempts() {
    let site = Arc::new(Timed::new(
        vec![
            outcome(429, Some("2")),
            Err("temporary disconnect".into()),
            outcome(200, None),
        ],
        Duration::ZERO,
    ));
    let mut opts = options(&["https://x.test/"]);
    opts.backoff_ms = 25;
    assert_eq!(crawl(opts, site.clone()).await[0].status, 200);
    let starts = site.starts.lock().unwrap();
    assert_eq!(starts.len(), 3);
    assert!(starts[1].1.duration_since(starts[0].1) >= Duration::from_secs(2));
    assert!(starts[2].1.duration_since(starts[1].1) >= Duration::from_millis(50));
}

#[tokio::test]
async fn oversized_retry_after_returns_real_failure_without_early_retry() {
    let site = Arc::new(Timed::new(
        vec![outcome(503, Some("999999999999999999999"))],
        Duration::ZERO,
    ));
    let result = crawl(options(&["https://x.test/"]), site.clone()).await;
    assert_eq!(result[0].status, 503);
    assert!(result[0].error.as_ref().unwrap().contains("no early retry"));
    assert_eq!(site.starts.lock().unwrap().len(), 1);
    let site = Arc::new(Timed::new(vec![Err("disconnect".into())], Duration::ZERO));
    let mut opts = options(&["https://x.test/"]);
    opts.backoff_ms = 1;
    opts.max_retry_delay_ms = 0;
    let result = crawl(opts, site.clone()).await;
    assert_eq!(result[0].status, 0);
    assert!(result[0]
        .error
        .as_ref()
        .unwrap()
        .contains("max_retry_delay"));
    assert_eq!(site.starts.lock().unwrap().len(), 1);
}

struct Delay(f64);
#[async_trait]
impl RobotsGate for Delay {
    async fn allowed(&self, url: &str, _: &str, _: u64) -> bool {
        !url.ends_with("private")
    }
    async fn crawl_delay(&self, _: &str, _: &str, _: u64) -> Option<f64> {
        Some(self.0)
    }
}
#[tokio::test(start_paused = true)]
async fn nonzero_robots_delay_is_strict_and_ignore_override_is_real() {
    let site = Arc::new(Timed::new(vec![], Duration::ZERO));
    let mut opts = options(&[
        "https://x.test/a",
        "https://x.test/b",
        "https://x.test/private",
    ]);
    opts.robots = Some(Arc::new(Delay(0.125)));
    opts.politeness_ms = 25;
    let records = crawl(opts, site.clone()).await;
    assert_eq!(records.len(), 2);
    {
        let starts = site.starts.lock().unwrap();
        assert_eq!(starts.len(), 2);
        assert!(starts[1].1.duration_since(starts[0].1) >= Duration::from_millis(125));
    }
    let mut opts = options(&["https://x.test/private"]);
    opts.robots = None;
    assert_eq!(crawl(opts, site.clone()).await[0].status, 200);
}
#[tokio::test]
async fn invalid_robots_delay_and_invalid_options_never_reach_navigator() {
    for delay in [-1.0, f64::NAN, f64::INFINITY, 86_401.0] {
        let site = Arc::new(Timed::new(vec![], Duration::ZERO));
        let mut opts = options(&["https://x.test/"]);
        opts.robots = Some(Arc::new(Delay(delay)));
        assert!(crawl(opts, site.clone()).await[0]
            .error
            .as_ref()
            .unwrap()
            .contains("Crawl-delay"));
        assert!(site.starts.lock().unwrap().is_empty());
    }
    let site = Arc::new(Timed::new(vec![], Duration::ZERO));
    let mut opts = options(&["https://x.test/"]);
    opts.concurrency = 0;
    assert!(crawl(opts, site.clone()).await[0].error.is_some());
    assert!(site.starts.lock().unwrap().is_empty());
}
#[tokio::test]
async fn dropping_crawl_aborts_the_owned_inflight_navigator_future() {
    let site = Arc::new(Timed::new(vec![], Duration::from_secs(3600)));
    let task = tokio::spawn(crawl(options(&["https://x.test/"]), site.clone()));
    tokio::time::timeout(Duration::from_secs(1), async {
        while site.active.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    tokio::time::timeout(Duration::from_secs(1), async {
        while site.active.load(Ordering::SeqCst) != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(site.starts.lock().unwrap().len(), 1);
}
#[tokio::test]
async fn terminal_errors_count_toward_page_budget_and_zero_pages_do_no_work() {
    let site = Arc::new(Timed::new(vec![Err("dead".into()); 4], Duration::ZERO));
    let mut opts = options(&["https://x.test/a", "https://x.test/b", "https://x.test/c"]);
    opts.max_pages = 1;
    opts.concurrency = 1;
    opts.retry_budget = 0;
    assert_eq!(crawl(opts, site.clone()).await.len(), 1);
    assert_eq!(site.starts.lock().unwrap().len(), 1);
    let mut opts = options(&["https://x.test/no"]);
    opts.max_pages = 0;
    assert!(crawl(opts, site.clone()).await.is_empty());
    assert_eq!(site.starts.lock().unwrap().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_second_origin_can_raise_the_host_delay_without_reusing_the_old_slot() {
    struct Origins;
    #[async_trait]
    impl RobotsGate for Origins {
        async fn allowed(&self, _: &str, _: &str, _: u64) -> bool {
            true
        }
        async fn crawl_delay(&self, origin: &str, _: &str, _: u64) -> Option<f64> {
            Some(if origin.starts_with("https:") {
                0.125
            } else {
                0.025
            })
        }
    }
    let (tx, _rx) = mpsc::unbounded_channel();
    let mut opts = options(&[]);
    opts.robots = Some(Arc::new(Origins));
    let ctx = Ctx {
        shared: Arc::new(Mutex::new(Shared {
            frontier: Frontier::new(),
            host_state: HashMap::new(),
            start_hosts: HashMap::new(),
            produced: 0,
            active: 0,
        })),
        opts: Arc::new(opts),
        nav: Arc::new(Timed::new(vec![], Duration::ZERO)),
        tx,
        started: tokio::time::Instant::now(),
    };
    resolve_politeness(&ctx, "x.test", "http://x.test/", now_ms())
        .await
        .unwrap();
    admit_attempt(&ctx, "x.test", 0).await;
    tokio::time::advance(Duration::from_millis(10)).await;
    resolve_politeness(&ctx, "x.test", "https://x.test/", now_ms())
        .await
        .unwrap();
    resolve_politeness(&ctx, "x.test", "https://x.test/reused", now_ms())
        .await
        .unwrap();
    let before = tokio::time::Instant::now();
    admit_attempt(&ctx, "x.test", 0).await;
    assert!(before.elapsed() >= Duration::from_millis(115));
    assert_eq!(
        ctx.shared.lock().unwrap().host_mut("x.test").politeness_ms,
        Some(125)
    );
}

#[tokio::test]
async fn cancelling_during_retry_wait_never_sends_a_late_request() {
    let site = Arc::new(Timed::new(vec![outcome(503, Some("60"))], Duration::ZERO));
    let task = tokio::spawn(crawl(options(&["https://x.test/"]), site.clone()));
    tokio::time::timeout(Duration::from_secs(1), async {
        while site.starts.lock().unwrap().is_empty() || site.active.load(Ordering::SeqCst) != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    assert_eq!(site.starts.lock().unwrap().len(), 1);
    assert_eq!(site.active.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn panicking_owned_worker_reports_error_and_retires_the_other_workers() {
    struct Panics;
    #[async_trait]
    impl Navigator for Panics {
        async fn goto(&self, _: &str) -> Result<Nav, String> {
            panic!("test worker failure")
        }
    }
    let result = tokio::time::timeout(
        Duration::from_secs(1),
        crawl(options(&["https://x.test/"]), Arc::new(Panics)),
    )
    .await
    .unwrap();
    assert_eq!(result.len(), 1);
    assert!(result[0]
        .error
        .as_ref()
        .unwrap()
        .contains("Crawl worker failed"));
}

struct ObservedRobots(Arc<Mutex<Vec<tokio::time::Instant>>>);
#[async_trait]
impl RobotsFetcher for ObservedRobots {
    async fn fetch_text(&self, _: &str) -> Result<(u16, String), ()> {
        self.0.lock().unwrap().push(tokio::time::Instant::now());
        tokio::task::yield_now().await;
        Ok((200, "User-agent: *\nCrawl-delay: 0.1\n".into()))
    }
}
#[tokio::test(start_paused = true)]
async fn real_robots_fetch_and_first_page_share_spacing_across_origins_and_cache_hits() {
    let requests = Arc::new(Mutex::new(vec![]));
    let site = Arc::new(Timed::new(vec![], Duration::ZERO));
    let mut opts = options(&["http://x.test/a", "https://x.test/b", "http://x.test/c"]);
    opts.concurrency = 3;
    opts.per_host_concurrency = 2;
    opts.politeness_ms = 25;
    opts.robots = Some(Arc::new(SharedRobots::new(RobotsCache::new(
        ObservedRobots(requests.clone()),
    ))));
    assert_eq!(crawl(opts, site.clone()).await.len(), 3);
    let mut all = requests.lock().unwrap().clone();
    assert_eq!(
        all.len(),
        2,
        "one actual robots fetch per origin; a cached URL is not a request"
    );
    all.extend(site.starts.lock().unwrap().iter().map(|(_, at)| *at));
    all.sort();
    assert_eq!(all.len(), 5);
    for pair in all.windows(2) {
        assert!(pair[1].duration_since(pair[0]) >= Duration::from_millis(100));
    }
}

#[tokio::test(start_paused = true)]
async fn default_robots_prepare_has_no_network_admission_and_cache_refresh_is_real() {
    struct Count(AtomicUsize);
    #[async_trait]
    impl RobotsAdmission for Count {
        async fn before_request(&self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
        fn completed(&self, _: u64) {
            self.0.fetch_add(10, Ordering::SeqCst);
        }
    }
    let count = Count(AtomicUsize::new(0));
    Delay(0.0)
        .prepare("https://x.test/a", "ua", 0, &count)
        .await
        .unwrap();
    assert_eq!(count.0.load(Ordering::SeqCst), 0);
    let calls = Arc::new(Mutex::new(vec![]));
    let gate = SharedRobots::new(RobotsCache::with_ttl(ObservedRobots(calls.clone()), 10));
    gate.prepare("https://x.test/a", "ua", 0, &count)
        .await
        .unwrap();
    gate.prepare("https://x.test/b", "ua", 1, &count)
        .await
        .unwrap();
    assert_eq!(count.0.load(Ordering::SeqCst), 11);
    gate.prepare("https://x.test/c", "ua", 10, &count)
        .await
        .unwrap();
    assert_eq!(count.0.load(Ordering::SeqCst), 22);
    gate.prepare("https://x.test/older-anchor", "ua", 9, &count)
        .await
        .unwrap();
    assert_eq!(
        count.0.load(Ordering::SeqCst),
        22,
        "an older queued clock anchor stays a cache hit"
    );
    assert_eq!(calls.lock().unwrap().len(), 2);
    assert!(gate.prepare("invalid", "ua", 11, &count).await.is_err());
}

#[tokio::test]
async fn real_robots_prepare_rejects_unbounded_delay_and_cancels_owned_fetch() {
    struct Invalid;
    #[async_trait]
    impl RobotsFetcher for Invalid {
        async fn fetch_text(&self, _: &str) -> Result<(u16, String), ()> {
            Ok((200, "User-agent: *\nCrawl-delay: 86401\n".into()))
        }
    }
    let site = Arc::new(Timed::new(vec![], Duration::ZERO));
    let mut opts = options(&["https://x.test/"]);
    opts.robots = Some(Arc::new(SharedRobots::new(RobotsCache::new(Invalid))));
    assert!(crawl(opts, site.clone()).await[0]
        .error
        .as_ref()
        .unwrap()
        .contains("Crawl-delay"));
    assert!(site.starts.lock().unwrap().is_empty());
    struct Blocked(Arc<AtomicUsize>);
    #[async_trait]
    impl RobotsFetcher for Blocked {
        async fn fetch_text(&self, _: &str) -> Result<(u16, String), ()> {
            self.0.fetch_add(1, Ordering::SeqCst);
            let _guard = Active(&self.0);
            std::future::pending().await
        }
    }
    let active = Arc::new(AtomicUsize::new(0));
    let mut opts = options(&["https://x.test/"]);
    opts.robots = Some(Arc::new(SharedRobots::new(RobotsCache::new(Blocked(
        active.clone(),
    )))));
    let task = tokio::spawn(crawl(opts, site.clone()));
    tokio::time::timeout(Duration::from_secs(1), async {
        while active.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    tokio::time::timeout(Duration::from_secs(1), async {
        while active.load(Ordering::SeqCst) != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(site.starts.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn different_nondefault_ports_keep_independent_host_authority_slots() {
    let site = Arc::new(Timed::new(vec![], Duration::from_millis(50)));
    let mut opts = options(&["https://x.test:1/a", "https://x.test:2/b"]);
    opts.concurrency = 2;
    opts.per_host_concurrency = 1;
    opts.politeness_ms = 100;
    assert_eq!(crawl(opts, site.clone()).await.len(), 2);
    assert_eq!(site.peak.load(Ordering::SeqCst), 2);
    let starts = site.starts.lock().unwrap();
    assert!(starts[1].1.duration_since(starts[0].1) < Duration::from_millis(100));
}
