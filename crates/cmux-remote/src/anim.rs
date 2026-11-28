//! The SwiftUI animation curves the ported views use.

use std::f64::consts::TAU;

/// `.spring(response:dampingFraction:)`, started at rest with no initial velocity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring {
    /// Period of the undamped oscillation, in seconds.
    pub response: f64,
    /// Damping ratio; 1 is critically damped. Values above 1 are treated as 1.
    pub damping_fraction: f64,
}

/// The tab switch in `FloatingTabBar`: `.spring(response: 0.32, dampingFraction: 0.86)`.
pub const TAB_SPRING: Spring = Spring {
    response: 0.32,
    damping_fraction: 0.86,
};

/// Sheet presentation and detent changes, shared by the surface drawer and the action sheet.
/// UIKit does not publish its sheet curve; this is a critically damped spring of about the
/// same length.
pub const SHEET_SPRING: Spring = Spring {
    response: 0.42,
    damping_fraction: 1.0,
};

/// How close to its target a spring must stay to count as settled.
const SETTLE_TOLERANCE: f64 = 0.001;

impl Spring {
    /// Progress from 0 to 1, `t` seconds after the animation started. An underdamped spring
    /// overshoots 1 a little before it settles, as in SwiftUI.
    pub fn value(&self, t: f64) -> f64 {
        if t <= 0.0 {
            return 0.0;
        }
        let w0 = TAU / self.response;
        let z = self.damping_fraction;
        if z < 1.0 {
            let root = (1.0 - z * z).sqrt();
            let wd = w0 * root;
            1.0 - (-z * w0 * t).exp() * ((wd * t).cos() + z / root * (wd * t).sin())
        } else {
            1.0 - (-w0 * t).exp() * (1.0 + w0 * t)
        }
    }

    /// Seconds until the spring stays within 0.1% of its target.
    pub fn settle_time(&self) -> f64 {
        let w0 = TAU / self.response;
        let z = self.damping_fraction;
        if z < 1.0 {
            // The decay envelope of the underdamped solution.
            let envelope = 1.0 / (1.0 - z * z).sqrt();
            return (envelope / SETTLE_TOLERANCE).ln() / (z * w0);
        }
        // Critically damped: the gap `(1 + x) e^-x` falls monotonically in `x = w0 t`.
        let (mut lo, mut hi) = (0.0, 50.0);
        for _ in 0..60 {
            let mid = f64::midpoint(lo, hi);
            if (1.0 + mid) * (-mid).exp() > SETTLE_TOLERANCE {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        hi / w0
    }
}

/// `.easeOut(duration:)`: the cubic Bézier `(0, 0, 0.58, 1)` at `t` in 0..=1.
pub fn ease_out(t: f64) -> f64 {
    cubic_bezier(0.0, 0.0, 0.58, 1.0, t)
}

/// A CSS-style timing curve through `(0, 0)`, `(x1, y1)`, `(x2, y2)`, `(1, 1)`, at `x`.
fn cubic_bezier(x1: f64, y1: f64, x2: f64, y2: f64, x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    let curve = |a: f64, b: f64, s: f64| {
        let r = 1.0 - s;
        3.0 * r * r * s * a + 3.0 * r * s * s * b + s * s * s
    };
    // Bisection on the x curve, which rises monotonically for these control points.
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..40 {
        let mid = f64::midpoint(lo, hi);
        if curve(x1, x2, mid) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    curve(y1, y2, f64::midpoint(lo, hi))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_spring_starts_at_zero_and_settles_at_one() {
        assert_eq!(TAB_SPRING.value(0.0), 0.0);
        assert!(TAB_SPRING.value(0.05) > 0.0);
        let settle = TAB_SPRING.settle_time();
        assert!((0.40..0.50).contains(&settle), "{settle}");
        assert!((TAB_SPRING.value(settle) - 1.0).abs() <= SETTLE_TOLERANCE * 1.5);
        // A damping fraction of 0.86 overshoots by about half a percent.
        let peak = (1..200)
            .map(|i| TAB_SPRING.value(f64::from(i) / 200.0))
            .fold(0.0, f64::max);
        assert!(peak > 1.0 && peak < 1.01, "{peak}");
    }

    #[test]
    fn a_critically_damped_spring_never_overshoots() {
        let spring = Spring {
            response: 0.42,
            damping_fraction: 1.0,
        };
        let settle = spring.settle_time();
        assert!((0.55..0.70).contains(&settle), "{settle}");
        assert!((spring.value(settle) - 1.0).abs() <= SETTLE_TOLERANCE * 1.01);
        assert!((1..400).all(|i| spring.value(f64::from(i) / 100.0) <= 1.0));
    }

    #[test]
    fn ease_out_matches_the_bezier_end_points() {
        assert!(ease_out(0.0).abs() < 1e-9);
        assert!((ease_out(1.0) - 1.0).abs() < 1e-9);
        // Ease-out runs ahead of linear.
        assert!(ease_out(0.25) > 0.25 && ease_out(0.5) > 0.5);
    }
}
