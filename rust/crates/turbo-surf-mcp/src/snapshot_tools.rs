//! MCP snapshot views, baselines, artifact comparisons, and scoped action refs.
use super::*;
use crate::retained::LiveCommand;
use crate::snapshot_views::{Control, Options, Scope, ScopedControl};

pub(super) async fn call(
    session: &mut Session,
    name: &str,
    args: &Value,
) -> Option<Result<Value, String>> {
    match name {
        "layer_stack" => Some(crate::layer_stack_tools::run(session, args).await),
        "snapshot" if crate::snapshot_shape::handles(args) => {
            Some(crate::snapshot_shape::capture(session, args).await)
        }
        "snapshot" if args.get("view").is_some() => {
            if session.live.is_some() && args.get("inline_frames") != Some(&Value::Bool(false)) {
                Some(crate::snapshot_shape::capture(session, args).await)
            } else {
                Some(capture(session, args).await)
            }
        }
        "snapshot_diff" => Some(diff(session, args)),
        "snapshot_compare" => Some(compare(session, args)),
        _ => None,
    }
}

fn integer(args: &Value, key: &str, default: usize) -> Result<usize, String> {
    match args.get(key) {
        None => Ok(default),
        Some(value) => value
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .ok_or_else(|| format!("{key} must be a non-negative integer")),
    }
}

fn options(args: &Value) -> Result<Options, String> {
    let forms_only = match args.get("view").and_then(Value::as_str) {
        Some("interactive") => false,
        Some("forms") => true,
        _ => return Err("snapshot view must be 'interactive' or 'forms'".into()),
    };
    let options = Options {
        forms_only,
        observed_total: None,
        max_controls: integer(args, "max_controls", 100)?,
        max_bytes: integer(args, "max_bytes", 32768)?,
    };
    options.validate()?;
    Ok(options)
}

struct Capture {
    scope: Scope,
    url: String,
    title: String,
    controls: Vec<Control>,
    observed_total: Option<usize>,
}

async fn current(session: &mut Session, args: &Value) -> Result<Capture, String> {
    if session.live.is_some() {
        return live_capture(session, args).await;
    }
    if ["target", "frame", "document_generation"]
        .iter()
        .any(|key| args.get(key).is_some())
    {
        return Err("Target addressing requires create_page retained mode".into());
    }
    let tree = session.tree()?;
    Ok(Capture {
        scope: Scope {
            target: session
                .root_target
                .clone()
                .ok_or("No current snapshot target")?,
            frame: None,
            document_generation: session.snapshot_document_generation,
        },
        url: session.url.clone(),
        title: title_of(tree),
        controls: snapshot_dom::controls(tree, &session.url),
        observed_total: None,
    })
}

async fn live_capture(session: &mut Session, args: &Value) -> Result<Capture, String> {
    let snapshot = session.live_command(args, LiveCommand::Snapshot).await?;
    let scope: Scope = serde_json::from_value(snapshot.clone())
        .map_err(|error| format!("Invalid live snapshot scope: {error}"))?;
    let scoped = scoped_args(args, &scope);
    let forms_only = args.get("view").and_then(Value::as_str) == Some("forms");
    let captured = session
        .live_command(
            &scoped,
            LiveCommand::NativeRead(crate::retained::ReadCommand::Controls(forms_only)),
        )
        .await?;
    let controls = crate::snapshot_hints::from_live(captured["controls"].clone())?;
    let observed_total = Some(
        captured["total"]
            .as_u64()
            .and_then(|total| usize::try_from(total).ok())
            .ok_or("Invalid live control count")?,
    );
    let html = snapshot["html"]
        .as_str()
        .ok_or("Live snapshot has no HTML")?;
    Ok(Capture {
        scope,
        url: snapshot["url"]
            .as_str()
            .ok_or("Live snapshot has no URL")?
            .into(),
        title: title_of(&Tree::parse(html)),
        controls,
        observed_total,
    })
}

async fn capture(session: &mut Session, args: &Value) -> Result<Value, String> {
    let per_document = session.live.is_some();
    let mut options = options(args)?;
    let current = current(session, args).await?;
    options.observed_total = current.observed_total;
    let controls: Vec<_> = current
        .controls
        .into_iter()
        .map(|control| ScopedControl {
            scope: current.scope.clone(),
            control,
        })
        .collect();
    let result = if per_document {
        session.snapshots.capture_scoped_transform(
            current.scope,
            &current.url,
            &current.title,
            &controls,
            options,
            |mut snapshot| {
                snapshot.truncated = true;
                Ok(snapshot)
            },
        )
    } else {
        session.snapshots.capture_scoped(
            current.scope,
            &current.url,
            &current.title,
            &controls,
            options,
        )
    }?;
    Ok(json!(result))
}

