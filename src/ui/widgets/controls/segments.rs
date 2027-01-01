//! Segmented choices. The chosen one is a raised paper chip that slides to
//! each new choice, as the current desk's does. The track is one tab stop:
//! Left and Right choose.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    div, prelude::*, px, App, Bounds, Div, ElementId, KeyDownEvent, MouseButton, Pixels,
    SharedString, Window,
};

use super::{in_view, ring_around, tint, Control, CONTROL_H, R, STRONG};
use crate::ui::motion::{Rect, SpringRect};
use crate::ui::surface;
use crate::ui::theme::Theme;

/// The track's padding around its chips.
const INSET: f32 = 2.;

type Pick<T> = Rc<dyn Fn(&T, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub(in crate::ui) struct Segments<T: Copy + PartialEq + 'static> {
    id: ElementId,
    options: Vec<(T, SharedString)>,
    current: T,
    pick: Pick<T>,
    stop: bool,
    theme: Theme,
}

/// `options` with their labels, `current` chosen. `pick` gets a new choice.
pub(in crate::ui) fn segments<T: Copy + PartialEq + 'static>(
    id: impl Into<ElementId>,
    options: impl IntoIterator<Item = (T, impl Into<SharedString>)>,
    current: T,
    pick: impl Fn(&T, &mut Window, &mut App) + 'static,
    t: &Theme,
) -> Segments<T> {
    Segments {
        id: id.into(),
        options: options.into_iter().map(|(v, l)| (v, l.into())).collect(),
        current,
        pick: Rc::new(pick),
        stop: true,
        theme: t.clone(),
    }
}

impl<T: Copy + PartialEq + 'static> Segments<T> {
    /// Leaves the keyboard to the row the choices sit in.
    pub fn without_stop(mut self) -> Self {
        self.stop = false;
        self
    }
}

/// The choice `by` places from `current`, stopping at the ends.
fn beside<T: Copy + PartialEq>(options: &[T], current: T, by: isize) -> Option<T> {
    let at = options.iter().position(|&o| o == current)?;
    options.get(at.checked_add_signed(by)?).copied()
}

/// Where the chip is, kept while the choices are on screen.
#[derive(Default)]
struct Slide {
    chosen: Option<usize>,
    /// Each segment's place on the track, as last laid out.
    places: Rc<RefCell<Vec<Rect>>>,
    /// The chip while it moves.
    chip: Option<SpringRect>,
}

impl Slide {
    /// Sends the chip to segment `to`. The first choice shown is at rest.
    fn choose(&mut self, to: Option<usize>) {
        if self.chosen == to {
            return;
        }
        let places = self.places.borrow();
        let place = |at: Option<usize>| at.and_then(|i| places.get(i).copied());
        self.chip = match (place(self.chosen), place(to)) {
            (Some(from), Some(to)) => {
                let mut chip = self.chip.take().unwrap_or_else(|| SpringRect::new(from));
                chip.set(to);
                Some(chip)
            }
            _ => None,
        };
        self.chosen = to;
    }
}

impl<T: Copy + PartialEq + 'static> RenderOnce for Segments<T> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &self.theme;
        let chosen = self.options.iter().position(|(v, _)| *v == self.current);
        let slide = window.use_keyed_state(self.id.clone(), cx, |_, _| Slide::default());
        let (moving, places) = slide.update(cx, |slide, cx| {
            slide.choose(chosen);
            let at = slide.chip.as_mut().map(|chip| chip.tick(window, cx));
            if slide.chip.as_ref().is_some_and(SpringRect::settled) {
                slide.chip = None;
            }
            (at.filter(|_| slide.chip.is_some()), slide.places.clone())
        });
        let focus = self.stop.then(|| {
            let own = window.use_keyed_state(self.id.clone(), cx, |_, cx| cx.focus_handle());
            own.read(cx).clone().tab_stop(true)
        });
        let labels: Vec<_> = self
            .options
            .iter()
            .enumerate()
            .map(|(i, (value, label))| {
                let (value, pick) = (*value, self.pick.clone());
                {
                    let (on, resting) = (chosen == Some(i), moving.is_none());
                    segment(("segment", i), label.clone(), on, resting, t)
                }
                .on_click(move |_, window, cx| pick(&value, window, cx))
            })
            .collect();
        let (values, current, pick) = (
            self.options.iter().map(|o| o.0).collect::<Vec<_>>(),
            self.current,
            self.pick,
        );
        let ring = ring_around(t);
        track(t)
            .id(self.id)
            .relative()
            .min_w_0()
            .children(moving.map(|at| {
                chip(t)
                    .absolute()
                    .left(px(INSET + at.x))
                    .top(px(INSET + at.y))
                    .w(px(at.width))
                    .h(px(at.height))
            }))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_wrap()
                    .min_w_0()
                    .gap(px(2.))
                    .children(labels)
                    .on_children_prepainted(move |bounds, _, _| {
                        *places.borrow_mut() = on_track(&bounds);
                    }),
            )
            .when_some(focus, |d, focus| {
                d.track_focus(&focus)
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .focus(move |d| d.shadow(ring))
                    .on_key_down(move |e: &KeyDownEvent, window, cx| {
                        let by = match e.keystroke.key.as_str() {
                            "left" => -1,
                            "right" => 1,
                            _ => return,
                        };
                        cx.stop_propagation();
                        if let Some(next) = beside(&values, current, by) {
                            pick(&next, window, cx);
                        }
                    })
                    .child(in_view(focus))
            })
    }
}

