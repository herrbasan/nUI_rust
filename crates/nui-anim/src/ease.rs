//! The ease catalog (§6).

/// Direction of an easing curve.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dir {
    In,
    Out,
    InOut,
}

/// An easing curve.
///
/// The variants are the storage; the constructors (`Ease::power2().out()`)
/// are the API.
#[derive(Clone, Copy, Debug)]
pub enum Ease {
    Linear,
    /// `exponent` is the polynomial degree: 2..=5 (power1=quad .. power4=quint).
    Power { exponent: u8, dir: Dir },
    Expo(Dir),
    Circ(Dir),
    Sine(Dir),
    Back { dir: Dir, overshoot: f32 },
    Elastic {
        dir: Dir,
        amplitude: f32,
        period: f32,
    },
    Bounce(Dir),
    /// Quantized steps: `floor(t * n) / n`.
    Steps(u32),
    CubicBezier(f32, f32, f32, f32),
    Custom(fn(f32) -> f32),
}

/// A direction-less ease, waiting for `.ease_in()` / `.out()` / `.in_out()`.
#[derive(Clone, Copy, Debug)]
pub struct EaseBuilder {
    kind: EaseKind,
}

#[derive(Clone, Copy, Debug)]
enum EaseKind {
    Power(u8),
    Expo,
    Circ,
    Sine,
    Back(f32),
    Elastic(f32, f32),
    Bounce,
}

impl EaseBuilder {
    /// Accelerate from zero (slow start, fast finish reversed).
    pub fn ease_in(self) -> Ease {
        match self.kind {
            EaseKind::Power(e) => Ease::Power {
                exponent: e,
                dir: Dir::In,
            },
            EaseKind::Expo => Ease::Expo(Dir::In),
            EaseKind::Circ => Ease::Circ(Dir::In),
            EaseKind::Sine => Ease::Sine(Dir::In),
            EaseKind::Back(o) => Ease::Back {
                dir: Dir::In,
                overshoot: o,
            },
            EaseKind::Elastic(a, p) => Ease::Elastic {
                dir: Dir::In,
                amplitude: a,
                period: p,
            },
            EaseKind::Bounce => Ease::Bounce(Dir::In),
        }
    }

    /// Decelerate to the target (fast start, soft landing).
    pub fn out(self) -> Ease {
        match self.kind {
            EaseKind::Power(e) => Ease::Power {
                exponent: e,
                dir: Dir::Out,
            },
            EaseKind::Expo => Ease::Expo(Dir::Out),
            EaseKind::Circ => Ease::Circ(Dir::Out),
            EaseKind::Sine => Ease::Sine(Dir::Out),
            EaseKind::Back(o) => Ease::Back {
                dir: Dir::Out,
                overshoot: o,
            },
            EaseKind::Elastic(a, p) => Ease::Elastic {
                dir: Dir::Out,
                amplitude: a,
                period: p,
            },
            EaseKind::Bounce => Ease::Bounce(Dir::Out),
        }
    }

    /// Symmetric accelerate-then-decelerate.
    pub fn in_out(self) -> Ease {
        match self.kind {
            EaseKind::Power(e) => Ease::Power {
                exponent: e,
                dir: Dir::InOut,
            },
            EaseKind::Expo => Ease::Expo(Dir::InOut),
            EaseKind::Circ => Ease::Circ(Dir::InOut),
            EaseKind::Sine => Ease::Sine(Dir::InOut),
            EaseKind::Back(o) => Ease::Back {
                dir: Dir::InOut,
                overshoot: o,
            },
            EaseKind::Elastic(a, p) => Ease::Elastic {
                dir: Dir::InOut,
                amplitude: a,
                period: p,
            },
            EaseKind::Bounce => Ease::Bounce(Dir::InOut),
        }
    }
}

impl Ease {
    pub fn linear() -> Ease {
        Ease::Linear
    }

    /// Explicit alias for [`Ease::Linear`].
    pub fn none() -> Ease {
        Ease::Linear
    }

    // Strength ladder above linear: polynomial degree is `level + 1` (power1 is Quad).
    /// Quad (`t^2`).
    pub fn power1() -> EaseBuilder {
        EaseBuilder {
            kind: EaseKind::Power(2),
        }
    }
    /// Cubic (`t^3`).
    pub fn power2() -> EaseBuilder {
        EaseBuilder {
            kind: EaseKind::Power(3),
        }
    }
    /// Quart (`t^4`).
    pub fn power3() -> EaseBuilder {
        EaseBuilder {
            kind: EaseKind::Power(4),
        }
    }
    /// Quint (`t^5`).
    pub fn power4() -> EaseBuilder {
        EaseBuilder {
            kind: EaseKind::Power(5),
        }
    }
    pub fn expo() -> EaseBuilder {
        EaseBuilder {
            kind: EaseKind::Expo,
        }
    }
    pub fn circ() -> EaseBuilder {
        EaseBuilder {
            kind: EaseKind::Circ,
        }
    }
    pub fn sine() -> EaseBuilder {
        EaseBuilder {
            kind: EaseKind::Sine,
        }
    }

