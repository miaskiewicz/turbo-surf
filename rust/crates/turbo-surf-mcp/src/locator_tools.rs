//! MCP locators reuse the view matchers and retain actual native nodes.
use crate::{
    retained::{LiveCommand, ReadCommand},
    snapshot_views::{Control, Options, Scope, SnapshotStore},
    Session,
};
use serde_json::{json, Value};
use turbo_dom_parser::rtdom::{tree::Handle, Tree};
use turbo_surf_view as view;

const MAX_MATCHES: usize = 256;
const MAX_BYTES: usize = 65536;
const PREFIX: &str = "locator-";
const KINDS: [&str; 7] = [
    "role",
    "text",
    "label",
    "placeholder",
    "altText",
    "title",
    "testId",
];

#[derive(Clone)]
pub(crate) struct Query {
    kind: String,
    value: String,
    name: Option<String>,
    exact: bool,
    index: Option<i64>,
    admission: SnapshotStore,
}

impl std::fmt::Debug for Query {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Query")
            .field("kind", &self.kind)
            .field("value", &self.value)
            .field("name", &self.name)
            .field("exact", &self.exact)
            .field("index", &self.index)
            .finish_non_exhaustive()
    }
}

fn boolean(args: &Value, key: &str) -> Result<bool, String> {
    match args.get(key) {
        None => Ok(false),
        Some(value) => value
            .as_bool()
            .ok_or_else(|| format!("{key} must be a boolean")),
    }
}

fn string(value: &Value, key: &str) -> Result<String, String> {
    let value = value
        .as_str()
        .ok_or_else(|| format!("{key} must be a string"))?;
    if value.len() > 8192 {
        return Err(format!("{key} exceeds 8192 bytes"));
    }
    Ok(value.into())
}

fn parse(args: &Value) -> Result<Query, String> {
    let supplied: Vec<_> = KINDS
        .iter()
        .filter(|key| args.get(**key).is_some())
        .collect();
    if supplied.len() != 1 {
        return Err(
            "get_by needs exactly one of role/text/label/placeholder/altText/title/testId".into(),
        );
    }
    let kind = *supplied[0];
    let value = string(&args[kind], kind)?;
    let name = args
        .get("name")
        .map(|value| string(value, "name"))
        .transpose()?;
    if name.is_some() && kind != "role" {
        return Err("name only filters a role locator".into());
    }
    let first = boolean(args, "first")?;
    let last = boolean(args, "last")?;
    let nth = args
        .get("nth")
        .map(|value| value.as_i64().ok_or("nth must be a signed integer"))
        .transpose()?;
    if usize::from(first) + usize::from(last) + usize::from(nth.is_some()) > 1 {
        return Err("Use only one of nth/first/last".into());
    }
    Ok(Query {
        admission: SnapshotStore::default(),
        kind: kind.into(),
        value,
        name,
        exact: boolean(args, "exact")?,
        index: nth.or(if first {
            Some(0)
        } else if last {
            Some(-1)
        } else {
            None
        }),
    })
}

fn selected(hits: Vec<Handle>, index: Option<i64>) -> Result<Vec<Handle>, String> {
    if let Some(index) = index {
        let at = if index < 0 {
            (hits.len() as i128) + i128::from(index)
        } else {
            i128::from(index)
        };
        return Ok(usize::try_from(at)
            .ok()
            .and_then(|at| hits.get(at))
            .copied()
            .into_iter()
            .collect());
    }
    if hits.len() > MAX_MATCHES {
        return Err(
            "get_by exceeds 256 matches; narrow the locator or select nth/first/last".into(),
        );
    }
    Ok(hits)
}

fn matches(tree: &Tree, query: &Query) -> Result<Vec<Handle>, String> {
    let mode = if query.exact {
        view::TextMode::Exact
    } else {
        view::TextMode::Substring
    };
    let hits = match query.kind.as_str() {
        "role" => view::by_role(
            tree,
            &query.value,
            query.name.as_deref().map(|name| (name, mode)),
        ),
        "text" => view::by_text(tree, &query.value, mode),
        "label" => view::by_label(tree, &query.value, mode),
        kind => {
            let attr = match kind {
                "placeholder" => "placeholder",
                "altText" => "alt",
                "title" => "title",
                _ => "data-testid",
            };
            view::by_attr_text(tree, attr, &query.value, mode)
        }
    };
    selected(hits, query.index)
}

