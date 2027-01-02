//! Per-isolate defaults. No process environment or host ICU changes.
use deno_core::{v8, JsRuntime};
use serde::{Deserialize, Serialize};
use std::{cell::RefCell, ffi::CString, rc::Rc, sync::OnceLock};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TimezoneSource {
    Host,
    Startup,
    Explicit,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimezoneStatus {
    pub timezone: String,
    pub configured_timezone: Option<String>,
    pub source: TimezoneSource,
    /// All Window and Worker realms in this owner share one default.
    pub scope: String,
}

struct Selection {
    zone: Option<CString>,
    source: TimezoneSource,
}

struct State {
    selection: Selection,
    resolver: v8::Global<v8::Function>,
}

type SharedState = Rc<RefCell<State>>;

pub(super) fn freeze_startup() -> &'static Result<Option<String>, String> {
    static STARTUP: OnceLock<Result<Option<String>, String>> = OnceLock::new();
    STARTUP.get_or_init(|| match std::env::var("TURBO_SURF_TZ") {
        Ok(value) if value.is_empty() => Ok(None),
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => {
            Err("TURBO_SURF_TZ must contain a Unicode timezone identifier".into())
        }
    })
}

fn identifier(value: &str) -> Result<CString, String> {
    if value.is_empty() || value.len() > 256 {
        return Err("Timezone identifier must contain 1 to 256 bytes".into());
    }
    CString::new(value).map_err(|_| "Timezone identifier must not contain NUL".into())
}

fn select(
    explicit: Option<&str>,
    startup: &Result<Option<String>, String>,
) -> Result<Selection, String> {
    if let Some(value) = explicit {
        return Ok(Selection {
            zone: Some(identifier(value)?),
            source: TimezoneSource::Explicit,
        });
    }
    match startup.as_ref().map_err(Clone::clone)? {
        Some(value) => Ok(Selection {
            zone: Some(identifier(value)?),
            source: TimezoneSource::Startup,
        }),
        None => Ok(Selection {
            zone: None,
            source: TimezoneSource::Host,
        }),
    }
}

fn apply(rt: &mut JsRuntime, selection: &Selection) -> Result<(), String> {
    if rt
        .v8_isolate()
        .set_time_zone_override(selection.zone.as_deref())
    {
        Ok(())
    } else {
        Err("Invalid timezone identifier".into())
    }
}

// A private realm prevents page changes to Intl, Reflect or their prototypes
// from changing host status or running guest callbacks during a setter.
fn capture_resolver(rt: &mut JsRuntime) -> Result<v8::Global<v8::Function>, String> {
    deno_core::scope!(scope, rt);
    let context = v8::Context::new(scope, Default::default());
    let scope = &mut v8::ContextScope::new(scope, context);
    let source = v8::String::new(
        scope,
        "(()=>{const F=Intl.DateTimeFormat,r=F.prototype.resolvedOptions,a=Reflect.apply;return ()=>a(r,new F(),[]).timeZone})()",
    )
    .ok_or("Timezone resolver source allocation failed")?;
    let function = v8::Script::compile(scope, source, None)
        .and_then(|script| script.run(scope))
        .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok())
        .ok_or("Timezone resolver initialization failed")?;
    Ok(v8::Global::new(scope, function))
}

fn read_zone(rt: &mut JsRuntime, resolver: &v8::Global<v8::Function>) -> Result<String, String> {
    deno_core::scope!(scope, rt);
    let function = v8::Local::new(scope, resolver);
    let context = function
        .get_creation_context(scope)
        .ok_or("Timezone resolver context unavailable")?;
    let scope = &mut v8::ContextScope::new(scope, context);
    v8::tc_scope!(let scope, scope);
    let receiver = v8::undefined(scope);
    let value = function
        .call(scope, receiver.into(), &[])
        .and_then(|value| v8::Local::<v8::String>::try_from(value).ok())
        .ok_or("Timezone status read failed")?;
    Ok(value.to_rust_string_lossy(scope))
}

fn state(rt: &JsRuntime) -> Result<SharedState, String> {
    rt.op_state()
        .borrow()
        .try_borrow::<SharedState>()
        .cloned()
        .ok_or_else(|| "Timezone state unavailable".into())
}

pub(super) fn install(rt: &mut JsRuntime, explicit: Option<&str>) -> Result<(), String> {
    let selection = select(explicit, freeze_startup())?;
    apply(rt, &selection)?;
    let resolver = capture_resolver(rt)?;
    read_zone(rt, &resolver)?;
    rt.op_state().borrow_mut().put(Rc::new(RefCell::new(State {
        selection,
        resolver,
    })));
    Ok(())
}

pub(super) fn status(rt: &mut JsRuntime) -> Result<TimezoneStatus, String> {
    let state = state(rt)?;
    let state = state.borrow();
    Ok(TimezoneStatus {
        timezone: read_zone(rt, &state.resolver)?,
        configured_timezone: state
            .selection
            .zone
            .as_ref()
            .map(|value| value.to_string_lossy().into_owned()),
        source: state.selection.source,
        scope: "isolate".into(),
    })
}

pub(super) fn set(rt: &mut JsRuntime, explicit: Option<&str>) -> Result<TimezoneStatus, String> {
    let next = select(explicit, freeze_startup())?;
    let state = state(rt)?;
    let mut state = state.borrow_mut();
    apply(rt, &next)?;
    let timezone = match read_zone(rt, &state.resolver) {
        Ok(zone) => zone,
        Err(error) => {
            apply(rt, &state.selection)?;
            return Err(error);
        }
    };
    state.selection = next;
    Ok(TimezoneStatus {
        timezone,
        configured_timezone: state
            .selection
            .zone
            .as_ref()
            .map(|value| value.to_string_lossy().into_owned()),
        source: state.selection.source,
        scope: "isolate".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_reject_empty_nul_and_excessive_bytes() {
        for value in ["".to_owned(), "Asia/\0Kolkata".into(), "x".repeat(257)] {
            assert!(identifier(&value).is_err());
        }
        assert_eq!(identifier("UTC").unwrap().to_bytes(), b"UTC");
        assert_eq!(identifier(&"x".repeat(256)).unwrap().to_bytes().len(), 256);
    }

    #[test]
    fn explicit_selection_overrides_bad_startup_and_reset_keeps_its_error() {
        let bad = Err("startup environment is not Unicode".to_owned());
        let explicit = select(Some("UTC"), &bad).unwrap();
        assert_eq!(explicit.source, TimezoneSource::Explicit);
        assert_eq!(explicit.zone.unwrap().to_bytes(), b"UTC");
        assert_eq!(
            select(None, &bad).err().unwrap(),
            "startup environment is not Unicode"
        );
        assert!(select(Some(""), &Ok(Some("UTC".into()))).is_err());
        assert!(select(None, &Ok(Some("".into()))).is_err());
    }

    #[test]
    fn startup_and_host_selection_are_distinct() {
        let startup = select(None, &Ok(Some("Asia/Kolkata".into()))).unwrap();
        assert_eq!(startup.source, TimezoneSource::Startup);
        assert_eq!(startup.zone.unwrap().to_bytes(), b"Asia/Kolkata");
        let host = select(None, &Ok(None)).unwrap();
        assert_eq!(host.source, TimezoneSource::Host);
        assert!(host.zone.is_none());
    }
}
