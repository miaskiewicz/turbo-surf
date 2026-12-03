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
        }
    }
}

pub(super) fn validated_steps(steps: &serde_json::Value) -> Result<serde_json::Value, String> {
    let mut steps = steps.clone();
    let values = steps.as_array_mut().ok_or("Input steps must be an array")?;
    for step in values {
        let Some(command) = step.get_mut("mouse") else {
            continue;
        };
        let parsed: MouseCommand = serde_json::from_value(command.clone())
            .map_err(|error| format!("Invalid mouse command: {error}"))?;
        parsed.validate()?;
        *command = serde_json::to_value(parsed).map_err(|error| error.to_string())?;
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
}
