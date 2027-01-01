//! The controls dialogs share: buttons, text boxes, switches, check boxes,
//! radio marks, sliders, segmented choices, and the rows, groups and type
//! they sit in. They are one set: 32px high with 6px corners, opaque fills
//! that darken on hover and again while pressed, and a 2px focus ring while
//! the keyboard is on them. The accent marks a switch that is on, a slider's
//! value and the main action; a choice is a raised paper chip in weight 650.

use gpui::{
    canvas, div, prelude::*, px, AnyElement, App, BoxShadow, Div, Element, ElementId, FocusHandle,
    FontWeight, Hsla, Interactivity, MouseButton, SharedString, Stateful, StyleRefinement, Window,
};

use super::{line_icon, tip};
use crate::ui::motion::Spring;
use crate::ui::surface;
use crate::ui::theme::{kde, Theme};

mod segments;
mod slider;
pub(in crate::ui) use segments::{segment, segments, toggle, track};
pub(in crate::ui) use slider::{fraction_at, slider};

/// Weight of the main action, a chosen segment and headings.
pub(in crate::ui) const STRONG: FontWeight = FontWeight(650.);
/// How strongly a disabled row's icon and name show. The name keeps 4.5:1.
pub(in crate::ui) const DIMMED: f32 = 0.65;
const R: f32 = 6.;
const CONTROL_H: f32 = 32.;
/// The label column every form shares, and the gap after it.
const LABEL_W: f32 = 96.;
const LABEL_GAP: f32 = 12.;
/// The group a control forms for the marks inside it.
const GROUP: &str = "control";

/// Ink over paper, opaque so a focus ring behind it stays hidden.
fn tint(t: &Theme, ink: f32) -> Hsla {
    t.window_bg.blend(t.fg.opacity(ink))
}

/// A disabled button's fill and label.
fn disabled(t: &Theme) -> (Hsla, Hsla) {
    let fill = tint(t, 0.05);
    let ink = kde::readable(t.fg2.into(), &[fill.into()], t.fg.into(), 4.5);
    (fill, ink.into())
}

/// The resting edge of a text box, an empty mark and a scheme preview, 3:1 on
/// paper.
pub(in crate::ui) fn outline(t: &Theme) -> Hsla {
    t.window_bg.blend(t.fg2.opacity(0.7))
}

/// The focus ring, with a sliver of paper between it and the control so it
/// shows around an accent fill too.
pub(in crate::ui) fn ring_around(t: &Theme) -> Vec<BoxShadow> {
    vec![surface::ring(t.focus, 4.), surface::ring(t.window_bg, 2.)]
}

/// The keyboard focus ring.
pub(in crate::ui) fn ring(t: &Theme) -> BoxShadow {
    surface::ring(t.focus, 2.)
}

/// Something a click, Enter or Space presses. While enabled it is a tab
/// stop, and its dialog scrolls it into view when the keyboard reaches it.
/// Pressing it with the mouse leaves the keyboard where it was, so the ring
/// shows only for keys. Callers attach `on_click` only when it is enabled.
#[derive(IntoElement)]
pub(in crate::ui) struct Control {
    div: Stateful<Div>,
    focus: Option<FocusHandle>,
    enabled: bool,
    stop: bool,
}

impl Control {
    fn new(id: impl Into<ElementId>, enabled: bool) -> Self {
        Control {
            div: div().id(id.into()).group(GROUP),
            focus: None,
            enabled,
            stop: enabled,
        }
    }

    /// Leaves the control to the mouse, for one of many in a long list.
    pub fn without_stop(mut self) -> Self {
        self.stop = false;
        self
    }

    /// Takes the keyboard through `focus` instead of a handle of its own.
    pub fn track_focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    /// Says why the control is disabled, in its tooltip.
    pub fn why(self, reason: impl Into<SharedString>, t: &Theme) -> Self {
        if self.enabled {
            self
        } else {
            self.tooltip(tip(reason, t))
        }
    }
}

impl Styled for Control {
    fn style(&mut self) -> &mut StyleRefinement {
        self.div.style()
    }
}

impl InteractiveElement for Control {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.div.interactivity()
    }
}

