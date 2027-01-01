//! The frame every dialog opens in and the keyboard it runs on.
//!
//! A dialog is a paper sheet over a light scrim, sized to its content within
//! the window. It grows from its center and fades in with `Presence`, as the
//! menu grows from the pointer, and the scrim fades with it. A closed dialog
//! stays on screen, drawn but inert, until it has shrunk away; its owner
//! drops it when `Modal::tick` returns `None`.
//!
//! A dialog implements `Dialog`, which names its parts, and draws a `Sheet`.
//! The keyboard then comes with it: Tab and Shift+Tab go round its controls
//! and never leave, Enter submits from a text box or the sheet itself and
//! presses a focused button, Escape closes, and a control the keyboard
//! reaches scrolls into view.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    canvas, div, fill, point, prelude::*, px, relative, AnyElement, App, ClipboardItem, Context,
    Div, FocusHandle, KeyDownEvent, KeyUpEvent, MouseButton, MouseDownEvent, ScrollHandle,
    SharedString, Stateful, Window,
};

use super::controls::{self as ui, Control, STRONG};
use crate::ui::browser::Browser;
use crate::ui::frame::{floats, RADIUS as WINDOW_R};
use crate::ui::motion::{Presence, QUICK};
use crate::ui::scroll;
use crate::ui::text_field::{FieldKey, TextField};
use crate::ui::theme::Theme;

/// Room left between the sheet and the window's edges.
pub(in crate::ui) const MARGIN: f32 = 24.;
/// The sheet's inner padding.
pub(in crate::ui) const PAD: f32 = 24.;
/// Between two rows of the body.
const GAP: f32 = 12.;
/// Room around the body's controls for their focus rings.
const RING: f32 = 4.;
/// The sheet starts this fraction smaller and grows to its size.
const GROW: f32 = 0.06;
const RADIUS: f32 = 10.;

/// Widths: a question or a set of facts, a form, and a form with a list or
/// a long row of choices.
pub(in crate::ui) const SMALL: f32 = 480.;
pub(in crate::ui) const FORM: f32 = 560.;
pub(in crate::ui) const WIDE: f32 = 620.;

/// What the shared code needs to know of a dialog.
pub(in crate::ui) trait Dialog: 'static {
    /// Its key context and element id.
    const NAME: &'static str;
    const WIDTH: f32;

    fn modal(b: &mut Browser) -> Option<&mut Modal>;

    /// The field in text box `ix`.
    fn text(_: &mut Browser, _ix: usize) -> Option<&mut TextField> {
        None
    }

    /// The text in box `ix` changed.
    fn edited(_: &mut Browser, _ix: usize, _: &mut Context<Browser>) {}

    /// Enter, where no button has the keyboard.
    fn submit(b: &mut Browser, window: &mut Window, cx: &mut Context<Browser>);

    /// Escape.
    fn close(b: &mut Browser, window: &mut Window, cx: &mut Context<Browser>);

    /// A click on the scrim.
    fn dismiss(b: &mut Browser, window: &mut Window, cx: &mut Context<Browser>) {
        Self::close(b, window, cx);
    }

    /// Takes a key nothing in the sheet used. Returns whether it did.
    fn key(_: &mut Browser, _: &KeyDownEvent, _: &mut Window, _: &mut Context<Browser>) -> bool {
        false
    }
}

/// What every dialog keeps: its motion, its focus and its scroll position.
pub(in crate::ui) struct Modal {
    presence: Presence,
    /// The sheet itself. It has the keyboard while no control does.
    pub focus: FocusHandle,
    /// Takes focus back when the dialog closes.
    restore: FocusHandle,
    /// The text boxes' handles. The first also serves the button a dialog
    /// without text boxes starts on.
    boxes: RefCell<Vec<FocusHandle>>,
    /// Takes the keyboard at the next frame.
    next: Option<FocusHandle>,
    /// What had the keyboard inside the sheet at the last frame.
    last: Option<FocusHandle>,
    /// What had the keyboard when Enter or Space went down.
    pressed: Option<FocusHandle>,
    scroll: ScrollHandle,
    /// The keyboard moved, so the next frame scrolls to where it is.
    reveal: Rc<Cell<bool>>,
}