fn rows(tree: &Tree, query: &Query, live: bool) -> Result<Vec<(u32, Value)>, String> {
    let mut result = Vec::new();
    let mut bytes = 0;
    for node in matches(tree, query)? {
        let row = json!({"node":node.raw(),"text":view::text(tree,node),
            "key":if live {String::new()} else {format!("{}:{}",node.raw(),crate::snapshot_dom::selector(tree,node))},
            "role":view::role_of(tree,node),"name":view::accessible_name(tree,node)});
        bytes += row.to_string().len();
        if bytes > MAX_BYTES {
            return Err("get_by match records exceed 65536 bytes; narrow the locator".into());
        }
        result.push((node.raw(), row));
    }
    Ok(result)
}

pub(super) fn native_query(
    page: &mut turbo_surf_render::PageSession,
    document: &turbo_surf_render::DocumentHandle,
    query: &Query,
    deadline: std::time::Instant,
    scope: Scope,
    url: &str,
) -> Result<Value, String> {
    let mut admission = query.admission.clone();
    let protected = admission.native_keys_in_scope(&scope)?;
    page.capture_locator_nodes_protected(
        document,
        deadline,
        &protected,
        |tree| rows(tree, query, true),
        |records| store_in(&mut admission, scope, url, records).map(|_| ()),
    )
}

fn store(session: &mut Session, scope: Scope, url: &str, records: &Value) -> Result<Value, String> {
    store_in(&mut session.locator_snapshots, scope, url, records)
}

