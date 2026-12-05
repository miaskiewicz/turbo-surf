//! MCP exposure of the native granular keyboard (#542), the human gesture planner
//! (#541) and the atomic session-default gesture profile (#543, milestone M4).
//!
//! Three retained-mode tools live here, all addressed through the shared owner bar
//! (`session_name`/`target`/`frame`/`document_generation`/`timeout_ms`), never a new
//! namespace:
//!
//! * `keyboard` — one raw key `down`/`up`/`press`/`type` (or an honest
//!   unsupported-capability rejection for `insert_text`), resolved to the single
//!   native keyboard executor through the shared input device. No guest-script
//!   fallback.
//! * `gestures` — a bounded, ordered mixed batch (`move_to`/`click`/`hover`/
//!   `pointer_drag`/`wheel`/`focus`/`type`/`key_down`/`key_up`/`press`/`wait`) that
//!   delegates every action to the same native mouse/keyboard primitives. Pointer
//!   motion is planned by the pure #541 planner under the resolved profile; the
//!   whole batch is serialized against the owner as one native input run.
//! * `input_profile` — atomic get/set/reset of the session-default
//!   [`GestureProfilePatch`]. A `set` validates the *complete* resolved profile
//!   before committing and never echoes any key text (a profile carries none).
//!
//! Profile precedence is library (`human-v1`) → Page (session default) → request →
//! per-action, exactly the layering [`resolve_profile`] consumes. Receipts are the
//! existing live-document snapshots; this module never logs key text or a printable
//! sequence in an error — a rejection names the offending field or position only.
use serde_json::{json, Value};
use turbo_surf_render::{
    plan_move, resolve_profile, DelayRange, Distribution, EaseFractions, GestureMode, GesturePlan,
    GestureProfilePatch, MotionBudget, PathShape, ResolvedProfile, SplitMix64, TemporalFactor,
    VelocityShape, GESTURE_PROFILE_VERSION,
};

use crate::retained::MAX_COMMAND_MS;
use crate::Session;

/// Largest number of actions one `gestures` call accepts before planning.
const MAX_GESTURE_ACTIONS: usize = 64;
/// Largest number of expanded native input steps one `gestures` call may produce.
/// Matches the retained `LiveCommand::Input` ceiling so a planned motion that would
/// overflow the owner's one input run rejects with a clear bound, not a generic cap.
const MAX_GESTURE_STEPS: usize = 256;
/// Upper bound on a single `wait` action and on `hold_ms`/`interval_ms` (ms).
const MAX_DELAY_MS: u64 = 10_000;

// =========================================================================================
// keyboard tool
// =========================================================================================

/// Resolve the `keyboard` tool arguments into the one-step native input array
/// `[{"keyboard": <raw op>}]`. The render layer performs final layout admission; this
/// stage enforces the strict schema (action enum, conditional required fields and
/// numeric bounds) and rejects `insert_text` as an explicit unsupported capability.
pub(crate) fn keyboard_steps(args: &Value) -> Result<Value, String> {
    let action = require_str(args, "action")?;
    let command =
        match action {
            "down" | "up" => key_edge_command(action, args)?,
            "press" => key_press_command(args)?,
            "type" => key_type_command(args)?,
            "insert_text" => return Err(
                "keyboard insert_text is not an admitted native capability; type dispatches real \
                 key events instead"
                    .into(),
            ),
            other => {
                return Err(format!(
                    "keyboard action must be down, up, press, type or insert_text, not {other}"
                ))
            }
        };
    Ok(json!([{ "keyboard": command }]))
}

/// A `down`/`up` edge: `code` is required; `key`/`location`/`repeat` are optional
/// assertions the render layout check enforces.
fn key_edge_command(op: &str, args: &Value) -> Result<Value, String> {
    let mut command = json!({ "op": op, "code": require_str(args, "code")? });
    let map = command.as_object_mut().expect("object");
    if let Some(key) = optional_str(args, "key")? {
        map.insert("key".into(), json!(key));
    }
    if let Some(location) = optional_location(args)? {
        map.insert("location".into(), json!(location));
    }
    if op == "down" {
        if let Some(repeat) = optional_bool(args, "repeat")? {
            map.insert("repeat".into(), json!(repeat));
        }
    } else if args.get("repeat").is_some() {
        return Err("keyboard repeat applies only to a down action".into());
    }
    Ok(command)
}

/// A `press`: main `code` with an optional modifier chord and a fixed down-anchored hold.
fn key_press_command(args: &Value) -> Result<Value, String> {
    let mut command = json!({ "op": "press", "code": require_str(args, "code")? });
    let map = command.as_object_mut().expect("object");
    if let Some(key) = optional_str(args, "key")? {
        map.insert("key".into(), json!(key));
    }
    if let Some(location) = optional_location(args)? {
        map.insert("location".into(), json!(location));
    }
    map.insert("modifiers".into(), json!(modifier_list(args)?));
    map.insert(
        "hold_ms".into(),
        json!(optional_delay(args, "hold_ms")?.unwrap_or(0)),
    );
    Ok(command)
}

