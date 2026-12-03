//! Explicit, deterministic cursor placement in top-level CSS pixels.

/// Validated fixed coordinates or a bounded deterministic seeded policy.
/// This policy never reads system entropy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InitialCursorPolicy {
    min: [u64; 2],
    max: [u64; 2],
    seed: Option<u64>,
}

impl InitialCursorPolicy {
    pub fn fixed(position: [f64; 2]) -> Result<Self, String> {
        Self::new(position, position, None)
    }

    /// Select a point in the inclusive CSS rectangle using SplitMix64.
    pub fn seeded(seed: u64, min: [f64; 2], max: [f64; 2]) -> Result<Self, String> {
        Self::new(min, max, Some(seed))
    }

    fn new(min: [f64; 2], max: [f64; 2], seed: Option<u64>) -> Result<Self, String> {
        for axis in 0..2 {
            if !min[axis].is_finite()
                || !max[axis].is_finite()
                || min[axis] < 0.0
                || max[axis] < min[axis]
            {
                return Err("Initial cursor requires finite nonnegative ordered bounds".into());
            }
        }
        Ok(Self {
            min: min.map(f64::to_bits),
            max: max.map(f64::to_bits),
            seed,
        })
    }

    /// Resolve once for a new Page. Reject bounds outside its viewport; never clamp.
    pub fn resolve(self, viewport: [f64; 2]) -> Result<[f64; 2], String> {
        let min = self.min.map(f64::from_bits);
        let max = self.max.map(f64::from_bits);
        for axis in 0..2 {
            if !viewport[axis].is_finite() || viewport[axis] <= 0.0 || max[axis] >= viewport[axis] {
                return Err("Initial cursor is outside the Page viewport".into());
            }
        }
        let Some(mut seed) = self.seed else {
            return Ok(min);
        };
        Ok(std::array::from_fn(|axis| {
            let fraction = next(&mut seed);
            min[axis] + (max[axis] - min[axis]) * fraction
        }))
    }
}

fn next(seed: &mut u64) -> f64 {
    *seed = seed.wrapping_add(0x9e3779b97f4a7c15);
    let mut value = *seed;
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d049bb133111eb);
    value ^= value >> 31;
    (value >> 11) as f64 / ((1u64 << 53) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_fractional_coordinates_ignore_viewport_scale() {
        let policy = InitialCursorPolicy::fixed([12.25, 30.75]).unwrap();
        assert_eq!(policy.resolve([100.0, 100.0]).unwrap(), [12.25, 30.75]);
        assert_eq!(policy.resolve([200.0, 200.0]).unwrap(), [12.25, 30.75]);
    }

    #[test]
    fn seeded_position_is_repeatable_bounded_and_not_a_constant() {
        let policy = InitialCursorPolicy::seeded(42, [10.25, 20.5], [90.25, 70.5]).unwrap();
        let point = policy.resolve([100.0, 100.0]).unwrap();
        assert_eq!(point, policy.resolve([200.0, 200.0]).unwrap());
        assert!(point[0] > 10.25 && point[0] < 90.25);
        assert!(point[1] > 20.5 && point[1] < 70.5);
        assert_ne!(
            point,
            InitialCursorPolicy::seeded(43, [10.25, 20.5], [90.25, 70.5])
                .unwrap()
                .resolve([100.0, 100.0])
                .unwrap()
        );
        assert_eq!(
            InitialCursorPolicy::seeded(u64::MAX, [3.25, 4.5], [3.25, 4.5])
                .unwrap()
                .resolve([5.0, 5.0])
                .unwrap(),
            [3.25, 4.5]
        );
    }

    #[test]
    fn reject_invalid_bounds_and_resized_viewports() {
        for (min, max) in [
            ([f64::NAN, 0.0], [1.0, 1.0]),
            ([0.0, 0.0], [f64::INFINITY, 1.0]),
            ([-1.0, 0.0], [1.0, 1.0]),
            ([2.0, 0.0], [1.0, 1.0]),
            ([0.0, 2.0], [1.0, 1.0]),
        ] {
            assert!(InitialCursorPolicy::seeded(0, min, max).is_err());
        }
        let policy = InitialCursorPolicy::fixed([20.25, 30.5]).unwrap();
        for viewport in [
            [20.25, 40.0],
            [40.0, 30.5],
            [0.0, 40.0],
            [40.0, -1.0],
            [f64::NAN, 40.0],
            [40.0, f64::INFINITY],
        ] {
            assert!(policy.resolve(viewport).is_err());
        }
    }
}
