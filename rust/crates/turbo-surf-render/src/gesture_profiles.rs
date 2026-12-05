//! Pure gesture-profile resolution and validation (issue #541, milestone M1).
//!
//! This module is the deterministic planning layer only: it owns the human-likeness
//! knobs an agent sets to make pointer motion look human rather than robotic, the
//! precedence merge across the library → Page → request → action layers, and honest
//! typed rejection of out-of-range or contradictory input *before* any value is
//! committed. It performs no input dispatch, holds no device state and never reads
//! guest randomness; the timed executor that consumes a [`ResolvedProfile`] arrives
//! in a later milestone (M3). The seeded PRNG and the path/velocity/noise planner
//! live beside this in [`crate::gesture_plan`].
//!
//! The frozen v1 model (`human-v1` / `direct`) and the admitted value ranges follow
//! the "Profile and motion contract" of `docs/plans/v0.8.8-keyboard-gestures.md`.

/// Published profile-model version. Resolved receipts and docs quote this so a plan
/// is reproducible against the exact model it was resolved under.
pub const GESTURE_PROFILE_VERSION: u32 = 1;

/// Typed rejection reason. Every validation failure maps to one of these; none is
/// ever silently clamped. `field` carries the offending knob for operator-facing
/// errors without leaking any guest content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GestureError {
    /// A scalar knob fell outside its admitted inclusive range.
    OutOfRange(&'static str),
    /// A numeric knob was NaN or infinite where a finite value is required.
    NotFinite(&'static str),
    /// A range's low bound exceeded its high bound.
    DisorderedRange(&'static str),
    /// Velocity attack/cruise/decay fractions did not sum to 1.
    EaseFractionsSum,
    /// A motion speed range was non-positive or disordered.
    SpeedRange,
    /// Temporal-duration variation was requested while an exact duration is selected.
    DurationFactorConflict,
    /// A distribution name other than the admitted `uniform` was supplied.
    UnknownDistribution,
    /// A requested destination or planned path sample left the Page viewport.
    OutsideViewport,
    /// The move needs more samples than the configured per-move ceiling allows.
    SampleBudgetExceeded,
    /// The whole request's generated dispatch count exceeded its hard cap.
    DispatchBudgetExceeded,
    /// The final noisy curve could not be certified within the speed/acceleration
    /// envelope.
    DerivativeBoundExceeded,
    /// A configured speed range leaves no temporal factor that preserves it.
    TemporalInfeasible,
    /// Overshoot correction would leave the viewport or miss the exact target.
    OvershootCorridor,
}

impl std::fmt::Display for GestureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OutOfRange(field) => write!(f, "{field} is outside its admitted range"),
            Self::NotFinite(field) => write!(f, "{field} must be a finite number"),
            Self::DisorderedRange(field) => write!(f, "{field} low bound exceeds high bound"),
            Self::EaseFractionsSum => f.write_str("velocity ease fractions must sum to 1"),
            Self::SpeedRange => f.write_str("motion speed range must be positive and ordered"),
            Self::DurationFactorConflict => {
                f.write_str("temporal-duration variation conflicts with an exact duration")
            }
            Self::UnknownDistribution => f.write_str("only the uniform distribution is admitted"),
            Self::OutsideViewport => f.write_str("point or path leaves the Page viewport"),
            Self::SampleBudgetExceeded => f.write_str("move exceeds its sample ceiling"),
            Self::DispatchBudgetExceeded => f.write_str("request exceeds its dispatch ceiling"),
            Self::DerivativeBoundExceeded => {
                f.write_str("curve exceeds the speed or acceleration bound")
            }
            Self::TemporalInfeasible => {
                f.write_str("no temporal factor preserves the configured speed range")
            }
            Self::OvershootCorridor => {
                f.write_str("overshoot correction leaves the target corridor")
            }
        }
    }
}

impl std::error::Error for GestureError {}

/// The two frozen named modes. Selecting a mode at a layer resets the whole baseline
/// to that mode before the layer's other leaves apply, so earlier custom leaves never
/// bleed through a later switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GestureMode {
    /// The default: curved, eased, jittered, human-timed motion.
    HumanV1,
    /// Robotic: linear path, zero amplitudes, instantaneous (duration 0), no delays.
    Direct,
}

