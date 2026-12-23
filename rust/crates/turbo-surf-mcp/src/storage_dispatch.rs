//! Storage shares retained document authentication, deadlines and cancellation.
use crate::{retained::LiveCommand, storage_tools, Session};
use serde_json::Value;

pub(super) async fn run(session: &mut Session, name: &str, args: &Value) -> Result<Value, String> {
    let command = storage_tools::command(name, args)?;
    let limit = command["max_bytes"]
        .as_u64()
        .and_then(|value| usize::try_from(value).ok())
        .ok_or("Invalid storage reply limit")?;
    let result = session
        .live_command(args, LiveCommand::Storage(command))
        .await?;
    storage_tools::project(name, &result, limit)
}

/// Keep storage admission before artifact dispatch and preserve early errors.
pub(super) async fn before_live(
    session: &mut Session,
    name: &str,
    args: &Value,
) -> Option<Result<Value, String>> {
    if storage_tools::handles(name) {
        Some(run(session, name, args).await)
    } else {
        crate::artifact_tools::call(session, name, args).await
    }
}
