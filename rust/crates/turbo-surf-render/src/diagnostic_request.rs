//! Owned request identity for one diagnostic; normal requests do not use this DTO.
use std::collections::{BTreeMap, BTreeSet};
use turbo_surf_core::fingerprint::{self, Profile};

const MAX_HEADERS: usize = 256;
const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_ORIGINS: usize = 128;
const MAX_LEASE_BYTES: usize = 1024 * 1024;
const IDENTITY: [&str; 3] = ["user-agent", "accept-language", "accept"];

#[derive(Clone, Debug)]
pub struct OriginHeaderLease {
    pub headers: BTreeMap<String, String>,
    /// Milliseconds since Unix epoch; +Infinity is an owner-bound session lease.
    pub expires_at_ms: f64,
}

#[derive(Clone, Copy, Debug)]
pub enum DiagnosticProfileSelection {
    RegistryDefault,
    HostSelected,
}

#[derive(Clone, Debug)]
pub struct DiagnosticRequestSnapshot {
    base_headers: BTreeMap<String, String>,
    leases: BTreeMap<String, OriginHeaderLease>,
    profile: DiagnosticProfileSelection,
}

fn clock(now: f64) -> Result<(), String> {
    if now.is_finite() && now >= 0.0 {
        Ok(())
    } else {
        Err("Invalid diagnostic request clock".into())
    }
}

fn origin(value: &str, origin_only: bool) -> Result<String, String> {
    if value.len() > 16_384 || value.chars().any(char::is_control) || value.contains('\\') {
        return Err("Invalid diagnostic request origin".into());
    }
    let url = url::Url::parse(value).map_err(|_| "Invalid diagnostic request origin")?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Invalid diagnostic request origin".into());
    }
    if origin_only
        && (!matches!(url.path(), "" | "/") || url.query().is_some() || url.fragment().is_some())
    {
        return Err("Diagnostic header lease requires an origin, not a document URL".into());
    }
    Ok(url.origin().ascii_serialization())
}

fn header_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
}

fn add_bytes(total: &mut usize, bytes: usize, cap: usize) -> Result<(), String> {
    *total = total
        .checked_add(bytes)
        .filter(|sum| *sum <= cap)
        .ok_or("Diagnostic request snapshot exceeds its byte bound")?;
    Ok(())
}

fn headers(
    input: &BTreeMap<String, String>,
    lease: bool,
) -> Result<BTreeMap<String, String>, String> {
    if input.len() > MAX_HEADERS {
        return Err("Too many diagnostic request headers".into());
    }
    let mut total = 0;
    let mut seen = BTreeSet::new();
    let mut result = BTreeMap::new();
    for (name, value) in input {
        let lower = name.to_ascii_lowercase();
        if !header_name(name)
            || value
                .bytes()
                .any(|byte| byte == 127 || byte < 32 && byte != b'\t')
        {
            return Err("Invalid diagnostic request header".into());
        }
        if lease
            && (!IDENTITY.contains(&lower.as_str())
                || !seen.insert(lower.clone())
                || value.len() > 8192
                || value.chars().any(char::is_control))
        {
            return Err("Diagnostic lease contains an invalid identity header".into());
        }
        add_bytes(&mut total, name.len(), MAX_HEADER_BYTES)?;
        add_bytes(&mut total, value.len(), MAX_HEADER_BYTES)?;
        // Match native case-insensitive map insertion in the input's stable order.
        result.insert(lower, value.clone());
    }
    Ok(result)
}

impl DiagnosticRequestSnapshot {
    pub fn new(
        base_headers: BTreeMap<String, String>,
        leases: BTreeMap<String, OriginHeaderLease>,
        profile: DiagnosticProfileSelection,
        admitted_at_ms: f64,
    ) -> Result<Self, String> {
        clock(admitted_at_ms)?;
        if leases.len() > MAX_ORIGINS {
            return Err("Too many diagnostic header origins".into());
        }
        let base_headers = headers(&base_headers, false)?;
        let mut retained = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut total = 0;
        for (key, lease) in leases {
            let key = origin(&key, true)?;
            if !seen.insert(key.clone())
                || lease.expires_at_ms.is_nan()
                || lease.expires_at_ms < 0.0
            {
                return Err("Invalid or duplicate diagnostic header lease".into());
            }
            let values = headers(&lease.headers, true)?;
            add_bytes(&mut total, key.len(), MAX_LEASE_BYTES)?;
            for (name, value) in &values {
                add_bytes(&mut total, name.len() + value.len(), MAX_LEASE_BYTES)?;
            }
            if lease.expires_at_ms > admitted_at_ms {
                retained.insert(
                    key,
                    OriginHeaderLease {
                        headers: values,
                        ..lease
                    },
                );
            }
        }
        Ok(Self {
            base_headers,
            leases: retained,
            profile,
        })
    }

    /// Merge before the native redirect loop strips sensitive caller headers.
    pub fn initial_headers(
        &self,
        context_headers: &BTreeMap<String, String>,
    ) -> Result<BTreeMap<String, String>, String> {
        let mut initial = headers(context_headers, false)?;
        initial.extend(self.base_headers.clone());
        headers(&initial, false)
    }

    /// Restore only identity defaults, then apply this hop's unexpired origin lease.
    /// `current_headers` already carries native cross-origin credential stripping.
    pub fn hop_headers(
        &self,
        target: &str,
        initial_headers: &BTreeMap<String, String>,
        current_headers: &mut BTreeMap<String, String>,
        now_ms: f64,
    ) -> Result<(), String> {
        clock(now_ms)?;
        let key = origin(target, false)?;
        let initial = headers(initial_headers, false)?;
        let mut next = headers(current_headers, false)?;
        for name in IDENTITY {
            next.remove(name);
            if let Some(value) = initial.get(name) {
                next.insert(name.into(), value.clone());
            }
        }
        if let Some(lease) = self
            .leases
            .get(&key)
            .filter(|lease| lease.expires_at_ms > now_ms)
        {
            next.extend(lease.headers.clone());
        }
        let next = headers(&next, false)?;
        *current_headers = next;
        Ok(())
    }

    pub fn profile_for(&self, target: &str) -> Profile {
        match self.profile {
            DiagnosticProfileSelection::RegistryDefault => fingerprint::default_profile(),
            DiagnosticProfileSelection::HostSelected => {
                let key =
                    turbo_surf_core::url::host_of(target).unwrap_or_else(|| target.to_owned());
                fingerprint::select(&key)
            }
        }
    }

    pub fn lease_count(&self) -> usize {
        self.leases.len()
    }
}

#[cfg(test)]
#[path = "diagnostic_request_tests.rs"]
mod tests;