/// A `type`: admitted text plus optional per-key hold/interval cadence.
fn key_type_command(args: &Value) -> Result<Value, String> {
    let text = require_str(args, "text")?;
    Ok(json!({
        "op": "type",
        "text": text,
        "hold_ms": optional_delay(args, "hold_ms")?.unwrap_or(0),
        "interval_ms": optional_delay(args, "interval_ms")?.unwrap_or(0),
    }))
}

/// Parse an optional modifier-name array for a `press` chord.
fn modifier_list(args: &Value) -> Result<Vec<String>, String> {
    match args.get("modifiers") {
        None => Ok(Vec::new()),
        Some(Value::Array(values)) => values
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| "keyboard modifiers must be strings".to_owned())
            })
            .collect(),
        Some(_) => Err("keyboard modifiers must be an array of strings".into()),
    }
}

// =========================================================================================
// input_profile tool
// =========================================================================================

/// Atomic session-default profile get/set/reset. `set` validates the complete
/// resolved profile before storing the patch; the reply names the resolved profile
/// and the model version and carries no keys or text.
pub(crate) fn run_input_profile(session: &mut Session, args: &Value) -> Result<Value, String> {
    let operation = optional_str(args, "operation")?.unwrap_or("get");
    match operation {
        "get" => Ok(profile_reply(session.gesture_profile.as_ref())),
        "reset" => {
            session.gesture_profile = None;
            Ok(profile_reply(None))
        }
        "set" => {
            let patch = parse_patch(
                args.get("profile")
                    .ok_or("input_profile set requires a 'profile' object")?,
            )?;
            // Validate the complete merged profile before committing the patch.
            resolve_profile(&[patch]).map_err(|error| error.to_string())?;
            session.gesture_profile = Some(patch);
            Ok(profile_reply(Some(&patch)))
        }
        other => Err(format!(
            "input_profile operation must be get, set or reset, not {other}"
        )),
    }
}

/// The resolved-profile receipt for the current session default (or the bare
/// library baseline when no default is set).
fn profile_reply(patch: Option<&GestureProfilePatch>) -> Value {
    let layers: Vec<GestureProfilePatch> = patch.into_iter().copied().collect();
    let resolved = resolve_profile(&layers).expect("stored patch already validated");
    json!({
        "version": GESTURE_PROFILE_VERSION,
        "has_session_default": patch.is_some(),
        "profile": resolved_summary(&resolved),
    })
}

/// A numeric, secret-free summary of a resolved profile.
fn resolved_summary(profile: &ResolvedProfile) -> Value {
    json!({
        "path": path_name(profile.path),
        "curvature": profile.curvature,
        "velocity": velocity_name(profile.velocity),
        "ease": {"attack": profile.ease.attack, "cruise": profile.ease.cruise, "decay": profile.ease.decay},
        "motion_budget": budget_summary(profile.motion_budget),
        "temporal_factor": factor_summary(profile.temporal_factor),
        "cadence_ms": profile.cadence_ms,
        "max_samples": profile.max_samples,
        "jitter_amplitude": profile.jitter_amplitude,
        "correlation_length": profile.correlation_length,
        "overshoot_px": profile.overshoot_px,
        "max_speed": profile.max_speed,
        "max_accel": profile.max_accel,
        "distribution": "uniform",
        "reaction": range_summary(profile.reaction),
        "pre_pause": range_summary(profile.pre_pause),
        "post_pause": range_summary(profile.post_pause),
        "click_hold": range_summary(profile.click_hold),
        "inter_click": range_summary(profile.inter_click),
        "inter_key": range_summary(profile.inter_key),
    })
}

fn path_name(path: PathShape) -> &'static str {
    match path {
        PathShape::Linear => "linear",
        PathShape::Curved => "curved",
    }
}

fn velocity_name(velocity: VelocityShape) -> &'static str {
    match velocity {
        VelocityShape::Linear => "linear",
        VelocityShape::Eased => "eased",
        VelocityShape::Logarithmic => "logarithmic",
    }
}

fn budget_summary(budget: MotionBudget) -> Value {
    match budget {
        MotionBudget::Duration { ms } => json!({ "duration_ms": ms }),
        MotionBudget::Speed { min, max } => json!({ "speed": { "min": min, "max": max } }),
    }
}

fn factor_summary(factor: TemporalFactor) -> Value {
    match factor {
        TemporalFactor::Fixed => json!("fixed"),
        TemporalFactor::Range { lo, hi } => json!({ "lo": lo, "hi": hi }),
    }
}

fn range_summary(range: DelayRange) -> Value {
    json!({ "lo": range.lo, "hi": range.hi })
}

// =========================================================================================
// profile patch parsing
// =========================================================================================

/// Admitted profile-patch keys. Any other key rejects (strict wire contract).
const PATCH_KEYS: &[&str] = &[
    "mode",
    "path",
    "curvature",
    "velocity",
    "ease",
    "motion_budget",
    "temporal_factor",
    "cadence_ms",
    "max_samples",
    "jitter_amplitude",
    "correlation_length",
    "overshoot_px",
    "max_speed",
    "max_accel",
    "distribution",
    "reaction",
    "pre_pause",
    "post_pause",
    "click_hold",
    "inter_click",
    "inter_key",
];

