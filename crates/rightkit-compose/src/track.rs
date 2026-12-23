//! Keyframed tracks and easing. Keyframes are placed at layer-local [`Ticks`].

use serde::{Deserialize, Serialize};

use crate::model::{Rect, Transform};
use crate::ticks::Ticks;

/// A keyframed property. An empty track means "use the property default".
pub type Track<T> = Vec<Keyframe<T>>;

/// Lower bound of the bounce accepted by [`Easing::CameraSpring`]. Values
/// outside it are clamped at evaluation, as ScreenRight's `springProgress` does.
pub const CAMERA_BOUNCE_MAX: f64 = 0.3;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Keyframe<T> {
    /// Layer-local time in ticks.
    #[serde(rename = "at_ticks")]
    pub at: Ticks,
    pub value: T,
    /// Easing of the segment that starts at this keyframe and ends at the next.
    #[serde(default)]
    pub easing: Easing,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Easing {
    #[default]
    Linear,
    /// Holds this keyframe's value until the next keyframe (a step).
    Hold,
    EaseIn,
    EaseOut,
    EaseInOut,
    /// CSS-style cubic bezier with control points `(x1, y1)` and `(x2, y2)`.
    /// `x1` and `x2` must lie in 0..=1.
    CubicBezier {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
    },
    /// Step response of a damped mass-spring released from rest, travelling
    /// from 0 to 1 over the segment. The segment's real duration is the
    /// physical time base: `t = u * span` seconds. The damping ratio is
    /// `damping / (2 * sqrt(stiffness * mass))`. A ratio of 1 or more never
    /// overshoots.
    Spring {
        /// Spring constant; must be positive.
        stiffness: f64,
        /// Non-negative viscous damping coefficient.
        damping: f64,
        /// Positive mass.
        mass: f64,
    },
    /// Half-cosine ease: `0.5 - 0.5 * cos(pi * u)`. Span-independent.
    Cosine,
    /// ScreenRight's camera curve, a unit-time step response that depends on
    /// `u` only. `bounce` is clamped to `0..=0.3`. Zero is critically damped,
    /// `1 - (1 + 9.23u) e^(-9.23u)`. Above zero the response is underdamped
    /// with `zeta = 1 - bounce` and `omega = 6.9 / zeta`, and it overshoots by
    /// up to `e^(-pi zeta / sqrt(1 - zeta^2))`. The endpoint is pinned to
    /// exactly 1 at `u >= 1`, as the source does. Span-independent.
    CameraSpring {
        bounce: f64,
    },
}

impl Easing {
    /// Maps linear progress `u` in 0..=1 to eased progress over a 1000 ms
    /// segment. `Hold` never reaches this function from [`sample`]; it returns
    /// 0 for completeness. Use [`Easing::apply_over`] to supply the real span.
    pub fn apply(self, u: f64) -> f64 {
        self.apply_over(u, Ticks::from_ms(1000))
    }

    /// Maps linear progress `u` in 0..=1 to eased progress over a segment of
    /// `span`. Only [`Easing::Spring`] depends on the span.
    pub fn apply_over(self, u: f64, span: Ticks) -> f64 {
        match self {
            Easing::Linear => u,
            Easing::Hold => 0.0,
            Easing::EaseIn => u * u * u,
            Easing::EaseOut => 1.0 - (1.0 - u).powi(3),
            Easing::EaseInOut => {
                if u < 0.5 {
                    4.0 * u * u * u
                } else {
                    1.0 - (-2.0 * u + 2.0).powi(3) / 2.0
                }
            }
            Easing::CubicBezier { x1, y1, x2, y2 } => bezier_ease(x1, y1, x2, y2, u),
            Easing::Spring {
                stiffness,
                damping,
                mass,
            } => spring_step(stiffness, damping, mass, u * span.to_seconds_f64()),
            Easing::Cosine => 0.5 - 0.5 * (std::f64::consts::PI * u).cos(),
            Easing::CameraSpring { bounce } => camera_spring_step(bounce, u),
        }
    }
}

/// Step response of `m x'' + c x' + k x = k` from rest, at time `t` seconds.
///
/// The closed forms are exact, so sampling is deterministic and needs no
/// integrator. Critically damped and overdamped responses are clamped to
/// 0..=1, so floating-point error cannot overshoot them.
fn spring_step(stiffness: f64, damping: f64, mass: f64, t: f64) -> f64 {
    let omega = (stiffness / mass).sqrt();
    let zeta = damping / (2.0 * (stiffness * mass).sqrt());
    if (zeta - 1.0).abs() < 1e-12 {
        return (1.0 - (1.0 + omega * t) * (-omega * t).exp()).clamp(0.0, 1.0);
    }
    if zeta < 1.0 {
        let damped = omega * (1.0 - zeta * zeta).sqrt();
        let decay = (-zeta * omega * t).exp();
        return 1.0 - decay * ((damped * t).cos() + (zeta * omega / damped) * (damped * t).sin());
    }
    // Overdamped: two real roots, both negative.
    let root = omega * (zeta * zeta - 1.0).sqrt();
    let s1 = -zeta * omega + root;
    let s2 = -zeta * omega - root;
    let x = 1.0 + (s2 * (s1 * t).exp() - s1 * (s2 * t).exp()) / (s1 - s2);
    x.clamp(0.0, 1.0)
}

/// ScreenRight's camera step response over normalised progress `u`. Matches
/// `springProgress` in ScreenRight's `src/postprocess.mjs`, including the
/// endpoint pin: `u <= 0` gives 0 and `u >= 1` gives exactly 1.
fn camera_spring_step(bounce: f64, u: f64) -> f64 {
    if u <= 0.0 {
        return 0.0;
    }
    if u >= 1.0 {
        return 1.0;
    }
    let b = bounce.clamp(0.0, CAMERA_BOUNCE_MAX);
    if b == 0.0 {
        const CRITICAL_OMEGA: f64 = 9.23;
        return 1.0 - (1.0 + CRITICAL_OMEGA * u) * (-CRITICAL_OMEGA * u).exp();
    }
    const SETTLE: f64 = 6.9;
    let zeta = 1.0 - b;
    let omega = SETTLE / zeta;
    let damped = omega * (1.0 - zeta * zeta).sqrt();
    let decay = (-zeta * omega * u).exp();
    1.0 - decay * ((damped * u).cos() + (zeta * omega / damped) * (damped * u).sin())
}

/// Types that can be interpolated between two keyframes.
pub trait Lerp: Copy {
    fn lerp(a: Self, b: Self, u: f64) -> Self;
}

impl Lerp for f64 {
    fn lerp(a: Self, b: Self, u: f64) -> Self {
        a + (b - a) * u
    }
}

impl Lerp for Rect {
    fn lerp(a: Self, b: Self, u: f64) -> Self {
        Rect {
            x: f64::lerp(a.x, b.x, u),
            y: f64::lerp(a.y, b.y, u),
            width: f64::lerp(a.width, b.width, u),
            height: f64::lerp(a.height, b.height, u),
        }
    }
}

impl Lerp for Transform {
    fn lerp(a: Self, b: Self, u: f64) -> Self {
        Transform {
            dx: f64::lerp(a.dx, b.dx, u),
            dy: f64::lerp(a.dy, b.dy, u),
            scale: f64::lerp(a.scale, b.scale, u),
        }
    }
}

/// Samples a track at a layer-local time.
///
/// Before the first keyframe the first value holds; at or after the last
/// keyframe the last value holds. Between keyframes the earlier keyframe's
/// easing shapes the interpolation, and a `Hold` easing keeps its value
/// until the next keyframe. Returns `None` for an empty track.
pub fn sample<T: Lerp>(track: &[Keyframe<T>], local: Ticks) -> Option<T> {
    let first = track.first()?;
    if local <= first.at {
        return Some(first.value);
    }
    let last = track.last()?;
    if local >= last.at {
        return Some(last.value);
    }
    // `first.at < local < last.at`, so the partition point is in 1..len.
    let index = track.partition_point(|k| k.at <= local) - 1;
    let a = &track[index];
    let b = &track[index + 1];
    if a.easing == Easing::Hold {
        return Some(a.value);
    }
    let span = Ticks(b.at.0 - a.at.0);
    let u = (local.0 - a.at.0) as f64 / span.0 as f64;
    Some(T::lerp(a.value, b.value, a.easing.apply_over(u, span)))
}

fn bezier_coord(p1: f64, p2: f64, s: f64) -> f64 {
    let inv = 1.0 - s;
    3.0 * inv * inv * s * p1 + 3.0 * inv * s * s * p2 + s * s * s
}

/// Solves x(s) = u by bisection, then returns y(s). Bisection keeps the
/// result deterministic across hosts; x is monotonic because x1, x2 in 0..=1.
fn bezier_ease(x1: f64, y1: f64, x2: f64, y2: f64, u: f64) -> f64 {
    let (mut lo, mut hi) = (0.0_f64, 1.0_f64);
    for _ in 0..64 {
        let mid = (lo + hi) / 2.0;
        if bezier_coord(x1, x2, mid) < u {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    bezier_coord(y1, y2, (lo + hi) / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        evaluate_ms, Canvas, Composition, Content, Layer, Pattern, Rational, Rgba, Timing,
    };

    const NO_OVERSHOOT: f64 = 1e-6;

    fn grid() -> Vec<f64> {
        (0..1000).map(|i| f64::from(i) / 999.0).collect()
    }

    /// Peak of the step response over the grid.
    fn peak(easing: Easing) -> f64 {
        grid()
            .into_iter()
            .map(|u| easing.apply(u))
            .fold(f64::MIN, f64::max)
    }

    #[test]
    fn cosine_is_a_half_cosine_ease_with_exact_endpoints() {
        let e = Easing::Cosine;
        assert_eq!(e.apply(0.0), 0.0);
        assert!((e.apply(0.5) - 0.5).abs() < 1e-12);
        assert!((e.apply(1.0) - 1.0).abs() < 1e-12);
        let quarter = 0.5 - 0.5 * std::f64::consts::FRAC_PI_4.cos();
        assert!((e.apply(0.25) - quarter).abs() < 1e-12);
        // Symmetric about the midpoint and monotone.
        for u in grid() {
            assert!(
                (e.apply(u) + e.apply(1.0 - u) - 1.0).abs() < 1e-12,
                "symmetry at {u}"
            );
        }
        let mut previous = 0.0;
        for u in grid() {
            let v = e.apply(u);
            assert!(v >= previous - 1e-12, "not monotone at {u}");
            previous = v;
        }
    }

    #[test]
    fn cosine_is_span_independent() {
        let track = vec![
            Keyframe {
                at: Ticks::ZERO,
                value: 0.0_f64,
                easing: Easing::Cosine,
            },
            Keyframe {
                at: Ticks::from_ms(2000),
                value: 1.0,
                easing: Easing::Linear,
            },
        ];
        let mid = sample(&track, Ticks::from_ms(500)).unwrap();
        assert!((mid - Easing::Cosine.apply(0.25)).abs() < 1e-12);
    }

    #[test]
    fn camera_spring_critical_has_exact_endpoints_and_never_overshoots() {
        let e = Easing::CameraSpring { bounce: 0.0 };
        assert_eq!(e.apply(0.0), 0.0);
        assert_eq!(e.apply(1.0), 1.0);
        let mut previous = 0.0_f64;
        for u in grid() {
            let v = e.apply(u);
            assert!(v <= 1.0 + NO_OVERSHOOT, "critical overshoot {v} at {u}");
            assert!(v >= previous - 1e-12, "critical not monotone at {u}");
            previous = v;
        }
    }

    #[test]
    fn camera_spring_critical_matches_the_closed_form() {
        let e = Easing::CameraSpring { bounce: 0.0 };
        for u in [0.1, 0.37, 0.5, 0.9] {
            let expected = 1.0 - (1.0 + 9.23 * u) * (-9.23_f64 * u).exp();
            assert!((e.apply(u) - expected).abs() < 1e-12, "u={u}");
        }
    }

    #[test]
    fn camera_spring_underdamped_endpoints_hold_and_overshoot_is_bounded() {
        for bounce in [0.1, 0.2, 0.3] {
            let e = Easing::CameraSpring { bounce };
            assert_eq!(e.apply(0.0), 0.0, "bounce {bounce} start");
            // The endpoint is pinned to exactly 1, so y(1) is within any tolerance of 1.
            assert_eq!(e.apply(1.0), 1.0, "bounce {bounce} end");

            // The step response of zeta < 1 peaks at 1 + exp(-pi zeta / sqrt(1 - zeta^2)).
            let zeta = 1.0 - bounce;
            let envelope = (-std::f64::consts::PI * zeta / (1.0 - zeta * zeta).sqrt()).exp();
            let observed = peak(e);
            assert!(
                observed > 1.0 + 1e-3,
                "bounce {bounce} should overshoot, peak {observed}"
            );
            assert!(
                observed <= 1.0 + envelope + NO_OVERSHOOT,
                "bounce {bounce} peak {observed} exceeds envelope {}",
                1.0 + envelope
            );
        }
    }

    #[test]
    fn camera_spring_bounce_is_clamped_to_zero_through_point_three() {
        let below = Easing::CameraSpring { bounce: -0.5 };
        let zero = Easing::CameraSpring { bounce: 0.0 };
        let above = Easing::CameraSpring { bounce: 0.9 };
        let max = Easing::CameraSpring { bounce: 0.3 };
        for u in grid() {
            assert_eq!(below.apply(u), zero.apply(u), "below clamps to 0 at {u}");
            assert_eq!(above.apply(u), max.apply(u), "above clamps to 0.3 at {u}");
        }
    }

    #[test]
    fn camera_spring_is_span_independent() {
        let e = Easing::CameraSpring { bounce: 0.15 };
        for span in [1000_u64, 2000, 500] {
            let track = vec![
                Keyframe {
                    at: Ticks::ZERO,
                    value: 0.0_f64,
                    easing: e,
                },
                Keyframe {
                    at: Ticks::from_ms(span),
                    value: 1.0,
                    easing: Easing::Linear,
                },
            ];
            let at_quarter = sample(&track, Ticks::from_ms(span / 4)).unwrap();
            assert!((at_quarter - e.apply(0.25)).abs() < 1e-12, "span {span}");
        }
    }

    #[test]
    fn camera_spring_bounce_must_be_finite_to_validate() {
        let canvas = Canvas {
            width: 640,
            height: 360,
        };
        let mut c = Composition::new(canvas, Rational::new(30, 1), Ticks::from_ms(1000));
        c.layers = vec![Layer {
            id: "bg".into(),
            timing: Timing {
                start: Ticks::ZERO,
                end: Ticks::from_ms(1000),
            },
            transform: Vec::new(),
            opacity: vec![
                Keyframe {
                    at: Ticks::ZERO,
                    value: 0.0,
                    easing: Easing::CameraSpring { bounce: f64::NAN },
                },
                Keyframe {
                    at: Ticks::from_ms(1000),
                    value: 1.0,
                    easing: Easing::Linear,
                },
            ],
            clip: None,
            shadow: None,
            motion_blur: None,
            content: Content::Background {
                pattern: Pattern::Solid {
                    color: Rgba {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: 1.0,
                    },
                },
            },
        }];
        assert!(evaluate_ms(&c, 0).is_err());
    }

    #[test]
    fn easing_serialises_with_kind_tags() {
        assert_eq!(
            serde_json::to_string(&Easing::Cosine).unwrap(),
            r#"{"kind":"cosine"}"#
        );
        assert_eq!(
            serde_json::to_string(&Easing::CameraSpring { bounce: 0.15 }).unwrap(),
            r#"{"kind":"camera_spring","bounce":0.15}"#
        );
        let back: Easing =
            serde_json::from_str(r#"{"kind":"camera_spring","bounce":0.15}"#).unwrap();
        assert_eq!(back, Easing::CameraSpring { bounce: 0.15 });
    }

    const EPS: f64 = 1e-6;

    /// ScreenRight `cameraConformanceVectors()` (archive/screenright-2026-10-08, src/postprocess.mjs):
    /// the 101 samples at u = 0.00, 0.01, ..., 1.00. Columns are `criticalSpring` (bounce 0) and
    /// `panSpring` (bounce 0.15), each rounded to six places by the source.
    const SCREENRIGHT_VECTORS: [(f64, f64, f64); 101] = [
        (0.00, 0.000000, 0.000000),
        (0.01, 0.004006, 0.003147),
        (0.02, 0.015080, 0.012020),
        (0.03, 0.031943, 0.025828),
        (0.04, 0.053490, 0.043848),
        (0.05, 0.078762, 0.065428),
        (0.06, 0.106935, 0.089975),
        (0.07, 0.137302, 0.116957),
        (0.08, 0.169257, 0.145892),
        (0.09, 0.202283, 0.176352),
        (0.10, 0.235943, 0.207953),
        (0.11, 0.269869, 0.240353),
        (0.12, 0.303753, 0.273250),
        (0.13, 0.337337, 0.306377),
        (0.14, 0.370411, 0.339500),
        (0.15, 0.402804, 0.372418),
        (0.16, 0.434380, 0.404953),
        (0.17, 0.465030, 0.436955),
        (0.18, 0.494672, 0.468295),
        (0.19, 0.523246, 0.498867),
        (0.20, 0.550709, 0.528581),
        (0.21, 0.577036, 0.557364),
        (0.22, 0.602213, 0.585161),
        (0.23, 0.626239, 0.611926),
        (0.24, 0.649120, 0.637629),
        (0.25, 0.670872, 0.662247),
        (0.26, 0.691515, 0.685771),
        (0.27, 0.711077, 0.708195),
        (0.28, 0.729588, 0.729523),
        (0.29, 0.747081, 0.749767),
        (0.30, 0.763591, 0.768940),
        (0.31, 0.779155, 0.787063),
        (0.32, 0.793813, 0.804160),
        (0.33, 0.807603, 0.820258),
        (0.34, 0.820564, 0.835387),
        (0.35, 0.832736, 0.849578),
        (0.36, 0.844156, 0.862866),
        (0.37, 0.854862, 0.875284),
        (0.38, 0.864892, 0.886868),
        (0.39, 0.874281, 0.897656),
        (0.40, 0.883065, 0.907682),
        (0.41, 0.891278, 0.916984),
        (0.42, 0.898951, 0.925598),
        (0.43, 0.906117, 0.933559),
        (0.44, 0.912804, 0.940902),
        (0.45, 0.919042, 0.947663),
        (0.46, 0.924858, 0.953874),
        (0.47, 0.930277, 0.959568),
        (0.48, 0.935325, 0.964777),
        (0.49, 0.940025, 0.969531),
        (0.50, 0.944399, 0.973860),
        (0.51, 0.948468, 0.977792),
        (0.52, 0.952252, 0.981353),
        (0.53, 0.955769, 0.984570),
        (0.54, 0.959037, 0.987468),
        (0.55, 0.962072, 0.990068),
        (0.56, 0.964891, 0.992395),
        (0.57, 0.967507, 0.994469),
        (0.58, 0.969935, 0.996309),
        (0.59, 0.972188, 0.997935),
        (0.60, 0.974277, 0.999364),
        (0.61, 0.976214, 1.000613),
        (0.62, 0.978009, 1.001697),
        (0.63, 0.979673, 1.002631),
        (0.64, 0.981214, 1.003428),
        (0.65, 0.982641, 1.004101),
        (0.66, 0.983963, 1.004663),
        (0.67, 0.985187, 1.005123),
        (0.68, 0.986319, 1.005492),
        (0.69, 0.987367, 1.005780),
        (0.70, 0.988337, 1.005996),
        (0.71, 0.989233, 1.006146),
        (0.72, 0.990063, 1.006240),
        (0.73, 0.990830, 1.006283),
        (0.74, 0.991538, 1.006282),
        (0.75, 0.992193, 1.006242),
        (0.76, 0.992799, 1.006169),
        (0.77, 0.993358, 1.006068),
        (0.78, 0.993875, 1.005942),
        (0.79, 0.994352, 1.005796),
        (0.80, 0.994793, 1.005633),
        (0.81, 0.995199, 1.005456),
        (0.82, 0.995575, 1.005269),
        (0.83, 0.995922, 1.005073),
        (0.84, 0.996242, 1.004872),
        (0.85, 0.996537, 1.004666),
        (0.86, 0.996809, 1.004458),
        (0.87, 0.997061, 1.004250),
        (0.88, 0.997292, 1.004042),
        (0.89, 0.997506, 1.003836),
        (0.90, 0.997703, 1.003634),
        (0.91, 0.997885, 1.003434),
        (0.92, 0.998052, 1.003240),
        (0.93, 0.998207, 1.003051),
        (0.94, 0.998349, 1.002867),
        (0.95, 0.998480, 1.002689),
        (0.96, 0.998601, 1.002518),
        (0.97, 0.998713, 1.002353),
        (0.98, 0.998815, 1.002195),
        (0.99, 0.998910, 1.002044),
        (1.00, 1.000000, 1.000000),
    ];

    /// ScreenRight `criticalSpring`: zeta = 1, omega = 9.23.
    fn critical_spring() -> Easing {
        Easing::Spring {
            stiffness: 9.23 * 9.23,
            damping: 2.0 * 9.23,
            mass: 1.0,
        }
    }

    /// ScreenRight `spring` with bounce 0.15: zeta = 0.85, omega = 6.9 / zeta.
    fn pan_spring() -> Easing {
        let zeta = 0.85_f64;
        let omega = 6.9 / zeta;
        Easing::Spring {
            stiffness: omega * omega,
            damping: 2.0 * zeta * omega,
            mass: 1.0,
        }
    }

    /// Samples a 0 -> 1 segment of `span_ms` with the given easing at `local` ms.
    fn segment(easing: Easing, span_ms: u64, local: u64) -> f64 {
        let track = vec![
            Keyframe {
                at: Ticks::from_ms(0),
                value: 0.0,
                easing,
            },
            Keyframe {
                at: Ticks::from_ms(span_ms),
                value: 1.0,
                easing: Easing::Linear,
            },
        ];
        sample(&track, Ticks::from_ms(local)).expect("non-empty track")
    }

    #[test]
    fn spring_matches_screenright_critical_spring_vectors() {
        for (index, (u, critical, _)) in SCREENRIGHT_VECTORS.iter().enumerate() {
            let local = index as u64 * 10;
            let got = segment(critical_spring(), 1000, local);
            assert!(
                (got - critical).abs() < EPS,
                "criticalSpring at u={u}: got {got}, ScreenRight {critical}"
            );
        }
    }

    #[test]
    fn spring_matches_screenright_pan_spring_vectors() {
        for (index, (u, _, pan)) in SCREENRIGHT_VECTORS.iter().enumerate() {
            let local = index as u64 * 10;
            let got = segment(pan_spring(), 1000, local);
            assert!(
                (got - pan).abs() < EPS,
                "panSpring (bounce 0.15) at u={u}: got {got}, ScreenRight {pan}"
            );
        }
    }

    #[test]
    fn critically_damped_spring_never_overshoots_and_is_monotonic() {
        // zeta = 1 exactly: damping = 2 * sqrt(stiffness * mass).
        let easing = Easing::Spring {
            stiffness: 100.0,
            damping: 20.0,
            mass: 1.0,
        };
        let mut previous = 0.0_f64;
        for local in 0..=1000 {
            let v = segment(easing, 1000, local);
            assert!(v <= 1.0, "overshoot {v} at {local} ms");
            assert!(v >= previous - 1e-12, "not monotonic at {local} ms");
            previous = v;
        }
    }

    #[test]
    fn overdamped_spring_is_monotonic_and_slower_than_critical() {
        let over = Easing::Spring {
            stiffness: 100.0,
            damping: 40.0,
            mass: 1.0,
        };
        let critical = critical_spring();
        let mut previous = 0.0_f64;
        for local in 0..=1000 {
            let v = segment(over, 1000, local);
            assert!(
                v <= 1.0 && v >= previous - 1e-12,
                "overdamped not monotonic at {local}"
            );
            previous = v;
        }
        assert!(segment(over, 1000, 300) < segment(critical, 1000, 300));
    }

    #[test]
    fn underdamped_spring_overshoots_as_configured() {
        let easing = Easing::Spring {
            stiffness: 100.0,
            damping: 4.0,
            mass: 1.0,
        };
        let peak = (0..=1000)
            .map(|local| segment(easing, 1000, local))
            .fold(0.0_f64, f64::max);
        assert!(peak > 1.1, "expected overshoot, peak was {peak}");
    }

    #[test]
    fn spring_runs_in_real_time_from_the_segment_start() {
        // t = u * span / 1000 equals local_ms / 1000, so a spring reads the same
        // value at a given local time whatever the segment's span.
        let easing = pan_spring();
        for local in [100_u64, 250, 500, 800] {
            let short = segment(easing, 1000, local);
            let long = segment(easing, 2000, local);
            assert!(
                (short - long).abs() < EPS,
                "real-time mismatch at {local} ms"
            );
        }
    }

    // --- ScreenRight camera conformance (fixture in tests/fixtures) -------------

    mod camera_conformance {
        use super::*;

        const TOLERANCE: f64 = 1e-6;

        fn round6(v: f64) -> f64 {
            (v * 1e6).round() / 1e6
        }

        struct Vector {
            u: f64,
            cosine: f64,
            critical: f64,
            pan: f64,
        }

        fn load_vectors() -> Vec<Vector> {
            let path = concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/camera_conformance.json"
            );
            let text = std::fs::read_to_string(path)
                .unwrap_or_else(|e| panic!("camera conformance fixture {path}: {e}"));
            let doc: serde_json::Value = serde_json::from_str(&text).expect("fixture is JSON");
            doc["vectors"]
                .as_array()
                .expect("vectors array")
                .iter()
                .map(|row| Vector {
                    u: row["u"].as_f64().expect("u"),
                    cosine: row["cosine"].as_f64().expect("cosine"),
                    critical: row["criticalSpring"].as_f64().expect("criticalSpring"),
                    pan: row["panSpring"].as_f64().expect("panSpring"),
                })
                .collect()
        }

        #[test]
        fn cosine_matches_screenright_vectors() {
            for row in load_vectors() {
                let got = round6(Easing::Cosine.apply(row.u));
                assert!(
                    (got - row.cosine).abs() <= TOLERANCE,
                    "cosine at u={}: got {got}, ScreenRight {}",
                    row.u,
                    row.cosine
                );
            }
        }

        #[test]
        fn critical_camera_spring_matches_screenright_vectors() {
            for row in load_vectors() {
                let got = round6(Easing::CameraSpring { bounce: 0.0 }.apply(row.u));
                assert!(
                    (got - row.critical).abs() <= TOLERANCE,
                    "criticalSpring at u={}: got {got}, ScreenRight {}",
                    row.u,
                    row.critical
                );
            }
        }

        #[test]
        fn pan_camera_spring_matches_screenright_vectors() {
            for row in load_vectors() {
                let got = round6(Easing::CameraSpring { bounce: 0.15 }.apply(row.u));
                assert!(
                    (got - row.pan).abs() <= TOLERANCE,
                    "panSpring (bounce 0.15) at u={}: got {got}, ScreenRight {}",
                    row.u,
                    row.pan
                );
            }
        }
    }
}
