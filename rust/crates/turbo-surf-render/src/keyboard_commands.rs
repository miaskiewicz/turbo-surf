//! Granular native keyboard protocol (#542): explicit key down/up/repeat, press and
//! chords, fixed key-hold and keyup->next-keydown cadence, and the admitted canonical
//! editing defaults. Admission (layout mapping, assertions, timing and expansion
//! bounds) finishes in Rust before any event dispatch; the resolved descriptors flow to
//! the one `host_input.js` keyboard executor, which drives the real event timeline and
//! the native edit/selection/focus seams. Key text and printable sequences never appear
//! in an error string: a rejection names the offending position, never its character.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::*;
use turbo_dom_browser_env::browser_env::{
    editing_user_input_outcome, keyboard_control_selection, keyboard_delete_content, CaretKey,
    EditingInputOutcome,
};
use turbo_dom_browser_env::host_internals::{
    sequential_focus_navigation, SequentialFocusOrigin, SequentialFocusStep,
};

// Only the `us-qwerty-v1` physical layout is admitted; the executor and receipt layout
// version exposure for tools/list is deferred to the #543 facade work.

/// The largest fixed hold / interval a raw keyboard command accepts (ms).
const MAX_DELAY_MS: u32 = 10_000;
/// Upper bound on text bytes and mapped keys for one `type`.
const MAX_TEXT_BYTES: usize = 4096;
const MAX_TYPED_KEYS: usize = 1024;

/// A physical key resolved against the admitted layout.
enum KeyShape {
    /// A key that produces a character; `key`/`text` depend on the runtime Shift state.
    Printable {
        key_code: u32,
        unshifted: char,
        shifted: char,
    },
    /// A named key whose canonical editing default the executor applies.
    Named {
        key_code: u32,
        key: &'static str,
        edit: &'static str,
    },
    /// A left/right modifier side; routed through the shared tracker transition.
    Modifier {
        key_code: u32,
        name: &'static str,
        location: u32,
    },
}

impl KeyShape {
    fn key_code(&self) -> u32 {
        match self {
            KeyShape::Printable { key_code, .. }
            | KeyShape::Named { key_code, .. }
            | KeyShape::Modifier { key_code, .. } => *key_code,
        }
    }
    fn location(&self) -> u32 {
        match self {
            KeyShape::Modifier { location, .. } => *location,
            _ => 0,
        }
    }
    /// The canonical `key` value for an assertion check (printable uses its unshifted form).
    fn assertion_key(&self) -> String {
        match self {
            KeyShape::Printable { unshifted, .. } => unshifted.to_string(),
            KeyShape::Named { key, .. } => (*key).to_string(),
            KeyShape::Modifier { name, .. } => (*name).to_string(),
        }
    }
}

/// The eleven admitted US punctuation keys: `(code, keyCode, unshifted, shifted)`.
const PUNCTUATION: &[(&str, u32, char, char)] = &[
    ("Backquote", 192, '`', '~'),
    ("Minus", 189, '-', '_'),
    ("Equal", 187, '=', '+'),
    ("BracketLeft", 219, '[', '{'),
    ("BracketRight", 221, ']', '}'),
    ("Backslash", 220, '\\', '|'),
    ("Semicolon", 186, ';', ':'),
    ("Quote", 222, '\'', '"'),
    ("Comma", 188, ',', '<'),
    ("Period", 190, '.', '>'),
    ("Slash", 191, '/', '?'),
];

/// US digit row shifted symbols, index 0..=9.
const DIGIT_SHIFTED: [char; 10] = [')', '!', '@', '#', '$', '%', '^', '&', '*', '('];

/// The named editing/control keys: `(code, keyCode, key, edit)`.
const NAMED: &[(&str, u32, &str, &str)] = &[
    ("Enter", 13, "Enter", "enter"),
    ("Tab", 9, "Tab", "tab"),
    ("Escape", 27, "Escape", "escape"),
    ("Backspace", 8, "Backspace", "deleteBackward"),
    ("Delete", 46, "Delete", "deleteForward"),
    ("ArrowLeft", 37, "ArrowLeft", "caretLeft"),
    ("ArrowRight", 39, "ArrowRight", "caretRight"),
    ("ArrowUp", 38, "ArrowUp", "caretUp"),
    ("ArrowDown", 40, "ArrowDown", "caretDown"),
    ("Home", 36, "Home", "home"),
    ("End", 35, "End", "end"),
];