/// Spatial path family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathShape {
    Linear,
    Curved,
}

/// Velocity (time → arc-length progress) family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VelocityShape {
    Linear,
    Eased,
    Logarithmic,
}

/// Only the uniform distribution is admitted in v1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Distribution {
    Uniform,
}

impl Distribution {
    /// Resolve a wire distribution name; anything but `uniform` rejects.
    pub fn from_name(name: &str) -> Result<Self, GestureError> {
        match name {
            "uniform" => Ok(Self::Uniform),
            _ => Err(GestureError::UnknownDistribution),
        }
    }
}

/// Tagged motion budget: either an exact duration OR a final-average-speed range.
/// Replace-as-unit across layers (never field-merged).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MotionBudget {
    /// Exact move duration in milliseconds (0–10000). Duration 0 is instantaneous.
    Duration { ms: f64 },
    /// Inclusive final average speed range in CSS px/ms (both positive, ordered).
    Speed { min: f64, max: f64 },
}

impl MotionBudget {
    /// Build an exact duration, rejecting non-finite or out-of-range values.
    pub fn duration(ms: f64) -> Result<Self, GestureError> {
        check_range("motion_budget.duration", ms, 0.0, 10_000.0)?;
        Ok(Self::Duration { ms })
    }

    /// Build a final-average-speed range in CSS px/ms.
    pub fn speed(min: f64, max: f64) -> Result<Self, GestureError> {
        if !min.is_finite() || !max.is_finite() || min <= 0.0 || max < min {
            return Err(GestureError::SpeedRange);
        }
        Ok(Self::Speed { min, max })
    }

    fn is_duration(&self) -> bool {
        matches!(self, Self::Duration { .. })
    }
}

/// Temporal-duration variation. `Fixed` is exactly 1 (no variation); `Range` is a
/// uniform multiplier band. Replace-as-unit across layers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TemporalFactor {
    Fixed,
    Range { lo: f64, hi: f64 },
}

impl TemporalFactor {
    /// Build a variation band, rejecting non-finite, non-positive or disordered bands.
    pub fn range(lo: f64, hi: f64) -> Result<Self, GestureError> {
        if !lo.is_finite() || !hi.is_finite() {
            return Err(GestureError::NotFinite("temporal_factor"));
        }
        if lo <= 0.0 {
            return Err(GestureError::OutOfRange("temporal_factor"));
        }
        if hi < lo {
            return Err(GestureError::DisorderedRange("temporal_factor"));
        }
        Ok(Self::Range { lo, hi })
    }

    fn is_variation(&self) -> bool {
        matches!(self, Self::Range { .. })
    }
}

/// An inclusive millisecond delay band (0–10000). `fixed(v)` yields `lo == hi`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DelayRange {
    pub lo: f64,
    pub hi: f64,
}

impl DelayRange {
    pub fn fixed(ms: f64) -> Result<Self, GestureError> {
        Self::new(ms, ms)
    }

    pub fn new(lo: f64, hi: f64) -> Result<Self, GestureError> {
        check_range("delay", lo, 0.0, 10_000.0)?;
        check_range("delay", hi, 0.0, 10_000.0)?;
        if hi < lo {
            return Err(GestureError::DisorderedRange("delay"));
        }
        Ok(Self { lo, hi })
    }
}

/// Velocity attack/cruise/decay fractions: nonnegative and summing to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EaseFractions {
    pub attack: f64,
    pub cruise: f64,
    pub decay: f64,
}

impl EaseFractions {
    pub fn new(attack: f64, cruise: f64, decay: f64) -> Result<Self, GestureError> {
        for value in [attack, cruise, decay] {
            if !value.is_finite() {
                return Err(GestureError::NotFinite("ease_fractions"));
            }
            if value < 0.0 {
                return Err(GestureError::OutOfRange("ease_fractions"));
            }
        }
        if (attack + cruise + decay - 1.0).abs() > 1e-9 {
            return Err(GestureError::EaseFractionsSum);
        }
        Ok(Self {
            attack,
            cruise,
            decay,
        })
    }
}