/// Segment bounds from the window, measured from the first one.
fn on_track(bounds: &[Bounds<Pixels>]) -> Vec<Rect> {
    let Some(origin) = bounds.first().map(|b| b.origin) else {
        return Vec::new();
    };
    bounds
        .iter()
        .map(|b| Rect {
            x: f32::from(b.origin.x - origin.x),
            y: f32::from(b.origin.y - origin.y),
            width: f32::from(b.size.width),
            height: f32::from(b.size.height),
        })
        .collect()
}

/// The groove a set of choices sits in.
pub(in crate::ui) fn track(t: &Theme) -> Div {
    div()
        .flex()
        .p(px(INSET))
        .rounded(px(R))
        .bg(if t.dark { t.paper_low } else { tint(t, 0.07) })
}

fn chip(t: &Theme) -> Div {
    div()
        .rounded(px(R - INSET))
        .bg(t.window_bg)
        .shadow(surface::sheet(t))
}

/// One choice, as wide as its label is in weight 650 so choosing it moves
/// nothing. `resting` draws the chip under the chosen one.
pub(in crate::ui) fn segment(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    resting: bool,
    t: &Theme,
) -> gpui::Stateful<Div> {
    let (fg, hover, pressed) = (t.fg, t.fg.opacity(0.06), t.fg.opacity(0.14));
    div()
        .map(|d| {
            if on && resting {
                d.child(chip(t).absolute().inset_0())
            } else {
                d
            }
        })
        .id(id.into())
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(CONTROL_H - 2. * INSET))
        .px(px(9.))
        .rounded(px(R - INSET))
        .text_size(px(13.))
        .whitespace_nowrap()
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .map(|d| {
            if on {
                d.text_color(t.fg).font_weight(STRONG)
            } else {
                d.text_color(t.fg2)
                    .hover(move |d| d.text_color(fg).bg(hover))
                    .active(move |d| d.text_color(fg).bg(pressed))
            }
        })
        .child(steady_label(label.into()))
}

/// A label in the weight around it, in a box that fits weight 650.
fn steady_label(label: SharedString) -> Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .items_center()
        .child(label.clone())
        .child(
            div()
                .h(px(0.))
                .overflow_hidden()
                .invisible()
                .font_weight(STRONG)
                .child(label),
        )
}

/// A choice that is on or off by itself, as a segment without a track. The
/// one that is on is the raised chip.
pub(in crate::ui) fn toggle(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    mark: impl IntoElement,
    on: bool,
    t: &Theme,
) -> Control {
    let (fg, hover, pressed) = (t.fg, tint(t, 0.07), tint(t, 0.16));
    // Over the chip's own hairline, which would show inside the ring.
    let mut ring = if on { surface::sheet(t) } else { Vec::new() };
    ring.extend(ring_around(t));
    Control::new(id, true)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(CONTROL_H - 2. * INSET))
        .px(px(8.))
        .rounded(px(R))
        .bg(t.window_bg)
        .text_size(px(13.))
        .whitespace_nowrap()
        .map(|d| {
            if on {
                d.text_color(t.fg)
                    .font_weight(STRONG)
                    .shadow(surface::sheet(t))
            } else {
                d.text_color(t.fg2)
                    .hover(move |d| d.text_color(fg).bg(hover))
            }
        })
        .active(move |d| d.bg(pressed))
        .focus(move |d| d.shadow(ring))
        .child(mark)
        .child(steady_label(label.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(x: f32) -> Rect {
        Rect {
            x,
            y: 0.,
            width: 40.,
            height: 28.,
        }
    }

    #[test]
    fn arrows_stop_at_the_ends() {
        let all = ['a', 'b', 'c'];
        assert_eq!(beside(&all, 'a', 1), Some('b'));
        assert_eq!(beside(&all, 'a', -1), None);
        assert_eq!(beside(&all, 'c', 1), None);
        assert_eq!(beside(&all, 'x', 1), None);
    }

    #[test]
    fn the_chip_rests_first_then_slides_from_the_old_choice() {
        let mut slide = Slide::default();
        slide.choose(Some(0));
        assert!(slide.chip.is_none(), "the first choice shown is at rest");
        *slide.places.borrow_mut() = vec![place(0.), place(42.)];
        slide.choose(Some(1));
        let mut chip = slide.chip.take().expect("a new choice slides");
        let start = std::time::Instant::now();
        assert_eq!(chip.step(start), place(0.));
        for frame in 1..=30 {
            chip.step(start + std::time::Duration::from_millis(16 * frame));
        }
        assert!(chip.settled());
        assert_eq!(chip.step(start), place(42.));
    }
}
