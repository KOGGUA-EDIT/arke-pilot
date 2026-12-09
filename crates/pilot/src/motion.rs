//! Global Material Design 3 Emphasized easing curves, frame-driven `AnimTrack`, and GPUI animation helpers.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{Animation, AnyElement, ElementId, IntoElement, Styled, px};

static ANIMATIONS_ENABLED: AtomicBool = AtomicBool::new(true);

/// Enables or disables animations globally.
pub fn set_animations_enabled(enabled: bool) {
    ANIMATIONS_ENABLED.store(enabled, Ordering::Relaxed);
}

/// Returns whether animations are currently enabled.
pub fn animations_enabled() -> bool {
    ANIMATIONS_ENABLED.load(Ordering::Relaxed)
}

/// Evaluates a 1D cubic Bezier easing curve `(x1, y1, x2, y2)` at progress `t` in `[0.0, 1.0]`.
///
/// Solves `B_x(u) = t` via 8 Newton-Raphson iterations with bisection fallback, then returns `B_y(u)`.
pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }

    let sample_x = |u: f32| -> f32 {
        let inv = 1.0 - u;
        3.0 * inv * inv * u * x1 + 3.0 * inv * u * u * x2 + u * u * u
    };
    let sample_dx = |u: f32| -> f32 {
        let inv = 1.0 - u;
        3.0 * inv * inv * x1 + 6.0 * inv * u * (x2 - x1) + 3.0 * u * u * (1.0 - x2)
    };
    let sample_y = |u: f32| -> f32 {
        let inv = 1.0 - u;
        3.0 * inv * inv * u * y1 + 3.0 * inv * u * u * y2 + u * u * u
    };

    let mut lo = 0.0_f32;
    let mut hi = 1.0_f32;
    let mut u = t;

    for _ in 0..8 {
        let x = sample_x(u) - t;
        if x.abs() < 1e-6 {
            return sample_y(u).clamp(0.0, 1.0);
        }
        if x < 0.0 {
            lo = u;
        } else {
            hi = u;
        }
        let dx = sample_dx(u);
        if dx.abs() < 1e-6 {
            u = f32::midpoint(lo, hi);
        } else {
            let next = u - x / dx;
            u = if next > lo && next < hi {
                next
            } else {
                f32::midpoint(lo, hi)
            };
        }
    }

    for _ in 0..16 {
        let x = sample_x(u) - t;
        if x.abs() < 1e-6 {
            break;
        }
        if x < 0.0 {
            lo = u;
        } else {
            hi = u;
        }
        u = f32::midpoint(lo, hi);
    }

    sample_y(u).clamp(0.0, 1.0)
}

/// M3 Emphasized curve: `cubic-bezier(0.20, 0.00, 0.00, 1.00)`.
pub fn emphasized(t: f32) -> f32 {
    cubic_bezier(0.20, 0.00, 0.00, 1.00, t)
}

/// M3 Emphasized Decelerate curve (enter / expand): `cubic-bezier(0.05, 0.70, 0.10, 1.00)`.
pub fn emphasized_decelerate(t: f32) -> f32 {
    cubic_bezier(0.05, 0.70, 0.10, 1.00, t)
}

/// M3 Emphasized Accelerate curve (exit / collapse): `cubic-bezier(0.30, 0.00, 0.80, 0.15)`.
pub fn emphasized_accelerate(t: f32) -> f32 {
    cubic_bezier(0.30, 0.00, 0.80, 0.15, t)
}

/// Which Emphasized curve an [`AnimTrack`] follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurveKind {
    /// Standard M3 Emphasized `(0.20, 0.0, 0.0, 1.0)`.
    Emphasized,
    /// Fast-out slow-in for opening / expanding `(0.05, 0.70, 0.10, 1.00)`.
    EmphasizedDecelerate,
    /// Slow-out fast-in for closing / collapsing `(0.30, 0.00, 0.80, 0.15)`.
    EmphasizedAccelerate,
}

