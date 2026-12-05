//! Pure seeded gesture planner (issue #541, milestone M1).
//!
//! Given a start and destination in Page viewport CSS points, the host viewport, a
//! [`ResolvedProfile`](crate::gesture_profiles::ResolvedProfile) and an explicit
//! request seed, this produces a deterministic list of timed pointer samples with
//! monotonic relative deadlines and an exactly placed endpoint. It is pure: it emits
//! a plan, dispatches nothing, and never touches guest randomness. Spatial curve and
//! velocity progress are separate functions; jitter is correlated and tapers to zero
//! at both endpoints; overshoot is a single opt-in correction that finishes exactly
//! on target. Every bound (viewport containment, per-move sample ceiling, whole-
//! request dispatch cap, final speed/acceleration envelope) is certified before the
//! plan is returned, and a bound that cannot be met rejects rather than silently
//! clamping or resampling.
//!
//! The derivative certification is a conservative sampled check over the final
//! piecewise curve/time envelope, not a wall-time measurement; the timed executor
//! that observes real scheduler timing arrives in a later milestone (M3).

use crate::gesture_profiles::{
    GestureError, MotionBudget, PathShape, ResolvedProfile, TemporalFactor, VelocityShape,
};

/// Published seeded-PRNG version. A plan quotes this so it is reproducible against
/// the exact stream model it was generated under.
pub const GESTURE_PRNG_VERSION: u32 = 1;

/// Hard per-move sample ceiling, independent of the configured `max_samples`.
const MAX_SAMPLES_PER_MOVE: usize = 1000;

/// Hard whole-request generated-dispatch ceiling.
const MAX_DISPATCH_PER_REQUEST: u32 = 4096;

/// Deterministic SplitMix64 stream. Never reads system or guest entropy.
#[derive(Clone, Debug)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.state;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^= value >> 31;
        value
    }

    /// A value in `[0, 1)`.
    pub fn next_unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / ((1u64 << 53) as f64)
    }

    /// A value uniformly in `[lo, hi]` (collapses to `lo` when `lo == hi`).
    pub fn next_range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.next_unit()
    }
}

/// The three independent entropy streams a plan draws from, all derived from one
/// request seed so a single seed reproduces the whole plan.
#[derive(Clone, Debug)]
pub struct GestureEntropy {
    pub path: SplitMix64,
    pub temporal: SplitMix64,
    pub jitter: SplitMix64,
}

impl GestureEntropy {
    pub fn new(seed: u64) -> Self {
        Self {
            path: SplitMix64::new(seed ^ 0x5041_5448_5f31_0001),
            temporal: SplitMix64::new(seed ^ 0x5445_4d50_5f31_0002),
            jitter: SplitMix64::new(seed ^ 0x4a49_5454_5f31_0003),
        }
    }
}

/// One planned pointer sample: a position in Page CSS points and its monotonic
/// relative deadline in milliseconds from the start of the move.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GestureSample {
    pub position: [f64; 2],
    pub t_ms: f64,
}

/// A fully planned move.
#[derive(Clone, Debug, PartialEq)]
pub struct GesturePlan {
    /// Motion samples after the start point; empty for a zero-distance move. The
    /// final sample's position is exactly the endpoint.
    pub samples: Vec<GestureSample>,
    /// The exact final cursor position (equals the start for a zero-distance move).
    pub endpoint: [f64; 2],
    /// The move's planned total duration in milliseconds.
    pub duration_ms: f64,
    pub prng_version: u32,
    pub seed: u64,
    /// Generated dispatch opportunities for this move (its sample count).
    pub dispatch_count: u32,
}

/// Plan one move. Rejects before producing a plan if any input or certified bound is
/// violated.
pub fn plan_move(
    start: [f64; 2],
    end: [f64; 2],
    viewport: [f64; 2],
    profile: &ResolvedProfile,
    seed: u64,
) -> Result<GesturePlan, GestureError> {
    ensure_viewport(viewport)?;
    ensure_in_viewport(start, viewport)?;
    ensure_in_viewport(end, viewport)?;

    let distance = (end[0] - start[0]).hypot(end[1] - start[1]);
    let mut entropy = GestureEntropy::new(seed);

    if distance == 0.0 {
        return Ok(empty_plan(end, seed));
    }

    let duration = resolve_duration(profile, distance, &mut entropy)?;
    if duration == 0.0 {
        return Ok(instantaneous_plan(end, seed));
    }

    let samples = build_motion_samples(start, end, viewport, profile, duration, &mut entropy)?;
    certify_derivatives(start, &samples, profile)?;

    let dispatch_count = samples.len() as u32;
    Ok(GesturePlan {
        samples,
        endpoint: end,
        duration_ms: duration,
        prng_version: GESTURE_PRNG_VERSION,
        seed,
        dispatch_count,
    })
}