impl Modal {
    /// Opens a dialog and gives it the keyboard. When it replaces `previous`,
    /// it keeps that one's motion and the focus to go back to.
    pub fn open(
        previous: Option<&mut Modal>,
        fallback: &FocusHandle,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let (mut presence, restore) = match previous {
            Some(m) => (
                std::mem::replace(&mut m.presence, Presence::hidden()),
                m.restore.clone(),
            ),
            None => (
                Presence::hidden_with(QUICK),
                window.focused(cx).unwrap_or_else(|| fallback.clone()),
            ),
        };
        presence.show();
        let focus = cx.focus_handle();
        window.focus(&focus);
        Modal {
            presence,
            focus,
            restore,
            boxes: RefCell::new(vec![cx.focus_handle()]),
            next: None,
            last: None,
            pressed: None,
            scroll: ScrollHandle::new(),
            reveal: Rc::default(),
        }
    }

    pub fn is_open(&self) -> bool {
        self.presence.is_shown()
    }

    /// Starts the exit. Focus goes back at the next frame.
    pub fn close(&mut self) {
        self.presence.hide();
    }

    /// The first text box, or the button a dialog without one starts on.
    pub fn first(&self) -> FocusHandle {
        self.boxes.borrow()[0].clone()
    }

    /// Moves the keyboard to `first`.
    pub fn focus_first(&mut self) {
        self.next = Some(self.first());
    }

    /// Moves the keyboard to the sheet, off every control.
    pub fn focus_sheet(&mut self) {
        self.next = Some(self.focus.clone());
    }

    /// The handle of text box `ix`.
    fn text_box(&self, ix: usize, cx: &App) -> FocusHandle {
        let mut boxes = self.boxes.borrow_mut();
        while boxes.len() <= ix {
            boxes.push(cx.focus_handle());
        }
        boxes[ix].clone()
    }

    /// Scrolls to what asks to be in view when the next frame is laid out.
    pub fn reveal(&self) {
        self.reveal.set(true);
    }

    /// This frame's progress, or `None` once a closed dialog has gone.
    pub fn tick(&mut self, window: &mut Window, cx: &App) -> Option<f32> {
        if !self.is_open() && self.focus.contains_focused(window, cx) {
            window.focus(&self.restore);
        }
        if let Some(next) = self.next.take().filter(|_| self.is_open()) {
            window.focus(&next);
            self.reveal();
        }
        let progress = self.presence.tick(window, cx);
        if progress.is_none() {
            // The window chose its key context before the owner drops the
            // dialog; one more frame lets it pick the browser's again.
            window.request_animation_frame();
        }
        progress
    }

    /// Moves the keyboard to the next control of the sheet, or the one
    /// before. Returns whether that went round an end.
    pub fn step(&self, back: bool, window: &mut Window, cx: &App) -> bool {
        self.reveal();
        cycle(&self.focus, back, window, cx)
    }

    pub fn scroll_to_top(&self) {
        self.scroll.set_offset(point(px(0.), px(0.)));
    }

    /// Takes the keyboard back when the control that had it was removed.
    fn keep_focus(&mut self, window: &mut Window, cx: &App) {
        let focused = window.focused(cx);
        if self.focus.contains_focused(window, cx) {
            self.last = focused;
        } else if self.is_open() && (focused.is_none() || focused == self.last) {
            window.focus(&self.focus);
        }
    }
}

/// Moves focus to the next tab stop inside `within`, passing those outside.
/// Returns whether it passed any, as it does from the last stop to the first.
pub(in crate::ui) fn cycle(
    within: &FocusHandle,
    back: bool,
    window: &mut Window,
    cx: &App,
) -> bool {
    let from = window.focused(cx);
    let mut passed = Vec::new();
    loop {
        if back {
            window.focus_prev();
        } else {
            window.focus_next();
        }
        let now = window.focused(cx);
        if within.contains_focused(window, cx) {
            return !passed.is_empty();
        }
        match now {
            Some(now) if !passed.contains(&now) => passed.push(now),
            // Every stop in the window has passed and none is inside.
            _ => {
                if let Some(from) = from {
                    window.focus(&from);
                }
                return true;
            }
        }
    }
}

fn is_press(key: &str) -> bool {
    matches!(key, "enter" | "space")
}

