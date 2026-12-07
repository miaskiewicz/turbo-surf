//! Branch-complete tests for the pure seeded gesture planner. Property-style checks
//! use fixed recorded seeds and assert invariants (exact endpoints, containment,
//! bounded jitter, derivative bounds), never statistical human-likeness.

use super::*;
use crate::gesture_profiles::{
    resolve_profile, EaseFractions, GestureMode, GestureProfilePatch, MotionBudget, PathShape,
    ResolvedProfile, TemporalFactor, VelocityShape,
};

const VIEWPORT: [f64; 2] = [1000.0, 800.0];

fn human() -> ResolvedProfile {
    ResolvedProfile::from_mode(GestureMode::HumanV1)
}

fn resolve(patch: GestureProfilePatch) -> ResolvedProfile {
    resolve_profile(&[patch]).unwrap()
}

#[test]
fn splitmix_streams_are_bounded_and_deterministic() {
    let mut a = SplitMix64::new(7);
    let mut b = SplitMix64::new(7);
    for _ in 0..64 {
        let x = a.next_unit();
        assert_eq!(x, b.next_unit());
        assert!((0.0..1.0).contains(&x));
    }
    assert_eq!(a.next_range(5.0, 5.0), 5.0); // collapses when lo == hi
    let r = a.next_range(2.0, 4.0);
    assert!((2.0..=4.0).contains(&r));

    let entropy = GestureEntropy::new(99);
    // Independent streams start from different states.
    assert_ne!(
        entropy.path.clone().next_unit(),
        entropy.jitter.clone().next_unit()
    );
}

#[test]
fn viewport_and_endpoints_are_validated() {
    let p = human();
    assert_eq!(
        plan_move([0.0, 0.0], [10.0, 10.0], [0.0, 100.0], &p, 1),
        Err(GestureError::OutsideViewport)
    );
    assert_eq!(
        plan_move([0.0, 0.0], [10.0, 10.0], [f64::NAN, 100.0], &p, 1),
        Err(GestureError::OutsideViewport)
    );
    assert_eq!(
        plan_move([-1.0, 0.0], [10.0, 10.0], VIEWPORT, &p, 1),
        Err(GestureError::OutsideViewport)
    );
    assert_eq!(
        plan_move([0.0, 0.0], [10.0, 9000.0], VIEWPORT, &p, 1),
        Err(GestureError::OutsideViewport)
    );
}

#[test]
fn zero_distance_makes_no_samples_but_keeps_exact_endpoint() {
    let plan = plan_move([42.5, 17.25], [42.5, 17.25], VIEWPORT, &human(), 3).unwrap();
    assert!(plan.samples.is_empty());
    assert_eq!(plan.endpoint, [42.5, 17.25]);
    assert_eq!(plan.duration_ms, 0.0);
    assert_eq!(plan.dispatch_count, 0);
    assert_eq!(plan.prng_version, GESTURE_PRNG_VERSION);
}

#[test]
fn direct_mode_is_instantaneous_single_sample() {
    let direct = ResolvedProfile::from_mode(GestureMode::Direct);
    let plan = plan_move([0.0, 0.0], [300.0, 200.0], VIEWPORT, &direct, 5).unwrap();
    assert_eq!(plan.duration_ms, 0.0);
    assert_eq!(plan.samples.len(), 1);
    assert_eq!(plan.samples[0].position, [300.0, 200.0]);
    assert_eq!(plan.samples[0].t_ms, 0.0);
    assert_eq!(plan.dispatch_count, 1);
}