/// The eight modifier side codes: `(code, keyCode, name, location)`.
const MODIFIERS: &[(&str, u32, &str, u32)] = &[
    ("ShiftLeft", 16, "Shift", 1),
    ("ShiftRight", 16, "Shift", 2),
    ("ControlLeft", 17, "Control", 1),
    ("ControlRight", 17, "Control", 2),
    ("AltLeft", 18, "Alt", 1),
    ("AltRight", 18, "Alt", 2),
    ("MetaLeft", 91, "Meta", 1),
    ("MetaRight", 92, "Meta", 2),
];

/// Resolve a physical `code` against the admitted layout.
fn resolve_code(code: &str) -> Option<KeyShape> {
    if let Some(letter) = letter_code(code) {
        let upper = letter.to_ascii_uppercase();
        return Some(KeyShape::Printable {
            key_code: upper as u32,
            unshifted: letter,
            shifted: upper,
        });
    }
    if let Some(digit) = digit_code(code) {
        let index = (digit as u8 - b'0') as usize;
        return Some(KeyShape::Printable {
            key_code: digit as u32,
            unshifted: digit,
            shifted: DIGIT_SHIFTED[index],
        });
    }
    if code == "Space" {
        return Some(KeyShape::Printable {
            key_code: 32,
            unshifted: ' ',
            shifted: ' ',
        });
    }
    if let Some(&(_, key_code, unshifted, shifted)) =
        PUNCTUATION.iter().find(|entry| entry.0 == code)
    {
        return Some(KeyShape::Printable {
            key_code,
            unshifted,
            shifted,
        });
    }
    if let Some(&(_, key_code, key, edit)) = NAMED.iter().find(|entry| entry.0 == code) {
        return Some(KeyShape::Named {
            key_code,
            key,
            edit,
        });
    }
    MODIFIERS
        .iter()
        .find(|entry| entry.0 == code)
        .map(|&(_, key_code, name, location)| KeyShape::Modifier {
            key_code,
            name,
            location,
        })
}

/// `KeyA`..`KeyZ` -> the lowercase letter.
fn letter_code(code: &str) -> Option<char> {
    let suffix = code.strip_prefix("Key")?;
    let mut chars = suffix.chars();
    let letter = chars.next()?;
    if chars.next().is_none() && letter.is_ascii_uppercase() {
        Some(letter.to_ascii_lowercase())
    } else {
        None
    }
}

/// `Digit0`..`Digit9` -> the digit character.
fn digit_code(code: &str) -> Option<char> {
    let suffix = code.strip_prefix("Digit")?;
    let mut chars = suffix.chars();
    let digit = chars.next()?;
    (chars.next().is_none() && digit.is_ascii_digit()).then_some(digit)
}

/// One typed character mapped to its physical key and required Shift state.
struct CharKey {
    code: String,
    key_code: u32,
    shift: bool,
    key: char,
}

/// Map a single character to an admitted physical key, or reject arbitrary Unicode.
fn resolve_char(ch: char) -> Option<CharKey> {
    if ch.is_ascii_lowercase() {
        return Some(CharKey {
            code: format!("Key{}", ch.to_ascii_uppercase()),
            key_code: ch.to_ascii_uppercase() as u32,
            shift: false,
            key: ch,
        });
    }
    if ch.is_ascii_uppercase() {
        return Some(CharKey {
            code: format!("Key{ch}"),
            key_code: ch as u32,
            shift: true,
            key: ch,
        });
    }
    if ch.is_ascii_digit() {
        return Some(CharKey {
            code: format!("Digit{ch}"),
            key_code: ch as u32,
            shift: false,
            key: ch,
        });
    }
    if ch == ' ' {
        return Some(CharKey {
            code: "Space".into(),
            key_code: 32,
            shift: false,
            key: ' ',
        });
    }
    resolve_symbol(ch)
}

/// Match a punctuation or shifted-digit symbol to its key and Shift requirement.
fn resolve_symbol(ch: char) -> Option<CharKey> {
    for &(code, key_code, unshifted, shifted) in PUNCTUATION {
        if ch == unshifted {
            return Some(CharKey {
                code: code.into(),
                key_code,
                shift: false,
                key: ch,
            });
        }
        if ch == shifted {
            return Some(CharKey {
                code: code.into(),
                key_code,
                shift: true,
                key: ch,
            });
        }
    }
    DIGIT_SHIFTED.iter().position(|&s| s == ch).map(|index| {
        let digit = (b'0' + index as u8) as char;
        CharKey {
            code: format!("Digit{digit}"),
            key_code: digit as u32,
            shift: true,
            key: ch,
        }
    })
}

