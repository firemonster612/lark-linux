use std::time::{Duration, Instant};

use gpui::{App, Window};

// For unit mass the exponential envelope decays as exp(-ζ * sqrt(k) * t),
// so k = (decay / (ζ * settle_seconds))². The critical response needs more
// decay to reach the resting thresholds because it also has a linear term.
pub const SNAPPY: Spring = preset(0.220, 1.0, 10.0);
/// Menus: grows and shrinks in about a tenth of a second.
pub const QUICK: Spring = preset(0.120, 1.0, 10.0);
/// Wheel notches: each eases to its target in about 150 ms.
pub const WHEEL: Spring = preset(0.160, 1.0, 10.0);

const POSITION_EPSILON: f64 = 0.001;
const VELOCITY_EPSILON: f64 = 0.02;
const MAX_SUBSTEP: Duration = Duration::from_millis(4);
const MAX_FRAME: Duration = Duration::from_millis(64);

const fn preset(settle_seconds: f32, damping_ratio: f32, decay: f32) -> Spring {
    let frequency = decay / (damping_ratio * settle_seconds);
    Spring::with(0., frequency * frequency, damping_ratio)
}

/// A damped spring with unit mass, holding one value.
pub struct Spring {
    // Keep the offset from the target so subpixel steps survive at large coordinates.
    displacement: f64,
    target: f32,
    velocity: f64,
    stiffness: f32,
    damping_ratio: f32,
    last_step: Option<Instant>,
}

impl Spring {
    pub fn new(value: f32) -> Self {
        Self {
            target: value,
            ..SNAPPY
        }
    }

    /// Both parameters must be finite. Stiffness must be positive and the
    /// damping ratio nonnegative.
    pub const fn with(value: f32, stiffness: f32, damping_ratio: f32) -> Self {
        assert!(stiffness.is_finite() && stiffness > 0.);
        assert!(damping_ratio.is_finite() && damping_ratio >= 0.);
        Self {
            displacement: 0.,
            target: value,
            velocity: 0.,
            stiffness,
            damping_ratio,
            last_step: None,
        }
    }

    /// Retarget without changing the displayed value or its velocity.
    pub fn set(&mut self, target: f32) {
        if self.target != target {
            self.displacement += f64::from(self.target) - f64::from(target);
            self.target = target;
            self.last_step = None;
        }
    }

    pub fn jump(&mut self, value: f32) {
        self.displacement = 0.;
        self.target = value;
        self.velocity = 0.;
        self.last_step = None;
    }

    pub fn value(&self) -> f32 {
        (f64::from(self.target) + self.displacement) as f32
    }

    pub fn target(&self) -> f32 {
        self.target
    }

    #[cfg(test)]
    pub fn velocity(&self) -> f32 {
        self.velocity as f32
    }

    pub fn settled(&self) -> bool {
        self.displacement.abs() < POSITION_EPSILON && self.velocity.abs() < VELOCITY_EPSILON
    }

    pub fn advance(&mut self, dt: Duration) {
        let mut remaining = dt.min(MAX_FRAME);
        while !remaining.is_zero() && !self.settled() {
            let substep = remaining.min(MAX_SUBSTEP);
            self.integrate(substep.as_secs_f64());
            remaining -= substep;
        }
        if self.settled() {
            self.jump(self.target);
        }
    }

    fn integrate(&mut self, seconds: f64) {
        let stiffness = f64::from(self.stiffness);
        let ratio = f64::from(self.damping_ratio);
        let decay = ratio * stiffness.sqrt();
        let frequency = (stiffness * (1. - ratio * ratio).abs()).sqrt();

        // Closed-form coefficients for x'' + 2 * decay * x' + stiffness * x = 0.
        let (cosine, sine) = if ratio < 1. {
            let envelope = (-decay * seconds).exp();
            let (sine, cosine) = (frequency * seconds).sin_cos();
            (envelope * cosine, envelope * sine / frequency)
        } else if ratio == 1. {
            let envelope = (-decay * seconds).exp();
            (envelope, envelope * seconds)
        } else {
            let fast_rate = decay + frequency;
            let slow = (-stiffness / fast_rate * seconds).exp();
            let fast = (-fast_rate * seconds).exp();
            ((slow + fast) / 2., (slow - fast) / (2. * frequency))
        };
        let (displacement, velocity) = (self.displacement, self.velocity);
        self.displacement = displacement * (cosine + decay * sine) + velocity * sine;
        self.velocity = velocity * (cosine - decay * sine) - displacement * stiffness * sine;
    }

    pub fn step(&mut self, now: Instant) -> f32 {
        let dt = self
            .last_step
            .replace(now)
            .map_or(Duration::ZERO, |last| now.saturating_duration_since(last));
        self.advance(dt);
        self.value()
    }

