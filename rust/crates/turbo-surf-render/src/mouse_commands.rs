//! Validated host mouse protocol. Admission finishes before any event dispatch.
use serde::{Deserialize, Serialize};

fn one() -> u32 {
    1
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MouseButton {
    #[default]
    Left,
    Middle,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MouseModifier {
    Alt,
    Control,
    Meta,
    Shift,
}

/// Outcome of one owner-scoped native hover reconciliation pass.
///
/// `mouse.move`, `Locator.hover` and this stationary maintenance pass all commit
/// the native CSS `:hover` chain through the single boundary path in
/// `host_input.js`. A reconcile pass re-hit-tests the stationary cursor and, when
/// the hovered chain changed under a layout/DOM mutation, recommits the native
/// hover state and fires the pointer/mouse boundary events before listeners read
/// `matches(':hover')` or computed style.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HoverReconcile {
    /// Whether the hovered chain changed, so boundary events were dispatched and
    /// the native `:hover` chain was recommitted. An unchanged chain emits nothing.
    pub changed: bool,
    /// The physical document's live-selector-state style revision observed after
    /// the pass, so a read sees exactly the reconciled hover state.
    pub revision: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum MouseCommand {
    Move {
        x: f64,
        y: f64,
        #[serde(default = "one")]
        steps: u32,
        #[serde(
            default,
            deserialize_with = "modifier_override",
            skip_serializing_if = "Option::is_none"
        )]
        modifiers: Option<Vec<MouseModifier>>,
    },
    Down {
        #[serde(default)]
        button: MouseButton,
        #[serde(default = "one")]
        click_count: u32,
        #[serde(
            default,
            deserialize_with = "modifier_override",
            skip_serializing_if = "Option::is_none"
        )]
        modifiers: Option<Vec<MouseModifier>>,
    },
    Up {
        #[serde(default)]
        button: MouseButton,
        #[serde(default = "one")]
        click_count: u32,
        #[serde(
            default,
            deserialize_with = "modifier_override",
            skip_serializing_if = "Option::is_none"
        )]
        modifiers: Option<Vec<MouseModifier>>,
    },
    Click {
        x: f64,
        y: f64,
        #[serde(default)]
        button: MouseButton,
        #[serde(default = "one")]
        click_count: u32,
        #[serde(default)]
        delay_ms: u32,
        #[serde(default = "one")]
        steps: u32,
        #[serde(
            default,
            deserialize_with = "modifier_override",
            skip_serializing_if = "Option::is_none"
        )]
        modifiers: Option<Vec<MouseModifier>>,
    },
    /// A trusted `wheel` at the current pointer target, with `deltaMode=0` CSS-pixel
    /// deltas. `deny_unknown_fields` rejects `button`/`count`/`steps`/units; the
    /// default-scroll admission (Ctrl/Meta zoom, missing target) lives in the native
    /// driver, after this schema admission.
    Wheel {
        delta_x: f64,
        delta_y: f64,
        #[serde(
            default,
            deserialize_with = "modifier_override",
            skip_serializing_if = "Option::is_none"
        )]
        modifiers: Option<Vec<MouseModifier>>,
    },
}

fn modifier_override<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<MouseModifier>>, D::Error> {
    Vec::deserialize(deserializer).map(Some)
}

fn coordinates(x: f64, y: f64, steps: u32) -> Result<(), String> {
    if !x.is_finite() || !y.is_finite() {
        return Err("Mouse coordinates must be finite CSS pixels".into());
    }
    if !(1..=1000).contains(&steps) {
        return Err("Mouse steps must be an integer from 1 to 1000".into());
    }
    Ok(())
}
fn count(value: u32) -> Result<(), String> {
    if !(1..=3).contains(&value) {
        return Err("Mouse click_count must be from 1 to 3".into());
    }
    Ok(())
}
fn modifiers(values: &[MouseModifier]) -> Result<(), String> {
    if values
        .iter()
        .enumerate()
        .any(|(index, value)| values[..index].contains(value))
    {
        return Err("Mouse modifiers must be unique".into());
    }
    Ok(())
}
impl MouseCommand {
    fn validate(&self) -> Result<(), String> {
        match self {
            Self::Move {
                x,
                y,
                steps,
                modifiers: values,
            } => {
                coordinates(*x, *y, *steps)?;
                modifiers(values.as_deref().unwrap_or(&[]))
            }
            Self::Down {
                click_count,
                modifiers: values,
                ..
            }
            | Self::Up {
                click_count,
                modifiers: values,
                ..
            } => {
                count(*click_count)?;
                modifiers(values.as_deref().unwrap_or(&[]))
            }
            Self::Click {
                x,
                y,
                steps,
                click_count,
                delay_ms,
                modifiers: values,
                ..
            } => {
                coordinates(*x, *y, *steps)?;
                count(*click_count)?;
                if *delay_ms > 10_000 {
                    return Err("Mouse delay_ms must not exceed 10000".into());
                }
                modifiers(values.as_deref().unwrap_or(&[]))
            }
            Self::Wheel {
                delta_x,
                delta_y,
                modifiers: values,
            } => {
                if !delta_x.is_finite() || !delta_y.is_finite() {
                    return Err("Mouse wheel deltas must be finite CSS pixels".into());
                }
                modifiers(values.as_deref().unwrap_or(&[]))
            }
        }
    }
}

