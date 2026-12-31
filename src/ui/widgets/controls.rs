//! The controls dialogs share: buttons, text boxes, switches, check boxes,
//! radio marks, segmented choices, and the type of headings, notes, setting
//! rows and fact rows. The accent marks focus, a switch that is on and the
//! main action; a choice is a raised paper chip in weight 650.

use gpui::{
    div, point, prelude::*, px, BoxShadow, Div, ElementId, FontWeight, Hsla, SharedString, Stateful,
};

use super::line_icon;
use crate::ui::surface;
use crate::ui::theme::Theme;

/// Weight of the main action, a chosen segment and headings.
pub(in crate::ui) const STRONG: FontWeight = FontWeight(650.);
const R: f32 = 5.;
pub(in crate::ui) const CONTROL_H: f32 = 30.;

/// A dialog button. The main action is filled with the accent and set in
/// weight 650; the others sit on a faint fill. Callers attach `on_click`
/// only when `enabled`.
pub(in crate::ui) fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    primary: bool,
    enabled: bool,
    t: &Theme,
) -> Stateful<Div> {
    let (hover, line) = (t.hover, t.line);
    div()
        .id(id.into())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(CONTROL_H))
        .px(px(14.))
        .rounded(px(R))
        .whitespace_nowrap()
        .map(|d| {
            if primary {
                d.bg(t.accent).text_color(gpui::white()).font_weight(STRONG)
            } else {
                d.bg(hover).text_color(t.fg)
            }
        })
        .map(|d| match (enabled, primary) {
            (false, _) => d.opacity(0.38),
            (true, true) => d.hover(|d| d.opacity(0.88)),
            (true, false) => d.hover(move |d| d.bg(line)),
        })
        .child(label.into())
}

/// The box around a `TextField`: a faint fill, with the accent edge while
/// it takes keys and the error color when its text was refused.
pub(in crate::ui) fn input(
    id: impl Into<ElementId>,
    focused: bool,
    invalid: bool,
    t: &Theme,
) -> Stateful<Div> {
    div()
        .id(id.into())
        .flex()
        .items_center()
        .min_w_0()
        .h(px(CONTROL_H))
        .px(px(8.))
        .rounded(px(R))
        .bg(t.hover)
        .border_2()
        .border_color(match (invalid, focused) {
            (true, _) => t.error,
            (false, true) => t.accent,
            (false, false) => gpui::transparent_black(),
        })
        .text_size(px(13.5))
        .text_color(t.fg)
}

/// A switch, `travel` of the way from its old state to `on`.
pub(in crate::ui) fn switch(on: bool, travel: f32, t: &Theme) -> Div {
    // Opaque, so the blend toward it during a flip lands on it exactly.
    let off = t.window_bg.blend(t.fg.opacity(0.22));
    let (was, now) = if on { (off, t.accent) } else { (t.accent, off) };
    let knob_x = if on { travel } else { 1. - travel } * 14.;
    div()
        .relative()
        .flex_none()
        .w(px(34.))
        .h(px(20.))
        .rounded_full()
        .bg(mix(was, now, travel))
        .child(
            div()
                .absolute()
                .top(px(2.))
                .left(px(2. + knob_x))
                .size(px(16.))
                .rounded_full()
                .bg(gpui::white())
                .shadow(vec![BoxShadow {
                    color: gpui::hsla(0., 0., 0., 0.25),
                    offset: point(px(0.), px(1.)),
                    blur_radius: px(2.),
                    spread_radius: px(0.),
                }]),
        )
}