    pub fn tick(&mut self, window: &mut Window, cx: &App) -> f32 {
        if !super::enabled(cx) {
            self.jump(self.target);
            return self.value();
        }
        let value = self.step(Instant::now());
        if !self.settled() {
            window.request_animation_frame();
        }
        value
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Four springs that share a frame time.
pub struct SpringRect {
    x: Spring,
    y: Spring,
    width: Spring,
    height: Spring,
}

impl SpringRect {
    pub fn new(rect: Rect) -> Self {
        Self {
            x: Spring::new(rect.x),
            y: Spring::new(rect.y),
            width: Spring::new(rect.width),
            height: Spring::new(rect.height),
        }
    }

    pub fn set(&mut self, rect: Rect) {
        self.x.set(rect.x);
        self.y.set(rect.y);
        self.width.set(rect.width);
        self.height.set(rect.height);
    }

    pub fn jump(&mut self, rect: Rect) {
        self.x.jump(rect.x);
        self.y.jump(rect.y);
        self.width.jump(rect.width);
        self.height.jump(rect.height);
    }

    pub fn settled(&self) -> bool {
        self.x.settled() && self.y.settled() && self.width.settled() && self.height.settled()
    }

    pub fn step(&mut self, now: Instant) -> Rect {
        Rect {
            x: self.x.step(now),
            y: self.y.step(now),
            width: self.width.step(now),
            height: self.height.step(now),
        }
    }

    pub fn tick(&mut self, window: &mut Window, cx: &App) -> Rect {
        if !super::enabled(cx) {
            let target = Rect {
                x: self.x.target(),
                y: self.y.target(),
                width: self.width.target(),
                height: self.height.target(),
            };
            self.jump(target);
            return target;
        }
        let rect = self.step(Instant::now());
        if !self.settled() {
            window.request_animation_frame();
        }
        rect
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snappy_settles_without_overshooting() {
        let mut spring = SNAPPY;
        spring.set(1.);
        let mut previous = spring.value();
        for _ in 0..75 {
            spring.advance(MAX_SUBSTEP);
            let value = spring.value();
            assert!((previous..=1.).contains(&value));
            previous = value;
        }
        assert!(spring.settled());
        assert_eq!(spring.value(), 1.);
        assert_eq!(spring.velocity(), 0.);
    }

    #[test]
    fn spring_settles_at_a_large_window_coordinate() {
        let mut spring = Spring::new(9_900.);
        spring.set(10_000.);
        for _ in 0..250 {
            spring.advance(MAX_SUBSTEP);
        }
        assert!(spring.settled());
        assert_eq!(spring.value(), 10_000.);
        assert_eq!(spring.velocity(), 0.);
    }

    #[test]
    fn soft_settles_with_small_overshoot() {
        let mut spring = preset(0.350, 0.9, 7.5);
        spring.set(1.);
        let mut peak: f32 = 0.;
        for _ in 0..112 {
            spring.advance(MAX_SUBSTEP);
            peak = peak.max(spring.value());
        }
        assert!(peak > 1. && peak < 1.05);
        assert!(spring.settled());
        assert_eq!(spring.value(), 1.);
    }

    #[test]
    fn retargeting_preserves_value_and_velocity() {
        let mut spring = Spring::new(0.);
        let start = Instant::now();
        spring.set(1.);
        assert_eq!(spring.step(start), 0.);
        let now = start + Duration::from_millis(36);
        let value = spring.step(now);
        let velocity = spring.velocity();
        assert!((0.4..0.6).contains(&value));
        assert!(velocity > 0.);

        spring.set(0.);
        assert_eq!(spring.value(), value);
        assert_eq!(spring.velocity(), velocity);
        assert_eq!(spring.step(now + MAX_SUBSTEP), value);
        let next = spring.step(now + 2 * MAX_SUBSTEP);
        assert!(next > value && next - value < 0.05);
    }

    #[test]
    fn stalled_frame_is_clamped() {
        let mut spring = SNAPPY;
        spring.set(1.);
        let start = Instant::now();
        spring.step(start);
        let value = spring.step(start + Duration::from_secs(5));

        let mut clamped = SNAPPY;
        clamped.set(1.);
        clamped.advance(MAX_FRAME);
        assert!((0.0..=1.0).contains(&value));
        assert!(spring.velocity().is_finite());
        assert_eq!(value, clamped.value());
    }

    #[test]
    fn overdamped_spring_settles_without_overshooting() {
        let mut spring = Spring::with(0., 1600., 2.);
        spring.set(1.);
        let mut previous = spring.value();
        for _ in 0..250 {
            spring.advance(MAX_SUBSTEP);
            let value = spring.value();
            assert!((previous..=1.).contains(&value));
            previous = value;
        }
        assert!(spring.settled());
        assert_eq!(spring.value(), 1.);
    }

    #[test]
    fn rect_reaches_its_target() {
        let start = Rect {
            x: 10.,
            y: 20.,
            width: 40.,
            height: 50.,
        };
        let target = Rect {
            x: 30.,
            y: 0.,
            width: 400.,
            height: 250.,
        };
        let mut spring = SpringRect::new(start);
        spring.set(target);
        let now = Instant::now();
        assert_eq!(spring.step(now), start);
        let mut rect = start;
        for frame in 1..=35 {
            rect = spring.step(now + Duration::from_millis(16 * frame));
        }
        assert!(spring.settled());
        assert_eq!(rect, target);
    }
}
