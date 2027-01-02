//! Bounded host rules shared by outbound request policies.
use ::url::{Host, Url};

const MAX_PATTERNS: usize = 256;
const MAX_RAW_HOST: usize = 4096;
const MAX_INPUT_BYTES: usize = 65_536;
const MAX_HOST_BYTES: usize = 253;

#[derive(Clone, Debug)]
struct Rule {
    host: Host<String>,
    subdomains: bool,
}
/// Host-only rules: URL schemes, ports and resolved IP-address policy stay with callers.
#[derive(Clone, Debug)]
pub struct HostPatterns(Vec<Rule>);

fn bounded_inputs(entries: &[String]) -> Result<(), String> {
    if entries.is_empty() || entries.len() > MAX_PATTERNS {
        return Err("Host patterns require 1 to 256 entries".into());
    }
    if entries.iter().any(|entry| entry.len() > MAX_RAW_HOST) {
        return Err("Host pattern input exceeds its byte limit".into());
    }
    if entries.iter().map(String::len).sum::<usize>() > MAX_INPUT_BYTES {
        return Err("Host pattern list exceeds its total byte limit".into());
    }
    Ok(())
}
fn pattern_syntax(host: &str) -> Result<(), String> {
    if host.is_empty()
        || host
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
        || host
            .bytes()
            .any(|byte| matches!(byte, b'/' | b'\\' | b'@' | b'?' | b'#' | b'%' | b'*'))
    {
        return Err("Host pattern must contain only a host".into());
    }
    if host.contains(':') && !(host.starts_with('[') && host.ends_with(']')) {
        return Err("Host pattern must not contain a scheme or port".into());
    }
    Ok(())
}
fn canonical_host(source: &str) -> Result<Host<String>, String> {
    let host = Host::parse(source).map_err(|_| "Host pattern has an invalid host")?;
    let Host::Domain(domain) = host else {
        return Ok(host);
    };
    let domain = domain.strip_suffix('.').unwrap_or(&domain);
    if domain.is_empty()
        || domain.len() > MAX_HOST_BYTES
        || domain
            .split('.')
            .any(|label| label.is_empty() || label.len() > 63)
    {
        return Err("Host pattern exceeds domain or label bounds".into());
    }
    Ok(Host::Domain(domain.into()))
}
impl Rule {
    fn parse(source: &str) -> Result<Self, String> {
        let (subdomains, source) = match source.strip_prefix("*.") {
            Some(host) => (true, host),
            None => (false, source),
        };
        pattern_syntax(source)?;
        let host = canonical_host(source)?;
        if subdomains && !matches!(host, Host::Domain(_)) {
            return Err("Wildcard host patterns cannot name an IP address".into());
        }
        Ok(Self { host, subdomains })
    }
    fn matches(&self, host: &Host<String>) -> bool {
        if let (true, Host::Domain(base), Host::Domain(candidate)) =
            (self.subdomains, &self.host, host)
        {
            return candidate == base
                || candidate
                    .strip_suffix(base)
                    .is_some_and(|prefix| prefix.ends_with('.'));
        }
        self.host == *host
    }
}
impl HostPatterns {
    /// Parse exact hosts or `*.domain` rules, which include the bare domain.
    /// One terminal root dot and IDNA/URL-standard IP aliases are canonicalized.
    pub fn parse(entries: &[String]) -> Result<Self, String> {
        bounded_inputs(entries)?;
        entries
            .iter()
            .map(|entry| Rule::parse(entry))
            .collect::<Result<Vec<_>, _>>()
            .map(Self)
    }
    /// Match the parsed URL authority, never a host-looking path, username or query.
    /// A URL with no host (for example `data:` or `blob:`) does not match.
    pub fn matches_url(&self, source: &str) -> bool {
        let Some(host) = Url::parse(source)
            .ok()
            .and_then(|url| url.host_str().and_then(|host| canonical_host(host).ok()))
        else {
            return false;
        };
        self.0.iter().any(|rule| rule.matches(&host))
    }
}

#[cfg(test)]
#[path = "host_patterns_tests.rs"]
mod tests;