    /// Quantized curve with `n` discrete levels.
    pub fn steps(n: u32) -> Ease {
        assert!(n > 0, "nui-anim: steps ease needs n > 0");
        Ease::Steps(n)
    }
    pub fn back(overshoot: f32) -> EaseBuilder {
        assert!(
            overshoot.is_finite(),
            "nui-anim: back ease overshoot must be finite"
        );
        EaseBuilder {
            kind: EaseKind::Back(overshoot),
        }
    }
    pub fn elastic(amplitude: f32, period: f32) -> EaseBuilder {
        assert!(
            amplitude.is_finite() && amplitude >= 0.0,
            "nui-anim: elastic ease amplitude must be finite and >= 0"
        );
        assert!(
            period.is_finite() && period > 0.0,
            "nui-anim: elastic ease period must be finite and > 0"
        );
        EaseBuilder {
            kind: EaseKind::Elastic(amplitude, period),
        }
    }
    pub fn bounce() -> EaseBuilder {
        EaseBuilder {
            kind: EaseKind::Bounce,
        }
    }

    /// An exact CSS `cubic-bezier(x1, y1, x2, y2)` curve.
    ///
    /// `x1` and `x2` must lie in `0.0..=1.0`; outside that range the curve is
    /// not monotonic in x and the solver would diverge.
    pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32) -> Ease {
        assert!(
            x1.is_finite() && y1.is_finite() && x2.is_finite() && y2.is_finite(),
            "nui-anim: cubic-bezier control points must be finite"
        );
        assert!(
            (0.0..=1.0).contains(&x1) && (0.0..=1.0).contains(&x2),
            "nui-anim: cubic-bezier x control points must be in 0.0..=1.0 (got {}, {})",
            x1,
            x2
        );
        Ease::CubicBezier(x1, y1, x2, y2)
    }

    pub fn custom(f: fn(f32) -> f32) -> Ease {
        Ease::Custom(f)
    }

    /// Evaluate the curve at `t` (clamped to `0.0..=1.0`).
    pub fn apply(&self, t: f32) -> f32 {
        assert!(t.is_finite(), "nui-anim: ease input t must be finite");
        let t = t.clamp(0.0, 1.0);
        match self {
            Ease::Linear => t,
            Ease::Power { exponent, dir } => {
                let e = (*exponent).max(2) as f32;
                match dir {
                    Dir::In => t.powf(e),
                    Dir::Out => 1.0 - (1.0 - t).powf(e),
                    Dir::InOut => {
                        if t < 0.5 {
                            (2.0 * t).powf(e) / 2.0
                        } else {
                            1.0 - (2.0 - 2.0 * t).powf(e) / 2.0
                        }
                    }
                }
            }
            Ease::Expo(dir) => match dir {
                Dir::In => {
                    if t <= 0.0 {
                        0.0
                    } else {
                        2.0f32.powf(10.0 * (t - 1.0))
                    }
                }
                Dir::Out => {
                    if t >= 1.0 {
                        1.0
                    } else {
                        1.0 - 2.0f32.powf(-10.0 * t)
                    }
                }
                Dir::InOut => {
                    if t <= 0.0 {
                        0.0
                    } else if t >= 1.0 {
                        1.0
                    } else if t < 0.5 {
                        2.0f32.powf(20.0 * t - 10.0) / 2.0
                    } else {
                        (2.0 - 2.0f32.powf(10.0 - 20.0 * t)) / 2.0
                    }
                }
            },
            Ease::Circ(dir) => match dir {
                Dir::In => 1.0 - (1.0 - t * t).max(0.0).sqrt(),
                Dir::Out => (1.0 - (t - 1.0) * (t - 1.0)).max(0.0).sqrt(),
                Dir::InOut => {
                    if t < 0.5 {
                        (1.0 - (1.0 - 4.0 * t * t).max(0.0).sqrt()) / 2.0
                    } else {
                        ((1.0 - (-2.0 * t + 2.0) * (-2.0 * t + 2.0)).max(0.0).sqrt() + 1.0) / 2.0
                    }
                }
            },
            Ease::Sine(dir) => match dir {
                Dir::In => 1.0 - (t * core::f32::consts::FRAC_PI_2).cos(),
                Dir::Out => (t * core::f32::consts::FRAC_PI_2).sin(),
                Dir::InOut => -((core::f32::consts::PI * t).cos() - 1.0) / 2.0,
            },
            Ease::Back { dir, overshoot } => {
                let s = *overshoot;
                match dir {
                    Dir::In => t * t * ((s + 1.0) * t - s),
                    Dir::Out => {
                        let u = t - 1.0;
                        1.0 + u * u * ((s + 1.0) * u + s)
                    }
                    Dir::InOut => {
                        if t < 0.5 {
                            let u = 2.0 * t;
                            0.5 * (u * u * ((s + 1.0) * u - s))
                        } else {
                            let u = 2.0 * t - 2.0;
                            0.5 * (u * u * ((s + 1.0) * u + s) + 2.0)
                        }
                    }
                }
            }
            Ease::Elastic {
                dir,
                amplitude,
                period,
            } => match dir {
                Dir::In => 1.0 - elastic_out(1.0 - t, *amplitude, *period),
                Dir::Out => elastic_out(t, *amplitude, *period),
                Dir::InOut => {
                    if t < 0.5 {
                        0.5 * (1.0 - elastic_out(1.0 - 2.0 * t, *amplitude, *period))
                    } else {
                        0.5 * (1.0 + elastic_out(2.0 * t - 1.0, *amplitude, *period))
                    }
                }
            },
            Ease::Bounce(dir) => match dir {
                Dir::In => 1.0 - bounce_out(1.0 - t),
                Dir::Out => bounce_out(t),
                Dir::InOut => {
                    if t < 0.5 {
                        (1.0 - bounce_out(1.0 - 2.0 * t)) / 2.0
                    } else {
                        (1.0 + bounce_out(2.0 * t - 1.0)) / 2.0
                    }
                }
            },
            Ease::Steps(n) => {
                if t <= 0.0 {
                    0.0
                } else if t >= 1.0 {
                    1.0
                } else {
                    (t * *n as f32).floor() / *n as f32
                }
            }
            Ease::CubicBezier(x1, y1, x2, y2) => cubic_bezier_value(*x1, *y1, *x2, *y2, t),
            Ease::Custom(f) => f(t),
        }
    }
}

