//! Validated bulk-crawl policy over the core scheduler.
use crate::{
    arg_str, fetch_html, json, CrawlOptions, FetchOptions, RobotsCache, RobotsFetcher, Value,
};
use std::sync::Arc;
use turbo_surf_core::crawl::SharedRobots;

const POLICY_KEYS: &[&str] = &[
    "perHostConcurrency",
    "politenessMs",
    "retryBudget",
    "backoffMs",
    "maxRetryDelayMs",
    "robots",
    "userAgent",
];

struct CrawlRobotsFetcher(String);
#[async_trait::async_trait]
impl RobotsFetcher for CrawlRobotsFetcher {
    async fn fetch_text(&self, url: &str) -> Result<(u16, String), ()> {
        let opts = FetchOptions {
            allow_non_html: true,
            headers: std::collections::BTreeMap::from([("user-agent".into(), self.0.clone())]),
            ..Default::default()
        };
        fetch_html(url, opts)
            .await
            .map(|r| (r.status, r.html))
            .map_err(|_| ())
    }
}

fn uint(args: &Value, key: &str, default: u64, min: u64, max: u64) -> Result<u64, String> {
    let Some(value) = args.get(key) else {
        return Ok(default);
    };
    value
        .as_u64()
        .filter(|v| (min..=max).contains(v))
        .ok_or_else(|| format!("crawl: {key} must be an integer between {min} and {max}"))
}

fn same_host(args: &Value) -> Result<bool, String> {
    args.get("sameHost").map_or(Ok(true), |value| {
        value
            .as_bool()
            .ok_or_else(|| "crawl: sameHost must be a boolean".into())
    })
}

fn user_agent(args: &Value) -> Result<String, String> {
    let Some(value) = args.get("userAgent") else {
        return Ok("turbo-surf".into());
    };
    let value = value.as_str().ok_or("crawl: userAgent must be a string")?;
    if value.is_empty()
        || value.len() > 512
        || !value.is_ascii()
        || value.bytes().any(|byte| byte.is_ascii_control())
    {
        return Err("crawl: userAgent must contain 1 to 512 printable ASCII bytes".into());
    }
    Ok(value.into())
}

fn start(args: &Value) -> Result<Vec<String>, String> {
    // Keep the existing array filter for older clients.
    let values = match args.get("start") {
        Some(Value::Array(values)) => values
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        Some(_) => return Err("crawl: start must be an array".into()),
        None => arg_str(args, "url")
            .map(|url| vec![url.to_owned()])
            .unwrap_or_default(),
    };
    if values.len() > 10_000 {
        return Err("crawl: at most 10000 start URLs are allowed".into());
    }
    for url in &values {
        if !turbo_surf_core::url::is_http_url(url) {
            return Err("crawl: start URLs must use http or https".into());
        }
    }
    Ok(values)
}

pub(super) fn options(args: &Value) -> Result<CrawlOptions, String> {
    let mut options = CrawlOptions {
        start: start(args)?,
        max_pages: uint(args, "maxPages", 50, 0, 100_000)? as usize,
        max_depth: uint(args, "maxDepth", 3, 0, 100)? as usize,
        concurrency: uint(args, "concurrency", 4, 1, 256)? as usize,
        per_host_concurrency: uint(args, "perHostConcurrency", 2, 1, 256)? as usize,
        politeness_ms: uint(args, "politenessMs", 0, 0, 86_400_000)?,
        retry_budget: uint(args, "retryBudget", 2, 0, 16)? as u32,
        backoff_ms: uint(args, "backoffMs", 200, 0, 60_000)?,
        max_retry_delay_ms: uint(args, "maxRetryDelayMs", 60_000, 0, 86_400_000)?,
        same_host_only: same_host(args)?,
        user_agent: user_agent(args)?,
        ..Default::default()
    };
    let mode = args
        .get("robots")
        .map(|value| {
            value
                .as_str()
                .ok_or("crawl: robots must be enforce or ignore")
        })
        .transpose()?
        .unwrap_or("ignore");
    match mode {
        "enforce" => {
            options.robots = Some(Arc::new(SharedRobots::new(
                RobotsCache::new(CrawlRobotsFetcher(options.user_agent.clone()))
                    .with_unreachable_disallow(),
            )))
        }
        "ignore" => {}
        _ => return Err("crawl: robots must be enforce or ignore".into()),
    }
    options
        .validate()
        .map_err(|error| format!("crawl: {error}"))?;
    Ok(options)
}

pub(super) fn reject_batch_policy(args: &Value) -> Result<(), String> {
    if POLICY_KEYS.iter().any(|key| args.get(key).is_some()) {
        return Err("batch: politeness, retry, robots and user-agent options require crawl; use crawl with start URLs and maxDepth:0".into());
    }
    Ok(())
}

pub(super) fn schemas(list: &mut [Value]) {
    for tool in list.iter_mut().filter(|tool| tool["name"] == "crawl") {
        tool["description"] = json!("Crawl a site with global/per-host concurrency, strict navigation-attempt and robots-fetch start spacing, bounded Retry-After/backoff and opt-in robots enforcement. Bulk tools use fresh native fetch navigators; redirects and internal fetch hops are not individually governed. Use maxDepth:0 for a bounded set of start URLs; crawl deduplicates URLs. Dropping the call aborts its owned workers.");
        tool["inputSchema"]["properties"] = json!({
            "url":{"type":"string"}, "start":{"type":"array","items":{"type":"string"},"maxItems":10000},
            "maxPages":{"type":"integer","minimum":0,"maximum":100000,"default":50},
            "maxDepth":{"type":"integer","minimum":0,"maximum":100,"default":3},
            "concurrency":{"type":"integer","minimum":1,"maximum":256,"default":4},
            "perHostConcurrency":{"type":"integer","minimum":1,"maximum":256,"default":2},
            "politenessMs":{"type":"integer","minimum":0,"maximum":86400000,"default":0},
            "retryBudget":{"type":"integer","minimum":0,"maximum":16,"default":2},
            "backoffMs":{"type":"integer","minimum":0,"maximum":60000,"default":200},
            "maxRetryDelayMs":{"type":"integer","minimum":0,"maximum":86400000,"default":60000},
            "sameHost":{"type":"boolean","default":true},
            "robots":{"enum":["enforce","ignore"],"default":"ignore","description":"Enforce robots exclusions and Crawl-delay, or explicitly override robots policy."},
            "userAgent":{"type":"string","minLength":1,"maxLength":512,"default":"turbo-surf"},
            "itemSelector":{"type":"string"}
        });
    }
}

#[cfg(test)]
#[path = "crawl_tools_tests.rs"]
mod tests;