/// A fully resolved, validated profile. Every knob is concrete; there are no
/// optional leaves left. This is the sole input the planner consumes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedProfile {
    pub path: PathShape,
    pub curvature: f64,
    pub velocity: VelocityShape,
    pub ease: EaseFractions,
    pub motion_budget: MotionBudget,
    pub temporal_factor: TemporalFactor,
    pub cadence_ms: f64,
    pub max_samples: u32,
    pub jitter_amplitude: f64,
    pub correlation_length: u32,
    pub overshoot_px: f64,
    pub max_speed: f64,
    pub max_accel: f64,
    pub distribution: Distribution,
    pub reaction: DelayRange,
    pub pre_pause: DelayRange,
    pub post_pause: DelayRange,
    pub click_hold: DelayRange,
    pub inter_click: DelayRange,
    pub inter_key: DelayRange,
}

impl ResolvedProfile {
    /// The frozen baseline for a named mode. These are the published v1 defaults.
    pub fn from_mode(mode: GestureMode) -> Self {
        match mode {
            GestureMode::HumanV1 => Self::human_v1(),
            GestureMode::Direct => Self::direct(),
        }
    }

    fn human_v1() -> Self {
        Self {
            path: PathShape::Curved,
            curvature: 0.12,
            velocity: VelocityShape::Eased,
            ease: EaseFractions {
                attack: 0.2,
                cruise: 0.6,
                decay: 0.2,
            },
            motion_budget: MotionBudget::Speed { min: 0.5, max: 1.2 },
            temporal_factor: TemporalFactor::Range { lo: 0.9, hi: 1.1 },
            cadence_ms: 16.0,
            max_samples: 1000,
            jitter_amplitude: 0.25,
            correlation_length: 4,
            overshoot_px: 0.0,
            max_speed: 8.0,
            max_accel: 1.0,
            distribution: Distribution::Uniform,
            reaction: DelayRange {
                lo: 80.0,
                hi: 180.0,
            },
            pre_pause: DelayRange { lo: 0.0, hi: 0.0 },
            post_pause: DelayRange { lo: 0.0, hi: 0.0 },
            click_hold: DelayRange {
                lo: 40.0,
                hi: 100.0,
            },
            inter_click: DelayRange {
                lo: 100.0,
                hi: 180.0,
            },
            inter_key: DelayRange { lo: 30.0, hi: 90.0 },
        }
    }

    fn direct() -> Self {
        let zero = DelayRange { lo: 0.0, hi: 0.0 };
        Self {
            path: PathShape::Linear,
            curvature: 0.0,
            velocity: VelocityShape::Linear,
            ease: EaseFractions {
                attack: 0.0,
                cruise: 1.0,
                decay: 0.0,
            },
            motion_budget: MotionBudget::Duration { ms: 0.0 },
            temporal_factor: TemporalFactor::Fixed,
            cadence_ms: 16.0,
            max_samples: 1000,
            jitter_amplitude: 0.0,
            correlation_length: 4,
            overshoot_px: 0.0,
            max_speed: 8.0,
            max_accel: 1.0,
            distribution: Distribution::Uniform,
            reaction: zero,
            pre_pause: zero,
            post_pause: zero,
            click_hold: zero,
            inter_click: zero,
            inter_key: zero,
        }
    }
}

/// One layer's override. Every leaf is optional; `mode` resets the baseline. Scalar
/// setters validate their own range at set time ("reject before mutation"); the
/// cross-field duration/factor contradiction is caught when layers are merged.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GestureProfilePatch {
    mode: Option<GestureMode>,
    path: Option<PathShape>,
    curvature: Option<f64>,
    velocity: Option<VelocityShape>,
    ease: Option<EaseFractions>,
    motion_budget: Option<MotionBudget>,
    temporal_factor: Option<TemporalFactor>,
    cadence_ms: Option<f64>,
    max_samples: Option<u32>,
    jitter_amplitude: Option<f64>,
    correlation_length: Option<u32>,
    overshoot_px: Option<f64>,
    max_speed: Option<f64>,
    max_accel: Option<f64>,
    distribution: Option<Distribution>,
    reaction: Option<DelayRange>,
    pre_pause: Option<DelayRange>,
    post_pause: Option<DelayRange>,
    click_hold: Option<DelayRange>,
    inter_click: Option<DelayRange>,
    inter_key: Option<DelayRange>,
}