fn elastic_out(t: f32, amplitude: f32, period: f32) -> f32 {
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    let a = amplitude.max(1.0);
    let p = period.min(1.0);
    // With an amplitude above 1 the oscillation has to be shifted, or the
    // curve starts below zero instead of at zero.
    let s = if a > 1.0 {
        p / (2.0 * core::f32::consts::PI) * (1.0 / a).asin()
    } else {
        p / 4.0
    };
    a * 2.0f32.powf(-10.0 * t) * ((t - s) * (2.0 * core::f32::consts::PI) / p).sin() + 1.0
}

fn bounce_out(t: f32) -> f32 {
    let n = 7.5625;
    let d = 2.75;
    if t < 1.0 / d {
        n * t * t
    } else if t < 2.0 / d {
        let u = t - 1.5 / d;
        n * u * u + 0.75
    } else if t < 2.5 / d {
        let u = t - 2.25 / d;
        n * u * u + 0.9375
    } else {
        let u = t - 2.625 / d;
        n * u * u + 0.984375
    }
}

/// Solve the CSS cubic-bezier curve for `x = t` and return the matching `y`.
///
/// Newton-Raphson with a bisection fallback.
fn cubic_bezier_value(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    let cx = 3.0 * x1;
    let bx = 3.0 * (x2 - x1) - cx;
    let ax = 1.0 - cx - bx;
    let cy = 3.0 * y1;
    let by = 3.0 * (y2 - y1) - cy;
    let ay = 1.0 - cy - by;

    let sample_x = |u: f32| ((ax * u + bx) * u + cx) * u;
    let sample_y = |u: f32| ((ay * u + by) * u + cy) * u;
    let slope_x = |u: f32| (3.0 * ax * u + 2.0 * bx) * u + cx;

    let mut u = t;
    for _ in 0..8 {
        let x = sample_x(u) - t;
        if x.abs() < 1e-6 {
            return sample_y(u);
        }
        let d = slope_x(u);
        if d.abs() < 1e-6 {
            break;
        }
        u -= x / d;
        if !(0.0..=1.0).contains(&u) {
            break;
        }
    }

    // Bisection fallback on [0, 1].
    let mut lo = 0.0f32;
    let mut hi = 1.0f32;
    u = t;
    for _ in 0..40 {
        let x = sample_x(u);
        if (x - t).abs() < 1e-6 {
            break;
        }
        if x < t {
            lo = u;
        } else {
            hi = u;
        }
        u = (lo + hi) * 0.5;
    }
    sample_y(u)
}