/// Generate the timed motion samples for a non-zero, non-instantaneous move, place
/// the exact endpoint, apply any overshoot correction and enforce the per-move
/// sample ceiling.
fn build_motion_samples(
    start: [f64; 2],
    end: [f64; 2],
    viewport: [f64; 2],
    profile: &ResolvedProfile,
    duration: f64,
    entropy: &mut GestureEntropy,
) -> Result<Vec<GestureSample>, GestureError> {
    let count = sample_count(duration, profile.cadence_ms, profile.max_samples)?;
    let control = curved_control(start, end, distance_between(start, end), profile, entropy);
    let nodes = jitter_nodes(count, profile, entropy);

    let mut samples = Vec::with_capacity(count + 2);
    for i in 1..=count {
        let last = i == count;
        let t_ms = if last {
            duration
        } else {
            (i as f64 * profile.cadence_ms).min(duration)
        };
        let u = t_ms / duration;
        let base = path_point(start, end, control, velocity_progress(profile, u));
        let position = if last {
            end
        } else {
            apply_jitter(base, u, &nodes, profile.jitter_amplitude)
        };
        ensure_in_viewport(position, viewport)?;
        samples.push(GestureSample { position, t_ms });
    }

    if profile.overshoot_px > 0.0 {
        apply_overshoot(&mut samples, start, end, viewport, profile)?;
    }
    if samples.len() > MAX_SAMPLES_PER_MOVE {
        return Err(GestureError::SampleBudgetExceeded);
    }
    Ok(samples)
}

fn distance_between(a: [f64; 2], b: [f64; 2]) -> f64 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

fn empty_plan(end: [f64; 2], seed: u64) -> GesturePlan {
    GesturePlan {
        samples: Vec::new(),
        endpoint: end,
        duration_ms: 0.0,
        prng_version: GESTURE_PRNG_VERSION,
        seed,
        dispatch_count: 0,
    }
}

fn instantaneous_plan(end: [f64; 2], seed: u64) -> GesturePlan {
    GesturePlan {
        samples: vec![GestureSample {
            position: end,
            t_ms: 0.0,
        }],
        endpoint: end,
        duration_ms: 0.0,
        prng_version: GESTURE_PRNG_VERSION,
        seed,
        dispatch_count: 1,
    }
}

fn ensure_viewport(viewport: [f64; 2]) -> Result<(), GestureError> {
    for extent in viewport {
        if !extent.is_finite() || extent <= 0.0 {
            return Err(GestureError::OutsideViewport);
        }
    }
    Ok(())
}

fn ensure_in_viewport(point: [f64; 2], viewport: [f64; 2]) -> Result<(), GestureError> {
    for axis in 0..2 {
        if !point[axis].is_finite() || point[axis] < 0.0 || point[axis] > viewport[axis] {
            return Err(GestureError::OutsideViewport);
        }
    }
    Ok(())
}

/// Resolve the move duration from the tagged motion budget, applying any temporal
/// variation that still preserves the configured final-average-speed range.
fn resolve_duration(
    profile: &ResolvedProfile,
    distance: f64,
    entropy: &mut GestureEntropy,
) -> Result<f64, GestureError> {
    match profile.motion_budget {
        MotionBudget::Duration { ms } => Ok(ms),
        MotionBudget::Speed { min, max } => {
            let avg = entropy.temporal.next_range(min, max);
            let base = distance / avg;
            match profile.temporal_factor {
                TemporalFactor::Fixed => Ok(base),
                TemporalFactor::Range { lo, hi } => {
                    let lo_eff = lo.max(avg / max);
                    let hi_eff = hi.min(avg / min);
                    if lo_eff > hi_eff {
                        return Err(GestureError::TemporalInfeasible);
                    }
                    Ok(base * entropy.temporal.next_range(lo_eff, hi_eff))
                }
            }
        }
    }
}

