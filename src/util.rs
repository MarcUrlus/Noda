//! Small numeric helpers shared by UI layout and interaction code.

/// Clamp an `f32` without panicking on reversed or non-finite bounds.
///
/// `f32::clamp` panics when `min > max` or when either bound is NaN. Layout and
/// gesture code derives those bounds from widget sizes, zoom levels and frame
/// ranges, so a transient tiny panel or stale range must never close the app.
/// Invalid bounds collapse to the smaller available bound, which keeps layout
/// values inside the space that actually exists.
pub fn clamp_f32(value: f32, min: f32, max: f32) -> f32 {
    let min = if min.is_finite() { min } else { 0.0 };
    let max = if max.is_finite() { max } else { min };
    if min <= max {
        if value.is_finite() {
            value.clamp(min, max)
        } else {
            min
        }
    } else {
        max
    }
}

/// Integer equivalent of [`clamp_f32`], for frame ranges and clip edges.
pub fn clamp_i32(value: i32, min: i32, max: i32) -> i32 {
    if min <= max {
        value.clamp(min, max)
    } else {
        max
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reversed_f32_bounds_collapse_instead_of_panicking() {
        assert_eq!(clamp_f32(100.0, 12.0, 6.0), 6.0);
        assert_eq!(clamp_f32(-100.0, 12.0, 6.0), 6.0);
    }

    #[test]
    fn non_finite_f32_bounds_or_value_are_sanitised() {
        assert_eq!(clamp_f32(0.5, 0.0, f32::NAN), 0.0);
        assert_eq!(clamp_f32(0.5, f32::NAN, 1.0), 0.5);
        assert_eq!(clamp_f32(f32::NAN, 0.0, 1.0), 0.0);
    }

    #[test]
    fn reversed_i32_bounds_collapse_instead_of_panicking() {
        assert_eq!(clamp_i32(5, 10, 2), 2);
        assert_eq!(clamp_i32(1, 10, 2), 2);
        assert_eq!(clamp_i32(7, 2, 10), 7);
    }
}