impl GestureProfilePatch {
    /// An empty override (the identity layer).
    pub fn new() -> Self {
        Self::default()
    }

    /// Select a named mode for this layer, resetting the baseline before later leaves.
    pub fn with_mode(mut self, mode: GestureMode) -> Self {
        self.mode = Some(mode);
        self
    }

    pub fn with_path(mut self, path: PathShape) -> Self {
        self.path = Some(path);
        self
    }

    pub fn with_curvature(mut self, curvature: f64) -> Result<Self, GestureError> {
        check_range("curvature", curvature, 0.0, 0.35)?;
        self.curvature = Some(curvature);
        Ok(self)
    }

    pub fn with_velocity(mut self, velocity: VelocityShape) -> Self {
        self.velocity = Some(velocity);
        self
    }

    pub fn with_ease(mut self, ease: EaseFractions) -> Self {
        self.ease = Some(ease);
        self
    }

    pub fn with_motion_budget(mut self, budget: MotionBudget) -> Self {
        self.motion_budget = Some(budget);
        self
    }

    pub fn with_temporal_factor(mut self, factor: TemporalFactor) -> Self {
        self.temporal_factor = Some(factor);
        self
    }

    pub fn with_cadence_ms(mut self, cadence_ms: f64) -> Result<Self, GestureError> {
        check_range("cadence_ms", cadence_ms, 1.0, 1000.0)?;
        self.cadence_ms = Some(cadence_ms);
        Ok(self)
    }

    pub fn with_max_samples(mut self, max_samples: u32) -> Result<Self, GestureError> {
        if !(1..=1000).contains(&max_samples) {
            return Err(GestureError::OutOfRange("max_samples"));
        }
        self.max_samples = Some(max_samples);
        Ok(self)
    }

    pub fn with_jitter_amplitude(mut self, amplitude: f64) -> Result<Self, GestureError> {
        check_range("jitter_amplitude", amplitude, 0.0, 0.75)?;
        self.jitter_amplitude = Some(amplitude);
        Ok(self)
    }

    pub fn with_correlation_length(mut self, length: u32) -> Result<Self, GestureError> {
        if !(2..=32).contains(&length) {
            return Err(GestureError::OutOfRange("correlation_length"));
        }
        self.correlation_length = Some(length);
        Ok(self)
    }

    pub fn with_overshoot_px(mut self, overshoot: f64) -> Result<Self, GestureError> {
        check_range("overshoot_px", overshoot, 0.0, 10.0)?;
        self.overshoot_px = Some(overshoot);
        Ok(self)
    }

    pub fn with_max_speed(mut self, max_speed: f64) -> Result<Self, GestureError> {
        self.max_speed = Some(positive_finite("max_speed", max_speed)?);
        Ok(self)
    }

    pub fn with_max_accel(mut self, max_accel: f64) -> Result<Self, GestureError> {
        self.max_accel = Some(positive_finite("max_accel", max_accel)?);
        Ok(self)
    }

    pub fn with_distribution(mut self, distribution: Distribution) -> Self {
        self.distribution = Some(distribution);
        self
    }

    pub fn with_reaction(mut self, reaction: DelayRange) -> Self {
        self.reaction = Some(reaction);
        self
    }

    pub fn with_pre_pause(mut self, pre_pause: DelayRange) -> Self {
        self.pre_pause = Some(pre_pause);
        self
    }

    pub fn with_post_pause(mut self, post_pause: DelayRange) -> Self {
        self.post_pause = Some(post_pause);
        self
    }

    pub fn with_click_hold(mut self, hold: DelayRange) -> Self {
        self.click_hold = Some(hold);
        self
    }

    pub fn with_inter_click(mut self, gap: DelayRange) -> Self {
        self.inter_click = Some(gap);
        self
    }

    pub fn with_inter_key(mut self, interval: DelayRange) -> Self {
        self.inter_key = Some(interval);
        self
    }

    /// Apply this layer to an accumulating profile. Scalars merge; the tagged
    /// budget/factor replace as units and enforce the duration/variation contract.
    fn apply(&self, state: &mut ResolvedProfile) -> Result<(), GestureError> {
        if let Some(mode) = self.mode {
            *state = ResolvedProfile::from_mode(mode);
        }
        apply_scalars(self, state);
        apply_budget_and_factor(self, state)
    }
}