impl StatefulInteractiveElement for Control {}

impl ParentElement for Control {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.div.extend(elements);
    }
}

impl RenderOnce for Control {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let div = self
            .div
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default());
        if !self.stop {
            return div;
        }
        let focus = self.focus.unwrap_or_else(|| {
            let id = Element::id(&div).expect("Stateful has an id");
            let own = window.use_keyed_state(id, cx, |_, cx| cx.focus_handle());
            own.read(cx).clone()
        });
        let focus = focus.tab_stop(true);
        div.relative().track_focus(&focus).child(in_view(focus))
    }
}

/// Asks the dialog's body to scroll the element around this into view while
/// `focus` has the keyboard.
pub(in crate::ui) fn in_view(focus: FocusHandle) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            if focus.is_focused(window) {
                window.request_autoscroll(bounds);
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// The same for a row that is highlighted without having focus itself.
pub(in crate::ui) fn shown() -> impl IntoElement {
    canvas(
        |bounds, window, _| window.request_autoscroll(bounds),
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// `target`, eased on a spring that lives as long as element `id` is drawn.
/// The first draw is at rest.
fn eased(id: ElementId, target: f32, window: &mut Window, cx: &mut App) -> f32 {
    let spring = window.use_keyed_state(id, cx, |_, _| Spring::new(target));
    spring.update(cx, |spring, cx| {
        spring.set(target);
        spring.tick(window, cx)
    })
}

/// A dialog button. The main action is filled with the accent and set in
/// weight 650; the others sit on a faint fill.
pub(in crate::ui) fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    primary: bool,
    enabled: bool,
    t: &Theme,
) -> Control {
    let (fill, ink) = if primary {
        t.action()
    } else {
        (tint(t, 0.07), t.fg)
    };
    filled(id, label, fill, ink, primary, enabled, t)
}

/// The main action of a dialog that destroys something for good.
pub(in crate::ui) fn danger_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    t: &Theme,
) -> Control {
    let (fill, ink) = t.danger();
    filled(id, label, fill, ink, true, enabled, t)
}

fn filled(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    fill: Hsla,
    ink: Hsla,
    strong: bool,
    enabled: bool,
    t: &Theme,
) -> Control {
    // Away from the label's color, so its contrast only grows.
    let toward = match (strong, ink.l > 0.5) {
        (false, _) => t.fg,
        (true, true) => gpui::black(),
        (true, false) => gpui::white(),
    };
    let (hover, pressed) = (
        fill.blend(toward.opacity(0.08)),
        fill.blend(toward.opacity(0.18)),
    );
    let ring = ring_around(t);
    Control::new(id, enabled)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(CONTROL_H))
        .min_w(px(72.))
        .px(px(14.))
        .rounded(px(R))
        .text_size(px(13.5))
        .whitespace_nowrap()
        .when(strong, |d| d.font_weight(STRONG))
        .map(|d| {
            if enabled {
                d.bg(fill)
                    .text_color(ink)
                    .hover(move |d| d.bg(hover))
                    .active(move |d| d.bg(pressed))
                    .focus(move |d| d.shadow(ring))
            } else {
                let (fill, ink) = disabled(t);
                d.bg(fill).text_color(ink)
            }
        })
        .child(label.into())
}

/// A 32px button that holds one glyph, beside a heading or a path.
pub(in crate::ui) fn glyph_button(
    id: impl Into<ElementId>,
    icon: &str,
    enabled: bool,
    t: &Theme,
) -> Control {
    let (hover, pressed, ring) = (tint(t, 0.07), tint(t, 0.16), ring_around(t));
    Control::new(id, enabled)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(CONTROL_H))
        .rounded(px(R))
        .bg(t.window_bg)
        .map(|d| {
            if enabled {
                d.hover(move |d| d.bg(hover))
                    .active(move |d| d.bg(pressed))
                    .focus(move |d| d.shadow(ring))
            } else {
                d.opacity(0.38)
            }
        })
        .child(line_icon(icon, super::CONTROL_GLYPH, t.fg2))
}