/// Parse a JSON patch object into a [`GestureProfilePatch`]. Each scalar setter
/// validates its own range; cross-field contradictions surface when the profile is
/// resolved. Every error is operator-facing and carries no key text.
pub(crate) fn parse_patch(value: &Value) -> Result<GestureProfilePatch, String> {
    let object = value.as_object().ok_or("profile must be a JSON object")?;
    for key in object.keys() {
        if !PATCH_KEYS.contains(&key.as_str()) {
            return Err(format!("unknown profile field '{key}'"));
        }
    }
    let mut patch = GestureProfilePatch::new();
    patch = apply_mode_and_shape(patch, object)?;
    patch = apply_motion(patch, object)?;
    patch = apply_delays(patch, object)?;
    Ok(patch)
}

fn apply_mode_and_shape(
    mut patch: GestureProfilePatch,
    object: &serde_json::Map<String, Value>,
) -> Result<GestureProfilePatch, String> {
    if let Some(mode) = object.get("mode") {
        patch = patch.with_mode(parse_mode(mode)?);
    }
    if let Some(path) = object.get("path") {
        patch = patch.with_path(parse_path(path)?);
    }
    if let Some(velocity) = object.get("velocity") {
        patch = patch.with_velocity(parse_velocity(velocity)?);
    }
    if let Some(distribution) = object.get("distribution") {
        patch = patch.with_distribution(parse_distribution(distribution)?);
    }
    if let Some(ease) = object.get("ease") {
        patch = patch.with_ease(parse_ease(ease)?);
    }
    Ok(patch)
}

fn apply_motion(
    mut patch: GestureProfilePatch,
    object: &serde_json::Map<String, Value>,
) -> Result<GestureProfilePatch, String> {
    patch = apply_number(
        patch,
        object,
        "curvature",
        GestureProfilePatch::with_curvature,
    )?;
    patch = apply_number(
        patch,
        object,
        "cadence_ms",
        GestureProfilePatch::with_cadence_ms,
    )?;
    patch = apply_integer(
        patch,
        object,
        "max_samples",
        GestureProfilePatch::with_max_samples,
    )?;
    patch = apply_number(
        patch,
        object,
        "jitter_amplitude",
        GestureProfilePatch::with_jitter_amplitude,
    )?;
    patch = apply_integer(
        patch,
        object,
        "correlation_length",
        GestureProfilePatch::with_correlation_length,
    )?;
    patch = apply_number(
        patch,
        object,
        "overshoot_px",
        GestureProfilePatch::with_overshoot_px,
    )?;
    patch = apply_number(
        patch,
        object,
        "max_speed",
        GestureProfilePatch::with_max_speed,
    )?;
    patch = apply_number(
        patch,
        object,
        "max_accel",
        GestureProfilePatch::with_max_accel,
    )?;
    if let Some(budget) = object.get("motion_budget") {
        patch = patch.with_motion_budget(parse_budget(budget)?);
    }
    if let Some(factor) = object.get("temporal_factor") {
        patch = patch.with_temporal_factor(parse_factor(factor)?);
    }
    Ok(patch)
}

/// Apply one optional `f64` profile field through its range-checked setter. The
/// JSON key doubles as the error label, matching the original inline parsing.
fn apply_number<F>(
    patch: GestureProfilePatch,
    object: &serde_json::Map<String, Value>,
    key: &str,
    setter: F,
) -> Result<GestureProfilePatch, String>
where
    F: FnOnce(
        GestureProfilePatch,
        f64,
    ) -> Result<GestureProfilePatch, turbo_surf_render::GestureError>,
{
    match object.get(key) {
        Some(value) => fail(setter(patch, number(value, key)?)),
        None => Ok(patch),
    }
}

/// Apply one optional `u32` profile field through its range-checked setter.
fn apply_integer<F>(
    patch: GestureProfilePatch,
    object: &serde_json::Map<String, Value>,
    key: &str,
    setter: F,
) -> Result<GestureProfilePatch, String>
where
    F: FnOnce(
        GestureProfilePatch,
        u32,
    ) -> Result<GestureProfilePatch, turbo_surf_render::GestureError>,
{
    match object.get(key) {
        Some(value) => fail(setter(patch, integer(value, key)?)),
        None => Ok(patch),
    }
}

fn apply_delays(
    mut patch: GestureProfilePatch,
    object: &serde_json::Map<String, Value>,
) -> Result<GestureProfilePatch, String> {
    if let Some(reaction) = object.get("reaction") {
        patch = patch.with_reaction(parse_range(reaction, "reaction")?);
    }
    if let Some(pre) = object.get("pre_pause") {
        patch = patch.with_pre_pause(parse_range(pre, "pre_pause")?);
    }
    if let Some(post) = object.get("post_pause") {
        patch = patch.with_post_pause(parse_range(post, "post_pause")?);
    }
    if let Some(hold) = object.get("click_hold") {
        patch = patch.with_click_hold(parse_range(hold, "click_hold")?);
    }
    if let Some(gap) = object.get("inter_click") {
        patch = patch.with_inter_click(parse_range(gap, "inter_click")?);
    }
    if let Some(interval) = object.get("inter_key") {
        patch = patch.with_inter_key(parse_range(interval, "inter_key")?);
    }
    Ok(patch)
}

