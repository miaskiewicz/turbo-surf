//! Branch-complete tests for pure gesture-profile resolution and validation.

use super::*;

fn human() -> ResolvedProfile {
    ResolvedProfile::from_mode(GestureMode::HumanV1)
}

#[test]
fn named_mode_baselines_are_the_frozen_defaults() {
    let h = ResolvedProfile::from_mode(GestureMode::HumanV1);
    assert_eq!(h.path, PathShape::Curved);
    assert_eq!(h.curvature, 0.12);
    assert_eq!(h.velocity, VelocityShape::Eased);
    assert_eq!(h.ease, EaseFractions::new(0.2, 0.6, 0.2).unwrap());
    assert_eq!(h.motion_budget, MotionBudget::Speed { min: 0.5, max: 1.2 });
    assert_eq!(
        h.temporal_factor,
        TemporalFactor::Range { lo: 0.9, hi: 1.1 }
    );
    assert_eq!(h.cadence_ms, 16.0);
    assert_eq!(h.max_samples, 1000);
    assert_eq!(h.jitter_amplitude, 0.25);
    assert_eq!(h.correlation_length, 4);
    assert_eq!(h.overshoot_px, 0.0);
    assert_eq!(h.max_speed, 8.0);
    assert_eq!(h.max_accel, 1.0);
    assert_eq!(h.distribution, Distribution::Uniform);
    assert_eq!(
        h.reaction,
        DelayRange {
            lo: 80.0,
            hi: 180.0
        }
    );

    let d = ResolvedProfile::from_mode(GestureMode::Direct);
    assert_eq!(d.path, PathShape::Linear);
    assert_eq!(d.curvature, 0.0);
    assert_eq!(d.velocity, VelocityShape::Linear);
    assert_eq!(d.motion_budget, MotionBudget::Duration { ms: 0.0 });
    assert_eq!(d.temporal_factor, TemporalFactor::Fixed);
    assert_eq!(d.jitter_amplitude, 0.0);
    assert_eq!(d.reaction, DelayRange { lo: 0.0, hi: 0.0 });
    assert_eq!(d.inter_key, DelayRange { lo: 0.0, hi: 0.0 });
}

#[test]
fn default_resolution_is_human_v1() {
    assert_eq!(resolve_profile(&[]).unwrap(), human());
    assert_eq!(GestureProfilePatch::new(), GestureProfilePatch::default());
}

#[test]
fn display_covers_every_variant() {
    let variants = [
        GestureError::OutOfRange("x"),
        GestureError::NotFinite("x"),
        GestureError::DisorderedRange("x"),
        GestureError::EaseFractionsSum,
        GestureError::SpeedRange,
        GestureError::DurationFactorConflict,
        GestureError::UnknownDistribution,
        GestureError::OutsideViewport,
        GestureError::SampleBudgetExceeded,
        GestureError::DispatchBudgetExceeded,
        GestureError::DerivativeBoundExceeded,
        GestureError::TemporalInfeasible,
        GestureError::OvershootCorridor,
    ];
    for variant in variants {
        let text = variant.to_string();
        assert!(!text.is_empty());
        // Exercise the std::error::Error impl too.
        let _: &dyn std::error::Error = &variant;
    }
}

#[test]
fn distribution_names() {
    assert_eq!(
        Distribution::from_name("uniform").unwrap(),
        Distribution::Uniform
    );
    assert_eq!(
        Distribution::from_name("gaussian"),
        Err(GestureError::UnknownDistribution)
    );
}

#[test]
fn motion_budget_duration_validation() {
    assert_eq!(
        MotionBudget::duration(250.0).unwrap(),
        MotionBudget::Duration { ms: 250.0 }
    );
    assert_eq!(
        MotionBudget::duration(0.0).unwrap(),
        MotionBudget::Duration { ms: 0.0 }
    );
    assert_eq!(
        MotionBudget::duration(f64::NAN),
        Err(GestureError::NotFinite("motion_budget.duration"))
    );
    assert_eq!(
        MotionBudget::duration(-1.0),
        Err(GestureError::OutOfRange("motion_budget.duration"))
    );
    assert_eq!(
        MotionBudget::duration(10_001.0),
        Err(GestureError::OutOfRange("motion_budget.duration"))
    );
}

#[test]
fn motion_budget_speed_validation() {
    assert_eq!(
        MotionBudget::speed(0.5, 1.2).unwrap(),
        MotionBudget::Speed { min: 0.5, max: 1.2 }
    );
    assert_eq!(
        MotionBudget::speed(f64::INFINITY, 1.0),
        Err(GestureError::SpeedRange)
    );
    assert_eq!(
        MotionBudget::speed(1.0, f64::NAN),
        Err(GestureError::SpeedRange)
    );
    assert_eq!(MotionBudget::speed(0.0, 1.0), Err(GestureError::SpeedRange));
    assert_eq!(MotionBudget::speed(1.2, 0.5), Err(GestureError::SpeedRange));
}

