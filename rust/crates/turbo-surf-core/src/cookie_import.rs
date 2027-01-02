//! Atomic import of complete browser cookie records.
use super::{key, Cookie, CookieJar};
use std::collections::HashSet;

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

fn valid_value(value: &str) -> bool {
    value
        .bytes()
        .all(|b| matches!(b, 0x21 | 0x23..=0x2b | 0x2d..=0x3a | 0x3c..=0x5b | 0x5d..=0x7e))
}

fn valid_domain(cookie: &Cookie) -> bool {
    let Ok(url) = url::Url::parse(&format!("http://{}/", cookie.domain)) else {
        return false;
    };
    if url.host_str() != Some(cookie.domain.as_str())
        || cookie.domain.starts_with('.')
        || cookie.domain.ends_with('.')
    {
        return false;
    }
    cookie.host_only
        || !(matches!(url.host(), Some(url::Host::Ipv4(_) | url::Host::Ipv6(_)))
            || psl::suffix_str(&cookie.domain) == Some(cookie.domain.as_str()))
}

fn valid_record(cookie: &Cookie) -> bool {
    let path_valid =
        cookie.path.starts_with('/') && !cookie.path.chars().any(|ch| ch.is_control() || ch == ';');
    let expiry_valid = cookie.expires_at.is_finite() || cookie.expires_at == f64::INFINITY;
    let site_valid = matches!(cookie.same_site.as_str(), "lax" | "strict")
        || cookie.same_site == "none" && cookie.secure;
    let prefix_valid = super::prefix_rejected(cookie, &format!("; Path={}", cookie.path));
    valid_name(&cookie.name)
        && valid_value(&cookie.value)
        && cookie.name.len() + cookie.value.len() <= 4096
        && cookie.domain.len() <= 253
        && valid_domain(cookie)
        && path_valid
        && expiry_valid
        && site_valid
        && !prefix_valid
}

impl CookieJar {
    /// Import complete records after their source-origin admission. Invalid batches
    /// leave the jar unchanged. Expired records remove that exact cookie key.
    pub fn import_cookies(&mut self, cookies: Vec<Cookie>, now: f64) -> Result<(), String> {
        if !now.is_finite() || cookies.len() > 3000 {
            return Err("Browser cookie import exceeds bounds or has an invalid clock".into());
        }
        let mut seen = HashSet::with_capacity(cookies.len());
        for cookie in &cookies {
            if !valid_record(cookie)
                || !seen.insert(key(&cookie.domain, &cookie.path, &cookie.name))
            {
                return Err("Browser cookie import contains an invalid or duplicate record".into());
            }
        }
        for cookie in cookies {
            let id = key(&cookie.domain, &cookie.path, &cookie.name);
            let record = (cookie.expires_at > now).then_some(cookie);
            self.write_cookie(id, record);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "cookie_import_tests.rs"]
mod tests;