fn parse_mode(value: &Value) -> Result<GestureMode, String> {
    match value.as_str() {
        Some("human-v1") => Ok(GestureMode::HumanV1),
        Some("direct") => Ok(GestureMode::Direct),
        _ => Err("mode must be 'human-v1' or 'direct'".into()),
    }
}

fn parse_path(value: &Value) -> Result<PathShape, String> {
    match value.as_str() {
        Some("linear") => Ok(PathShape::Linear),
        Some("curved") => Ok(PathShape::Curved),
        _ => Err("path must be 'linear' or 'curved'".into()),
    }
}

fn parse_velocity(value: &Value) -> Result<VelocityShape, String> {
    match value.as_str() {
        Some("linear") => Ok(VelocityShape::Linear),
        Some("eased") => Ok(VelocityShape::Eased),
        Some("logarithmic") => Ok(VelocityShape::Logarithmic),
        _ => Err("velocity must be 'linear', 'eased' or 'logarithmic'".into()),
    }
}

fn parse_distribution(value: &Value) -> Result<Distribution, String> {
    match value.as_str() {
        Some(name) => Distribution::from_name(name).map_err(|error| error.to_string()),
        None => Err("distribution must be a string".into()),
    }
}

fn parse_ease(value: &Value) -> Result<EaseFractions, String> {
    let object = value.as_object().ok_or("ease must be an object")?;
    strict_keys(object, &["attack", "cruise", "decay"], "ease")?;
    let field = |name| {
        object
            .get(name)
            .ok_or_else(|| format!("ease.{name} is required"))
            .and_then(|value| number(value, "ease"))
    };
    EaseFractions::new(field("attack")?, field("cruise")?, field("decay")?)
        .map_err(|error| error.to_string())
}

fn parse_budget(value: &Value) -> Result<MotionBudget, String> {
    let object = value.as_object().ok_or("motion_budget must be an object")?;
    match (object.get("duration_ms"), object.get("speed")) {
        (Some(duration), None) => {
            strict_keys(object, &["duration_ms"], "motion_budget")?;
            MotionBudget::duration(number(duration, "motion_budget.duration_ms")?)
                .map_err(|error| error.to_string())
        }
        (None, Some(speed)) => {
            strict_keys(object, &["speed"], "motion_budget")?;
            let speed = speed
                .as_object()
                .ok_or("motion_budget.speed must be an object")?;
            strict_keys(speed, &["min", "max"], "motion_budget.speed")?;
            let field = |name| {
                speed
                    .get(name)
                    .ok_or_else(|| format!("motion_budget.speed.{name} is required"))
                    .and_then(|value| number(value, "motion_budget.speed"))
            };
            MotionBudget::speed(field("min")?, field("max")?).map_err(|error| error.to_string())
        }
        _ => Err("motion_budget needs exactly one of 'duration_ms' or 'speed'".into()),
    }
}

fn parse_factor(value: &Value) -> Result<TemporalFactor, String> {
    if value.as_str() == Some("fixed") {
        return Ok(TemporalFactor::Fixed);
    }
    let object = value
        .as_object()
        .ok_or("temporal_factor must be 'fixed' or an object")?;
    strict_keys(object, &["lo", "hi"], "temporal_factor")?;
    let field = |name| {
        object
            .get(name)
            .ok_or_else(|| format!("temporal_factor.{name} is required"))
            .and_then(|value| number(value, "temporal_factor"))
    };
    TemporalFactor::range(field("lo")?, field("hi")?).map_err(|error| error.to_string())
}

fn parse_range(value: &Value, field: &str) -> Result<DelayRange, String> {
    if let Some(fixed) = value.as_f64() {
        return DelayRange::fixed(fixed).map_err(|error| error.to_string());
    }
    let object = value
        .as_object()
        .ok_or_else(|| format!("{field} must be a number or a {{lo,hi}} object"))?;
    strict_keys(object, &["lo", "hi"], field)?;
    let read = |name| {
        object
            .get(name)
            .ok_or_else(|| format!("{field}.{name} is required"))
            .and_then(|value| number(value, field))
    };
    DelayRange::new(read("lo")?, read("hi")?).map_err(|error| error.to_string())
}

/// Reject any object key not in `allowed`.
fn strict_keys(
    object: &serde_json::Map<String, Value>,
    allowed: &[&str],
    field: &str,
) -> Result<(), String> {
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("unknown {field} field '{key}'"));
        }
    }
    Ok(())
}

/// Map a profile builder `Result` to an operator-facing error string.
fn fail(
    result: Result<GestureProfilePatch, turbo_surf_render::GestureError>,
) -> Result<GestureProfilePatch, String> {
    result.map_err(|error| error.to_string())
}