fn required<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing '{key}'"))
}

fn diff(session: &Session, args: &Value) -> Result<Value, String> {
    Ok(json!(session.snapshots.diff(
        required(args, "baseline")?,
        required(args, "current")?,
        integer(args, "max_bytes", 32768)?
    )?))
}

fn compare(session: &Session, args: &Value) -> Result<Value, String> {
    let before = session.artifact_read(required(args, "before")?)?;
    let after = session.artifact_read(required(args, "after")?)?;
    if before.mime != "image/png" || after.mime != "image/png" {
        return Err("snapshot_compare requires two image/png artifacts".into());
    }
    Ok(json!(snapshot_pixels::compare_png(
        &before.bytes,
        &after.bytes
    )?))
}

fn scoped_args(args: &Value, scope: &Scope) -> Value {
    let mut scoped = args.clone();
    scoped["target"] = json!(scope.target);
    scoped["document_generation"] = json!(scope.document_generation);
    match &scope.frame {
        Some(frame) => scoped["frame"] = json!(frame),
        None => {
            scoped.as_object_mut().unwrap().remove("frame");
        }
    }
    scoped
}

fn snapshot_ref_error(error: String) -> String {
    if error.starts_with("Stale document_generation") || error == "Unknown or detached frame ID" {
        "stale snapshot reference: document scope changed".into()
    } else if error.starts_with("stale locator reference")
        || error.starts_with("Native locator node is disposed, foreign, or unavailable")
    {
        "stale snapshot reference: control was removed".into()
    } else {
        error
    }
}

async fn live_snapshot_ref_state(
    session: &mut Session,
    args: &Value,
    reference: &str,
) -> Result<(Scope, Vec<Control>), String> {
    let (_, control) = session.snapshots.entry_for_ref(reference)?;
    let id = control
        .key
        .parse::<u32>()
        .map_err(|_| "Invalid native control identity")?;
    let current = session
        .live_command(
            args,
            crate::retained::LiveCommand::NativeRead(
                crate::retained::ReadCommand::ResolveSnapshot(id),
            ),
        )
        .await
        .map_err(snapshot_ref_error)?;
    let scope = serde_json::from_value::<Scope>(current["scope"].clone())
        .map_err(|error| format!("Invalid live snapshot scope: {error}"))?;
    let control = serde_json::from_value::<Option<Control>>(current["control"].clone())
        .map_err(|error| format!("Invalid live snapshot control: {error}"))?;
    Ok((scope, control.into_iter().collect()))
}

/// Resolve again at the action boundary; a reference is never just a selector alias.
pub(super) async fn resolve_args(session: &mut Session, args: &Value) -> Result<Value, String> {
    let Some(reference) = args.get("ref") else {
        return Ok(args.clone());
    };
    let reference = reference.as_str().ok_or("ref must be a string")?;
    if args.get("selector").is_some() || args.get("handle").is_some() {
        return Err("ref cannot be combined with selector or handle".into());
    }
    let seeded;
    let capture_args = if session.live.is_some() {
        let scope = session.snapshots.scope_for_ref(reference)?;
        let expected = scoped_args(&json!({}), &scope);
        for key in ["target", "frame", "document_generation"] {
            if args
                .get(key)
                .is_some_and(|value| Some(value) != expected.get(key))
            {
                return Err(format!("snapshot ref conflicts with {key}"));
            }
        }
        seeded = scoped_args(args, &scope);
        &seeded
    } else {
        args
    };
    let (current_scope, current_controls) = if session.live.is_some() {
        live_snapshot_ref_state(session, capture_args, reference).await?
    } else {
        let current = current(session, capture_args).await?;
        (current.scope, current.controls)
    };
    let key = session
        .snapshots
        .resolve(reference, &current_scope, &current_controls)?;
    let mut resolved = capture_args.clone();
    resolved
        .as_object_mut()
        .ok_or("tool arguments must be an object")?
        .remove("ref");
    if session.live.is_some() {
        resolved["handle"] = json!(key
            .parse::<u32>()
            .map_err(|_| "Invalid native control identity")?);
        resolved = scoped_args(&resolved, &current_scope);
    } else {
        resolved["selector"] = json!(snapshot_dom::resolve_selector(session.tree()?, &key)?);
    }
    Ok(resolved)
}

#[cfg(test)]
#[path = "snapshot_tools_tests.rs"]
mod tests;
