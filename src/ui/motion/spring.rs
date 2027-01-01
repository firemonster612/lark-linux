use std::time::{Duration, Instant};

use gpui::{App, Window};

/// The time constants a spring takes to rest. A critically damped spring needs
/// more than its exponential envelope alone, since it also has a linear term.
const DECAY: f32 = 10.;

pub const SNAPPY: Spring = settling_in(0.220, UNIT_REST);
/// Menus: grows and shrinks in about a tenth of a second.
pub const QUICK: Spring = settling_in(0.120, UNIT_REST);
/// Wheel notches, in pixels: each eases to its target in about 150 ms.
pub const WHEEL: Spring = settling_in(0.160, PIXEL_REST);

/// How near its target a spring rests: closer than anyone can see, for an
/// opacity or share from 0 to 1, and for a position in pixels.
const UNIT_REST: f64 = 0.001;
const PIXEL_REST: f64 = 0.1;
/// The speed a resting spring may still have, per unit of its distance.
const REST_SPEED: f64 = 20.;
const MAX_SUBSTEP: Duration = Duration::from_millis(4);
const MAX_FRAME: Duration = Duration::from_millis(64);

const fn settling_in(seconds: f32, rest: f64) -> Spring {
    Spring {
        displacement: 0.,
        target: 0.,
        velocity: 0.,
        frequency: DECAY / seconds,
        rest,
        last_step: None,
    }
}

/// A critically damped spring holding one value: it arrives without
/// overshooting.
pub struct Spring {
    // Keep the offset from the target so subpixel steps survive at large coordinates.
    displacement: f64,
    target: f32,
    velocity: f64,
    frequency: f32,
    rest: f64,
    last_step: Option<Instant>,
}

impl Spring {
    pub fn new(value: f32) -> Self {
        Self {
            target: value,
            ..SNAPPY
        }
    }

    /// A spring for a position in pixels.
    fn pixels(value: f32) -> Self {
        Self {
            rest: PIXEL_REST,
            ..Self::new(value)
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
        self.displacement.abs() < self.rest && self.velocity.abs() < self.rest * REST_SPEED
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

    /// The exact solution of x'' + 2fx' + f²x = 0 after `seconds`.
    fn integrate(&mut self, seconds: f64) {
        let frequency = f64::from(self.frequency);
        let envelope = (-frequency * seconds).exp();
        let slope = self.velocity + frequency * self.displacement;
        self.displacement = envelope * (self.displacement + slope * seconds);
        self.velocity = envelope * (self.velocity - frequency * slope * seconds);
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

/// Four springs in pixels that share a frame time.
pub struct SpringRect {
    x: Spring,
    y: Spring,
    width: Spring,
    height: Spring,
}

impl SpringRect {
    pub fn new(rect: Rect) -> Self {
        Self {
            x: Spring::pixels(rect.x),
            y: Spring::pixels(rect.y),
            width: Spring::pixels(rect.width),
            height: Spring::pixels(rect.height),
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
    fn pixel_springs_rest_on_target_once_no_motion_shows() {
        for (mut spring, distance, frames) in [(WHEEL, 60., 11), (Spring::pixels(0.), 500., 18)] {
            spring.set(distance);
            let mut taken = 0;
            let mut last = spring.value();
            while !spring.settled() {
                last = spring.value();
                spring.advance(Duration::from_nanos(16_666_667));
                taken += 1;
            }
            assert_eq!(spring.value(), distance);
            assert!(
                distance - last < 0.5,
                "the last step is {}",
                distance - last
            );
            assert!(taken <= frames, "{distance} px took {taken} frames");
        }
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