/// A row of a list that opens or picks something. Its text keeps the
/// dialog's left edge and its fill reaches 8px past it. A disabled row's
/// caller dims its icon and name by `DIMMED`, and never its detail.
pub(in crate::ui) fn list_row(id: impl Into<ElementId>, enabled: bool, t: &Theme) -> Control {
    let (hover, pressed, ring) = (tint(t, 0.07), tint(t, 0.14), t.focus);
    Control::new(id, enabled)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(12.))
        .min_h(px(48.))
        .mx(px(-8.))
        .px(px(6.))
        .rounded(px(R))
        .border_2()
        .border_color(gpui::transparent_black())
        .map(|d| {
            if enabled {
                d.hover(move |d| d.bg(hover))
                    .active(move |d| d.bg(pressed))
                    .focus(move |d| d.border_color(ring))
            } else {
                d
            }
        })
}

/// A list row's name over its detail, each on one line.
pub(in crate::ui) fn two_lines(name: impl IntoElement, detail: impl IntoElement, t: &Theme) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .child(div().truncate().text_size(px(13.5)).child(name))
        .child(
            div()
                .truncate()
                .text_size(px(12.))
                .text_color(t.fg2)
                .font_weight(FontWeight::NORMAL)
                .child(detail),
        )
}

/// The box around a text field: paper with a visible edge, a 2px focus
/// edge while it takes keys and the error color when its text was refused.
pub(in crate::ui) fn input(
    id: impl Into<ElementId>,
    focused: bool,
    invalid: bool,
    t: &Theme,
) -> Stateful<Div> {
    let hover = t.fg2;
    let edge = match (invalid, focused) {
        (true, _) => t.error,
        (false, true) => t.focus,
        (false, false) => outline(t),
    };
    div()
        .id(id.into())
        .relative()
        .flex()
        .items_center()
        .min_w_0()
        .w_full()
        .h(px(CONTROL_H))
        .px(px(9.))
        .rounded(px(R))
        .bg(t.window_bg)
        .border_1()
        .border_color(edge)
        .cursor_text()
        .map(|d| {
            if focused {
                d.shadow(vec![surface::ring(edge, 1.)])
            } else if invalid {
                d
            } else {
                d.hover(move |d| d.border_color(hover))
            }
        })
        .text_size(px(13.5))
        .text_color(t.fg)
}

/// A switch, sliding to its new state when that changes.
#[derive(IntoElement)]
pub(in crate::ui) struct Switch {
    id: ElementId,
    on: bool,
    theme: Theme,
}

pub(in crate::ui) fn switch(id: impl Into<ElementId>, on: bool, t: &Theme) -> Switch {
    Switch {
        id: id.into(),
        on,
        theme: t.clone(),
    }
}

impl RenderOnce for Switch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let t = &self.theme;
        let p = eased(self.id, if self.on { 1. } else { 0. }, window, cx).clamp(0., 1.);
        let (on, knob_on) = t.action();
        div()
            .relative()
            .flex_none()
            .w(px(36.))
            .h(px(20.))
            .rounded_full()
            .bg(outline(t).blend(on.opacity(p)))
            .child(knob(16., gpui::white().blend(knob_on.opacity(p)), t).left(px(2. + 16. * p)))
    }
}

