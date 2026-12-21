//! Persistent session hooks; a shared transaction keeps actor and registry in sync.
use crate::{
    retained::{LiveCommand, MAX_COMMAND_MS},
    Session,
};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex,
};
use turbo_surf_render::InitScript;
static NEXT: AtomicU64 = AtomicU64::new(1);
#[derive(Clone)]
pub(super) struct Registry(Arc<Mutex<State>>);
#[derive(Clone)]
struct State {
    namespace: u64,
    next: u64,
    revision: u64,
    scripts: Vec<InitScript>,
}
impl Default for Registry {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(State {
            namespace: NEXT.fetch_add(1, Ordering::Relaxed),
            next: 0,
            revision: 0,
            scripts: vec![],
        })))
    }
}
pub(crate) struct Change {
    registry: Registry,
    revision: u64,
    state: State,
    pub id: String,
}
impl Change {
    pub(crate) fn commit_with(
        self,
        apply: impl FnOnce(&[InitScript]) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut current = self
            .registry
            .0
            .lock()
            .map_err(|_| "Init registry unavailable")?;
        if current.revision != self.revision {
            return Err("Init registry changed; retry the request".into());
        }
        apply(&self.state.scripts)?;
        *current = self.state;
        Ok(())
    }
}
impl Registry {
    fn snapshot(&self) -> Result<State, String> {
        self.0
            .lock()
            .map(|state| state.clone())
            .map_err(|_| "Init registry unavailable".into())
    }
    pub(crate) fn scripts(&self) -> Result<Vec<InitScript>, String> {
        Ok(self.snapshot()?.scripts)
    }
    fn add(&self, source: String, all_frames: bool) -> Result<Change, String> {
        let mut state = self.snapshot()?;
        let revision = state.revision;
        if state.scripts.len() >= 32
            || source.len() > 32768
            || state
                .scripts
                .iter()
                .map(|script| script.source.len())
                .sum::<usize>()
                .saturating_add(source.len())
                > 131072
        {
            return Err(
                "Init scripts exceed 32 entries, 32 KiB per source or 128 KiB total".into(),
            );
        }
        state.next = state
            .next
            .checked_add(1)
            .ok_or("Init script IDs exhausted")?;
        state.revision = state
            .revision
            .checked_add(1)
            .ok_or("Init script revisions exhausted")?;
        let id = format!("init-{:x}-{:x}", state.namespace, state.next);
        state.scripts.push(InitScript {
            id: id.clone(),
            source,
            all_frames,
        });
        Ok(Change {
            registry: self.clone(),
            revision,
            state,
            id,
        })
    }
    fn remove(&self, id: &str) -> Result<Change, String> {
        let mut state = self.snapshot()?;
        let revision = state.revision;
        let at = state
            .scripts
            .iter()
            .position(|script| script.id == id)
            .ok_or("Unknown init script ID")?;
        state.scripts.remove(at);
        state.revision = state
            .revision
            .checked_add(1)
            .ok_or("Init script revisions exhausted")?;
        Ok(Change {
            registry: self.clone(),
            revision,
            state,
            id: id.into(),
        })
    }
}
fn flag(args: &Value) -> Result<bool, String> {
    args.get("all_frames").map_or(Ok(false), |value| {
        value
            .as_bool()
            .ok_or_else(|| "all_frames must be a boolean".into())
    })
}
fn source(args: &Value) -> Result<String, String> {
    match (args.get("script"), args.get("path")) {
        (Some(Value::String(source)), None) => Ok(source.clone()),
        (None, Some(Value::String(path))) if !path.is_empty() && path.len() <= 8192 => {
            use std::io::Read;
            let metadata =
                std::fs::metadata(path).map_err(|error| format!("Init script file: {error}"))?;
            if !metadata.is_file() || metadata.len() > 32768 {
                return Err("Init script path must name a regular file of at most 32 KiB".into());
            }
            let file =
                std::fs::File::open(path).map_err(|error| format!("Init script file: {error}"))?;
            let mut bytes = vec![];
            file.take(32769)
                .read_to_end(&mut bytes)
                .map_err(|error| format!("Init script file: {error}"))?;
            if bytes.len() > 32768 {
                return Err("Init script exceeds 32 KiB".into());
            }
            String::from_utf8(bytes).map_err(|_| "Init script file must be UTF-8".into())
        }
        _ => Err("Supply exactly one string: script or path".into()),
    }
}
pub(super) fn handles(name: &str) -> bool {
    matches!(
        name,
        "init_script_add" | "init_script_remove" | "init_scripts_list"
    )
}
fn timeout(args: &Value) -> Result<u64, String> {
    let value = match args.get("timeout_ms") {
        None => 5_000,
        Some(value) => value
            .as_u64()
            .ok_or("timeout_ms must be an unsigned integer")?,
    };
    if !(1..=MAX_COMMAND_MS).contains(&value) {
        return Err(format!("timeout_ms must be between 1 and {MAX_COMMAND_MS}"));
    }
    Ok(value)
}

async fn prepare_add(registry: &Registry, args: &Value) -> Result<Change, String> {
    let all_frames = flag(args)?;
    let owned = args.clone();
    let source = tokio::task::spawn_blocking(move || source(&owned))
        .await
        .map_err(|_| "Init file worker failed")??;
    let change = registry.add(source.clone(), all_frames)?;
    tokio::task::spawn_blocking(move || turbo_surf_render::validate_init_script(&source))
        .await
        .map_err(|_| "Init syntax task failed")??;
    Ok(change)
}

pub(super) async fn run(session: &mut Session, name: &str, args: &Value) -> Result<Value, String> {
    timeout(args)?;
    if ["target", "frame", "document_generation"]
        .iter()
        .any(|field| args.get(field).is_some())
    {
        return Err("Init scripts belong to the session, not one document".into());
    }
    if name == "init_scripts_list" {
        let scripts = session.init_scripts.scripts()?;
        return Ok(
            json!({"scripts":scripts.iter().map(|script|json!({"id":script.id,"bytes":script.source.len(),"all_frames":script.all_frames})).collect::<Vec<_>>()}),
        );
    }
    let change = if name == "init_script_add" {
        prepare_add(&session.init_scripts, args).await?
    } else {
        session
            .init_scripts
            .remove(args["id"].as_str().ok_or("id must be an init script ID")?)?
    };
    let id = change.id.clone();
    if session.live.is_some() {
        session
            .live_command(args, LiveCommand::InitScripts(change))
            .await?;
    } else {
        change.commit_with(|_| Ok(()))?;
    }
    Ok(json!({"id":id,"registered":name=="init_script_add","future_documents_only":true}))
}
pub(super) fn schemas(list: &mut Vec<Value>) {
    for (name,description) in [("init_script_add","Register bounded classic JS before page JS in future documents. Supply script OR explicit local path; all_frames defaults false. Does not run in existing documents."),("init_script_remove","Remove a registered ID from future document initialization. Does not undo JS already run."),("init_scripts_list","List session init script IDs, byte sizes and frame scope; source content is not returned.")] {
        list.push(json!({"name":name,"description":description,"inputSchema":{"type":"object","additionalProperties":false,"properties":{"session_name":{"type":"string"},"timeout_ms":{"type":"integer","minimum":1,"maximum":30000},"script":{"type":"string","maxLength":32768},"path":{"type":"string","maxLength":8192},"all_frames":{"type":"boolean","default":false},"id":{"type":"string"}}}}));
    }
}
#[cfg(test)]
#[path = "init_scripts_tests.rs"]
mod tests;