impl CurveKind {
    fn eval(self, t: f32) -> f32 {
        match self {
            Self::Emphasized => emphasized(t),
            Self::EmphasizedDecelerate => emphasized_decelerate(t),
            Self::EmphasizedAccelerate => emphasized_accelerate(t),
        }
    }
}

/// Frame-driven bidirectional animation track with seamless mid-flight reversal.
#[derive(Clone, Debug)]
pub struct AnimTrack {
    start_val: f32,
    target_val: f32,
    current_val: f32,
    started_at: Instant,
    duration: Duration,
    curve: CurveKind,
    running: bool,
}

impl AnimTrack {
    /// Creates a settled track already at `val`.
    pub fn settled(val: f32) -> Self {
        Self {
            start_val: val,
            target_val: val,
            current_val: val,
            started_at: Instant::now(),
            duration: Duration::from_millis(1),
            curve: CurveKind::Emphasized,
            running: false,
        }
    }

    /// Starts animating from `from` to `to` immediately.
    pub fn from_to(from: f32, to: f32, duration_ms: u64, curve: CurveKind) -> Self {
        if !animations_enabled() {
            return Self::settled(to);
        }
        Self {
            start_val: from,
            target_val: to,
            current_val: from,
            started_at: Instant::now(),
            duration: Duration::from_millis(duration_ms.max(1)),
            curve,
            running: (to - from).abs() > 1e-4,
        }
    }

    /// Sets a new target value, seamlessly reversing from `current_val` if mid-flight.
    pub fn set_target(&mut self, target: f32, duration_ms: u64, curve: CurveKind) {
        if !animations_enabled() {
            self.start_val = target;
            self.target_val = target;
            self.current_val = target;
            self.running = false;
            return;
        }
        if (self.target_val - target).abs() < 1e-4 && (self.running || (self.current_val - target).abs() < 1e-4) {
            return;
        }
        self.start_val = self.current_val;
        self.target_val = target;
        self.started_at = Instant::now();
        self.duration = Duration::from_millis(duration_ms.max(1));
        self.curve = curve;
        self.running = (target - self.current_val).abs() > 1e-4;
    }

    /// Animates to `1.0` with Emphasized Decelerate (280ms).
    pub fn open(&mut self) {
        self.set_target(1.0, 280, CurveKind::EmphasizedDecelerate);
    }

    /// Animates to `0.0` with Emphasized Decelerate (240ms) — unified Emphasized curve for both open & close.
    pub fn close(&mut self) {
        self.set_target(0.0, 240, CurveKind::EmphasizedDecelerate);
    }

    /// Returns whether this track is currently animating.
    pub const fn is_running(&self) -> bool {
        self.running
    }

    /// Immediately snaps the track to `val` without animation.
    pub fn snap(&mut self, val: f32) {
        self.start_val = val;
        self.target_val = val;
        self.current_val = val;
        self.running = false;
    }

    /// Advances `current_val` to `now`. Returns `true` if still animating.
    pub fn tick(&mut self, now: Instant) -> bool {
        if !self.running {
            return false;
        }
        if !animations_enabled() {
            self.current_val = self.target_val;
            self.running = false;
            return false;
        }
        let elapsed = now.saturating_duration_since(self.started_at).as_secs_f32();
        let dur = self.duration.as_secs_f32().max(1e-4);
        let t = (elapsed / dur).clamp(0.0, 1.0);
        let eased = self.curve.eval(t);
        self.current_val = self.start_val + (self.target_val - self.start_val) * eased;
        if t >= 1.0 {
            self.current_val = self.target_val;
            self.running = false;
        }
        self.running
    }

    /// Returns the current interpolated value.
    pub const fn value(&self) -> f32 {
        self.current_val
    }

    /// Returns true if the animated surface should remain mounted/visible.
    pub fn is_visible(&self) -> bool {
        self.current_val > 0.008 || self.target_val > 0.5
    }

    /// Returns true if the target state is open (`> 0.5`).
    pub fn is_open(&self) -> bool {
        self.target_val > 0.5
    }
}

