//! Touchpad glides and eased wheel notches, in offset space: offsets run
//! from 0 down to minus the scroll range.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use gpui::{point, Point, TouchPhase};

use crate::ui::motion::{Spring, WHEEL};

use super::clamp;

/// Touchpad silence that counts as lifting the fingers, on backends that
/// don't report the lift.
pub(super) const LIFT: Duration = Duration::from_millis(40);
/// How far back from the lift the release speed is measured. Motion that
/// stopped this long before the lift doesn't glide.
const SPEED_WINDOW: Duration = Duration::from_millis(80);
/// How fast a glide slows, in px/s².
pub(super) const DECELERATION: f32 = 1500.;
/// Slowest release, in px/s, that starts a glide.
const MIN_SPEED: f32 = 200.;
const MAX_SPEED: f32 = 2500.;

/// How long a glide released at `speed` px/s lasts, in seconds.
fn glide_time(speed: Point<f32>) -> f32 {
    speed.x.hypot(speed.y) / DECELERATION
}

/// How far a glide released at `speed` has moved after `t` seconds. It
/// slows at a constant [`DECELERATION`] along its direction.
pub(super) fn glide(speed: Point<f32>, t: f32) -> Point<f32> {
    let end = glide_time(speed);
    if end == 0. {
        return Point::default();
    }
    let t = t.min(end);
    let along = t - t * t / (2. * end);
    point(speed.x * along, speed.y * along)
}

/// Touchpad samples and the motion of a glide or a wheel notch, in offset
/// space: offsets run from 0 down to minus the scroll range.
#[derive(Default)]
pub(super) struct Kinetic {
    samples: VecDeque<(Instant, Point<f32>)>,
    /// The backend reports touch phases, so the lift needn't be guessed.
    phased: bool,
    motion: Option<Motion>,
    /// The offset `motion` last set, to notice anything else moving the view.
    last: Point<f32>,
}

enum Motion {
    Glide {
        start: Instant,
        from: Point<f32>,
        speed: Point<f32>,
    },
    /// Its own clock, since retargeting a [`Spring`] restarts the spring's
    /// clock, and a notch can arrive every frame.
    Wheel { x: Spring, y: Spring, at: Instant },
}

impl Kinetic {
    /// Records a touchpad event that left the view at `offset`. New motion
    /// stops a glide, and the lift starts one.
    pub(super) fn touch(&mut self, now: Instant, phase: TouchPhase, offset: Point<f32>) {
        match phase {
            TouchPhase::Started => {
                self.stop();
                self.phased = true;
            }
            TouchPhase::Moved => self.motion = None,
            TouchPhase::Ended => {
                self.release(now, now);
                self.phased = false;
                return;
            }
        }
        while self
            .samples
            .front()
            .is_some_and(|&(t, _)| now.duration_since(t) > SPEED_WINDOW)
        {
            self.samples.pop_front();
        }
        self.samples.push_back((now, offset));
    }

    /// Starts a glide at `now` for fingers that lifted at `lift`.
    pub(super) fn release(&mut self, lift: Instant, now: Instant) {
        let speed = self.release_speed(lift);
        let Some((_, from)) = self.samples.back().copied() else {
            return;
        };
        self.samples.clear();
        let magnitude = speed.x.hypot(speed.y);
        if magnitude < MIN_SPEED {
            return;
        }
        let scale = MAX_SPEED.min(magnitude) / magnitude;
        self.motion = Some(Motion::Glide {
            start: now,
            from,
            speed: point(speed.x * scale, speed.y * scale),
        });
        self.last = from;
    }

    /// Eases a wheel notch that GPUI applied in one jump from `before` to
    /// `after`. Returns the offset to show now.
    pub(super) fn wheel(
        &mut self,
        now: Instant,
        before: Point<f32>,
        after: Point<f32>,
        max: Point<f32>,
    ) -> Point<f32> {
        self.samples.clear();
        self.phased = false;
        let (mut x, mut y, at) = match self.motion.take() {
            Some(Motion::Wheel { x, y, at }) if !moved(before, self.last) => (x, y, at),
            _ => {
                let (mut x, mut y) = (WHEEL, WHEEL);
                x.jump(before.x);
                y.jump(before.y);
                (x, y, now)
            }
        };
        let target = clamp(
            point(
                x.target() + after.x - before.x,
                y.target() + after.y - before.y,
            ),
            max,
        );
        x.set(target.x);
        y.set(target.y);
        self.motion = Some(Motion::Wheel { x, y, at });
        self.last = before;
        before
    }

    pub(super) fn stop(&mut self) {
        self.samples.clear();
        self.motion = None;
        self.phased = false;
    }

    /// Whether the next frames have work: motion, or a lift to detect.
    /// True while a wheel notch eases, rather than a glide or nothing.
    pub(super) fn easing_wheel(&self) -> bool {
        matches!(self.motion, Some(Motion::Wheel { .. }))
    }

