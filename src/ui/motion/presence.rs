use std::time::Instant;

use gpui::{App, Window};

use super::{Spring, SNAPPY};

/// Keeps an element renderable until its exit animation finishes.
pub struct Presence {
    progress: Spring,
}

impl Presence {
    pub fn hidden() -> Self {
        Self { progress: SNAPPY }
    }

    /// Hidden, moving on `spring` instead of the default.
    pub fn hidden_with(spring: Spring) -> Self {
        Self { progress: spring }
    }

    pub fn shown() -> Self {
        let mut presence = Self::hidden();
        presence.progress.jump(1.);
        presence
    }

    pub fn show(&mut self) {
        self.set(true);
    }

    pub fn hide(&mut self) {
        self.set(false);
    }

    pub fn set(&mut self, shown: bool) {
        self.progress.set(if shown { 1. } else { 0. });
    }

    pub fn is_shown(&self) -> bool {
        self.progress.target() == 1.
    }

    pub fn tick(&mut self, window: &mut Window, cx: &App) -> Option<f32> {
        let progress = self.progress.tick(window, cx);
        self.visible_progress(progress)
    }

    pub fn step(&mut self, now: Instant) -> Option<f32> {
        let progress = self.progress.step(now);
        self.visible_progress(progress)
    }

    fn visible_progress(&self, progress: f32) -> Option<f32> {
        (self.is_shown() || !self.progress.settled()).then_some(progress.clamp(0., 1.))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn hide_keeps_rendering_until_the_exit_settles() {
        let mut presence = Presence::shown();
        let now = Instant::now();
        presence.hide();
        assert!(!presence.is_shown());
        assert_eq!(presence.step(now), Some(1.));
        let mut previous = 1.;
        for frame in 1..=75 {
            let Some(progress) = presence.step(now + Duration::from_millis(4 * frame)) else {
                assert!(previous < 0.01);
                return;
            };
            assert!(progress < previous && progress >= 0.);
            previous = progress;
        }
        panic!("exit did not settle");
    }

    #[test]
    fn show_during_exit_reverses_without_a_jump() {
        let mut presence = Presence::shown();
        let now = Instant::now();
        presence.hide();
        presence.step(now);
        let progress = presence.step(now + Duration::from_millis(36)).unwrap();
        assert!((0.4..0.6).contains(&progress));
        presence.show();
        assert!(presence.is_shown());
        assert_eq!(
            presence.step(now + Duration::from_millis(40)),
            Some(progress)
        );
        let next = presence.step(now + Duration::from_millis(44)).unwrap();
        assert!(next < progress && progress - next < 0.05);
        assert!(presence.step(now + Duration::from_millis(84)).unwrap() > progress);
        for frame in 1..=20 {
            presence.step(now + Duration::from_millis(84 + 16 * frame));
        }
        assert_eq!(presence.step(now + Duration::from_millis(420)), Some(1.));
    }
}