/// The scrim and the sheet at progress `p`. `content` is laid out in a
/// column and fits the window's height; the frame gives it paper, a shadow
/// and the keyboard. `side` is the width of a lower paper panel along the
/// left edge.
pub(in crate::ui) fn frame<D: Dialog>(
    modal: &Modal,
    p: f32,
    side: Option<f32>,
    content: Stateful<Div>,
    window: &mut Window,
    cx: &mut Context<Browser>,
    t: &Theme,
) -> AnyElement {
    let open = modal.is_open();
    let viewport = window.viewport_size();
    let width = D::WIDTH.min(f32::from(viewport.width) - 2. * MARGIN);
    let max_h = f32::from(viewport.height) - 2. * MARGIN;
    // Runs once this frame is drawn, when it shows what left the sheet.
    cx.defer_in(window, |b, window, cx| {
        if let Some(modal) = D::modal(b) {
            modal.keep_focus(window, cx);
        }
    });
    // Lay out the controls at their final size before painting the first frame.
    // The paper can grow without clipping the controls' hitboxes.
    let inset = relative(GROW * (1. - p) / 2.);
    let paper = div()
        .id("dialog-sheet")
        .relative()
        .flex_none()
        .w(px(width))
        .opacity(p)
        // Without this a click on the paper would take focus off a control.
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .child(
            div()
                .absolute()
                .left(inset)
                .right(inset)
                .top(inset)
                .bottom(inset)
                .rounded(px(RADIUS))
                .bg(t.window_bg)
                .shadow(crate::ui::menu::floating(t))
                .children(side.map(|width| {
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(width))
                        .rounded_tl(px(RADIUS))
                        .rounded_bl(px(RADIUS))
                        .border_r_1()
                        .border_color(t.line)
                        .bg(t.paper_low)
                })),
        )
        .child(
            content
                .track_focus(&modal.focus)
                // GPUI clicks a control when Enter or Space comes up. Let
                // that through only where the key also went down, not where
                // the key that opened this dialog is let go.
                .capture_key_down(cx.listener(|b, e: &KeyDownEvent, window, cx| {
                    if is_press(&e.keystroke.key) && !e.is_held {
                        if let Some(modal) = D::modal(b) {
                            modal.pressed = window.focused(cx);
                        }
                    }
                }))
                .capture_key_up(cx.listener(|b, e: &KeyUpEvent, window, cx| {
                    if is_press(&e.keystroke.key) {
                        let pressed = D::modal(b).and_then(|modal| modal.pressed.take());
                        if pressed != window.focused(cx) {
                            cx.stop_propagation();
                        }
                    }
                }))
                .relative()
                .max_h(px(max_h))
                .text_color(t.fg)
                .text_size(px(13.5)),
        )
        .when(!open, |d| d.child(div().absolute().inset_0().occlude()));
    let dim = if t.dark { 0.34 } else { 0.14 };
    div()
        .id("dialog-scrim")
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(gpui::hsla(0., 0., 0., dim * p))
        .when(floats(window), |d| d.rounded(px(WINDOW_R)))
        .when(open, |d| {
            d.occlude().on_mouse_down(
                MouseButton::Left,
                cx.listener(|b, _, window, cx| {
                    window.prevent_default();
                    D::dismiss(b, window, cx);
                }),
            )
        })
        .child(paper)
        .into_any_element()
}

/// A dialog's content: its title, the rows of its body, and its actions
/// with the main one last.
pub(in crate::ui) struct Sheet {
    title: AnyElement,
    rows: Vec<AnyElement>,
    status: Option<AnyElement>,
    buttons: Vec<Control>,
}

impl Sheet {
    pub fn new(title: impl IntoElement) -> Self {
        Sheet {
            title: title.into_any_element(),
            rows: Vec::new(),
            status: None,
            buttons: Vec::new(),
        }
    }

    /// Adds a row under the others, a `GAP` below.
    pub fn row(mut self, row: impl IntoElement) -> Self {
        self.rows.push(row.into_any_element());
        self
    }

    pub fn rows(mut self, rows: impl IntoIterator<Item = impl IntoElement>) -> Self {
        self.rows
            .extend(rows.into_iter().map(IntoElement::into_any_element));
        self
    }

    /// Text at the left of the actions, in the error color when `error`.
    pub fn status(mut self, text: impl Into<SharedString>, error: bool, t: &Theme) -> Self {
        let text = text.into();
        self.status = Some(if error {
            ui::failure(text, t).into_any_element()
        } else {
            ui::note(text, t).into_any_element()
        });
        self
    }