fn mix(from: Hsla, to: Hsla, p: f32) -> Hsla {
    from.blend(to.opacity(p.clamp(0., 1.) * to.a))
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(in crate::ui) enum Check {
    Off,
    /// Some of several items have it.
    Mixed,
    On,
}

/// A check box in ink: filled with a check, a dash, or an empty square.
pub(in crate::ui) fn checkbox(state: Check, t: &Theme) -> Div {
    let mark = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(16.))
        .rounded(px(4.));
    match state {
        Check::Off => mark.border(px(1.5)).border_color(t.fg2.opacity(0.7)),
        Check::On => mark.bg(t.fg).child(line_icon("check", 12., t.window_bg)),
        Check::Mixed => mark
            .bg(t.fg)
            .child(div().w(px(8.)).h(px(2.)).rounded_full().bg(t.window_bg)),
    }
}

/// A radio mark in ink.
pub(in crate::ui) fn radio(on: bool, t: &Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(16.))
        .rounded_full()
        .border(px(1.5))
        .border_color(if on { t.fg } else { t.fg2.opacity(0.7) })
        .when(on, |d| d.child(div().size(px(8.)).rounded_full().bg(t.fg)))
}

/// The track that holds a set of `segment`s.
pub(in crate::ui) fn segments(t: &Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .gap(px(2.))
        .p(px(2.))
        .rounded(px(6.))
        .bg(t.hover)
}

/// One choice. The chosen one is a raised paper chip in weight 650, as the
/// current desk and place are. Without a track it works as a toggle chip.
pub(in crate::ui) fn segment(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    t: &Theme,
) -> Stateful<Div> {
    let (fg, hover) = (t.fg, t.hover);
    div()
        .id(id.into())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(26.))
        .px(px(10.))
        .rounded(px(R))
        .text_size(px(13.))
        .whitespace_nowrap()
        .map(|d| {
            if on {
                d.bg(t.window_bg)
                    .shadow(surface::sheet(t))
                    .text_color(t.fg)
                    .font_weight(STRONG)
            } else {
                d.text_color(t.fg2)
                    .hover(move |d| d.text_color(fg).bg(hover))
            }
        })
        .child(label.into())
}

/// A group heading inside a dialog.
pub(in crate::ui) fn heading(text: impl Into<SharedString>) -> Div {
    div()
        .pt(px(20.))
        .pb(px(6.))
        .text_size(px(14.))
        .font_weight(STRONG)
        .child(text.into())
}

/// Plain explanatory text.
pub(in crate::ui) fn note(text: impl Into<SharedString>, t: &Theme) -> Div {
    let text = text.into();
    div()
        .text_size(px(12.5))
        .text_color(t.fg2)
        .whitespace_normal()
        .child(super::body_text(text.clone(), text, t))
}

/// The label above a text box or a set of choices.
pub(in crate::ui) fn field_label(text: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .pb(px(6.))
        .text_size(px(13.))
        .text_color(t.fg2)
        .child(text.into())
}

/// A setting: its name, a short explanation under it when the name alone
/// is unclear, and its control at the right.
pub(in crate::ui) fn setting(
    label: impl Into<SharedString>,
    explanation: Option<SharedString>,
    control: impl IntoElement,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(16.))
        .min_h(px(40.))
        .py(px(6.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .flex_1()
                .min_w_0()
                .child(div().text_size(px(13.5)).child(label.into()))
                .children(explanation.map(|e| {
                    div()
                        .text_size(px(12.))
                        .text_color(t.fg2)
                        .whitespace_normal()
                        .child(super::body_text("explanation", e, t))
                })),
        )
        .child(control)
}

/// A fact as the details on the glass show it: the label in pencil at the
/// left, the value in ink at the right.
pub(in crate::ui) fn fact(label: &'static str, value: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .flex()
        .items_start()
        .justify_between()
        .gap(px(12.))
        .py(px(5.))
        .text_size(px(13.))
        .child(div().flex_none().text_color(t.fg2).child(label))
        .child(
            div()
                .min_w_0()
                .text_right()
                .child(super::body_text(label, value, t)),
        )
}

/// The keyboard focus ring.
pub(in crate::ui) fn ring(t: &Theme) -> BoxShadow {
    surface::ring(t.accent, 2.)
}
