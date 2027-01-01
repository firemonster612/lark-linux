//! A slider: a track filled with the accent up to a white knob.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{canvas, div, prelude::*, px, Bounds, Div, ElementId, Hsla, Pixels, Stateful};

use super::{knob, tint};
use crate::ui::theme::Theme;

const WIDTH: f32 = 160.;
const KNOB: f32 = 16.;

/// A slider at `fraction` of its range. `track` receives its bounds, which
/// `fraction_at` reads a pointer with.
pub(in crate::ui) fn slider(
    id: impl Into<ElementId>,
    fraction: f32,
    track: Rc<Cell<Bounds<Pixels>>>,
    t: &Theme,
) -> Stateful<Div> {
    let x = fraction.clamp(0., 1.) * (WIDTH - KNOB);
    let bar = |width: f32, color: Hsla| {
        div()
            .absolute()
            .top(px(8.))
            .w(px(width))
            .h(px(4.))
            .rounded_full()
            .bg(color)
    };
    let (hover, pressed) = (t.fg.opacity(0.07), t.fg.opacity(0.14));
    div()
        .id(id.into())
        .group("slider")
        .relative()
        .flex_none()
        .w(px(WIDTH))
        .h(px(20.))
        .child(
            canvas(move |bounds, _, _| track.set(bounds), |_, _, _, _| {})
                .absolute()
                .size_full(),
        )
        .child(bar(WIDTH, tint(t, 0.16)))
        .child(bar(x + KNOB / 2., t.action().0))
        .child(
            // The halo that answers the pointer, fainter until it presses.
            div()
                .id("halo")
                .absolute()
                .top(px(-2.))
                .left(px(x - 4.))
                .size(px(KNOB + 8.))
                .rounded_full()
                .group_hover("slider", move |d| d.bg(hover))
                .group_active("slider", move |d| d.bg(pressed)),
        )
        .child(knob(KNOB, gpui::white(), t).left(px(x)))
}

/// How far along `track` a pointer at `x` is, from 0 to 1.
pub(in crate::ui) fn fraction_at(x: Pixels, track: Bounds<Pixels>) -> f32 {
    let usable = (track.size.width - px(KNOB)).max(px(1.));
    ((x - track.left() - px(KNOB / 2.)) / usable).clamp(0., 1.)
}
