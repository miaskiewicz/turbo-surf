//! Bounded real HTTP response effects, published only by a successful transaction.
use std::sync::Mutex;
use turbo_surf_core::request_context::RequestContext;

const MAX_HOPS: usize = 16;
const MAX_BYTES: usize = 256 * 1024;
#[derive(Clone)]
pub(super) struct Effect {
    pub context: RequestContext,
    pub url: String,
    pub headers: Vec<(String, String)>,
}
#[derive(Default)]
struct State {
    rows: Vec<Effect>,
    bytes: usize,
    error: bool,
}
#[derive(Default)]
pub(super) struct Journal(Mutex<State>);
fn size(context: &RequestContext, url: &str, headers: &[(String, String)]) -> Option<usize> {
    crate::strategy_profile::origin(url).ok()?;
    if headers.len() > 256 {
        return None;
    }
    let mut bytes = url.len();
    for value in [
        &context.source,
        &context.referrer,
        &context.top_level_source,
        &context.redirect_site,
    ]
    .into_iter()
    .flatten()
    {
        if value.len() > 16384 || value.chars().any(char::is_control) {
            return None;
        }
        bytes = bytes.checked_add(value.len())?;
    }
    for (name, value) in headers {
        if name.len() > 128 || value.len() > 16384 {
            return None;
        }
        bytes = bytes.checked_add(name.len())?.checked_add(value.len())?;
    }
    Some(bytes)
}
impl Journal {
    pub fn record(&self, context: &RequestContext, url: &str, headers: &[(String, String)]) {
        let Ok(mut state) = self.0.lock() else {
            return;
        };
        let total = size(context, url, headers).and_then(|bytes| state.bytes.checked_add(bytes));
        if state.error
            || state.rows.len() == MAX_HOPS
            || total.is_none_or(|bytes| bytes > MAX_BYTES)
        {
            state.error = true;
            return;
        }
        state.bytes = total.unwrap_or_default();
        state.rows.push(Effect {
            context: context.clone(),
            url: url.into(),
            headers: headers.to_vec(),
        });
    }
    pub fn snapshot(&self) -> Result<Vec<Effect>, String> {
        let state = self
            .0
            .lock()
            .map_err(|_| "Compatibility response journal unavailable")?;
        if state.error {
            return Err("Compatibility response journal exceeds bounds".into());
        }
        if state.rows.is_empty() {
            return Err("Compatibility replay has no actual HTTP response source".into());
        }
        Ok(state.rows.clone())
    }
}

#[cfg(test)]
#[path = "strategy_profile_effects_tests.rs"]
mod tests;