// =========================================================================================
// gestures tool
// =========================================================================================

/// Resolve a `gestures` call into one ordered native input array under the layered
/// profile (library → Page → request → action). Pointer motion is planned by the
/// pure #541 planner; every action maps to the shared native mouse/keyboard/wait
/// primitives. Rejects before producing any step if a bound or a profile is invalid,
/// so a failed admission dispatches nothing.
pub(crate) fn gesture_steps(
    page_default: Option<&GestureProfilePatch>,
    args: &Value,
    viewport: [f64; 2],
) -> Result<Value, String> {
    let actions = args
        .get("actions")
        .and_then(Value::as_array)
        .ok_or("gestures requires an 'actions' array")?;
    if actions.is_empty() {
        return Err("gestures 'actions' must not be empty".into());
    }
    if actions.len() > MAX_GESTURE_ACTIONS {
        return Err(format!(
            "gestures accepts at most {MAX_GESTURE_ACTIONS} actions per call"
        ));
    }
    let request = match args.get("profile") {
        Some(profile) => Some(parse_patch(profile)?),
        None => None,
    };
    let seed = optional_u64(args, "seed")?.unwrap_or(0);
    let mut cursor = parse_cursor(args, viewport)?;
    let mut delays = SplitMix64::new(seed ^ 0x6765_7374_7572_6573);
    let mut steps: Vec<Value> = Vec::new();
    for (index, action) in actions.iter().enumerate() {
        let profile = resolve_action_profile(page_default, request.as_ref(), action)?;
        build_action(
            action,
            &profile,
            viewport,
            seed.wrapping_add(index as u64),
            &mut cursor,
            &mut delays,
            &mut steps,
        )?;
        if steps.len() > MAX_GESTURE_STEPS {
            return Err(format!(
                "gestures expands beyond {MAX_GESTURE_STEPS} native input steps; shorten the \
                 motion, raise the cadence or use the direct profile"
            ));
        }
    }
    Ok(Value::Array(steps))
}

/// Resolve the profile for one action: `[Page, request, action]` over the library
/// baseline. A missing layer is skipped.
fn resolve_action_profile(
    page_default: Option<&GestureProfilePatch>,
    request: Option<&GestureProfilePatch>,
    action: &Value,
) -> Result<ResolvedProfile, String> {
    let mut layers: Vec<GestureProfilePatch> = Vec::new();
    if let Some(page) = page_default {
        layers.push(*page);
    }
    if let Some(request) = request {
        layers.push(*request);
    }
    if let Some(profile) = action.get("profile") {
        layers.push(parse_patch(profile)?);
    }
    resolve_profile(&layers).map_err(|error| error.to_string())
}

