//! Bounded performance observations over the retained native document.
use crate::{
    retained::{LiveCommand, ReadCommand},
    Session,
};
use serde_json::{json, Value};

pub(super) fn handles(name: &str) -> bool {
    name == "performance"
}

fn max_resources(args: &Value) -> Result<usize, String> {
    match args.get("max_resources") {
        None => Ok(100),
        Some(value) => value
            .as_u64()
            .filter(|limit| *limit <= 256)
            .map(|limit| limit as usize)
            .ok_or_else(|| "max_resources must be an integer from 0 to 256".into()),
    }
}

pub(super) async fn run(session: &mut Session, args: &Value) -> Result<Value, String> {
    let limit = max_resources(args)?;
    session
        .live_command(
            args,
            LiveCommand::NativeRead(ReadCommand::Performance(limit)),
        )
        .await
}

pub(super) fn schemas(list: &mut Vec<Value>) {
    list.push(json!({"name":"performance","description":"Read trusted observed navigation phases and bounded parser/declarative resource timing for one retained document. Unobserved phases are null; DNS/TLS/transfer sizes and paint vitals are explicitly unavailable. Nondestructive synchronous collector; the tool keeps the normal native-read progress and deadline policy. Requires create_page.","inputSchema":{"type":"object","additionalProperties":false,"properties":{
        "session_name":{"type":"string"},"target":{"type":"string"},"frame":{"type":"string"},"document_generation":{"type":"integer","minimum":1},"timeout_ms":{"type":"integer","minimum":1,"maximum":30000},"max_resources":{"type":"integer","minimum":0,"maximum":256,"default":100}
    }}}));
}

#[cfg(test)]
#[path = "performance_tools_tests.rs"]
mod tests;