#[test]
fn temporal_factor_validation() {
    assert_eq!(
        TemporalFactor::range(0.9, 1.1).unwrap(),
        TemporalFactor::Range { lo: 0.9, hi: 1.1 }
    );
    assert_eq!(
        TemporalFactor::range(f64::NAN, 1.0),
        Err(GestureError::NotFinite("temporal_factor"))
    );
    assert_eq!(
        TemporalFactor::range(1.0, f64::INFINITY),
        Err(GestureError::NotFinite("temporal_factor"))
    );
    assert_eq!(
        TemporalFactor::range(0.0, 1.0),
        Err(GestureError::OutOfRange("temporal_factor"))
    );
    assert_eq!(
        TemporalFactor::range(1.1, 0.9),
        Err(GestureError::DisorderedRange("temporal_factor"))
    );
}

#[test]
fn delay_range_validation() {
    assert_eq!(
        DelayRange::fixed(0.0).unwrap(),
        DelayRange { lo: 0.0, hi: 0.0 }
    );
    assert_eq!(
        DelayRange::new(30.0, 90.0).unwrap(),
        DelayRange { lo: 30.0, hi: 90.0 }
    );
    assert_eq!(
        DelayRange::new(-1.0, 90.0),
        Err(GestureError::OutOfRange("delay"))
    );
    assert_eq!(
        DelayRange::new(30.0, 10_001.0),
        Err(GestureError::OutOfRange("delay"))
    );
    assert_eq!(
        DelayRange::new(90.0, 30.0),
        Err(GestureError::DisorderedRange("delay"))
    );
}

#[test]
fn ease_fractions_validation() {
    assert!(EaseFractions::new(0.2, 0.6, 0.2).is_ok());
    assert_eq!(
        EaseFractions::new(f64::NAN, 0.6, 0.2),
        Err(GestureError::NotFinite("ease_fractions"))
    );
    assert_eq!(
        EaseFractions::new(-0.1, 0.7, 0.4),
        Err(GestureError::OutOfRange("ease_fractions"))
    );
    assert_eq!(
        EaseFractions::new(0.5, 0.6, 0.2),
        Err(GestureError::EaseFractionsSum)
    );
}

#[test]
fn validating_setters_accept_and_reject() {
    // curvature: finite range, plus both out-of-range directions and non-finite.
    assert!(GestureProfilePatch::new().with_curvature(0.3).is_ok());
    assert_eq!(
        GestureProfilePatch::new().with_curvature(0.4),
        Err(GestureError::OutOfRange("curvature"))
    );
    assert_eq!(
        GestureProfilePatch::new().with_curvature(-0.1),
        Err(GestureError::OutOfRange("curvature"))
    );
    assert_eq!(
        GestureProfilePatch::new().with_curvature(f64::NAN),
        Err(GestureError::NotFinite("curvature"))
    );

    assert!(GestureProfilePatch::new().with_cadence_ms(16.0).is_ok());
    assert_eq!(
        GestureProfilePatch::new().with_cadence_ms(0.5),
        Err(GestureError::OutOfRange("cadence_ms"))
    );

    assert!(GestureProfilePatch::new().with_max_samples(256).is_ok());
    assert_eq!(
        GestureProfilePatch::new().with_max_samples(0),
        Err(GestureError::OutOfRange("max_samples"))
    );
    assert_eq!(
        GestureProfilePatch::new().with_max_samples(1001),
        Err(GestureError::OutOfRange("max_samples"))
    );

    assert!(GestureProfilePatch::new()
        .with_jitter_amplitude(0.75)
        .is_ok());
    assert_eq!(
        GestureProfilePatch::new().with_jitter_amplitude(0.76),
        Err(GestureError::OutOfRange("jitter_amplitude"))
    );

    assert!(GestureProfilePatch::new()
        .with_correlation_length(32)
        .is_ok());
    assert_eq!(
        GestureProfilePatch::new().with_correlation_length(1),
        Err(GestureError::OutOfRange("correlation_length"))
    );
    assert_eq!(
        GestureProfilePatch::new().with_correlation_length(33),
        Err(GestureError::OutOfRange("correlation_length"))
    );

    assert!(GestureProfilePatch::new().with_overshoot_px(10.0).is_ok());
    assert_eq!(
        GestureProfilePatch::new().with_overshoot_px(10.1),
        Err(GestureError::OutOfRange("overshoot_px"))
    );

    assert!(GestureProfilePatch::new().with_max_speed(8.0).is_ok());
    assert_eq!(
        GestureProfilePatch::new().with_max_speed(0.0),
        Err(GestureError::OutOfRange("max_speed"))
    );
    assert_eq!(
        GestureProfilePatch::new().with_max_speed(f64::INFINITY),
        Err(GestureError::NotFinite("max_speed"))
    );

    assert!(GestureProfilePatch::new().with_max_accel(1.0).is_ok());
    assert_eq!(
        GestureProfilePatch::new().with_max_accel(-1.0),
        Err(GestureError::OutOfRange("max_accel"))
    );
    assert_eq!(
        GestureProfilePatch::new().with_max_accel(f64::NAN),
        Err(GestureError::NotFinite("max_accel"))
    );
}