/// The starting logical cursor for planning, defaulting to the viewport center.
fn parse_cursor(args: &Value, viewport: [f64; 2]) -> Result<[f64; 2], String> {
    match args.get("cursor") {
        None => Ok([viewport[0] / 2.0, viewport[1] / 2.0]),
        Some(cursor) => {
            let object = cursor.as_object().ok_or("cursor must be a {x,y} object")?;
            strict_keys(object, &["x", "y"], "cursor")?;
            let point = [
                number(object.get("x").ok_or("cursor.x is required")?, "cursor.x")?,
                number(object.get("y").ok_or("cursor.y is required")?, "cursor.y")?,
            ];
            Ok(point)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_action(
    action: &Value,
    profile: &ResolvedProfile,
    viewport: [f64; 2],
    seed: u64,
    cursor: &mut [f64; 2],
    delays: &mut SplitMix64,
    steps: &mut Vec<Value>,
) -> Result<(), String> {
    match require_str(action, "action")? {
        "move_to" => motion(action, profile, viewport, seed, cursor, delays, steps, None),
        "hover" => motion(action, profile, viewport, seed, cursor, delays, steps, None),
        "click" => click(action, profile, viewport, seed, cursor, delays, steps),
        "pointer_drag" => pointer_drag(action, profile, viewport, seed, cursor, delays, steps),
        "wheel" => wheel(action, steps),
        "focus" => {
            steps.push(json!({ "focus": require_str(action, "selector")? }));
            Ok(())
        }
        "wait" => {
            steps.push(json!({ "wait": require_delay(action, "ms")? }));
            Ok(())
        }
        "type" => {
            steps.push(json!({ "keyboard": gesture_type_command(action, profile, delays)? }));
            Ok(())
        }
        "key_down" | "key_up" => {
            let op = &require_str(action, "action")?[4..];
            steps.push(json!({ "keyboard": key_edge_command(op, action)? }));
            Ok(())
        }
        "press" => {
            steps.push(json!({ "keyboard": key_press_command(action)? }));
            Ok(())
        }
        other => Err(format!("unknown gesture action '{other}'")),
    }
}

/// Plan a pointer move to `(x,y)` (or to an explicit `destination`) and append the
/// per-sample native moves and inter-sample waits. Updates the logical cursor to the
/// exact planned endpoint.
#[allow(clippy::too_many_arguments)]
fn motion(
    action: &Value,
    profile: &ResolvedProfile,
    viewport: [f64; 2],
    seed: u64,
    cursor: &mut [f64; 2],
    delays: &mut SplitMix64,
    steps: &mut Vec<Value>,
    destination: Option<[f64; 2]>,
) -> Result<(), String> {
    let end = match destination {
        Some(end) => end,
        None => endpoint(action)?,
    };
    let reaction = sample_delay(profile.reaction, delays);
    if reaction > 0 {
        steps.push(json!({ "wait": reaction }));
    }
    let plan =
        plan_move(*cursor, end, viewport, profile, seed).map_err(|error| error.to_string())?;
    append_plan(&plan, steps);
    *cursor = plan.endpoint;
    Ok(())
}

/// Append a planned move's samples as native single-step mouse moves separated by
/// their inter-sample waits.
fn append_plan(plan: &GesturePlan, steps: &mut Vec<Value>) {
    let mut previous = 0.0;
    for sample in &plan.samples {
        let wait = (sample.t_ms - previous).round() as i64;
        if wait > 0 {
            steps.push(json!({ "wait": wait }));
        }
        previous = sample.t_ms;
        steps.push(json!({
            "mouse": { "kind": "move", "x": sample.position[0], "y": sample.position[1], "steps": 1 }
        }));
    }
}

/// A `click`: optionally plan an approach to `(x,y)` first, then a native click at the
/// logical cursor with a profile-sampled press hold.
#[allow(clippy::too_many_arguments)]
fn click(
    action: &Value,
    profile: &ResolvedProfile,
    viewport: [f64; 2],
    seed: u64,
    cursor: &mut [f64; 2],
    delays: &mut SplitMix64,
    steps: &mut Vec<Value>,
) -> Result<(), String> {
    if action.get("x").is_some() || action.get("y").is_some() {
        motion(action, profile, viewport, seed, cursor, delays, steps, None)?;
    }
    let hold = sample_delay(profile.click_hold, delays);
    let mut command = json!({
        "kind": "click",
        "x": cursor[0],
        "y": cursor[1],
        "steps": 1,
        "click_count": optional_count(action)?,
        "delay_ms": hold,
    });
    if let Some(button) = optional_str(action, "button")? {
        command
            .as_object_mut()
            .expect("object")
            .insert("button".into(), json!(parse_button(button)?));
    }
    steps.push(json!({ "mouse": command }));
    Ok(())
}

/// A held-pointer drag: press at the current cursor, plan a move to `(x,y)`, release.
#[allow(clippy::too_many_arguments)]
fn pointer_drag(
    action: &Value,
    profile: &ResolvedProfile,
    viewport: [f64; 2],
    seed: u64,
    cursor: &mut [f64; 2],
    delays: &mut SplitMix64,
    steps: &mut Vec<Value>,
) -> Result<(), String> {
    steps.push(json!({ "mouse": { "kind": "down" } }));
    motion(
        action,
        profile,
        viewport,
        seed,
        cursor,
        delays,
        steps,
        Some(endpoint(action)?),
    )?;
    steps.push(json!({ "mouse": { "kind": "up" } }));
    Ok(())
}

fn wheel(action: &Value, steps: &mut Vec<Value>) -> Result<(), String> {
    let delta_x = number(
        action.get("delta_x").ok_or("wheel requires delta_x")?,
        "delta_x",
    )?;
    let delta_y = number(
        action.get("delta_y").ok_or("wheel requires delta_y")?,
        "delta_y",
    )?;
    steps.push(json!({ "mouse": { "kind": "wheel", "delta_x": delta_x, "delta_y": delta_y } }));
    Ok(())
}

/// A gesture `type`: profile `inter_key` seeds the default interval when the action
/// omits one; the admitted character set is enforced by the render keyboard layer.
fn gesture_type_command(
    action: &Value,
    profile: &ResolvedProfile,
    delays: &mut SplitMix64,
) -> Result<Value, String> {
    let interval = match optional_delay(action, "interval_ms")? {
        Some(interval) => interval,
        None => sample_delay(profile.inter_key, delays),
    };
    Ok(json!({
        "op": "type",
        "text": require_str(action, "text")?,
        "hold_ms": optional_delay(action, "hold_ms")?.unwrap_or(0),
        "interval_ms": interval,
    }))
}

fn endpoint(action: &Value) -> Result<[f64; 2], String> {
    Ok([
        number(
            action.get("x").ok_or("action requires an 'x' coordinate")?,
            "x",
        )?,
        number(
            action.get("y").ok_or("action requires a 'y' coordinate")?,
            "y",
        )?,
    ])
}

fn parse_button(button: &str) -> Result<&'static str, String> {
    match button {
        "left" => Ok("left"),
        "middle" => Ok("middle"),
        "right" => Ok("right"),
        other => Err(format!("button must be left, middle or right, not {other}")),
    }
}

/// Sample an inclusive delay band to an integer millisecond, deterministically.
fn sample_delay(range: DelayRange, rng: &mut SplitMix64) -> u64 {
    if range.hi <= 0.0 {
        return 0;
    }
    rng.next_range(range.lo, range.hi).round().max(0.0) as u64
}

// =========================================================================================
// shared argument helpers
// =========================================================================================

fn require_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string argument '{key}'"))
}

fn optional_str<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_str()
            .map(Some)
            .ok_or_else(|| format!("'{key}' must be a string")),
    }
}

