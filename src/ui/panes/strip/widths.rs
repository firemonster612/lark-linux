//! Allocate desk widths and hold them steady during repeated mouse closes.

// Chromium chrome/browser/ui/tabs/tab_style.cc uses a 232 px interior,
// 32/56 px minima and a 24 px pinned interior. Lark adds 12 px on either
// side of pins and leaves a gap instead of overlapping the curved ends.
// views/tabs/tab.h requires 68 px between two 20 px insets for hover close.
// tab/tab_close_button.cc adds 12 px to the 14 px rounded glyph.
const STANDARD: f32 = 232.;
const PINNED: f32 = 48.;
const MIN_ACTIVE: f32 = 56.;
const MIN_INACTIVE: f32 = 32.;
pub(super) const HOVER_CLOSE: f32 = 108.;
pub(super) const CLOSE: f32 = 26.;
pub(super) const GAP: f32 = 2.;

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(super) struct Widths {
    active: f32,
    inactive: f32,
}

impl Widths {
    fn fit(room: f32, count: usize, pinned: usize, active: usize) -> Self {
        let room = room - pinned as f32 * PINNED - (count - 1) as f32 * GAP;
        let regular = count - pinned;
        let equal = (room / regular.max(1) as f32).min(STANDARD);
        let active_width = equal.max(MIN_ACTIVE);
        let inactive = if active >= pinned && regular > 1 {
            (room - active_width) / (regular - 1) as f32
        } else {
            equal
        };
        Self {
            active: active_width,
            inactive: inactive.clamp(MIN_INACTIVE, STANDARD),
        }
    }

    pub(super) fn width(self, pinned: bool, active: bool) -> f32 {
        if pinned {
            PINNED
        } else if active {
            self.active
        } else {
            self.inactive
        }
    }
}

#[derive(Default)]
pub(super) struct Sizing {
    widths: Widths,
    frozen: bool,
}

impl Sizing {
    pub(super) fn closing(&mut self, mouse: bool) {
        self.frozen = mouse;
    }

    pub(super) fn thaw(&mut self) {
        self.frozen = false;
    }

    pub(super) fn frozen(&self) -> bool {
        self.frozen
    }

    pub(super) fn layout(
        &mut self,
        room: f32,
        count: usize,
        pinned: usize,
        active: usize,
    ) -> Widths {
        if !self.frozen {
            self.widths = Widths::fit(room, count, pinned, active);
        }
        self.widths
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_share_room_until_the_active_desk_needs_its_minimum() {
        assert_eq!(Widths::fit(900., 2, 0, 0).inactive, STANDARD);
        let widths = Widths::fit(252., 3, 1, 1);
        assert_eq!(widths.width(true, false), PINNED);
        assert_eq!(
            widths,
            Widths {
                active: 100.,
                inactive: 100.
            }
        );
        assert_eq!(
            Widths::fit(100., 2, 0, 1),
            Widths {
                active: 56.,
                inactive: 42.
            }
        );
        assert_eq!(Widths::fit(30., 2, 0, 1).inactive, MIN_INACTIVE);
        assert_eq!(Widths::fit(142., 3, 1, 0).inactive, 45.);
    }

    #[test]
    fn repeated_mouse_closes_hold_widths_until_exit() {
        let mut sizing = Sizing::default();
        let initial = sizing.layout(600., 5, 0, 0);
        for n in [4, 3] {
            sizing.closing(true);
            assert_eq!(sizing.layout(600., n, 0, 0), initial);
        }
        sizing.thaw();
        assert!(sizing.layout(600., 3, 0, 0).active > initial.active);
    }
}