#[test]
fn human_plan_is_deterministic_curved_eased_and_bounded() {
    let p = human();
    let plan = plan_move([50.0, 60.0], [450.0, 360.0], VIEWPORT, &p, 2024).unwrap();
    // Same seed reproduces exactly.
    assert_eq!(
        plan,
        plan_move([50.0, 60.0], [450.0, 360.0], VIEWPORT, &p, 2024).unwrap()
    );
    // A different seed yields a different (but valid) plan.
    let other = plan_move([50.0, 60.0], [450.0, 360.0], VIEWPORT, &p, 777).unwrap();
    assert_ne!(plan.samples, other.samples);

    // Endpoint is exact and monotonic deadlines increase.
    assert_eq!(plan.samples.last().unwrap().position, [450.0, 360.0]);
    assert_eq!(plan.endpoint, [450.0, 360.0]);
    let mut prev = -1.0;
    for sample in &plan.samples {
        assert!(sample.t_ms > prev);
        prev = sample.t_ms;
        assert!(sample.position[0] >= 0.0 && sample.position[0] <= VIEWPORT[0]);
        assert!(sample.position[1] >= 0.0 && sample.position[1] <= VIEWPORT[1]);
    }
    assert!((plan.samples.last().unwrap().t_ms - plan.duration_ms).abs() < 1e-9);
    assert_eq!(plan.dispatch_count, plan.samples.len() as u32);
}

#[test]
fn speed_with_fixed_factor_hits_average_in_range() {
    let p = resolve(
        GestureProfilePatch::new()
            .with_motion_budget(MotionBudget::speed(0.6, 0.6).unwrap())
            .with_temporal_factor(TemporalFactor::Fixed),
    );
    let plan = plan_move([0.0, 0.0], [120.0, 0.0], VIEWPORT, &p, 11).unwrap();
    let avg = 120.0 / plan.duration_ms;
    assert!((avg - 0.6).abs() < 1e-9);
}

#[test]
fn temporal_variation_preserves_the_speed_range() {
    let p = human(); // speed 0.5..1.2, factor 0.9..1.1
                     // Centered so the curved path's perpendicular bow stays inside the viewport.
    let plan = plan_move([100.0, 400.0], [340.0, 400.0], VIEWPORT, &p, 4321).unwrap();
    let avg = 240.0 / plan.duration_ms;
    assert!((0.5..=1.2).contains(&avg), "avg {avg} out of range");
}

#[test]
fn infeasible_speed_range_rejects() {
    let p = resolve(
        GestureProfilePatch::new()
            .with_motion_budget(MotionBudget::speed(1.0, 1.0).unwrap())
            .with_temporal_factor(TemporalFactor::range(1.05, 1.1).unwrap()),
    );
    assert_eq!(
        plan_move([0.0, 0.0], [100.0, 0.0], VIEWPORT, &p, 1),
        Err(GestureError::TemporalInfeasible)
    );
}

#[test]
fn linear_path_and_linear_velocity_plan() {
    let p = resolve(
        GestureProfilePatch::new()
            .with_path(PathShape::Linear)
            .with_velocity(VelocityShape::Linear)
            .with_jitter_amplitude(0.0)
            .unwrap()
            .with_motion_budget(MotionBudget::duration(100.0).unwrap()),
    );
    let plan = plan_move([0.0, 0.0], [200.0, 100.0], VIEWPORT, &p, 9).unwrap();
    // No jitter + linear path: every sample lies on the start→end segment.
    for sample in &plan.samples {
        let t = sample.position[0] / 200.0;
        assert!((sample.position[1] - t * 100.0).abs() < 1e-9);
    }
    assert_eq!(plan.samples.last().unwrap().position, [200.0, 100.0]);
}

#[test]
fn logarithmic_velocity_is_monotonic_from_zero() {
    let p = resolve(
        GestureProfilePatch::new()
            .with_velocity(VelocityShape::Logarithmic)
            .with_path(PathShape::Linear)
            .with_jitter_amplitude(0.0)
            .unwrap()
            .with_motion_budget(MotionBudget::duration(160.0).unwrap()),
    );
    let plan = plan_move([0.0, 0.0], [320.0, 0.0], VIEWPORT, &p, 1).unwrap();
    let mut prev = 0.0;
    for sample in &plan.samples {
        assert!(sample.position[0] >= prev);
        prev = sample.position[0];
    }
    assert_eq!(prev, 320.0);
}