    pub fn buttons(mut self, buttons: impl IntoIterator<Item = Control>) -> Self {
        self.buttons.extend(buttons);
        self
    }

    /// Draws the dialog at progress `p`.
    pub fn show<D: Dialog>(
        self,
        modal: &Modal,
        p: f32,
        window: &mut Window,
        cx: &mut Context<Browser>,
        t: &Theme,
    ) -> AnyElement {
        let content = div()
            .id(D::NAME)
            .key_context(D::NAME)
            .flex()
            .flex_col()
            .on_key_down(cx.listener(key::<D>))
            .child(self.title)
            .child(body(modal, div().gap(px(GAP)).children(self.rows), t))
            .child(actions(modal, self.status, self.buttons, t));
        frame::<D>(modal, p, None, content, window, cx, t)
    }
}

/// Keys that bubbled up to the sheet.
fn key<D: Dialog>(
    b: &mut Browser,
    e: &KeyDownEvent,
    window: &mut Window,
    cx: &mut Context<Browser>,
) {
    let m = e.keystroke.modifiers;
    match e.keystroke.key.as_str() {
        "tab" if !m.control && !m.alt && !m.platform => step::<D>(b, m.shift, window, cx),
        "escape" => D::close(b, window, cx),
        // A focused control takes its own Enter, when it comes up.
        "enter" if window.focused(cx).is_some_and(|f| !f.tab_stop) => {
            if !e.is_held {
                submit::<D>(b, window, cx);
            }
        }
        _ if D::key(b, e, window, cx) => {}
        _ => return,
    }
    cx.stop_propagation();
}

/// Enter went down. Its release must not press the control the keyboard
/// goes back to if this closes the dialog.
fn submit<D: Dialog>(b: &mut Browser, window: &mut Window, cx: &mut Context<Browser>) {
    b.regions.skip_enter_release();
    D::submit(b, window, cx);
}

/// Tab. A text box it reaches has its text selected.
fn step<D: Dialog>(b: &mut Browser, back: bool, window: &mut Window, cx: &mut Context<Browser>) {
    let Some(modal) = D::modal(b) else {
        return;
    };
    modal.step(back, window, cx);
    let at = modal
        .boxes
        .borrow()
        .iter()
        .position(|focus| focus.is_focused(window));
    if let Some(field) = at.and_then(|ix| D::text(b, ix)) {
        field.select_all();
    }
    cx.notify();
}

/// How a text box differs from a plain one.
#[derive(Clone, Copy, Default)]
pub(in crate::ui) struct TextBox {
    pub placeholder: &'static str,
    /// Its text was refused.
    pub invalid: bool,
    /// Shows dots, and never copies them out.
    pub secret: bool,
}

/// Text box `ix` of dialog `D`, showing `field`.
pub(in crate::ui) fn text_box<D: Dialog>(
    ix: usize,
    field: &TextField,
    look: TextBox,
    modal: &Modal,
    window: &Window,
    cx: &mut Context<Browser>,
    t: &Theme,
) -> Stateful<Div> {
    let focus = modal.text_box(ix, cx).tab_stop(true);
    let focused = focus.is_focused(window);
    let TextBox {
        placeholder,
        invalid,
        secret,
    } = look;
    let shown = if secret {
        let dots = "•".repeat(field.text().chars().count());
        TextField::at_end(dots).render(t, focused, placeholder, cx, |_: &mut Browser| None)
    } else {
        field.render(t, focused, placeholder, cx, move |b| D::text(b, ix))
    };
    let press = focus.clone();
    ui::input(("text-box", ix), focused, invalid, t)
        .key_context("TextInput")
        .track_focus(&focus)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |b, e: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                window.focus(&press);
                window.prevent_default();
                if let Some(field) = D::text(b, ix).filter(|_| !secret) {
                    field.mouse_down(e.position.x, e.click_count, e.modifiers.shift);
                }
                cx.notify();
            }),
        )
        .on_key_down(cx.listener(move |b, e: &KeyDownEvent, window, cx| {
            let paste = || cx.read_from_clipboard().and_then(|c| c.text());
            let Some(field) = D::text(b, ix) else {
                return;
            };
            let before = field.text().to_owned();
            match field.key(&e.keystroke, paste) {
                FieldKey::Cancel | FieldKey::Ignored => return,
                FieldKey::Submit if e.is_held => {}
                FieldKey::Submit => submit::<D>(b, window, cx),
                FieldKey::Copied(text) if !secret => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
                FieldKey::Copied(_) | FieldKey::Changed => {}
            }
            if D::text(b, ix).is_some_and(|field| field.text() != before) {
                D::edited(b, ix, cx);
            }
            cx.stop_propagation();
            cx.notify();
        }))
        .child(shown)
        .child(ui::in_view(focus))
}