fn apply_scalars(patch: &GestureProfilePatch, state: &mut ResolvedProfile) {
    apply_shape(patch, state);
    apply_sampling(patch, state);
    apply_delays(patch, state);
}

fn apply_shape(patch: &GestureProfilePatch, state: &mut ResolvedProfile) {
    if let Some(path) = patch.path {
        state.path = path;
    }
    if let Some(curvature) = patch.curvature {
        state.curvature = curvature;
    }
    if let Some(velocity) = patch.velocity {
        state.velocity = velocity;
    }
    if let Some(ease) = patch.ease {
        state.ease = ease;
    }
}

fn apply_sampling(patch: &GestureProfilePatch, state: &mut ResolvedProfile) {
    if let Some(cadence) = patch.cadence_ms {
        state.cadence_ms = cadence;
    }
    if let Some(max_samples) = patch.max_samples {
        state.max_samples = max_samples;
    }
    if let Some(jitter) = patch.jitter_amplitude {
        state.jitter_amplitude = jitter;
    }
    if let Some(length) = patch.correlation_length {
        state.correlation_length = length;
    }
    if let Some(overshoot) = patch.overshoot_px {
        state.overshoot_px = overshoot;
    }
    if let Some(max_speed) = patch.max_speed {
        state.max_speed = max_speed;
    }
    if let Some(max_accel) = patch.max_accel {
        state.max_accel = max_accel;
    }
    if let Some(distribution) = patch.distribution {
        state.distribution = distribution;
    }
}

fn apply_delays(patch: &GestureProfilePatch, state: &mut ResolvedProfile) {
    if let Some(reaction) = patch.reaction {
        state.reaction = reaction;
    }
    if let Some(pre) = patch.pre_pause {
        state.pre_pause = pre;
    }
    if let Some(post) = patch.post_pause {
        state.post_pause = post;
    }
    if let Some(hold) = patch.click_hold {
        state.click_hold = hold;
    }
    if let Some(gap) = patch.inter_click {
        state.inter_click = gap;
    }
    if let Some(interval) = patch.inter_key {
        state.inter_key = interval;
    }
}

/// The tagged-unit budget/factor rules: selecting an exact duration drops any
/// inherited speed and resets the factor to fixed 1; requesting non-1 variation
/// while a duration is in force (this layer or inherited) is a contradiction.
fn apply_budget_and_factor(
    patch: &GestureProfilePatch,
    state: &mut ResolvedProfile,
) -> Result<(), GestureError> {
    if let Some(budget) = patch.motion_budget {
        state.motion_budget = budget;
        if budget.is_duration() {
            state.temporal_factor = TemporalFactor::Fixed;
        }
    }
    if let Some(factor) = patch.temporal_factor {
        if factor.is_variation() && state.motion_budget.is_duration() {
            return Err(GestureError::DurationFactorConflict);
        }
        state.temporal_factor = factor;
    }
    Ok(())
}

/// Resolve the layered overrides into one validated profile. Layers apply in
/// precedence order (pass them library → Page → request → action); the baseline is
/// `human-v1` unless the first layer selects a mode. Any contradiction rejects
/// before a caller can act on a half-merged profile.
pub fn resolve_profile(layers: &[GestureProfilePatch]) -> Result<ResolvedProfile, GestureError> {
    let mut state = ResolvedProfile::from_mode(GestureMode::HumanV1);
    for layer in layers {
        layer.apply(&mut state)?;
    }
    Ok(state)
}

fn check_range(field: &'static str, value: f64, lo: f64, hi: f64) -> Result<(), GestureError> {
    if !value.is_finite() {
        return Err(GestureError::NotFinite(field));
    }
    if value < lo || value > hi {
        return Err(GestureError::OutOfRange(field));
    }
    Ok(())
}

fn positive_finite(field: &'static str, value: f64) -> Result<f64, GestureError> {
    if !value.is_finite() {
        return Err(GestureError::NotFinite(field));
    }
    if value <= 0.0 {
        return Err(GestureError::OutOfRange(field));
    }
    Ok(value)
}

#[cfg(test)]
#[path = "gesture_profiles_tests.rs"]
mod tests;