#[test]
fn jitter_is_bounded_and_tapers_to_endpoints() {
    let p = resolve(
        GestureProfilePatch::new()
            .with_path(PathShape::Linear)
            .with_velocity(VelocityShape::Linear)
            .with_jitter_amplitude(0.75)
            .unwrap()
            .with_correlation_length(4)
            .unwrap()
            .with_motion_budget(MotionBudget::duration(200.0).unwrap()),
    );
    let plan = plan_move([100.0, 100.0], [500.0, 100.0], VIEWPORT, &p, 55).unwrap();
    for sample in &plan.samples {
        // Jitter is on the perpendicular here; amplitude bounded by 0.75 * taper(<=1).
        assert!((sample.position[1] - 100.0).abs() <= 0.75 + 1e-9);
    }
    // Final sample is exactly the endpoint (taper -> 0).
    assert_eq!(plan.samples.last().unwrap().position, [500.0, 100.0]);
}

#[test]
fn overshoot_adds_one_correction_and_finishes_exact() {
    let p = resolve(
        GestureProfilePatch::new()
            .with_path(PathShape::Linear)
            .with_velocity(VelocityShape::Linear)
            .with_jitter_amplitude(0.0)
            .unwrap()
            .with_overshoot_px(5.0)
            .unwrap()
            .with_motion_budget(MotionBudget::duration(64.0).unwrap()),
    );
    let plan = plan_move([0.0, 0.0], [100.0, 0.0], VIEWPORT, &p, 7).unwrap();
    let n = plan.samples.len();
    // The penultimate sample overshoots past the target along the direction.
    assert!(plan.samples[n - 2].position[0] > 100.0);
    assert!((plan.samples[n - 2].position[0] - 105.0).abs() < 1e-9);
    // The last sample is exactly the endpoint and later in time.
    assert_eq!(plan.samples[n - 1].position, [100.0, 0.0]);
    assert!(plan.samples[n - 1].t_ms > plan.samples[n - 2].t_ms);
}

#[test]
fn overshoot_outside_viewport_rejects() {
    let p = resolve(
        GestureProfilePatch::new()
            .with_path(PathShape::Linear)
            .with_velocity(VelocityShape::Linear)
            .with_jitter_amplitude(0.0)
            .unwrap()
            .with_overshoot_px(10.0)
            .unwrap()
            .with_motion_budget(MotionBudget::duration(32.0).unwrap()),
    );
    // End exactly at the right edge: any rightward overshoot leaves the viewport.
    assert_eq!(
        plan_move([0.0, 400.0], [1000.0, 400.0], VIEWPORT, &p, 1),
        Err(GestureError::OvershootCorridor)
    );
}

#[test]
fn insufficient_max_samples_rejects_without_raising_cadence() {
    let p = resolve(
        GestureProfilePatch::new()
            .with_max_samples(4)
            .unwrap()
            .with_cadence_ms(16.0)
            .unwrap()
            .with_motion_budget(MotionBudget::duration(1000.0).unwrap()),
    );
    assert_eq!(
        plan_move([0.0, 0.0], [100.0, 0.0], VIEWPORT, &p, 1),
        Err(GestureError::SampleBudgetExceeded)
    );
}

#[test]
fn per_move_hard_ceiling_counts_overshoot() {
    let big = [4000.0, 4000.0];
    let p = resolve(
        GestureProfilePatch::new()
            .with_path(PathShape::Linear)
            .with_velocity(VelocityShape::Linear)
            .with_jitter_amplitude(0.0)
            .unwrap()
            .with_cadence_ms(1.0)
            .unwrap()
            .with_max_samples(1000)
            .unwrap()
            .with_overshoot_px(1.0)
            .unwrap()
            .with_max_speed(10.0)
            .unwrap()
            .with_motion_budget(MotionBudget::duration(1000.0).unwrap()),
    );
    // 1000 motion samples + overshoot correction exceeds the 1000 per-move ceiling.
    assert_eq!(
        plan_move([0.0, 0.0], [1000.0, 0.0], big, &p, 1),
        Err(GestureError::SampleBudgetExceeded)
    );
}