fn anim(ms: u64, easing: fn(f32) -> f32) -> Animation {
    let dur = if animations_enabled() {
        Duration::from_millis(ms)
    } else {
        Duration::from_millis(1)
    };
    Animation::new(dur).with_easing(easing)
}

/// Enter / appear animation (320ms, Emphasized Decelerate).
pub fn enter() -> Animation {
    anim(320, emphasized_decelerate)
}

/// Large panel / modal expand animation (380ms, Emphasized Decelerate).
pub fn panel_expand() -> Animation {
    anim(380, emphasized_decelerate)
}

/// Applies a slide-and-fade entrance animation driven by Emphasized Decelerate.
pub fn slide_in<E>(el: E, id: impl Into<ElementId>, dx: f32, dy: f32) -> AnyElement
where
    E: Styled + IntoElement + 'static,
{
    use gpui::AnimationExt as _;
    if !animations_enabled() {
        return el.into_any_element();
    }
    el.with_animation(id, enter(), move |el, t| {
        let inv = 1.0 - t.clamp(0.0, 1.0);
        el.opacity(t.clamp(0.0, 1.0))
            .left(px(dx * inv))
            .top(px(dy * inv))
    })
    .into_any_element()
}

/// Applies a subtle upward pop-in animation for floating panels and modals.
pub fn scale_fade_in<E>(el: E, id: impl Into<ElementId>, dy: f32) -> AnyElement
where
    E: Styled + IntoElement + 'static,
{
    use gpui::AnimationExt as _;
    if !animations_enabled() {
        return el.into_any_element();
    }
    el.with_animation(id, panel_expand(), move |el, t| {
        let p = t.clamp(0.0, 1.0);
        el.opacity(p).top(px(dy * (1.0 - p)))
    })
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints_and_monotonicity() {
        let curves: [fn(f32) -> f32; 3] =
            [emphasized, emphasized_decelerate, emphasized_accelerate];
        let samples = [0.0, 0.25, 0.5, 0.75, 1.0];
        for curve in curves {
            assert!((curve(0.0) - 0.0).abs() < 1e-5);
            assert!((curve(1.0) - 1.0).abs() < 1e-5);
            let mut prev = -0.1_f32;
            for &s in &samples {
                let v = curve(s);
                assert!(v >= prev, "curve must be monotonic at {s}: {v} < {prev}");
                prev = v;
            }
        }
    }

    #[test]
    fn emphasized_decelerate_is_fast_out_slow_in() {
        assert!(
            emphasized_decelerate(0.2) > 0.5,
            "expected fast out at t=0.2, got {}",
            emphasized_decelerate(0.2)
        );
        assert!(
            emphasized_accelerate(0.2) < 0.2,
            "expected slow start for accelerate at t=0.2, got {}",
            emphasized_accelerate(0.2)
        );
    }

    #[test]
    fn anim_track_open_and_midflight_reverse() {
        set_animations_enabled(true);
        let mut track = AnimTrack::settled(0.0);
        track.open();
        let t0 = track.started_at;
        assert!(track.tick(t0 + Duration::from_millis(120)));
        let mid = track.value();
        assert!(mid > 0.5 && mid < 1.0);

        track.close();
        let t1 = track.started_at;
        assert!(track.tick(t1 + Duration::from_millis(80)));
        assert!(track.value() < mid);
        assert!(!track.tick(t1 + Duration::from_millis(250)));
        assert!((track.value() - 0.0).abs() < 1e-4);
    }

    #[test]
    fn anim_track_close_uses_emphasized_decelerate() {
        set_animations_enabled(true);
        let mut track = AnimTrack::settled(1.0);
        track.close();
        let t0 = track.started_at;
        assert!(track.tick(t0 + Duration::from_millis(48)));
        assert!(
            track.value() < 0.5,
            "close should be fast-out slow-in (EmphasizedDecelerate), got {}",
            track.value()
        );
    }
}
