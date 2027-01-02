//! Typed admission for the retained native mouse/drag MCP tools (#539).
//!
//! The MCP transport fields map directly onto the native `MouseCommand`
//! primitives and the native HTML5 `drag` input step. Admission is strict and
//! finishes before any event dispatch: unknown or contradictory fields (for
//! example `delta_x` on a `click`, or `x` on a `down`) are rejected here, and the
//! native layer re-validates coordinate finiteness and numeric bounds. Nothing in
//! this module reaches guest JavaScript; the retained owner routes the admitted
//! commands through the trusted `PageSession` input capability.
use serde::Deserialize;
use serde_json::{json, Map, Value};
use turbo_surf_render::{MouseButton, MouseCommand, MouseModifier};

/// Owner-addressing fields shared by every retained tool. They are stripped
/// before the remaining object is admitted as a strict mouse/drag payload, so an
/// addressing field is never mistaken for a command field (and vice versa).
const COMMON: &[&str] = &[
    "session_name",
    "target",
    "frame",
    "document_generation",
    "timeout_ms",
];

/// A bounded `mouse_actions` batch stays a single atomic native input turn; the
/// native input device already caps a turn at 256 steps.
const MAX_ACTIONS: usize = 256;

fn one() -> u32 {
    1
}

#[derive(Deserialize, Clone, Copy, Default)]
#[serde(rename_all = "snake_case")]
enum Button {
    #[default]
    Left,
    Middle,
    Right,
}
impl From<Button> for MouseButton {
    fn from(button: Button) -> Self {
        match button {
            Button::Left => Self::Left,
            Button::Middle => Self::Middle,
            Button::Right => Self::Right,
        }
    }
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Modifier {
    Alt,
    Control,
    Meta,
    Shift,
}
impl From<Modifier> for MouseModifier {
    fn from(modifier: Modifier) -> Self {
        match modifier {
            Modifier::Alt => Self::Alt,
            Modifier::Control => Self::Control,
            Modifier::Meta => Self::Meta,
            Modifier::Shift => Self::Shift,
        }
    }
}

/// An absent `modifiers` array inherits the live held-keyboard modifiers; a
/// present array (even empty) is an explicit override.
fn override_modifiers(values: Option<Vec<Modifier>>) -> Option<Vec<MouseModifier>> {
    values.map(|values| values.into_iter().map(MouseModifier::from).collect())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MoveFields {
    x: f64,
    y: f64,
    #[serde(default = "one")]
    steps: u32,
    #[serde(default)]
    modifiers: Option<Vec<Modifier>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PressFields {
    #[serde(default)]
    button: Button,
    #[serde(default = "one")]
    click_count: u32,
    #[serde(default)]
    modifiers: Option<Vec<Modifier>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClickFields {
    x: f64,
    y: f64,
    #[serde(default)]
    button: Button,
    #[serde(default = "one")]
    click_count: u32,
    #[serde(default)]
    delay_ms: u32,
    #[serde(default = "one")]
    steps: u32,
    #[serde(default)]
    modifiers: Option<Vec<Modifier>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WheelFields {
    delta_x: f64,
    delta_y: f64,
    #[serde(default)]
    modifiers: Option<Vec<Modifier>>,
}

fn invalid(error: impl std::fmt::Display) -> String {
    format!("Invalid mouse command: {error}")
}

fn parse<T: serde::de::DeserializeOwned>(fields: Value) -> Result<T, String> {
    serde_json::from_value(fields).map_err(invalid)
}

/// Turn one admitted step object (already stripped of owner addressing) into a
/// native command. The `action` discriminant selects the field schema, so a
/// field that does not belong to the action is a hard rejection, not a silent
/// drop.
fn command(step: Value) -> Result<MouseCommand, String> {
    let mut object = match step {
        Value::Object(object) => object,
        _ => return Err("Each mouse action must be an object".into()),
    };
    let action = object
        .remove("action")
        .ok_or("Mouse action requires an 'action'")?;
    let action = action
        .as_str()
        .ok_or("Mouse 'action' must be a string")?
        .to_owned();
    let fields = Value::Object(object);
    match action.as_str() {
        "move" => {
            let fields: MoveFields = parse(fields)?;
            Ok(MouseCommand::Move {
                x: fields.x,
                y: fields.y,
                steps: fields.steps,
                modifiers: override_modifiers(fields.modifiers),
            })
        }
        "down" => press(fields, false),
        "up" => press(fields, true),
        "click" => {
            let fields: ClickFields = parse(fields)?;
            Ok(MouseCommand::Click {
                x: fields.x,
                y: fields.y,
                button: fields.button.into(),
                click_count: fields.click_count,
                delay_ms: fields.delay_ms,
                steps: fields.steps,
                modifiers: override_modifiers(fields.modifiers),
            })
        }
        "wheel" => {
            let fields: WheelFields = parse(fields)?;
            Ok(MouseCommand::Wheel {
                delta_x: fields.delta_x,
                delta_y: fields.delta_y,
                modifiers: override_modifiers(fields.modifiers),
            })
        }
        other => Err(format!(
            "Unknown mouse action '{other}'; expected move, down, up, click or wheel"
        )),
    }
}

fn press(fields: Value, up: bool) -> Result<MouseCommand, String> {
    let fields: PressFields = parse(fields)?;
    let button = fields.button.into();
    let click_count = fields.click_count;
    let modifiers = override_modifiers(fields.modifiers);
    Ok(if up {
        MouseCommand::Up {
            button,
            click_count,
            modifiers,
        }
    } else {
        MouseCommand::Down {
            button,
            click_count,
            modifiers,
        }
    })
}

/// Every non-addressing field of a retained tool call, as the admitted payload.
fn payload(args: &Value) -> Result<Map<String, Value>, String> {
    let object = args.as_object().ok_or("Tool arguments must be an object")?;
    Ok(object
        .iter()
        .filter(|(key, _)| !COMMON.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect())
}

/// Admit the single `mouse` tool payload as one native command.
pub(super) fn single(args: &Value) -> Result<Vec<MouseCommand>, String> {
    Ok(vec![command(Value::Object(payload(args)?))?])
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    actions: Vec<Value>,
}

/// Admit the `mouse_actions` batch as one atomic native command sequence.
pub(super) fn batch(args: &Value) -> Result<Vec<MouseCommand>, String> {
    let batch: Batch = parse(Value::Object(payload(args)?))?;
    if batch.actions.is_empty() {
        return Err("mouse_actions requires at least one action".into());
    }
    if batch.actions.len() > MAX_ACTIONS {
        return Err(format!("mouse_actions exceeds {MAX_ACTIONS} actions"));
    }
    batch.actions.into_iter().map(command).collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Datum {
    #[serde(rename = "type")]
    kind: String,
    value: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DragFields {
    source: String,
    #[serde(default)]
    destination: Option<String>,
    #[serde(default)]
    steps: Option<u32>,
    #[serde(default)]
    data: Option<Vec<Datum>>,
}

/// Admit the `drag` tool payload as one native HTML5 `drag` input step. The MCP
/// `destination` maps onto the native drag `target`, since `target` is already
/// the owner-addressing Page field.
pub(super) fn drag_steps(args: &Value) -> Result<Value, String> {
    let fields: DragFields = parse(Value::Object(payload(args)?))?;
    let mut drag = Map::new();
    drag.insert("source".into(), json!(fields.source));
    if let Some(destination) = fields.destination {
        drag.insert("target".into(), json!(destination));
    }
    if let Some(steps) = fields.steps {
        drag.insert("steps".into(), json!(steps));
    }
    if let Some(data) = fields.data {
        let data = data
            .into_iter()
            .map(|datum| json!({"type":datum.kind,"value":datum.value}))
            .collect::<Vec<_>>();
        drag.insert("data".into(), json!(data));
    }
    Ok(json!([{ "drag": Value::Object(drag) }]))
}

/// Shared per-action field schema, reused for the single tool and each batch item.
fn step_schema() -> Value {
    let modifiers = json!({"type":"array","items":{"enum":["alt","control","meta","shift"]},"maxItems":4,"description":"Explicit modifier override; omit to inherit the live held-keyboard modifiers."});
    json!({
        "action":{"enum":["move","down","up","click","wheel"],"description":"Raw trusted device primitive."},
        "x":{"type":"number","description":"Destination viewport CSS x pixel (move/click)."},
        "y":{"type":"number","description":"Destination viewport CSS y pixel (move/click)."},
        "button":{"enum":["left","middle","right"],"default":"left","description":"Pressed button (down/up/click)."},
        "click_count":{"type":"integer","minimum":1,"maximum":3,"default":1,"description":"For click, send 1-3 complete clicks with increasing detail; 2 emits trusted dblclick. For down/up, the press ordinal."},
        "steps":{"type":"integer","minimum":1,"maximum":1000,"default":1,"description":"Interpolated motion samples (move/click)."},
        "delay_ms":{"type":"integer","minimum":0,"maximum":10000,"default":0,"description":"Hold between press and release (click)."},
        "delta_x":{"type":"number","description":"Horizontal wheel delta in CSS pixels (wheel)."},
        "delta_y":{"type":"number","description":"Vertical wheel delta in CSS pixels (wheel)."},
        "modifiers":modifiers,
    })
}

const RECEIPT: &str = "the post-input retained document snapshot {target,frame,document_generation,url,html,network,targets}. The native cursor, pressed buttons and held modifiers persist on the owning Page across calls and are observable through evaluate/read; a same-Page navigation keeps them and each popup starts from the library default.";

/// Append the three native mouse/drag tools to the retained tool listing.
pub(super) fn schemas(list: &mut Vec<Value>, address: &Value) {
    let step = step_schema();
    let mut mouse = address.as_object().expect("address schema").clone();
    mouse.extend(step.as_object().expect("step schema").clone());
    list.push(json!({
        "name":"mouse",
        "description":format!("Dispatch one trusted native mouse primitive (move/down/up/click/wheel) on the retained Page. move/click move the cursor to x,y; down/up/wheel act at the retained cursor. Coordinates are finite top-level viewport CSS pixels even when a child frame is addressed. Returns {RECEIPT}"),
        "inputSchema":{"type":"object","properties":mouse,"required":["action"],"additionalProperties":false},
    }));

    let mut actions = address.as_object().expect("address schema").clone();
    actions.insert("actions".into(), json!({
        "type":"array","minItems":1,"maxItems":MAX_ACTIONS,
        "items":{"type":"object","properties":step,"required":["action"],"additionalProperties":false},
        "description":"Ordered native mouse primitives dispatched as one atomic input turn; a runtime failure stops the sequence and non-idempotent clicks are never retried.",
    }));
    list.push(json!({
        "name":"mouse_actions",
        "description":format!("Dispatch a bounded batch of native mouse primitives in one atomic input turn, sharing the retained cursor/buttons/modifiers. Returns {RECEIPT}"),
        "inputSchema":{"type":"object","properties":actions,"required":["actions"],"additionalProperties":false},
    }));

    let mut drag = address.as_object().expect("address schema").clone();
    let drag_fields = json!({
        "source":{"type":"string","description":"CSS selector of the drag source in the addressed document."},
        "destination":{"type":"string","description":"CSS selector of the drop target in the same document; omit for a drag with no drop."},
        "steps":{"type":"integer","minimum":1,"maximum":1000,"description":"Interpolated dragover samples from source to destination."},
        "data":{"type":"array","maxItems":32,"items":{"type":"object","properties":{"type":{"type":"string"},"value":{"type":"string"}},"required":["type","value"],"additionalProperties":false},"description":"Initial string DataTransfer items seeded into the operation-owned store."},
    });
    drag.extend(drag_fields.as_object().expect("drag schema").clone());
    list.push(json!({
        "name":"drag",
        "description":format!("Run one trusted native HTML5 drag-and-drop (dragstart→drag/dragenter/dragover→drop/dragend) with an operation-owned DataTransfer, distinct from a held-pointer drag done with raw mouse down/move/up. Source and destination resolve in the one addressed document. Returns {RECEIPT}"),
        "inputSchema":{"type":"object","properties":drag,"required":["source"],"additionalProperties":false},
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(command: &MouseCommand) -> Value {
        serde_json::to_value(command).unwrap()
    }

    #[test]
    fn single_admits_each_primitive_with_defaults_and_overrides() {
        let moved = single(&json!({"action":"move","x":1.5,"y":2.25,"target":"page-1-1"})).unwrap();
        assert_eq!(
            kind(&moved[0]),
            json!({"kind":"move","x":1.5,"y":2.25,"steps":1})
        );
        let stepped = single(
            &json!({"action":"move","x":1.0,"y":2.0,"steps":4,"modifiers":["shift","meta","alt","control"]}),
        )
        .unwrap();
        assert_eq!(
            kind(&stepped[0]),
            json!({"kind":"move","x":1.0,"y":2.0,"steps":4,"modifiers":["Shift","Meta","Alt","Control"]})
        );
        let down = single(&json!({"action":"down"})).unwrap();
        assert_eq!(
            kind(&down[0]),
            json!({"kind":"down","button":"left","click_count":1})
        );
        let up = single(&json!({"action":"up","button":"right","click_count":2})).unwrap();
        assert_eq!(
            kind(&up[0]),
            json!({"kind":"up","button":"right","click_count":2})
        );
        let middle = single(&json!({"action":"down","button":"middle","modifiers":[]})).unwrap();
        assert_eq!(
            kind(&middle[0]),
            json!({"kind":"down","button":"middle","click_count":1,"modifiers":[]})
        );
        let click = single(
            &json!({"action":"click","x":3.0,"y":4.0,"button":"right","click_count":2,"delay_ms":5,"steps":2}),
        )
        .unwrap();
        assert_eq!(
            kind(&click[0]),
            json!({"kind":"click","x":3.0,"y":4.0,"button":"right","click_count":2,"delay_ms":5,"steps":2})
        );
        let wheel = single(&json!({"action":"wheel","delta_x":0.0,"delta_y":120.0})).unwrap();
        assert_eq!(
            kind(&wheel[0]),
            json!({"kind":"wheel","delta_x":0.0,"delta_y":120.0})
        );
    }

    #[test]
    fn single_rejects_unknown_contradictory_and_malformed_fields() {
        for bad in [
            json!({"action":"move","x":1,"y":2,"delta_x":3}),
            json!({"action":"down","x":1,"y":2}),
            json!({"action":"up","steps":2}),
            json!({"action":"click","x":1,"y":2,"delta_y":3}),
            json!({"action":"wheel","delta_x":1,"delta_y":2,"button":"left"}),
            json!({"action":"move","x":1}),
            json!({"action":"move","x":1,"y":2,"extra":true}),
            json!({"action":"move","x":1,"y":2,"button":"purple"}),
            json!({"action":"move","x":1,"y":2,"modifiers":["hyper"]}),
            json!({"action":"spin"}),
            json!({"action":5}),
            json!({"x":1,"y":2}),
        ] {
            assert!(single(&bad).is_err(), "{bad}");
        }
        assert!(command(json!("not-an-object")).is_err());
        assert!(single(&json!("scalar")).is_err());
    }

    #[test]
    fn batch_is_bounded_and_atomic() {
        let commands = batch(
            &json!({"actions":[{"action":"move","x":0,"y":0},{"action":"down"},{"action":"up"}],"target":"page-1-1"}),
        )
        .unwrap();
        assert_eq!(commands.len(), 3);
        assert!(batch(&json!({"actions":[]}))
            .unwrap_err()
            .contains("at least one"));
        let many = json!({"actions":vec![json!({"action":"up"}); MAX_ACTIONS + 1]});
        assert!(batch(&many).unwrap_err().contains("exceeds"));
        assert!(batch(&json!({"actions":[{"action":"spin"}]})).is_err());
        assert!(batch(&json!({"actions":"nope"})).is_err());
        assert!(batch(&json!({"actions":[],"unknown":1})).is_err());
        assert!(batch(&json!({})).is_err());
    }

    #[test]
    fn drag_steps_map_destination_and_data_and_reject_unknowns() {
        assert_eq!(
            drag_steps(&json!({"source":"#a","target":"page-1-1"})).unwrap(),
            json!([{"drag":{"source":"#a"}}])
        );
        assert_eq!(
            drag_steps(&json!({"source":"#a","destination":"#b","steps":3,
                "data":[{"type":"text/plain","value":"hi"}]}))
            .unwrap(),
            json!([{"drag":{"source":"#a","target":"#b","steps":3,
                "data":[{"type":"text/plain","value":"hi"}]}}])
        );
        for bad in [
            json!({"destination":"#b"}),
            json!({"source":"#a","unknown":1}),
            json!({"source":"#a","data":[{"type":"t"}]}),
            json!({"source":"#a","data":[{"type":"t","value":"v","extra":1}]}),
            json!({"source":5}),
        ] {
            assert!(drag_steps(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn payload_requires_an_object() {
        assert!(payload(&json!([1, 2])).is_err());
        assert_eq!(payload(&json!({"timeout_ms":5})).unwrap().len(), 0);
    }

    #[test]
    fn schemas_describe_three_strict_tools() {
        let mut list = Vec::new();
        let address = json!({"target":{"type":"string"},"timeout_ms":{"type":"integer"}});
        schemas(&mut list, &address);
        let names = list
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(names, ["mouse", "mouse_actions", "drag"]);
        for tool in &list {
            assert_eq!(tool["inputSchema"]["additionalProperties"], false);
            assert_eq!(
                tool["inputSchema"]["properties"]["target"]["type"],
                "string"
            );
        }
        let count = &list[0]["inputSchema"]["properties"]["click_count"];
        assert_eq!(count["minimum"], 1);
        assert_eq!(count["maximum"], 3);
        assert!(count["description"].as_str().unwrap().contains("dblclick"));
        assert_eq!(list[0]["inputSchema"]["required"], json!(["action"]));
        assert_eq!(list[1]["inputSchema"]["required"], json!(["actions"]));
        assert_eq!(list[2]["inputSchema"]["required"], json!(["source"]));
        assert_eq!(
            list[1]["inputSchema"]["properties"]["actions"]["maxItems"],
            MAX_ACTIONS
        );
    }
}