/// The raw `keyboard` command protocol. Admission is complete before dispatch.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum KeyboardCommand {
    /// A physical key down; stays held. A down on an already-held code is a repeat.
    Down {
        code: String,
        #[serde(default)]
        key: Option<String>,
        #[serde(default)]
        location: Option<u32>,
        /// Optional assertion: true requires the code already held, false requires not.
        #[serde(default)]
        repeat: Option<bool>,
    },
    /// A physical key up; never edits and never auto-repeats.
    Up {
        code: String,
        #[serde(default)]
        key: Option<String>,
        #[serde(default)]
        location: Option<u32>,
    },
    /// Main key with an optional modifier chord and a fixed down-anchored hold.
    Press {
        code: String,
        #[serde(default)]
        key: Option<String>,
        #[serde(default)]
        location: Option<u32>,
        #[serde(default)]
        modifiers: Vec<String>,
        #[serde(default)]
        hold_ms: u32,
    },
    /// Type admitted text; each character is a real key press with temporary Shift.
    Type {
        text: String,
        #[serde(default)]
        hold_ms: u32,
        #[serde(default)]
        interval_ms: u32,
    },
}

fn check_assertions(
    shape: &KeyShape,
    key: &Option<String>,
    location: &Option<u32>,
) -> Result<(), String> {
    if let Some(key) = key {
        if *key != shape.assertion_key() {
            return Err("Keyboard key assertion does not match the layout".into());
        }
    }
    if let Some(location) = location {
        if *location != shape.location() {
            return Err("Keyboard location assertion does not match the layout".into());
        }
    }
    Ok(())
}

fn delay_ms(value: u32, field: &str) -> Result<(), String> {
    if value > MAX_DELAY_MS {
        return Err(format!("Keyboard {field} must not exceed {MAX_DELAY_MS}"));
    }
    Ok(())
}

/// Resolve a physical-key descriptor for the executor from a layout shape.
fn key_descriptor(code: &str, shape: &KeyShape) -> Value {
    let mut descriptor = json!({
        "code": code,
        "keyCode": shape.key_code(),
        "location": shape.location(),
    });
    let map = descriptor.as_object_mut().expect("object");
    match shape {
        KeyShape::Printable {
            unshifted, shifted, ..
        } => {
            map.insert("unshifted".into(), json!(unshifted.to_string()));
            map.insert("shifted".into(), json!(shifted.to_string()));
        }
        KeyShape::Named { key, edit, .. } => {
            map.insert("key".into(), json!(key));
            map.insert("edit".into(), json!(edit));
        }
        KeyShape::Modifier { name, .. } => {
            map.insert("key".into(), json!(name));
            map.insert("name".into(), json!(name));
            map.insert("modifier".into(), json!(true));
        }
    }
    descriptor
}

/// Resolve a modifier name or side code used in a `press` chord.
fn chord_descriptor(entry: &str) -> Result<Value, String> {
    let code = match entry {
        "Shift" | "Control" | "Alt" | "Meta" => format!("{entry}Left"),
        other => other.to_string(),
    };
    let shape = resolve_code(&code).ok_or("Keyboard chord entry is not a known key")?;
    match shape {
        KeyShape::Modifier { .. } => Ok(key_descriptor(&code, &shape)),
        _ => Err("Keyboard chord entries must be modifier keys".into()),
    }
}

impl KeyboardCommand {
    /// Admit the command and resolve it to the executor descriptor, or reject it.
    fn resolve(&self) -> Result<Value, String> {
        match self {
            Self::Down {
                code,
                key,
                location,
                repeat,
            } => {
                let shape = resolve_code(code).ok_or("Keyboard code is not in the layout")?;
                check_assertions(&shape, key, location)?;
                let mut value = json!({"op": "down", "kd": key_descriptor(code, &shape)});
                if let Some(repeat) = repeat {
                    value["repeat"] = json!(repeat);
                }
                Ok(value)
            }
            Self::Up {
                code,
                key,
                location,
            } => {
                let shape = resolve_code(code).ok_or("Keyboard code is not in the layout")?;
                check_assertions(&shape, key, location)?;
                Ok(json!({"op": "up", "kd": key_descriptor(code, &shape)}))
            }
            Self::Press {
                code,
                key,
                location,
                modifiers,
                hold_ms,
            } => self.resolve_press(code, key, location, modifiers, *hold_ms),
            Self::Type {
                text,
                hold_ms,
                interval_ms,
            } => self.resolve_type(text, *hold_ms, *interval_ms),
        }
    }