/// Samples needed at the configured cadence. Never silently raises the cadence: an
/// insufficient `max_samples` rejects.
fn sample_count(duration: f64, cadence: f64, max_samples: u32) -> Result<usize, GestureError> {
    let intervals = (duration / cadence).ceil().max(1.0) as u64;
    if intervals > max_samples as u64 {
        return Err(GestureError::SampleBudgetExceeded);
    }
    Ok(intervals as usize)
}

/// Optional cubic-Bézier control offset for a curved path; `None` for a linear path.
/// The two control points sit at the chord thirds, offset perpendicular within the
/// curvature corridor by a seeded signed amount.
fn curved_control(
    start: [f64; 2],
    end: [f64; 2],
    distance: f64,
    profile: &ResolvedProfile,
    entropy: &mut GestureEntropy,
) -> Option<[[f64; 2]; 2]> {
    if profile.path == PathShape::Linear {
        return None;
    }
    let dir = [
        (end[0] - start[0]) / distance,
        (end[1] - start[1]) / distance,
    ];
    let perp = [-dir[1], dir[0]];
    let offset = profile.curvature * distance * (2.0 * entropy.path.next_unit() - 1.0);
    let c1 = [
        start[0] + (end[0] - start[0]) / 3.0 + perp[0] * offset,
        start[1] + (end[1] - start[1]) / 3.0 + perp[1] * offset,
    ];
    let c2 = [
        start[0] + 2.0 * (end[0] - start[0]) / 3.0 + perp[0] * offset,
        start[1] + 2.0 * (end[1] - start[1]) / 3.0 + perp[1] * offset,
    ];
    Some([c1, c2])
}

fn path_point(start: [f64; 2], end: [f64; 2], control: Option<[[f64; 2]; 2]>, p: f64) -> [f64; 2] {
    match control {
        None => [
            start[0] + (end[0] - start[0]) * p,
            start[1] + (end[1] - start[1]) * p,
        ],
        Some([c1, c2]) => {
            let mt = 1.0 - p;
            let b0 = mt * mt * mt;
            let b1 = 3.0 * mt * mt * p;
            let b2 = 3.0 * mt * p * p;
            let b3 = p * p * p;
            std::array::from_fn(|axis| {
                b0 * start[axis] + b1 * c1[axis] + b2 * c2[axis] + b3 * end[axis]
            })
        }
    }
}

/// Map a time fraction `u` in `[0, 1]` to an arc-length progress in `[0, 1]`.
fn velocity_progress(profile: &ResolvedProfile, u: f64) -> f64 {
    match profile.velocity {
        VelocityShape::Linear => u,
        VelocityShape::Logarithmic => {
            // log1p normalization with an exact finite value at the zero endpoint.
            const K: f64 = 9.0;
            (u * K).ln_1p() / K.ln_1p()
        }
        VelocityShape::Eased => eased_progress(profile, u),
    }
}

/// Integral of a trapezoidal velocity (attack ramp, cruise, decay ramp) normalized so
/// `p(0) = 0` and `p(1) = 1`. Endpoints may have zero speed; there is no positive
/// pointwise minimum.
fn eased_progress(profile: &ResolvedProfile, u: f64) -> f64 {
    let (a, c, d) = (profile.ease.attack, profile.ease.cruise, profile.ease.decay);
    let area = a / 2.0 + c + d / 2.0;
    let vmax = 1.0 / area;
    if u <= a {
        if a == 0.0 {
            return 0.0;
        }
        return vmax * u * u / (2.0 * a);
    }
    let attack_area = vmax * a / 2.0;
    if u <= a + c {
        return attack_area + vmax * (u - a);
    }
    let cruise_area = vmax * c;
    let td = u - (a + c);
    // Reaching here requires `u > a + c`; with `a + c + d == 1` and `u <= 1` that
    // forces `d > 0`, so the decay divisor is always positive.
    let decay_area = vmax * (td - td * td / (2.0 * d));
    attack_area + cruise_area + decay_area
}

/// Seeded correlated jitter nodes, one per correlation segment plus an end node. Each
/// node offset is uniform in `[-amplitude, amplitude]` per axis.
fn jitter_nodes(
    count: usize,
    profile: &ResolvedProfile,
    entropy: &mut GestureEntropy,
) -> Vec<[f64; 2]> {
    let amp = profile.jitter_amplitude;
    let node_count = count / profile.correlation_length as usize + 2;
    (0..node_count)
        .map(|_| {
            [
                entropy.jitter.next_range(-amp, amp),
                entropy.jitter.next_range(-amp, amp),
            ]
        })
        .collect()
}