#[test]
fn speed_bound_rejects_a_too_fast_move() {
    let p = resolve(
        GestureProfilePatch::new()
            .with_path(PathShape::Linear)
            .with_velocity(VelocityShape::Linear)
            .with_jitter_amplitude(0.0)
            .unwrap()
            .with_motion_budget(MotionBudget::duration(1.0).unwrap()),
    );
    // 500 px in 1 ms = 500 px/ms, far above the 8 px/ms human bound.
    assert_eq!(
        plan_move([0.0, 0.0], [500.0, 0.0], VIEWPORT, &p, 1),
        Err(GestureError::DerivativeBoundExceeded)
    );
}

#[test]
fn acceleration_bound_rejects_when_tightened() {
    let p = resolve(
        GestureProfilePatch::new()
            .with_velocity(VelocityShape::Eased)
            .with_path(PathShape::Linear)
            .with_jitter_amplitude(0.0)
            .unwrap()
            .with_max_accel(0.00001)
            .unwrap()
            .with_motion_budget(MotionBudget::duration(200.0).unwrap()),
    );
    assert_eq!(
        plan_move([0.0, 0.0], [200.0, 0.0], VIEWPORT, &p, 1),
        Err(GestureError::DerivativeBoundExceeded)
    );
}

#[test]
fn tiny_move_produces_a_single_finite_sample() {
    let p = resolve(
        GestureProfilePatch::new()
            .with_path(PathShape::Linear)
            .with_velocity(VelocityShape::Linear)
            .with_jitter_amplitude(0.0)
            .unwrap()
            .with_cadence_ms(16.0)
            .unwrap()
            .with_motion_budget(MotionBudget::duration(4.0).unwrap()),
    );
    let plan = plan_move([10.0, 10.0], [11.0, 10.0], VIEWPORT, &p, 1).unwrap();
    assert_eq!(plan.samples.len(), 1);
    assert_eq!(plan.samples[0].position, [11.0, 10.0]);
    assert!(plan.samples[0].position.iter().all(|v| v.is_finite()));
}

#[test]
fn eased_progress_covers_all_segments() {
    // attack > 0 at u = 0 (ramp branch, non-zero divisor).
    let ramp = human();
    assert_eq!(eased_progress(&ramp, 0.0), 0.0);
    assert!(eased_progress(&ramp, 0.1) > 0.0);
    // cruise segment.
    let mid = eased_progress(&ramp, 0.5);
    assert!(mid > 0.0 && mid < 1.0);
    // decay segment reaches exactly 1 at the end.
    assert!((eased_progress(&ramp, 1.0) - 1.0).abs() < 1e-9);

    // attack == 0 guard: u <= a with a == 0 returns exactly 0.
    let flat_attack = ResolvedProfile {
        ease: EaseFractions::new(0.0, 0.5, 0.5).unwrap(),
        ..human()
    };
    assert_eq!(eased_progress(&flat_attack, 0.0), 0.0);
    assert!((eased_progress(&flat_attack, 1.0) - 1.0).abs() < 1e-9);
}

#[test]
fn sample_nodes_endpoint_and_interpolation() {
    let nodes = [[0.0, 0.0], [1.0, 2.0], [3.0, 4.0]];
    // u = 1.0 hits the last-node branch.
    assert_eq!(sample_nodes(&nodes, 1.0), [3.0, 4.0]);
    // interior interpolation stays between the bracketing nodes.
    let mid = sample_nodes(&nodes, 0.25);
    assert!(mid[0] > 0.0 && mid[0] < 1.0);
    assert!(mid[1] > 0.0 && mid[1] < 2.0);
}

#[test]
fn expansion_budget_accounts_and_rejects() {
    let mut budget = ExpansionBudget::new();
    assert_eq!(budget, ExpansionBudget::default());
    budget.add(100).unwrap();
    assert_eq!(budget.total(), 100);
    budget.add(3996).unwrap(); // exactly at the 4096 cap
    assert_eq!(budget.total(), 4096);

    // Over the cap.
    let mut over = ExpansionBudget::new();
    assert_eq!(over.add(5000), Err(GestureError::DispatchBudgetExceeded));
    assert_eq!(over.total(), 0);

    // Integer overflow on add is reported, never wrapped.
    assert_eq!(
        budget.add(u32::MAX),
        Err(GestureError::DispatchBudgetExceeded)
    );
}