    pub(super) fn busy(&self) -> bool {
        self.motion.is_some() || (!self.phased && !self.samples.is_empty())
    }

    /// The offset for the frame at `now`, or `None` to leave the view alone.
    /// `max` is the scroll range on each axis.
    pub(super) fn step(
        &mut self,
        now: Instant,
        offset: Point<f32>,
        max: Point<f32>,
    ) -> Option<Point<f32>> {
        if self.motion.is_none() {
            let &(last, _) = self.samples.back()?;
            if self.phased || now.duration_since(last) < LIFT {
                return None;
            }
            self.release(last, now);
        }
        // Keyboard navigation, a scrollbar or a reveal moved the view.
        if moved(offset, self.last) {
            self.motion = None;
            return None;
        }
        let (next, done) = match self.motion.as_mut()? {
            Motion::Glide { start, from, speed } => {
                let t = now.duration_since(*start).as_secs_f32();
                let moved = glide(*speed, t);
                let raw = point(from.x + moved.x, from.y + moved.y);
                let next = clamp(raw, max);
                let blocked = |speed: f32, raw: f32, next: f32| speed == 0. || raw != next;
                let at_edges = blocked(speed.x, raw.x, next.x) && blocked(speed.y, raw.y, next.y);
                (next, at_edges || t >= glide_time(*speed))
            }
            Motion::Wheel { x, y, at } => {
                // Content may have shrunk since the notch.
                let target = clamp(point(x.target(), y.target()), max);
                x.set(target.x);
                y.set(target.y);
                let dt = now.saturating_duration_since(*at);
                *at = now;
                x.advance(dt);
                y.advance(dt);
                let next = clamp(point(x.value(), y.value()), max);
                (next, x.settled() && y.settled())
            }
        };
        self.last = next;
        if done {
            self.motion = None;
        }
        Some(next)
    }

    /// Offset change per second over the [`SPEED_WINDOW`] before `lift`.
    /// Time without motion before the lift counts too, so it slows the
    /// release, and a finger resting for the whole window releases at zero.
    fn release_speed(&self, lift: Instant) -> Point<f32> {
        let mut recent = self
            .samples
            .iter()
            .filter(|&&(t, _)| lift.duration_since(t) <= SPEED_WINDOW);
        let (Some(&(t0, a)), Some(&(_, b))) = (recent.next(), self.samples.back()) else {
            return Point::default();
        };
        let dt = lift.duration_since(t0).as_secs_f32();
        if dt < 0.005 {
            return Point::default();
        }
        point((b.x - a.x) / dt, (b.y - a.y) / dt)
    }
}