/// Add smoothly interpolated, endpoint-tapered jitter to a base sample.
fn apply_jitter(base: [f64; 2], u: f64, nodes: &[[f64; 2]], amplitude: f64) -> [f64; 2] {
    if amplitude == 0.0 {
        return base;
    }
    let taper = 4.0 * u * (1.0 - u);
    let offset = sample_nodes(nodes, u);
    [base[0] + offset[0] * taper, base[1] + offset[1] * taper]
}

fn sample_nodes(nodes: &[[f64; 2]], u: f64) -> [f64; 2] {
    let span = (nodes.len() - 1) as f64;
    let scaled = u * span;
    let index = scaled.floor() as usize;
    if index >= nodes.len() - 1 {
        return nodes[nodes.len() - 1];
    }
    let frac = scaled - index as f64;
    let smooth = frac * frac * (3.0 - 2.0 * frac);
    [
        nodes[index][0] + (nodes[index + 1][0] - nodes[index][0]) * smooth,
        nodes[index][1] + (nodes[index + 1][1] - nodes[index][1]) * smooth,
    ]
}

/// Replace the final endpoint sample with a single overshoot beyond the target, then
/// append the exact endpoint as the correction. The overshoot must stay in the
/// viewport.
fn apply_overshoot(
    samples: &mut Vec<GestureSample>,
    start: [f64; 2],
    end: [f64; 2],
    viewport: [f64; 2],
    profile: &ResolvedProfile,
) -> Result<(), GestureError> {
    let distance = distance_between(start, end);
    let dir = [
        (end[0] - start[0]) / distance,
        (end[1] - start[1]) / distance,
    ];
    let overshoot = [
        end[0] + dir[0] * profile.overshoot_px,
        end[1] + dir[1] * profile.overshoot_px,
    ];
    if ensure_in_viewport(overshoot, viewport).is_err() {
        return Err(GestureError::OvershootCorridor);
    }
    // Overshoot only runs after at least one motion sample was produced.
    let last = samples
        .last_mut()
        .expect("overshoot follows a non-empty sample list");
    let overshoot_t = last.t_ms;
    last.position = overshoot;
    samples.push(GestureSample {
        position: end,
        t_ms: overshoot_t + profile.cadence_ms,
    });
    Ok(())
}

/// Conservative sampled certification of the final curve's speed and acceleration
/// against the profile envelope, treating the start as the sample at time 0.
fn certify_derivatives(
    start: [f64; 2],
    samples: &[GestureSample],
    profile: &ResolvedProfile,
) -> Result<(), GestureError> {
    let mut prev_pos = start;
    let mut prev_t = 0.0;
    let mut prev_speed: Option<f64> = None;
    for sample in samples {
        let dt = sample.t_ms - prev_t;
        let step = (sample.position[0] - prev_pos[0]).hypot(sample.position[1] - prev_pos[1]);
        let speed = step / dt;
        if speed > profile.max_speed {
            return Err(GestureError::DerivativeBoundExceeded);
        }
        if let Some(previous) = prev_speed {
            if (speed - previous).abs() / dt > profile.max_accel {
                return Err(GestureError::DerivativeBoundExceeded);
            }
        }
        prev_pos = sample.position;
        prev_t = sample.t_ms;
        prev_speed = Some(speed);
    }
    Ok(())
}

/// Whole-request expansion accounting: sums per-move (and other action) dispatch
/// opportunities and rejects once the hard request cap is passed. Freezing the cap in
/// one helper keeps schemas, admission and tests in agreement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExpansionBudget {
    total: u32,
}

impl ExpansionBudget {
    pub fn new() -> Self {
        Self::default()
    }

    /// Account for `count` more dispatch opportunities.
    pub fn add(&mut self, count: u32) -> Result<(), GestureError> {
        let next = self
            .total
            .checked_add(count)
            .ok_or(GestureError::DispatchBudgetExceeded)?;
        if next > MAX_DISPATCH_PER_REQUEST {
            return Err(GestureError::DispatchBudgetExceeded);
        }
        self.total = next;
        Ok(())
    }

    pub fn total(&self) -> u32 {
        self.total
    }
}

#[cfg(test)]
#[path = "gesture_plan_tests.rs"]
mod tests;