#[test]
fn every_scalar_leaf_merges() {
    let patch = GestureProfilePatch::new()
        .with_path(PathShape::Linear)
        .with_curvature(0.2)
        .unwrap()
        .with_velocity(VelocityShape::Logarithmic)
        .with_ease(EaseFractions::new(0.3, 0.4, 0.3).unwrap())
        .with_motion_budget(MotionBudget::speed(0.4, 0.9).unwrap())
        .with_temporal_factor(TemporalFactor::range(0.95, 1.05).unwrap())
        .with_cadence_ms(20.0)
        .unwrap()
        .with_max_samples(500)
        .unwrap()
        .with_jitter_amplitude(0.1)
        .unwrap()
        .with_correlation_length(8)
        .unwrap()
        .with_overshoot_px(3.0)
        .unwrap()
        .with_max_speed(6.0)
        .unwrap()
        .with_max_accel(0.5)
        .unwrap()
        .with_distribution(Distribution::Uniform)
        .with_reaction(DelayRange::new(90.0, 120.0).unwrap())
        .with_pre_pause(DelayRange::fixed(5.0).unwrap())
        .with_post_pause(DelayRange::fixed(6.0).unwrap())
        .with_click_hold(DelayRange::new(50.0, 70.0).unwrap())
        .with_inter_click(DelayRange::new(110.0, 150.0).unwrap())
        .with_inter_key(DelayRange::new(40.0, 60.0).unwrap());

    let resolved = resolve_profile(&[patch]).unwrap();
    assert_eq!(resolved.path, PathShape::Linear);
    assert_eq!(resolved.curvature, 0.2);
    assert_eq!(resolved.velocity, VelocityShape::Logarithmic);
    assert_eq!(resolved.ease, EaseFractions::new(0.3, 0.4, 0.3).unwrap());
    assert_eq!(
        resolved.motion_budget,
        MotionBudget::Speed { min: 0.4, max: 0.9 }
    );
    assert_eq!(
        resolved.temporal_factor,
        TemporalFactor::Range { lo: 0.95, hi: 1.05 }
    );
    assert_eq!(resolved.cadence_ms, 20.0);
    assert_eq!(resolved.max_samples, 500);
    assert_eq!(resolved.jitter_amplitude, 0.1);
    assert_eq!(resolved.correlation_length, 8);
    assert_eq!(resolved.overshoot_px, 3.0);
    assert_eq!(resolved.max_speed, 6.0);
    assert_eq!(resolved.max_accel, 0.5);
    assert_eq!(
        resolved.reaction,
        DelayRange {
            lo: 90.0,
            hi: 120.0
        }
    );
    assert_eq!(resolved.pre_pause, DelayRange { lo: 5.0, hi: 5.0 });
    assert_eq!(resolved.post_pause, DelayRange { lo: 6.0, hi: 6.0 });
    assert_eq!(resolved.click_hold, DelayRange { lo: 50.0, hi: 70.0 });
    assert_eq!(
        resolved.inter_click,
        DelayRange {
            lo: 110.0,
            hi: 150.0
        }
    );
    assert_eq!(resolved.inter_key, DelayRange { lo: 40.0, hi: 60.0 });
}

#[test]
fn precedence_library_page_request_action() {
    // Later layers win per leaf; unset leaves inherit.
    let page = GestureProfilePatch::new().with_curvature(0.2).unwrap();
    let request = GestureProfilePatch::new().with_curvature(0.3).unwrap();
    let action = GestureProfilePatch::new().with_path(PathShape::Linear);
    let resolved = resolve_profile(&[page, request, action]).unwrap();
    assert_eq!(resolved.curvature, 0.3); // request overrides page
    assert_eq!(resolved.path, PathShape::Linear); // action sets path
    assert_eq!(resolved.velocity, VelocityShape::Eased); // library baseline kept
}

