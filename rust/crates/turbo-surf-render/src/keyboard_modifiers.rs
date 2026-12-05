//! Bounded held modifiers shared by trusted keyboard and mouse input.
use serde::{Deserialize, Serialize};

use super::mouse_commands::MouseModifier;

/// Left-side physical modifier keys. No text editing or automatic repeat timer.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ModifierCommand {
    Down { key: MouseModifier },
    Up { key: MouseModifier },
}

pub(super) fn validated_steps(steps: &serde_json::Value) -> Result<(), String> {
    let steps = steps.as_array().ok_or("Input steps must be an array")?;
    if steps
        .iter()
        .filter(|step| step.get("modifier").is_some())
        .count()
        > 1024
    {
        return Err("At most 1024 modifier commands are allowed per input operation".into());
    }
    for step in steps {
        if let Some(command) = step.get("modifier") {
            if step
                .as_object()
                .expect("modifier field belongs to an object")
                .len()
                != 1
            {
                return Err("Modifier steps require exactly one command".into());
            }
            serde_json::from_value::<ModifierCommand>(command.clone())
                .map_err(|error| format!("Invalid modifier command: {error}"))?;
        }
    }
    Ok(())
}

fn command_steps(commands: &[ModifierCommand]) -> serde_json::Value {
    serde_json::Value::Array(
        commands
            .iter()
            .map(|command| serde_json::json!({"modifier": command}))
            .collect(),
    )
}

impl super::PageSession {
    /// Hold/release a left-side modifier. A repeated down reports `repeat=true`.
    pub async fn modifier_input(&mut self, commands: &[ModifierCommand]) -> Result<(), String> {
        self.input(&command_steps(commands)).await
    }

    pub async fn modifier_input_in_document(
        &mut self,
        document: &super::DocumentHandle,
        commands: &[ModifierCommand],
    ) -> Result<(), String> {
        self.input_in_document(document, &command_steps(commands))
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn complete_modifier_requests_validate_before_dispatch() {
        for key in ["Alt", "Control", "Meta", "Shift"] {
            assert!(validated_steps(&json!([
                {"focus": "#target"},
                {"modifier": {"kind": "down", "key": key}},
                {"modifier": {"kind": "up", "key": key}}
            ]))
            .is_ok());
        }
        for invalid in [
            json!({}),
            json!([{"modifier": {"kind": "down", "key": "CapsLock"}}]),
            json!([{"modifier": {"kind": "press", "key": "Shift"}}]),
            json!([{"modifier": {"kind": "up", "key": "Shift", "repeat": true}}]),
            json!([{"modifier": null}]),
            json!([{"modifier": {"kind":"down","key":"Shift"}, "focus":"#target"}]),
            json!(vec![
                json!({"modifier":{"kind":"down","key":"Shift"}});
                1025
            ]),
        ] {
            assert!(validated_steps(&invalid).is_err(), "{invalid}");
        }
        assert_eq!(
            command_steps(&[
                ModifierCommand::Down {
                    key: MouseModifier::Shift
                },
                ModifierCommand::Up {
                    key: MouseModifier::Shift
                }
            ]),
            json!([
                {"modifier": {"kind": "down", "key": "Shift"}},
                {"modifier": {"kind": "up", "key": "Shift"}}
            ])
        );
    }
}