fn store_in(
    store: &mut SnapshotStore,
    scope: Scope,
    url: &str,
    records: &Value,
) -> Result<Value, String> {
    let records = records.as_array().ok_or("Invalid native locator records")?;
    let controls = records
        .iter()
        .map(|row| {
            Ok(Control {
                key: row["key"]
                    .as_str()
                    .ok_or("Invalid native locator key")?
                    .into(),
                role: row["role"]
                    .as_str()
                    .ok_or("Invalid native locator role")?
                    .into(),
                hint: None,
                name: row["name"]
                    .as_str()
                    .ok_or("Invalid native locator name")?
                    .into(),
                value: None,
                checked: None,
                disabled: false,
                form: None,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let mut snapshots = store.clone();
    let snapshot = snapshots.capture(
        scope,
        url,
        "",
        &controls,
        Options {
            max_controls: MAX_MATCHES,
            max_bytes: MAX_BYTES,
            ..Default::default()
        },
    )?;
    if snapshot.truncated {
        return Err("get_by reference metadata exceeds 65536 bytes; narrow the locator".into());
    }
    let result=records.iter().zip(snapshot.controls).map(|(row,entry)|json!({"node":row["node"],"text":row["text"],"ref":format!("{PREFIX}{}",entry.reference)})).collect::<Vec<_>>();
    let result = json!(result);
    if result.to_string().len() > MAX_BYTES {
        return Err("get_by output exceeds 65536 bytes; narrow the locator".into());
    }
    *store = snapshots;
    Ok(result)
}

pub(super) async fn run(session: &mut Session, args: &Value) -> Result<Value, String> {
    let mut query = parse(args)?;
    if session.live.is_some() {
        query.admission = session.locator_snapshots.clone();
        let result = session
            .live_command(args, LiveCommand::NativeRead(ReadCommand::Locate(query)))
            .await?;
        let scope = serde_json::from_value(result["scope"].clone())
            .map_err(|error| format!("Invalid native locator scope: {error}"))?;
        return store(
            session,
            scope,
            result["url"].as_str().ok_or("Invalid native locator URL")?,
            &result["rows"],
        );
    }
    reject_static_address(args)?;
    let records = json!(rows(session.tree()?, &query, false)?
        .into_iter()
        .map(|(_, row)| row)
        .collect::<Vec<_>>());
    let scope = Scope {
        target: session
            .root_target
            .clone()
            .ok_or("No current snapshot target")?,
        frame: None,
        document_generation: session.snapshot_document_generation,
    };
    let url = session.url.clone();
    store(session, scope, &url, &records)
}

fn reject_static_address(args: &Value) -> Result<(), String> {
    if ["target", "frame", "document_generation"]
        .iter()
        .any(|key| args.get(key).is_some())
    {
        return Err("Target addressing requires create_page retained mode".into());
    }
    Ok(())
}

fn lookup_reference(session: &Session, reference: &str) -> Result<(Scope, Control), String> {
    let (id, _) = reference
        .rsplit_once(":e")
        .ok_or("unknown or expired locator reference")?;
    let snapshot = session.locator_snapshots.get(id)?;
    let entry = snapshot
        .controls
        .iter()
        .find(|entry| entry.reference == reference)
        .ok_or("unknown or expired locator reference")?;
    Ok((snapshot.scope.clone(), entry.control.clone()))
}

fn remove_reference(args: &Value) -> Result<Value, String> {
    if args.get("selector").is_some() || args.get("handle").is_some() {
        return Err("ref cannot be combined with selector or handle".into());
    }
    let mut resolved = args.clone();
    resolved
        .as_object_mut()
        .ok_or("tool arguments must be an object")?
        .remove("ref");
    Ok(resolved)
}

async fn resolve_live(
    session: &mut Session,
    args: &Value,
    scope: &Scope,
    control: &Control,
    resolved: &mut Value,
) -> Result<Scope, String> {
    let frame = scope
        .frame
        .as_deref()
        .ok_or("Native locator frame is missing")?;
    for (key, expected) in [
        ("target", json!(scope.target)),
        ("frame", json!(frame)),
        ("document_generation", json!(scope.document_generation)),
    ] {
        if args.get(key).is_some_and(|value| value != &expected) {
            return Err("stale locator reference: explicit document scope differs".into());
        }
        resolved[key] = expected;
    }
    let id = control
        .key
        .parse::<u32>()
        .map_err(|_| "Invalid native locator key")?;
    let result = session
        .live_command(
            resolved,
            LiveCommand::NativeRead(ReadCommand::ResolveLocator(id)),
        )
        .await?;
    resolved["handle"] = json!(id);
    serde_json::from_value(result).map_err(|error| format!("Invalid native locator scope: {error}"))
}

fn resolve_static(
    session: &Session,
    args: &Value,
    control: &Control,
    resolved: &mut Value,
) -> Result<Scope, String> {
    reject_static_address(args)?;
    let (raw, selector) = control
        .key
        .split_once(':')
        .ok_or("Invalid static locator key")?;
    let found = session
        .tree()?
        .query_selector(selector)
        .ok_or("stale locator reference: node removed")?;
    if found.raw().to_string() != raw {
        return Err("stale locator reference: node identity changed".into());
    }
    resolved["selector"] = json!(selector);
    Ok(Scope {
        target: session
            .root_target
            .clone()
            .ok_or("No current snapshot target")?,
        frame: None,
        document_generation: session.snapshot_document_generation,
    })
}

pub(super) async fn resolve_args(
    session: &mut Session,
    args: &Value,
) -> Result<Option<Value>, String> {
    let Some(reference) = args
        .get("ref")
        .and_then(Value::as_str)
        .and_then(|reference| reference.strip_prefix(PREFIX))
    else {
        return Ok(None);
    };
    let mut resolved = remove_reference(args)?;
    let (scope, control) = lookup_reference(session, reference)?;
    let current = if session.live.is_some() {
        resolve_live(session, args, &scope, &control, &mut resolved).await?
    } else {
        resolve_static(session, args, &control, &mut resolved)?
    };
    session
        .locator_snapshots
        .resolve(reference, &current, &[control])?;
    Ok(Some(resolved))
}

pub(super) fn schemas(list: &mut [Value]) {
    for tool in list.iter_mut().filter(|tool| tool["name"] == "get_by") {
        let properties = tool["inputSchema"]["properties"]
            .as_object_mut()
            .expect("get_by properties");
        for kind in KINDS {
            properties.insert(kind.into(), json!({"type":"string","maxLength":8192}));
        }
        properties.insert("name".into(), json!({"type":"string","maxLength":8192}));
        for key in ["exact", "first", "last"] {
            properties.insert(key.into(), json!({"type":"boolean","default":false}));
        }
        properties.insert("nth".into(),json!({"type":"integer","description":"Zero-based index; negative indexes count from the last match."}));
        tool["inputSchema"]
            .as_object_mut()
            .expect("get_by schema")
            .remove("anyOf");
        tool["inputSchema"]["oneOf"] = json!(KINDS.map(|kind| json!({"required":[kind]})));
        tool["description"]=json!("Locate by role/text/label/placeholder/altText/title/testId and return [{node,text,ref}]. exact=false is case-insensitive substring; exact=true is case-sensitive whitespace-normalized equality. nth/first/last selects one match. Refs retain actual nodes, are frame/document scoped, and expire after eight locator batches. At most 256 matches and 65536 response bytes; excess rejects.");
    }
}

#[cfg(test)]
#[path = "locator_tools_tests.rs"]
mod tests;