    fn resolve_press(
        &self,
        code: &str,
        key: &Option<String>,
        location: &Option<u32>,
        modifiers: &[String],
        hold_ms: u32,
    ) -> Result<Value, String> {
        delay_ms(hold_ms, "hold_ms")?;
        let shape = resolve_code(code).ok_or("Keyboard code is not in the layout")?;
        if matches!(shape, KeyShape::Modifier { .. }) {
            return Err("Keyboard press main key must not be a modifier; use down/up".into());
        }
        check_assertions(&shape, key, location)?;
        let mut chord = Vec::with_capacity(modifiers.len());
        let mut seen = Vec::with_capacity(modifiers.len());
        for entry in modifiers {
            let descriptor = chord_descriptor(entry)?;
            let resolved = descriptor["code"].as_str().unwrap_or_default().to_string();
            if seen.contains(&resolved) {
                return Err("Keyboard chord modifiers must be unique".into());
            }
            seen.push(resolved);
            chord.push(descriptor);
        }
        Ok(json!({
            "op": "press",
            "main": key_descriptor(code, &shape),
            "chord": chord,
            "holdMs": hold_ms,
        }))
    }

    fn resolve_type(&self, text: &str, hold_ms: u32, interval_ms: u32) -> Result<Value, String> {
        delay_ms(hold_ms, "hold_ms")?;
        delay_ms(interval_ms, "interval_ms")?;
        if text.len() > MAX_TEXT_BYTES {
            return Err(format!(
                "Keyboard type text must not exceed {MAX_TEXT_BYTES} UTF-8 bytes"
            ));
        }
        let mut keys = Vec::new();
        for (index, ch) in text.chars().enumerate() {
            let mapped = resolve_char(ch).ok_or_else(|| {
                format!("Keyboard type text has an unsupported character at position {index}")
            })?;
            if keys.len() == MAX_TYPED_KEYS {
                return Err(format!(
                    "Keyboard type text must not exceed {MAX_TYPED_KEYS} mapped keys"
                ));
            }
            keys.push(json!({
                "code": mapped.code,
                "keyCode": mapped.key_code,
                "location": 0,
                "key": mapped.key.to_string(),
                "shift": mapped.shift,
            }));
        }
        Ok(json!({
            "op": "type",
            "keys": keys,
            "holdMs": hold_ms,
            "intervalMs": interval_ms,
        }))
    }
}

/// Validate and resolve every `keyboard` step; other steps pass through unchanged.
pub(super) fn validated_steps(steps: &Value) -> Result<Value, String> {
    let mut steps = steps.clone();
    let values = steps.as_array_mut().ok_or("Input steps must be an array")?;
    for step in values {
        let Some(command) = step.get("keyboard") else {
            continue;
        };
        let parsed: KeyboardCommand = serde_json::from_value(command.clone())
            .map_err(|error| format!("Invalid keyboard command: {error}"))?;
        step["keyboard"] = parsed.resolve()?;
    }
    Ok(steps)
}

fn command_steps(commands: &[KeyboardCommand]) -> Result<Value, String> {
    let mut steps = Vec::with_capacity(commands.len());
    for command in commands {
        // Validate now (fail fast, secret-safe), but ship the raw command: `input`'s
        // admission resolves it exactly once, so the executor never re-parses a resolved form.
        command.resolve()?;
        let raw = serde_json::to_value(command).map_err(|error| error.to_string())?;
        steps.push(json!({ "keyboard": raw }));
    }
    Ok(Value::Array(steps))
}

impl PageSession {
    /// Dispatch granular native keyboard commands into the focused document.
    pub async fn keyboard_input(&mut self, commands: &[KeyboardCommand]) -> Result<(), String> {
        self.input(&command_steps(commands)?).await
    }

    pub async fn keyboard_input_in_document(
        &mut self,
        document: &DocumentHandle,
        commands: &[KeyboardCommand],
    ) -> Result<(), String> {
        self.input_in_document(document, &command_steps(commands)?)
            .await
    }
}

