//! Retained predicate waits and the native initial-hydration continuation.
use crate::{
    retained::{LiveCommand, Wait},
    Session,
};
use serde_json::{json, Value};

const MAX_EXPRESSION: usize = 1024 * 1024;

pub(super) fn handles(name: &str) -> bool {
    matches!(
        name,
        "wait_for_function" | "initial_hydration_status" | "continue_initial_hydration"
    )
}

fn expression(args: &Value) -> Result<&str, String> {
    let source = args
        .get("expr")
        .and_then(Value::as_str)
        .ok_or("expr must be a string")?;
    if source.trim().is_empty() || source.len() > MAX_EXPRESSION {
        return Err("expr must contain 1 to 1048576 bytes of JavaScript".into());
    }
    Ok(source)
}

fn command(name: &str, args: &Value) -> Result<LiveCommand, String> {
    match name {
        "wait_for_function" => Ok(LiveCommand::Wait(Wait::Function(expression(args)?.into()))),
        "initial_hydration_status" => Ok(LiveCommand::InitialHydration(false)),
        "continue_initial_hydration" => Ok(LiveCommand::InitialHydration(true)),
        _ => Err("Unknown retained wait tool".into()),
    }
}

pub(super) async fn run(session: &mut Session, name: &str, args: &Value) -> Result<Value, String> {
    let result = session.live_command(args, command(name, args)?).await?;
    if name == "wait_for_function" {
        session.accept_live_snapshot(&result)?;
        return Ok(crate::retained_tools::public_snapshot(result));
    }
    Ok(result)
}

/// Await actual predicate results rather than treating a Promise as truthy.
pub(super) fn predicate(source: &str) -> String {
    format!("(async()=>{{const candidate=({source}\n);return !!(await (typeof candidate==='function'?candidate():candidate));}})()")
}

pub(super) fn initial_status(page: &turbo_surf_render::PageSession) -> Value {
    let diagnostics = page.hydration_diagnostics();
    json!({"timedOut":diagnostics.budget_exceeded,
        "initialProgress":diagnostics.progress,"initialError":diagnostics.open_error})
}

/// A separate initial load allowance permits a bounded unfinished-load handoff.
pub(super) fn initial_budget(args: &Value, command_budget: u64) -> Result<Option<u64>, String> {
    let Some(value) = args.get("initial_hydration_budget_ms") else {
        return Ok(None);
    };
    let value = value
        .as_u64()
        .ok_or("initial_hydration_budget_ms must be an unsigned integer")?;
    if value == 0 || value > command_budget {
        return Err("initial_hydration_budget_ms must be between 1 and timeout_ms".into());
    }
    Ok(Some(value))
}

pub(super) fn schemas(list: &mut Vec<Value>) {
    for tool in list.iter_mut().filter(|tool| tool["name"] == "create_page") {
        tool["inputSchema"]["properties"]["initial_hydration_budget_ms"] = json!({"type":"integer","minimum":1,"maximum":30000,"description":"Optional native initial-load allowance, no greater than timeout_ms. If genuine load work remains, return its bounded partial state; initial_hydration_status reports the original result and continue_initial_hydration resumes the authenticated load. This is not a debugger pause."});
    }

    for (name, description) in [
        ("wait_for_function", "Poll expr in the live addressed document until its result is truthy. A function expression is invoked; Promises are awaited. Exceptions, rejections and the wall-clock timeout reject. Requires create_page."),
        ("initial_hydration_status", "Read the retained actor root's original native bootstrap diagnostics: timedOut, initialProgress and initialError. This is the initial capture, not a fresh readiness claim. Child frames and popup targets are rejected."),
        ("continue_initial_hydration", "Continue the authenticated actor-root initial hydration through the existing native continuation. Returns outcome reached, host-reply or superseded; unavailable continuations reject. Child frames and popup targets are rejected."),
    ] {
        let mut properties = json!({"session_name":{"type":"string"},"target":{"type":"string"},
            "frame":{"type":"string"},"document_generation":{"type":"integer","minimum":1},
            "timeout_ms":{"type":"integer","minimum":1,"maximum":30000}});
        let required = if name == "wait_for_function" {
            properties["expr"] = json!({"type":"string","minLength":1,"maxLength":MAX_EXPRESSION});
            json!(["expr"])
        } else { json!([]) };
        list.push(json!({"name":name,"description":description,"inputSchema":{
            "type":"object","properties":properties,"required":required,"additionalProperties":false
        }}));
    }
}

#[cfg(test)]
#[path = "wait_tools_tests.rs"]
mod tests;