fn optional_bool(args: &Value, key: &str) -> Result<Option<bool>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_bool()
            .map(Some)
            .ok_or_else(|| format!("'{key}' must be a boolean")),
    }
}

fn optional_location(args: &Value) -> Result<Option<u32>, String> {
    match args.get("location") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => {
            let location = value
                .as_u64()
                .filter(|location| *location <= 2)
                .ok_or("location must be 0, 1 or 2")?;
            Ok(Some(location as u32))
        }
    }
}

fn optional_count(action: &Value) -> Result<u32, String> {
    match action.get("click_count") {
        None | Some(Value::Null) => Ok(1),
        Some(value) => value
            .as_u64()
            .filter(|count| (1..=3).contains(count))
            .map(|count| count as u32)
            .ok_or_else(|| "click_count must be 1, 2 or 3".into()),
    }
}

fn optional_delay(args: &Value, key: &str) -> Result<Option<u64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => {
            let delay = value
                .as_u64()
                .filter(|delay| *delay <= MAX_DELAY_MS)
                .ok_or_else(|| format!("'{key}' must be an integer from 0 to {MAX_DELAY_MS}"))?;
            Ok(Some(delay))
        }
    }
}

fn require_delay(args: &Value, key: &str) -> Result<u64, String> {
    optional_delay(args, key)?.ok_or_else(|| format!("missing integer argument '{key}'"))
}

fn optional_u64(args: &Value, key: &str) -> Result<Option<u64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("'{key}' must be an unsigned integer")),
    }
}

fn number(value: &Value, field: &str) -> Result<f64, String> {
    // serde_json never parses a non-finite number, so a decoded `Value::Number` is
    // always finite; the profile builders re-check finiteness where it matters.
    value
        .as_f64()
        .ok_or_else(|| format!("{field} must be a number"))
}

fn integer(value: &Value, field: &str) -> Result<u32, String> {
    value
        .as_u64()
        .filter(|value| *value <= u32::MAX as u64)
        .map(|value| value as u32)
        .ok_or_else(|| format!("{field} must be an unsigned 32-bit integer"))
}

// =========================================================================================
// tools/list schemas
// =========================================================================================

/// Append the strict `keyboard`, `gestures` and `input_profile` tool schemas.
pub(super) fn schemas(list: &mut Vec<Value>) {
    list.push(keyboard_schema());
    list.push(gestures_schema());
    list.push(input_profile_schema());
}

/// The shared retained owner-address properties every tool here accepts.
fn address_props() -> Value {
    json!({
        "session_name": {"type": "string", "minLength": 1, "maxLength": 128},
        "target": {"type": "string"},
        "frame": {"type": "string"},
        "document_generation": {"type": "integer", "minimum": 1},
        "timeout_ms": {"type": "integer", "minimum": 1, "maximum": MAX_COMMAND_MS}
    })
}

fn with_address(mut extra: Value) -> Value {
    let map = extra.as_object_mut().expect("schema object");
    for (key, value) in address_props().as_object().expect("address").clone() {
        map.insert(key, value);
    }
    extra
}

fn keyboard_schema() -> Value {
    let properties = with_address(json!({
        "action": {"type": "string", "enum": ["down", "up", "press", "type", "insert_text"]},
        "code": {"type": "string", "description": "Physical US-QWERTY code, e.g. KeyA, Digit1, Enter, ShiftLeft."},
        "key": {"type": "string", "description": "Optional key-value assertion checked against the layout."},
        "location": {"type": "integer", "minimum": 0, "maximum": 2, "description": "Optional side assertion: 0 standard, 1 left, 2 right."},
        "repeat": {"type": "boolean", "description": "down only: assert the code is (true) or is not (false) already held."},
        "modifiers": {"type": "array", "items": {"type": "string", "enum": ["Shift", "Control", "Alt", "Meta", "ShiftLeft", "ShiftRight", "ControlLeft", "ControlRight", "AltLeft", "AltRight", "MetaLeft", "MetaRight"]}, "description": "press only: a unique modifier chord held for the main key."},
        "hold_ms": {"type": "integer", "minimum": 0, "maximum": 10000, "description": "press/type: down-anchored hold per key in milliseconds."},
        "interval_ms": {"type": "integer", "minimum": 0, "maximum": 10000, "description": "type only: keyup→next keydown gap in milliseconds."},
        "text": {"type": "string", "description": "type/insert_text: admitted US-QWERTY text. Never logged in any receipt or error."}
    }));
    json!({
        "name": "keyboard",
        "description": "Drive the single native keyboard on the focused owning document of a retained Page: \
            one raw key event per call. action 'down'/'up' require 'code'; 'press' requires 'code' and \
            accepts a modifier chord; 'type' requires 'text'. insert_text is rejected as an explicit \
            unsupported capability (no guest-script fallback). Modifier and focus state persist across \
            calls and across the mouse/gesture tools. Returns a live document snapshot \
            {target,frame,document_generation,url,html,network,targets}; key text is never echoed.",
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": ["action"],
            "additionalProperties": false,
            "allOf": [
                {"if": {"properties": {"action": {"enum": ["down", "up", "press"]}}}, "then": {"required": ["code"]}},
                {"if": {"properties": {"action": {"enum": ["type", "insert_text"]}}}, "then": {"required": ["text"]}}
            ]
        }
    })
}