fn caret_key(name: &str) -> Option<CaretKey> {
    Some(match name {
        "caretLeft" => CaretKey::ArrowLeft,
        "caretRight" => CaretKey::ArrowRight,
        "caretUp" => CaretKey::ArrowUp,
        "caretDown" => CaretKey::ArrowDown,
        "home" => CaretKey::Home,
        "end" => CaretKey::End,
        _ => return None,
    })
}

/// Apply the uncanceled caret/selection default of an admitted arrow/Home/End key to the
/// focused text control. Returns `0` rejected, `1` unchanged, `2` moved, `3` no rendered
/// line geometry (vertical move with no caret-line seam). An unknown edit name rejects.
#[op2(nofast, reentrant)]
pub(super) fn op_host_caret_selection<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    control: v8::Local<'s, v8::Object>,
    #[string] edit: &str,
    extend: bool,
) -> Result<i32, JsErrorBox> {
    let key = caret_key(edit).ok_or_else(|| JsErrorBox::type_error("Unknown caret key"))?;
    use turbo_dom_browser_env::browser_env::KeyboardSelectionOutcome::{
        Moved, Rejected, Unchanged, UnsupportedGeometry,
    };
    Ok(
        match keyboard_control_selection(scope, control, key, extend) {
            Rejected => 0,
            Unchanged => 1,
            Moved => 2,
            UnsupportedGeometry => 3,
        },
    )
}

/// Apply the uncanceled Tab / Shift+Tab default: move sequential focus within the
/// addressed document. Returns `0` rejected, `1` focused, `2` ran past the document
/// edge (the executor wraps once at the top level), `3` the next area is a child frame
/// owner the embedder does not descend into on the raw route. `from_frame` wraps from the
/// document edge rather than the current focus.
#[op2(nofast, reentrant)]
pub(super) fn op_host_sequential_focus<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    document: v8::Local<'s, v8::Object>,
    backward: bool,
    from_frame: bool,
) -> i32 {
    let origin = if from_frame {
        SequentialFocusOrigin::FrameEntry
    } else {
        SequentialFocusOrigin::ActiveElement
    };
    match sequential_focus_navigation(scope, document, backward, origin) {
        SequentialFocusStep::Focused(_) => 1,
        SequentialFocusStep::LeaveDocument => 2,
        SequentialFocusStep::EnterFrame(_) => 3,
        SequentialFocusStep::Rejected => 0,
    }
}

/// Apply the uncanceled Backspace/Delete default at a collapsed caret (or over a selection) via
/// the select-event-free deletion seam: a cancelable `beforeinput`, then the native edit, `input`
/// and `selectionchange`, never a `select`. `forward` is Delete; the seam re-resolves the live
/// focused control after `beforeinput`. Returns `0` unreachable/boundary no-op (nothing
/// dispatched), `1` edited, `2` guest-canceled `beforeinput`.
#[op2(nofast, reentrant)]
pub(super) fn op_host_keyboard_delete<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    control: v8::Local<'s, v8::Object>,
    forward: bool,
) -> i32 {
    use turbo_dom_browser_env::browser_env::KeyboardDeleteOutcome::{
        Canceled, Mutated, Unreachable,
    };
    match keyboard_delete_content(scope, control, forward) {
        Unreachable => 0,
        Mutated => 1,
        Canceled => 2,
    }
}

/// Apply the canonical trusted text-input default through the binding's editing seam: a
/// cancelable `beforeinput`, then — with the live focused control re-resolved after any
/// `beforeinput` listener ran — the native value edit and a trusted `input`. This is the
/// printable-insert, textarea line-break and whole-selection delete path.
/// `edit` is one of `insertText`, `insertLineBreak`, `deleteContentBackward` or
/// `deleteContentForward`; `data` carries the inserted text for `insertText` (absent for the
/// deletion and line-break kinds). The seam owns the focus/connection/editability guard that
/// the host JS used to re-check by hand. Returns `0` unreachable (nothing editable, or the
/// control went stale after `beforeinput`), `1` edited, `2` guest-canceled `beforeinput`.
#[op2(reentrant)]
pub(super) fn op_host_editing_input<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    control: v8::Local<'s, v8::Object>,
    #[string] edit: &str,
    #[string] data: Option<String>,
) -> i32 {
    use EditingInputOutcome::{Canceled, Mutated, Unreachable};
    match editing_user_input_outcome(scope, control, edit, data.as_deref()) {
        Unreachable => 0,
        Mutated => 1,
        Canceled => 2,
    }
}

#[cfg(test)]
#[path = "keyboard_commands_tests.rs"]
mod tests;