/// Whether something other than this module's motion moved the view.
fn moved(offset: Point<f32>, last: Point<f32>) -> bool {
    (offset.x - last.x).abs() > 0.5 || (offset.y - last.y).abs() > 0.5
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Swipes the offset down at 2000 px/s, one event every 10 ms, and
    /// returns where it ended. With `phases`, the first event is `Started`.
    fn swipe(kinetic: &mut Kinetic, t0: Instant, phases: bool) -> Point<f32> {
        let mut offset = point(0., 0.);
        for i in 0..6 {
            offset.y = -20. * i as f32;
            let phase = if phases && i == 0 {
                TouchPhase::Started
            } else {
                TouchPhase::Moved
            };
            kinetic.touch(t0 + ms(10 * i), phase, offset);
        }
        offset
    }

    /// Steps 60 frames a second from `t` until the motion ends, and returns
    /// where it ended and when, in ms after `t0`.
    fn run(
        kinetic: &mut Kinetic,
        t0: Instant,
        mut t: u64,
        mut at: Point<f32>,
        max: Point<f32>,
    ) -> (Point<f32>, u64) {
        while kinetic.busy() {
            at = kinetic.step(t0 + ms(t), at, max).unwrap_or(at);
            t += 16;
        }
        (at, t)
    }

    #[test]
    fn the_lift_event_starts_a_glide_that_decelerates_evenly() {
        let t0 = Instant::now();
        let mut kinetic = Kinetic::default();
        let offset = swipe(&mut kinetic, t0, true);
        let max = point(0., 1e5);
        // Fingers resting: with phases, a pause is no lift.
        assert_eq!(kinetic.step(t0 + ms(52), offset, max), None);
        assert!(!kinetic.busy());
        kinetic.touch(t0 + ms(52), TouchPhase::Ended, offset);
        // 100 px over the 52 ms since the window's first sample.
        let speed = 100. / 0.052;
        let (end, t) = run(&mut kinetic, t0, 52, offset, max);
        let distance = offset.y - end.y;
        assert!(
            (distance - speed * speed / (2. * DECELERATION)).abs() < 1.,
            "{distance}"
        );
        let duration = (t - 52) as f32 / 1000.;
        assert!((duration - speed / DECELERATION).abs() < 0.04, "{duration}");
        // Halfway through, it has covered three quarters of the distance.
        assert!(
            (glide(point(0., speed), speed / DECELERATION / 2.).y - 0.75 * distance).abs() < 1.
        );
    }

    #[test]
    fn a_pause_marks_the_lift_without_phases() {
        let t0 = Instant::now();
        let mut kinetic = Kinetic::default();
        let offset = swipe(&mut kinetic, t0, false);
        let max = point(0., 1e5);
        assert_eq!(kinetic.step(t0 + ms(70), offset, max), None);
        assert!(kinetic.busy());
        // Measured up to the last event, so it is the swipe's own speed.
        assert_eq!(kinetic.step(t0 + ms(100), offset, max), Some(offset));
        let Some(Motion::Glide { speed, .. }) = kinetic.motion else {
            panic!("no glide");
        };
        assert!((speed.y + 2000.).abs() < 1., "{speed:?}");
    }

    #[test]
    fn release_speed_follows_recent_motion() {
        let t0 = Instant::now();
        let mut kinetic = Kinetic::default();
        // Fast, then slow over the last 80 ms.
        kinetic.touch(t0, TouchPhase::Started, point(0., 0.));
        kinetic.touch(t0 + ms(10), TouchPhase::Moved, point(0., -500.));
        for i in 0..9 {
            kinetic.touch(
                t0 + ms(100 + 10 * i),
                TouchPhase::Moved,
                point(0., -500. - i as f32),
            );
        }
        assert!(kinetic.release_speed(t0 + ms(185)).y.abs() < MIN_SPEED);

        // A finger that stops before lifting releases slower, then not at all.
        let mut kinetic = Kinetic::default();
        swipe(&mut kinetic, t0, true);
        let fresh = kinetic.release_speed(t0 + ms(52)).y;
        let late = kinetic.release_speed(t0 + ms(110)).y;
        assert!(late.abs() < fresh.abs() / 2., "{fresh} {late}");
        kinetic.touch(t0 + ms(200), TouchPhase::Ended, point(0., -100.));
        assert!(!kinetic.busy());
    }

    #[test]
    fn a_glide_stops_at_the_edge_and_caps_its_speed() {
        let t0 = Instant::now();
        let mut kinetic = Kinetic::default();
        for i in 0..6 {
            kinetic.touch(
                t0 + ms(10 * i),
                TouchPhase::Moved,
                point(0., -100. * i as f32),
            );
        }
        kinetic.touch(t0 + ms(52), TouchPhase::Ended, point(0., -500.));
        let Some(Motion::Glide { speed, .. }) = kinetic.motion else {
            panic!("no glide");
        };
        assert_eq!(speed.y, -MAX_SPEED);
        let (end, t) = run(&mut kinetic, t0, 52, point(0., -500.), point(0., 700.));
        assert_eq!(end.y, -700.);
        assert!(t < 300, "stopped at the edge, not by slowing: {t}");
    }

    #[test]
    fn new_input_stops_a_glide() {
        let t0 = Instant::now();
        let max = point(0., 1e5);
        let start = |kinetic: &mut Kinetic| {
            let offset = swipe(kinetic, t0, true);
            kinetic.touch(t0 + ms(52), TouchPhase::Ended, offset);
            kinetic.step(t0 + ms(60), offset, max).unwrap()
        };
        // Keyboard navigation moved the view.
        let mut kinetic = Kinetic::default();
        start(&mut kinetic);
        assert_eq!(kinetic.step(t0 + ms(76), point(0., -900.), max), None);
        assert!(!kinetic.busy());
        // Fingers land again, as motion or as a resting hold.
        let at = start(&mut kinetic);
        kinetic.touch(t0 + ms(70), TouchPhase::Started, at);
        assert_eq!(kinetic.step(t0 + ms(86), at, max), None);
    }

    #[test]
    fn wheel_notches_ease_and_add_up() {
        let t0 = Instant::now();
        let mut kinetic = Kinetic::default();
        let max = point(0., 200.);
        // GPUI jumped 60 px; the view stays put and then eases there.
        let mut at = kinetic.wheel(t0, point(0., 0.), point(0., -60.), max);
        assert_eq!(at, point(0., 0.));
        // A notch every frame keeps the view moving, and the notches add up
        // until the end of the content.
        for frame in 1..=4 {
            let next = kinetic.step(t0 + ms(16 * frame), at, max).unwrap();
            assert!(next.y < at.y, "frame {frame}: {next:?}");
            at = next;
            kinetic.wheel(t0 + ms(16 * frame), at, point(0., at.y - 60.), max);
        }
        let (end, _) = run(&mut kinetic, t0, 80, at, max);
        assert_eq!(end.y, -200.);
    }
}