/// One initial string datum (`{ type, value }`) a native HTML5 drag seeds its store with.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DragDatum {
    #[serde(rename = "type")]
    pub r#type: String,
    pub value: String,
}

/// A native HTML5 drag-and-drop command, distinct from held-pointer dragging: it dispatches
/// the trusted `dragstart` → `drag`/`dragenter`/`dragover`/`dragleave` → `drop`/`dragend`
/// lifecycle with one operation-owned `DataTransfer`. Source and the optional drop target
/// resolve in the one dispatching document (same owning document; a cross-document endpoint is
/// not expressible here until an explicit ownership/transfer contract exists). `steps` bounds
/// the interpolated `dragover` samples walked from the source to the target.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DragCommand {
    source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target: Option<String>,
    #[serde(default = "one")]
    steps: u32,
    #[serde(default)]
    data: Vec<DragDatum>,
}

impl DragCommand {
    fn validate(&self) -> Result<(), String> {
        if !(1..=1000).contains(&self.steps) {
            return Err("HTML5 drag steps must be an integer from 1 to 1000".into());
        }
        Ok(())
    }
}

pub(super) fn validated_steps(steps: &serde_json::Value) -> Result<serde_json::Value, String> {
    let mut steps = steps.clone();
    let values = steps.as_array_mut().ok_or("Input steps must be an array")?;
    for step in values {
        if let Some(command) = step.get_mut("mouse") {
            let parsed: MouseCommand = serde_json::from_value(command.clone())
                .map_err(|error| format!("Invalid mouse command: {error}"))?;
            parsed.validate()?;
            *command = serde_json::to_value(parsed).map_err(|error| error.to_string())?;
        } else if let Some(command) = step.get_mut("drag") {
            let parsed: DragCommand = serde_json::from_value(command.clone())
                .map_err(|error| format!("Invalid drag command: {error}"))?;
            parsed.validate()?;
            *command = serde_json::to_value(parsed).map_err(|error| error.to_string())?;
        }
    }
    Ok(steps)
}

fn command_steps(commands: &[MouseCommand]) -> Result<serde_json::Value, String> {
    let mut steps = Vec::with_capacity(commands.len());
    for command in commands {
        command.validate()?;
        steps.push(serde_json::json!({"mouse": command}));
    }
    Ok(serde_json::Value::Array(steps))
}
impl super::PageSession {
    pub async fn mouse_input(&mut self, commands: &[MouseCommand]) -> Result<(), String> {
        self.input(&command_steps(commands)?).await
    }
    pub async fn mouse_input_in_document(
        &mut self,
        document: &super::DocumentHandle,
        commands: &[MouseCommand],
    ) -> Result<(), String> {
        self.input_in_document(document, &command_steps(commands)?)
            .await
    }
    /// Dispatch-only native pointer input (#576): return after the trusted events are
    /// dispatched, leaving any admitted navigation for the background actor loop to
    /// drain. This is the entry the Playwright-shim `page.mouse` uses so it keeps
    /// Playwright's non-waiting timing (wait-for-navigation stays the caller's step).
    pub async fn mouse_input_in_document_no_follow(
        &mut self,
        document: &super::DocumentHandle,
        commands: &[MouseCommand],
    ) -> Result<(), String> {
        self.input_in_document_no_follow(document, &command_steps(commands)?)
            .await
    }
}
