//! Bounded lifecycle and metadata tools over one retained native owner.
use crate::{retained::LiveCommand, Session};
use serde_json::{json, Value};

pub(crate) enum Command {
    State { drain: bool },
    Wait { revision: u64 },
    Popup(Popup),
    Adopt,
    Configure { context_wide: bool, source: String },
    History,
}
pub(crate) struct Popup {
    pub opener: Option<String>,
    pub exclude: Vec<String>,
    pub url: Option<String>,
}
pub(super) fn handles(name: &str) -> bool {
    matches!(
        name,
        "auxiliary_state"
            | "auxiliary_wait"
            | "wait_for_popup"
            | "adopt_target"
            | "target_history"
            | "configure_targets"
    )
}
fn text(args: &Value, key: &str, limit: usize) -> Result<Option<String>, String> {
    args.get(key)
        .map(|value| {
            let value = value
                .as_str()
                .ok_or_else(|| format!("{key} must be a string"))?;
            if value.is_empty() || value.len() > limit {
                return Err(format!("{key} must contain 1..{limit} bytes"));
            }
            Ok(value.to_owned())
        })
        .transpose()
}
fn boolean(args: &Value, key: &str) -> Result<bool, String> {
    args.get(key).map_or(Ok(false), |value| {
        value
            .as_bool()
            .ok_or_else(|| format!("{key} must be a boolean"))
    })
}
fn revision(args: &Value) -> Result<u64, String> {
    let text = text(args, "revision", 20)?.ok_or("revision is required")?;
    let value = text
        .parse::<u64>()
        .map_err(|_| "revision must be canonical decimal u64")?;
    if value.to_string() != text {
        return Err("revision must be canonical decimal u64".into());
    }
    Ok(value)
}
fn exclusions(args: &Value) -> Result<Vec<String>, String> {
    let Some(value) = args.get("exclude") else {
        return Ok(vec![]);
    };
    let values = value
        .as_array()
        .filter(|values| values.len() <= 128)
        .ok_or("exclude must be an array of at most 128 Page IDs")?;
    let mut result = Vec::with_capacity(values.len());
    for value in values {
        let id = value
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 256)
            .ok_or("exclude must contain bounded Page IDs")?;
        if result.iter().any(|prior| prior == id) {
            return Err("exclude contains duplicate Page IDs".into());
        }
        result.push(id.to_owned());
    }
    Ok(result)
}
fn validate_fields(name: &str, args: &Value) -> Result<(), String> {
    let object = args
        .as_object()
        .ok_or("target tool arguments must be an object")?;
    let extra: &[&str] = match name {
        "auxiliary_state" => &["drain"],
        "auxiliary_wait" => &["revision"],
        "wait_for_popup" => &["opener", "exclude", "url"],
        "adopt_target" => &["id", "select", "label"],
        "configure_targets" => &["script", "context_wide"],
        "target_history" => &[],
        _ => return Err("Unknown target tool".into()),
    };
    for key in object.keys() {
        if ![
            "session_name",
            "target",
            "frame",
            "document_generation",
            "timeout_ms",
        ]
        .contains(&key.as_str())
            && !extra.contains(&key.as_str())
        {
            return Err(format!("Unknown {name} field: {key}"));
        }
    }
    if name != "target_history"
        && (args.get("frame").is_some() || args.get("document_generation").is_some())
    {
        return Err("This lifecycle tool addresses a Page or actor, not a child document".into());
    }
    if matches!(
        name,
        "auxiliary_state" | "auxiliary_wait" | "wait_for_popup"
    ) && args.get("target").is_some()
    {
        return Err("This lifecycle tool is actor-wide; use opener to filter popups".into());
    }
    Ok(())
}
fn configuration(args: &Value) -> Result<Command, String> {
    let source = args
        .get("script")
        .and_then(Value::as_str)
        .ok_or("script must be a string")?;
    if source.len() > 32768 {
        return Err("Target init script exceeds 32 KiB".into());
    }
    let context_wide = boolean(args, "context_wide")?;
    if context_wide && args.get("target").is_some() {
        return Err("context_wide configuration cannot also select target".into());
    }
    Ok(Command::Configure {
        context_wide,
        source: source.into(),
    })
}
fn timeout(args: &Value) -> Result<(), String> {
    if let Some(value) = args.get("timeout_ms") {
        if !value
            .as_u64()
            .is_some_and(|value| (1..=30000).contains(&value))
        {
            return Err("timeout_ms must be an integer between 1 and 30000".into());
        }
    }
    Ok(())
}
fn command(name: &str, args: &Value) -> Result<Command, String> {
    validate_fields(name, args)?;
    timeout(args)?;
    match name {
        "auxiliary_state" => Ok(Command::State {
            drain: boolean(args, "drain")?,
        }),
        "auxiliary_wait" => Ok(Command::Wait {
            revision: revision(args)?,
        }),
        "wait_for_popup" => Ok(Command::Popup(Popup {
            opener: text(args, "opener", 256)?,
            exclude: exclusions(args)?,
            url: text(args, "url", 65536)?,
        })),
        "adopt_target" => {
            text(args, "id", 256)?.ok_or("id is required")?;
            boolean(args, "select")?;
            Ok(Command::Adopt)
        }
        "target_history" => Ok(Command::History),
        "configure_targets" => configuration(args),
        _ => Err("Unknown target tool".into()),
    }
}
fn scoped_arguments(name: &str, args: &Value) -> Result<Value, String> {
    let mut scoped = args.clone();
    if name == "adopt_target" {
        if args
            .get("target")
            .is_some_and(|target| target != &args["id"])
        {
            return Err("adopt_target id conflicts with target".into());
        }
        scoped["target"] = args["id"].clone();
    }
    Ok(scoped)
}
fn admit_result(
    session: &mut Session,
    args: &Value,
    result: &Value,
    label: Option<&str>,
) -> Result<(), String> {
    let target = result["target"]
        .as_str()
        .ok_or("Missing adopted target")?
        .to_owned();
    if boolean(args, "select")? {
        session.accept_live_snapshot(result)?;
        session.target_address.clear_frame()?;
        session
            .live
            .as_mut()
            .ok_or("Retained owner closed")?
            .selected = target.clone();
    }
    session.target_address.attach(label, &target)?;
    Ok(())
}
pub(super) async fn run(session: &mut Session, name: &str, args: &Value) -> Result<Value, String> {
    let command = command(name, args)?;
    let label = if name == "adopt_target" {
        session.target_address.validate_label(args)?
    } else {
        None
    };
    if let Command::Configure { source, .. } = &command {
        turbo_surf_render::validate_init_script(source)?;
    }
    let scoped = scoped_arguments(name, args)?;
    let result = session
        .live_command(&scoped, LiveCommand::Targets(command))
        .await?;
    if name == "adopt_target" {
        admit_result(session, args, &result, label.as_deref())?;
    }
    Ok(if name == "adopt_target" {
        crate::retained_tools::public_snapshot(result)
    } else {
        let mut result = result;
        session.target_address.decorate(&mut result)?;
        result
    })
}
pub(super) fn schemas(list: &mut Vec<Value>) {
    for (name,description,properties,required) in [
        ("auxiliary_state","Read bounded actor lifecycle metadata; drain:true consumes its event queue.",json!({"drain":{"type":"boolean"}}),json!([])),
        ("auxiliary_wait","Wait for a lifecycle revision change while native page work progresses. Decimal revision comes from auxiliary_state.",json!({"revision":{"type":"string","pattern":"^(0|[1-9][0-9]{0,19})$"}}),json!(["revision"])),
        ("wait_for_popup","Wait for exactly one live popup, optionally filtered by opener, exact URL and excluded prior IDs. Does not select it.",json!({"opener":{"type":"string"},"url":{"type":"string","maxLength":65536},"exclude":{"type":"array","maxItems":128,"uniqueItems":true,"items":{"type":"string"}}}),json!([])),
        ("adopt_target","Admit an existing live owner Page, optionally selecting it. No new actor or ownership transfer.",json!({"id":{"type":"string"},"select":{"type":"boolean"},"label":{"type":"string"}}),json!(["id"])),
        ("target_history","Read acknowledged native target history or the addressed child frame's retained response/local history metadata; excludes guest state payloads.",json!({"target":{"type":"string"},"frame":{"type":"string"},"document_generation":{"type":"integer","minimum":1}}),json!([])),
        ("configure_targets","Replace this tool's future guest init script slot for a target or context. Empty source removes only this slot; private driver and session hooks stay intact.",json!({"target":{"type":"string"},"script":{"type":"string","maxLength":32768},"context_wide":{"type":"boolean"}}),json!(["script"])),
    ] {
        let mut properties=properties.as_object().unwrap().clone();
        properties.insert("session_name".into(),json!({"type":"string"}));
        properties.insert("timeout_ms".into(),json!({"type":"integer","minimum":1,"maximum":30000}));
        list.push(json!({"name":name,"description":description,"inputSchema":{"type":"object","additionalProperties":false,"properties":properties,"required":required}}));
    }
}
#[cfg(test)]
#[path = "target_tools_tests.rs"]
mod tests;