/// The dialog's title: the heaviest text on the sheet.
pub(in crate::ui) fn title(text: impl Into<SharedString>, t: &Theme) -> Div {
    title_beside(None, text, t)
}

/// A title beside the artwork of what the dialog is about.
pub(in crate::ui) fn title_beside(
    art: Option<AnyElement>,
    text: impl Into<SharedString>,
    t: &Theme,
) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(16.))
        .min_w_0()
        .px(px(PAD))
        .pt(px(20.))
        .pb(px(GAP))
        .text_size(px(16.))
        .line_height(px(24.))
        .font_weight(STRONG)
        .children(art)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(super::body_text("dialog-title", text, t)),
        )
}

/// The dialog's body, which scrolls once the sheet reaches the window's
/// height, and by itself to a control the keyboard moved to.
pub(in crate::ui) fn body(modal: &Modal, content: Div, t: &Theme) -> impl IntoElement {
    let (handle, reveal) = (modal.scroll.clone(), modal.reveal.clone());
    let follow = canvas(
        move |_, window, _| {
            let wanted = reveal.take();
            let Some(at) = window.take_autoscroll().filter(|_| wanted) else {
                return;
            };
            let view = handle.bounds();
            let above = view.top() + px(GAP) - at.top();
            let below = at.bottom() - view.bottom() + px(GAP);
            let by = if above > px(0.) {
                above
            } else {
                -below.max(px(0.))
            };
            let old = handle.offset();
            let y = (old.y + by).clamp(-handle.max_offset().height, px(0.));
            if y != old.y {
                let handle = handle.clone();
                window.on_next_frame(move |window, _| {
                    handle.set_offset(point(old.x, y));
                    window.refresh();
                });
            }
        },
        |_, _, _, _| {},
    );
    // Drops what a control above the body asked for.
    let start = canvas(
        |_, window, _| {
            window.take_autoscroll();
        },
        |_, _, _, _| {},
    );
    scroll::vertical(
        div()
            .id("dialog-body")
            .flex()
            .flex_col()
            .flex_grow()
            .flex_shrink()
            .min_h_0()
            .px(px(PAD))
            .py(px(RING))
            .child(start.absolute().size(px(0.)))
            .child(content.flex().flex_col().flex_none().min_w_0())
            .child(follow.absolute().size(px(0.))),
        Some(&modal.scroll),
        t.fg,
    )
}

/// The actions row: an optional status at the left, then the buttons at
/// the right with the main action last. A hairline parts it from a body that
/// overflows.
pub(in crate::ui) fn actions(
    modal: &Modal,
    status: Option<AnyElement>,
    buttons: impl IntoIterator<Item = impl IntoElement>,
    t: &Theme,
) -> Div {
    let (scroll, line) = (modal.scroll.clone(), t.line);
    // The body above has its size once this paints.
    let hairline = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            if scroll.max_offset().height >= px(1.) {
                window.paint_quad(fill(bounds, line));
            }
        },
    );
    div()
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .px(px(PAD))
        .pt(px(PAD - RING))
        .pb(px(PAD))
        .child(hairline.absolute().top_0().left_0().right_0().h(px(1.)))
        .child(div().flex_1().min_w_0().pr(px(8.)).children(status))
        .children(buttons)
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    #[test]
    fn dismissed_modal_is_closed_while_still_visible() {
        gpui::Application::headless().run(|cx| {
            let mut modal = Modal {
                presence: Presence::shown(),
                focus: cx.focus_handle(),
                restore: cx.focus_handle(),
                boxes: RefCell::new(vec![cx.focus_handle()]),
                next: None,
                last: None,
                pressed: None,
                scroll: ScrollHandle::new(),
                reveal: Rc::default(),
            };
            assert!(modal.is_open());

            modal.close();

            assert!(!modal.is_open());
            assert_eq!(modal.presence.step(Instant::now()), Some(1.));
            cx.spawn(async |cx| cx.update(|cx| cx.quit()).unwrap())
                .detach();
        });
    }
}
