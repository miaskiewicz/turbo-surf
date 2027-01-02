//! One caller-owned guest slot, preserving existing driver and guest bootstrap sources.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone)]
struct Slot {
    baseline: String,
    source: String,
}
#[derive(Clone, Default)]
struct Slots(BTreeMap<Option<u64>, Slot>);
fn replacement(
    slots: &Slots,
    target: Option<u64>,
    baseline: &str,
    source: &str,
) -> Result<(Slots, String), String> {
    if source.len() > 32768 {
        return Err("Target init script exceeds 32 KiB".into());
    }
    let mut next = slots.clone();
    let slot = next.0.entry(target).or_insert_with(|| Slot {
        baseline: baseline.into(),
        source: String::new(),
    });
    slot.source = source.into();
    let combined = if source.is_empty() {
        slot.baseline.clone()
    } else if slot.baseline.is_empty() {
        source.to_owned()
    } else {
        format!("{}\n;\n{}", slot.baseline, source)
    };
    if !source.is_empty() && combined.len() > 32768 {
        return Err("Combined target guest bootstrap exceeds 32 KiB".into());
    }
    if source.is_empty() {
        next.0.remove(&target);
    }
    if next.0.len() > 33 || next.0.values().map(|slot| slot.source.len()).sum::<usize>() > 131072 {
        return Err("Target init slots exceed 33 scopes or 128 KiB total".into());
    }
    Ok((next, combined))
}
fn retained_slots(slots: &Slots, live: &BTreeSet<u64>) -> Slots {
    Slots(
        slots
            .0
            .iter()
            .filter(|(target, _)| target.is_none_or(|target| live.contains(&target)))
            .map(|(target, slot)| (*target, slot.clone()))
            .collect(),
    )
}
fn effective_source(context: &str, target: &str) -> Result<String, String> {
    if context.len().saturating_add(target.len()).saturating_add(1) > 65536 {
        return Err("Effective guest bootstrap exceeds 64 KiB".into());
    }
    Ok(format!("{context}\n{target}"))
}
fn configurations(
    pages: &Pages,
    target: Option<u64>,
    source: &str,
) -> Result<BTreeSet<String>, String> {
    let mut sources = BTreeSet::new();
    if let Some(target) = target {
        pages.targets.get(&target).ok_or("Target page is closed")?;
        sources.insert(effective_source(&pages.bootstrap.init_script, source)?);
    } else {
        if pages.targets.len() > 129 {
            return Err("Bootstrap validation exceeds 129 owned Pages".into());
        }
        sources.insert(effective_source(source, "")?);
        for page in pages.targets.values() {
            sources.insert(effective_source(source, &page.page_bootstrap.init_script)?);
        }
    }
    Ok(sources)
}
fn compile_configurations(rt: &mut OwnedRuntime, sources: BTreeSet<String>) -> Result<(), String> {
    let _activation = rt.activation_key().enter();
    deno_core::scope!(scope, rt);
    v8::tc_scope!(let scope,scope);
    for source in sources {
        let text = v8::String::new(scope, &source).ok_or("Guest bootstrap allocation failed")?;
        if v8::Script::compile(scope, text, None).is_none() {
            return Err("Combined context/target guest bootstrap syntax is invalid".into());
        }
    }
    Ok(())
}
pub(crate) fn has_configured_guest_init<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
) -> bool {
    let target = top_level_identity(scope, context).map(|id| id.0);
    let state = JsRuntime::op_state_from(scope);
    let state = state.borrow();
    state.try_borrow::<Slots>().is_some_and(|slots| {
        slots.0.contains_key(&None)
            || target.is_some_and(|target| slots.0.contains_key(&Some(target)))
    })
}
pub(crate) fn run_configured_guest_init<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    source: &str,
    filename: &str,
) -> Result<(), JsErrorBox> {
    v8::tc_scope!(let scope,scope);
    let code = v8::String::new(scope, source)
        .ok_or_else(|| JsErrorBox::generic("Configured guest init source unavailable"))?;
    let name = v8::String::new(scope, filename)
        .ok_or_else(|| JsErrorBox::generic("Configured guest init origin unavailable"))?;
    let origin = v8::ScriptOrigin::new(
        scope,
        name.into(),
        0,
        0,
        false,
        0,
        None,
        false,
        false,
        false,
        None,
    );
    if v8::Script::compile(scope, code, Some(&origin))
        .and_then(|script| script.run(scope))
        .is_some()
    {
        return Ok(());
    }
    if scope.is_execution_terminating() {
        return Err(JsErrorBox::generic(
            "Configured guest init exceeded execution budget",
        ));
    }
    let error = scope
        .exception()
        .map(|error| error.to_rust_string_lossy(scope))
        .unwrap_or_else(|| "Guest script failed".into());
    scope.reset();
    Err(JsErrorBox::generic(format!(
        "Configured guest init failed ({filename}): {error}"
    )))
}
impl PageSession {
    /// Replace only this host slot for future documents; no guest code is run here.
    pub fn configure_guest_target_bootstrap(
        &mut self,
        target: Option<u64>,
        source: &str,
    ) -> Result<(), String> {
        if let Some(target) = target {
            self.documents(target)?;
        }
        let (next, combined, sources) = {
            let state = self.rt.op_state();
            let state = state.borrow();
            let slots = state.try_borrow::<Slots>().cloned().unwrap_or_default();
            let pages = state.borrow::<Pages>();
            let live = pages
                .targets
                .keys()
                .copied()
                .filter(|target| {
                    pages
                        .events
                        .info(&target.to_string())
                        .is_some_and(|page| !page.closed)
                })
                .collect();
            let slots = retained_slots(&slots, &live);
            let baseline = match target {
                Some(target) => {
                    &pages
                        .targets
                        .get(&target)
                        .ok_or("Target page is closed")?
                        .page_bootstrap
                        .init_script
                }
                None => &pages.bootstrap.init_script,
            };
            let (next, combined) = replacement(&slots, target, baseline, source)?;
            let sources = configurations(pages, target, &combined)?;
            (next, combined, sources)
        };
        // Compile-only: no guest callback or state serialization runs under an OpState borrow.
        compile_configurations(&mut self.rt, sources)?;
        let state = self.rt.op_state();
        let mut state = state.borrow_mut();
        let pages = state.borrow_mut::<Pages>();
        match target {
            Some(target) => {
                pages
                    .targets
                    .get_mut(&target)
                    .ok_or("Target page is closed")?
                    .page_bootstrap
                    .init_script = combined
            }
            None => pages.bootstrap.init_script = combined,
        };
        state.put(next);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slots_preserve_baseline_and_are_atomic_at_all_bounds() {
        let base = Slots::default();
        let (first, text) = replacement(&base, None, "let old=1;", "let next=2;").unwrap();
        assert_eq!(text, "let old=1;\n;\nlet next=2;");
        let (second, text) =
            replacement(&first, None, "must not become baseline", "let next=3;").unwrap();
        assert_eq!(text, "let old=1;\n;\nlet next=3;");
        let (_, text) = replacement(&second, None, "ignored", "").unwrap();
        assert_eq!(text, "let old=1;");
        assert!(replacement(&base, None, "", &";".repeat(32768)).is_ok());
        assert!(replacement(&base, None, "", &";".repeat(32769)).is_err());
        let mut state = base;
        for at in 0..33 {
            state = replacement(&state, Some(at), "", ";").unwrap().0;
        }
        assert!(replacement(&state, None, "", ";").is_err());
        assert_eq!(state.0.len(), 33);
        let released = replacement(&state, Some(0), "", "").unwrap().0;
        assert_eq!(released.0.len(), 32);
        assert!(replacement(&released, None, "", ";").is_ok());
        assert!(replacement(&Slots::default(), None, &";".repeat(32768), ";").is_err());
        let mut state = Slots::default();
        for at in 0..4 {
            state = replacement(&state, Some(at), "", &";".repeat(32768))
                .unwrap()
                .0;
        }
        assert!(replacement(&state, None, "", ";").is_err());
        assert_eq!(state.0.len(), 4);
    }
    #[test]
    fn closed_scope_pruning_preserves_context_live_baselines_and_effective_bounds() {
        let mut slots = Slots::default();
        slots = replacement(&slots, None, "original context", "context")
            .unwrap()
            .0;
        for target in 1..=32 {
            slots = replacement(&slots, Some(target), "original target", "source")
                .unwrap()
                .0;
        }
        let live = BTreeSet::from([7]);
        let retained = retained_slots(&slots, &live);
        assert_eq!(retained.0.len(), 2);
        assert_eq!(retained.0[&Some(7)].baseline, "original target");
        assert!(retained.0.contains_key(&None));
        assert!(replacement(&retained, Some(99), "", "next").is_ok());
        assert_eq!(
            effective_source("let a=1;", "let b=2;").unwrap(),
            "let a=1;\nlet b=2;"
        );
        assert!(effective_source(&";".repeat(65535), "").is_ok());
        assert!(effective_source(&";".repeat(65536), "").is_err());
    }
}