#[test]
fn named_mode_switch_resets_earlier_custom_leaves() {
    // A page custom leaf must not bleed through a later direct switch.
    let page = GestureProfilePatch::new()
        .with_jitter_amplitude(0.5)
        .unwrap();
    let request = GestureProfilePatch::new().with_mode(GestureMode::Direct);
    let resolved = resolve_profile(&[page, request]).unwrap();
    assert_eq!(resolved.jitter_amplitude, 0.0); // reset by direct, not 0.5
    assert_eq!(resolved.path, PathShape::Linear);

    // Switching back to human resets the baseline again, then applies later leaves.
    let back = GestureProfilePatch::new()
        .with_mode(GestureMode::HumanV1)
        .with_curvature(0.05)
        .unwrap();
    let resolved = resolve_profile(&[request, back]).unwrap();
    assert_eq!(resolved.jitter_amplitude, 0.25);
    assert_eq!(resolved.curvature, 0.05);
}

#[test]
fn duration_selection_drops_speed_and_resets_factor() {
    // human → duration alone works: factor becomes fixed 1 implicitly.
    let patch =
        GestureProfilePatch::new().with_motion_budget(MotionBudget::duration(300.0).unwrap());
    let resolved = resolve_profile(&[patch]).unwrap();
    assert_eq!(resolved.motion_budget, MotionBudget::Duration { ms: 300.0 });
    assert_eq!(resolved.temporal_factor, TemporalFactor::Fixed);
}

#[test]
fn explicit_fixed_one_factor_with_duration_is_allowed() {
    let patch = GestureProfilePatch::new()
        .with_motion_budget(MotionBudget::duration(300.0).unwrap())
        .with_temporal_factor(TemporalFactor::Fixed);
    let resolved = resolve_profile(&[patch]).unwrap();
    assert_eq!(resolved.temporal_factor, TemporalFactor::Fixed);
}

#[test]
fn non_one_factor_in_the_duration_layer_conflicts() {
    let patch = GestureProfilePatch::new()
        .with_motion_budget(MotionBudget::duration(300.0).unwrap())
        .with_temporal_factor(TemporalFactor::range(0.9, 1.1).unwrap());
    assert_eq!(
        resolve_profile(&[patch]),
        Err(GestureError::DurationFactorConflict)
    );
}

#[test]
fn later_factor_override_while_duration_remains_conflicts() {
    let first =
        GestureProfilePatch::new().with_motion_budget(MotionBudget::duration(300.0).unwrap());
    let later =
        GestureProfilePatch::new().with_temporal_factor(TemporalFactor::range(0.9, 1.1).unwrap());
    assert_eq!(
        resolve_profile(&[first, later]),
        Err(GestureError::DurationFactorConflict)
    );
}

#[test]
fn speed_with_variation_is_allowed_and_switch_back_keeps_fixed_one() {
    // speed + explicit range factor: variation allowed because budget is not duration.
    let patch = GestureProfilePatch::new()
        .with_motion_budget(MotionBudget::speed(0.6, 1.0).unwrap())
        .with_temporal_factor(TemporalFactor::range(0.95, 1.05).unwrap());
    let resolved = resolve_profile(&[patch]).unwrap();
    assert_eq!(
        resolved.temporal_factor,
        TemporalFactor::Range { lo: 0.95, hi: 1.05 }
    );

    // duration → speed without an explicit factor preserves fixed 1 (no resurrection).
    let to_duration =
        GestureProfilePatch::new().with_motion_budget(MotionBudget::duration(200.0).unwrap());
    let to_speed =
        GestureProfilePatch::new().with_motion_budget(MotionBudget::speed(0.6, 1.0).unwrap());
    let resolved = resolve_profile(&[to_duration, to_speed]).unwrap();
    assert_eq!(resolved.temporal_factor, TemporalFactor::Fixed);
    assert_eq!(
        resolved.motion_budget,
        MotionBudget::Speed { min: 0.6, max: 1.0 }
    );
}

#[test]
fn speed_duration_speed_duration_across_layers() {
    let s1 = GestureProfilePatch::new().with_motion_budget(MotionBudget::speed(0.5, 1.0).unwrap());
    let d1 = GestureProfilePatch::new().with_motion_budget(MotionBudget::duration(100.0).unwrap());
    let s2 = GestureProfilePatch::new().with_motion_budget(MotionBudget::speed(0.7, 1.1).unwrap());
    let d2 = GestureProfilePatch::new().with_motion_budget(MotionBudget::duration(200.0).unwrap());
    let resolved = resolve_profile(&[s1, d1, s2, d2]).unwrap();
    assert_eq!(resolved.motion_budget, MotionBudget::Duration { ms: 200.0 });
    assert_eq!(resolved.temporal_factor, TemporalFactor::Fixed);
}