/// The knob of a switch or slider, `top` centering it in 20px.
fn knob(size: f32, color: Hsla, t: &Theme) -> Div {
    // Keeps a white knob apart from light paper. In the dark it stands out.
    let edge = if t.dark {
        Vec::new()
    } else {
        let mut edge = surface::sheet(t);
        edge.push(surface::ring(t.fg.opacity(0.28), 1.));
        edge
    };
    div()
        .absolute()
        .top(px((20. - size) / 2.))
        .size(px(size))
        .rounded_full()
        .bg(color)
        .shadow(edge)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(in crate::ui) enum Check {
    Off,
    /// Some of several items have it.
    Mixed,
    On,
}

impl From<bool> for Check {
    fn from(on: bool) -> Self {
        if on {
            Check::On
        } else {
            Check::Off
        }
    }
}

/// A check box in ink, filled with a check or a dash, and its label.
pub(in crate::ui) fn checkbox(
    id: impl Into<ElementId>,
    state: Check,
    label: Option<SharedString>,
    enabled: bool,
    t: &Theme,
) -> Control {
    check_box(id, state, label, enabled, outline(t), t).bg(t.window_bg)
}

/// A check box drawn on the glass instead of on paper.
pub(in crate::ui) fn glass_checkbox(
    id: impl Into<ElementId>,
    state: Check,
    label: Option<SharedString>,
    t: &Theme,
) -> Control {
    check_box(id, state, label, true, t.glass_fg2, t)
}

fn check_box(
    id: impl Into<ElementId>,
    state: Check,
    label: Option<SharedString>,
    enabled: bool,
    edge: Hsla,
    t: &Theme,
) -> Control {
    let (ink, pressed, ring) = (t.fg, tint(t, 0.18), ring_around(t));
    let mark = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(18.))
        .rounded(px(4.))
        .id("mark");
    let mark = match state {
        Check::Off => mark.border(px(1.5)).border_color(edge).when(enabled, |d| {
            d.group_hover(GROUP, move |d| d.border_color(ink))
                .group_active(GROUP, move |d| d.bg(pressed))
        }),
        Check::On => mark.bg(t.fg).child(line_icon("check", 12., t.window_bg)),
        Check::Mixed => mark
            .bg(t.fg)
            .child(div().w(px(8.)).h(px(2.)).rounded_full().bg(t.window_bg)),
    };
    Control::new(id, enabled)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .h(px(28.))
        .rounded(px(R))
        .text_size(px(13.5))
        .map(|d| {
            if enabled {
                d.focus(move |d| d.shadow(ring))
            } else {
                d.opacity(0.5)
            }
        })
        .child(mark)
        .children(label)
}

/// A radio mark in ink, for a row that picks one of several.
pub(in crate::ui) fn radio(on: bool, t: &Theme) -> Div {
    let ink = t.fg;
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(18.))
        .rounded_full()
        .border(px(1.5))
        .border_color(if on { t.fg } else { outline(t) })
        .group_hover(GROUP, move |d| d.border_color(ink))
        .when(on, |d| d.child(div().size(px(9.)).rounded_full().bg(t.fg)))
}

/// A bar filled to `fraction` with the accent.
pub(in crate::ui) fn meter(fraction: f32, t: &Theme) -> Div {
    div().h(px(4.)).rounded_full().bg(tint(t, 0.14)).child(
        div()
            .h_full()
            .rounded_full()
            .bg(t.accent)
            .w(gpui::relative(fraction.clamp(0., 1.))),
    )
}

/// The recessed panel a dialog's list scrolls in.
pub(in crate::ui) fn well(height: f32, t: &Theme) -> Div {
    div()
        .flex_none()
        .w_full()
        .h(px(height))
        .rounded(px(8.))
        .border_1()
        .border_color(t.line)
        .bg(t.paper_low)
        .overflow_hidden()
}

/// A group heading inside a dialog.
pub(in crate::ui) fn heading(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(13.5))
        .font_weight(STRONG)
        .child(text.into())
}

/// Plain explanatory text.
pub(in crate::ui) fn note(text: impl Into<SharedString>, t: &Theme) -> Div {
    let text = text.into();
    div()
        .text_size(px(12.5))
        .text_color(t.fg2)
        .min_w_0()
        .whitespace_normal()
        .child(super::body_text(text.clone(), text, t))
}

/// Why something failed or is unavailable, behind a warning glyph.
pub(in crate::ui) fn failure(text: impl Into<SharedString>, t: &Theme) -> Div {
    let text = text.into();
    div()
        .flex()
        .items_start()
        .min_w_0()
        .gap(px(8.))
        .text_size(px(12.5))
        .text_color(t.error)
        .child(line_icon("cloud-error", 16., t.error).mt(px(1.)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .child(super::body_text(text.clone(), text, t)),
        )
}

/// What a dialog shows where its content would be while there is none: a
/// glyph, what is going on, and what to do about it.
pub(in crate::ui) fn empty(
    icon: &str,
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(4.))
        .py(px(24.))
        .text_center()
        .child(line_icon(icon, 32., t.fg2).mb(px(8.)))
        .child(heading(title))
        .child(note(detail, t))
}

