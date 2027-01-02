use crate::Session;
use serde_json::{json, Value};

pub(crate) fn set_mode(session: &mut Session, args: &Value) -> Result<Value, String> {
    let mode = match args.get("mode") {
        None => "no-js",
        Some(value) => value.as_str().ok_or("mode must be a string")?,
    };
    if !["no-js", "fetch", "fast", "secure", "js", "render", "auto"].contains(&mode) {
        return Err("mode must be no-js, fetch, fast, secure, js, render or auto".into());
    }
    let selected: Option<turbo_surf_render::AnimationPolicy> = args
        .get("animations")
        .map(|value| serde_json::from_value(value.clone()))
        .transpose()
        .map_err(|error| format!("Invalid animation presentation policy: {error}"))?;
    let previous_strategy = session.strategy.clone();
    if mode == "auto" {
        crate::strategy_tools::configure(session, args)?;
    }
    if let Some(policy) = selected {
        if let Err(error) = session.browsing_storage.set_animation_policy(policy) {
            session.strategy = previous_strategy;
            return Err(error);
        }
    }
    session.mode = mode.to_string();
    // Mode-only calls retain their original protocol result shape.
    let mut result = json!({"mode": session.mode});
    if let Some(policy) = selected {
        result["animations"] = json!(policy);
    }
    Ok(result)
}

#[cfg(test)]
#[path = "render_policy_tests.rs"]
mod tests;