fn gestures_schema() -> Value {
    let properties = with_address(json!({
        "actions": {
            "type": "array",
            "minItems": 1,
            "maxItems": MAX_GESTURE_ACTIONS,
            "description": "Ordered mixed batch, serialized as one native input run. Each item is tagged by 'action'.",
            "items": {
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["move_to", "click", "hover", "pointer_drag", "wheel", "focus", "type", "key_down", "key_up", "press", "wait"]},
                    "x": {"type": "number"},
                    "y": {"type": "number"},
                    "button": {"type": "string", "enum": ["left", "middle", "right"]},
                    "click_count": {"type": "integer", "minimum": 1, "maximum": 3},
                    "delta_x": {"type": "number"},
                    "delta_y": {"type": "number"},
                    "selector": {"type": "string"},
                    "text": {"type": "string", "description": "Never logged in any receipt or error."},
                    "code": {"type": "string"},
                    "key": {"type": "string"},
                    "location": {"type": "integer", "minimum": 0, "maximum": 2},
                    "modifiers": {"type": "array", "items": {"type": "string"}},
                    "hold_ms": {"type": "integer", "minimum": 0, "maximum": 10000},
                    "interval_ms": {"type": "integer", "minimum": 0, "maximum": 10000},
                    "ms": {"type": "integer", "minimum": 0, "maximum": 10000},
                    "profile": {"type": "object", "description": "Per-action profile override, highest precedence."}
                },
                "required": ["action"],
                "additionalProperties": false
            }
        },
        "profile": {"type": "object", "description": "Request-level profile override applied under each action override."},
        "seed": {"type": "integer", "minimum": 0, "description": "Deterministic PRNG seed for planned motion and sampled timing."},
        "cursor": {
            "type": "object",
            "description": "Starting logical cursor in Page CSS pixels; defaults to the viewport center.",
            "properties": {"x": {"type": "number"}, "y": {"type": "number"}},
            "required": ["x", "y"],
            "additionalProperties": false
        }
    }));
    json!({
        "name": "gestures",
        "description": "Run a bounded, ordered mixed human batch on a retained Page: move_to/click/hover/\
            pointer_drag/wheel/focus/type/key_down/key_up/press/wait. Pointer motion is planned by the \
            native gesture planner under the resolved profile (library human-v1 → Page default → request \
            → per-action); 'direct' mode is instantaneous and robotic. Every action delegates to the same \
            native mouse/keyboard device as the keyboard and mouse tools; the batch is serialized against \
            the owner, bootstraps once and never replays an accepted navigation. The whole batch expands to \
            at most 256 native input steps. Returns the post-batch live document snapshot; no key text is \
            echoed.",
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": ["actions"],
            "additionalProperties": false
        }
    })
}

fn input_profile_schema() -> Value {
    let properties = with_address(json!({
        "operation": {"type": "string", "enum": ["get", "set", "reset"], "default": "get"},
        "profile": {
            "type": "object",
            "description": "Gesture profile patch (set only). Any subset of the human-likeness knobs; the \
                complete merged profile is validated before commit.",
            "properties": {
                "mode": {"type": "string", "enum": ["human-v1", "direct"]},
                "path": {"type": "string", "enum": ["linear", "curved"]},
                "curvature": {"type": "number"},
                "velocity": {"type": "string", "enum": ["linear", "eased", "logarithmic"]},
                "ease": {"type": "object"},
                "motion_budget": {"type": "object"},
                "temporal_factor": {},
                "cadence_ms": {"type": "number"},
                "max_samples": {"type": "integer"},
                "jitter_amplitude": {"type": "number"},
                "correlation_length": {"type": "integer"},
                "overshoot_px": {"type": "number"},
                "max_speed": {"type": "number"},
                "max_accel": {"type": "number"},
                "distribution": {"type": "string", "enum": ["uniform"]},
                "reaction": {},
                "pre_pause": {},
                "post_pause": {},
                "click_hold": {},
                "inter_click": {},
                "inter_key": {}
            },
            "additionalProperties": false
        }
    }));
    json!({
        "name": "input_profile",
        "description": "Atomically get, set or reset the session-default gesture profile used by the \
            gestures tool (the Page precedence layer). set validates the complete resolved profile before \
            commit and rejects any contradiction without mutating the stored default. Returns \
            {version,has_session_default,profile} with the resolved numeric knobs only; it carries no keys \
            or text.",
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": [],
            "additionalProperties": false
        }
    })
}

#[cfg(test)]
#[path = "retained_keyboard_tests.rs"]
mod tests;