/// A form row: its label in the shared column, then its control.
pub(in crate::ui) fn row(
    label: impl Into<SharedString>,
    control: impl IntoElement,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .flex_none()
        .items_start()
        .gap(px(LABEL_GAP))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .w(px(LABEL_W))
                .h(px(CONTROL_H))
                .text_size(px(13.))
                .text_color(t.fg2)
                .child(label.into()),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .justify_center()
                .flex_1()
                .min_w_0()
                .min_h(px(CONTROL_H))
                .child(control),
        )
}

/// What belongs to the control above: text or a check box, in line with it.
pub(in crate::ui) fn under(content: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_none()
        .min_w_0()
        .pl(px(LABEL_W + LABEL_GAP))
        .child(content)
}

/// A fact: its label in the shared column and its value beside it.
pub(in crate::ui) fn fact(label: &'static str, value: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_start()
        .gap(px(LABEL_GAP))
        .py(px(3.))
        .text_size(px(13.))
        .child(
            div()
                .flex_none()
                .w(px(LABEL_W))
                .text_color(t.fg2)
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(super::body_text(label, value, t)),
        )
}

/// A table row in a form: a label in the shared column and three cells.
pub(in crate::ui) fn cells(
    label: impl Into<SharedString>,
    cells: [AnyElement; 3],
    t: &Theme,
) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(LABEL_GAP))
        .min_h(px(28.))
        .text_size(px(13.))
        .child(
            div()
                .flex_none()
                .w(px(LABEL_W))
                .text_color(t.fg2)
                .child(label.into()),
        )
        .child(
            div()
                .flex()
                .flex_1()
                .children(cells.map(|cell| div().flex().flex_1().child(cell))),
        )
}

/// Settings that belong together, in one outline with hairlines between.
pub(in crate::ui) fn group(rows: Vec<AnyElement>, t: &Theme) -> Div {
    let line = t.line;
    div()
        .flex()
        .flex_col()
        .flex_none()
        .p(px(3.))
        .rounded(px(8.))
        .border_1()
        .border_color(line)
        .children(rows.into_iter().enumerate().map(move |(i, row)| {
            div()
                .when(i > 0, |d| d.child(div().mx(px(9.)).h(px(1.)).bg(line)))
                .child(row)
        }))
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

/// One key combination as `keymap::display` writes it, drawn as keycaps.
pub(in crate::ui) fn keycaps(keys: &str, t: &Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .gap(px(3.))
        .children(caps(keys).into_iter().map(|key| {
            div()
                .flex()
                .items_center()
                .justify_center()
                .min_w(px(24.))
                .h(px(24.))
                .px(px(6.))
                .rounded(px(4.))
                .border_1()
                .border_color(t.line)
                .bg(t.paper_low)
                .text_size(px(12.))
                .text_color(t.fg)
                .child(key.to_owned())
        }))
}

/// "Ctrl+Shift+N" as its keys. The last one may itself be a plus.
fn caps(keys: &str) -> Vec<&str> {
    let last = keys.char_indices().next_back().map_or(0, |(at, _)| at);
    match keys[..last].rfind('+') {
        Some(plus) => keys[..plus].split('+').chain([&keys[plus + 1..]]).collect(),
        None => vec![keys],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::{daylight, graphite};

    #[test]
    fn a_disabled_button_stays_readable() {
        // Secondary text that only just reaches 4.5:1 on the paper itself.
        let mut faint = daylight();
        faint.fg2 = gpui::rgb(0x747474).into();
        for t in [daylight(), graphite(), faint] {
            let (fill, ink) = disabled(&t);
            assert!(kde::contrast(fill.into(), ink.into()) >= 4.5);
        }
    }

    #[test]
    fn a_combination_splits_into_its_keys() {
        assert_eq!(caps("Ctrl+Shift+N"), ["Ctrl", "Shift", "N"]);
        assert_eq!(caps("F5"), ["F5"]);
        assert_eq!(caps("Ctrl++"), ["Ctrl", "+"]);
        assert_eq!(caps("+"), ["+"]);
    }
}
