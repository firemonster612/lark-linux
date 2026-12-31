//! Desks on the window glass. Hit targets use their final positions while
//! the labels and chip slide. Queued events identify a desk by key.

use std::collections::HashMap;
use std::time::Instant;

use gpui::{
    div, linear_color_stop, linear_gradient, point, prelude::*, px, Context, DragMoveEvent,
    MouseButton, MouseUpEvent, Pixels, Render, ScrollHandle, SharedString, Window,
};

use super::super::browser::{trash_files, Browser};
use super::super::editing::location_text;
use super::super::motion::{self, Rect, SpringRect};
use super::super::settings::OpenPreferences;
use super::super::theme::{self, Theme};
use super::super::widgets::controls::{self, STRONG};
use super::super::widgets::icon_button::{icon_button, BUTTON};
use super::super::widgets::{line_icon, tip, tip_below, CONTROL_GLYPH};
use super::super::{frame, surface, Find};
use super::activation::{drag_target, move_item};
use super::closed::ClosedTab;
use widths::{Sizing, CLOSE, GAP, HOVER_CLOSE};

mod widths;

const DESK_H: f32 = 36.;
const DESK_PAD: f32 = 12.;
const CLOSE_PAD: f32 = 5.;
const ITEM_GAP: f32 = 4.;
const END: f32 = 12.;
const GRAB_SPACE: f32 = 32.;
const EDGE: f32 = 24.;
#[derive(Default)]
pub struct TabStrip {
    scroll: ScrollHandle,
    pub(super) closed: Vec<ClosedTab>,
    dragging: Option<u64>,
    room: f32,
    revealing: bool,
    sizing: Sizing,
    chip: Option<SpringRect>,
    desks: HashMap<u64, DeskMotion>,
    departing: Vec<DeskMotion>,
}

struct DeskMotion {
    label: SharedString,
    spring: SpringRect,
    target: Rect,
}

impl TabStrip {
    pub(super) fn closing(&mut self, key: u64, mouse: bool) {
        self.sizing.closing(mouse);
        if let Some(mut desk) = self.desks.remove(&key) {
            desk.target.width = 0.;
            desk.spring.set(desk.target);
            self.departing.push(desk);
        }
    }

    pub(super) fn thaw(&mut self) {
        self.sizing.thaw();
    }

    /// Keep a chosen desk clear of both edge fades. The scroll handle
    /// reports child bounds before the scroll offset is applied.
    fn scroll_by(&self, dx: Pixels) -> bool {
        let old = self.scroll.offset();
        let x = (old.x + dx).clamp(-self.scroll.max_offset().width, px(0.));
        if x == old.x {
            return false;
        }
        self.scroll.set_offset(point(x, old.y));
        true
    }

    fn reveal(&self, index: usize) {
        let Some(item) = self.scroll.bounds_for_item(index) else {
            return;
        };
        let view = self.scroll.bounds();
        let x = self.scroll.offset().x;
        let edge = px(EDGE).min(((view.size.width - item.size.width) * 0.5).max(px(0.)));
        let left = view.left() + edge - item.left() - x;
        let right = view.right() - edge - item.right() - x;
        self.scroll_by(left.max(px(0.)) + right.min(px(0.)));
    }
}

// Fade the final glyphs in the text itself so translucent glass and hover
// backgrounds show through.
fn desk_name(label: SharedString, room: f32, active: bool, window: &Window) -> gpui::Div {
    let mut style = window.text_style();
    style.font_family = theme::FONT.into();
    if active {
        style.font_weight = STRONG;
    }
    let line =
        window
            .text_system()
            .layout_line(&label, px(14.), &[style.to_run(label.len())], None);
    let mut text = gpui::StyledText::new(label.clone());
    if line.width > px(room) {
        let start = line
            .index_for_x(px((room - 20.).max(0.)))
            .unwrap_or_default();
        let end = line.index_for_x(px(room)).unwrap_or(label.len());
        text = text.with_highlights(
            label[start..]
                .char_indices()
                .take_while(|(i, _)| start + i <= end)
                .map(|(i, ch)| {
                    let at = start + i;
                    let alpha = ((room - f32::from(line.x_for_index(at))) / 20.).clamp(0., 1.);
                    (
                        at..at + ch.len_utf8(),
                        gpui::HighlightStyle {
                            fade_out: Some(1. - alpha),
                            ..Default::default()
                        },
                    )
                }),
        );
    }
    div()
        .w(px(room.max(0.)))
        .whitespace_nowrap()
        .overflow_hidden()
        .child(text)
}

#[derive(Clone)]
struct DraggedTab {
    key: u64,
    label: SharedString,
    width: f32,
    icon: Option<&'static str>,
    theme: Theme,
}

impl Render for DraggedTab {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        div()
            .flex()
            .items_center()
            .h(px(DESK_H))
            .w(px(self.width))
            .px(px(DESK_PAD))
            .rounded(px(7.))
            .bg(t.window_bg)
            .shadow(surface::float(t))
            .font_family(theme::FONT)
            .text_size(px(14.))
            .font_weight(STRONG)
            .text_color(t.fg)
            .map(|d| {
                if let Some(icon) = self.icon {
                    d.justify_center()
                        .child(line_icon(icon, CONTROL_GLYPH, t.fg))
                } else {
                    d.child(desk_name(
                        self.label.clone(),
                        self.width - 2. * DESK_PAD,
                        true,
                        window,
                    ))
                }
            })
    }
}

/// How far the strip's right group, from Settings to the window controls,
/// reaches in from the window's right edge.
pub(in crate::ui) fn right_group_width(window: &Window) -> Pixels {
    px(2. * BUTTON + ITEM_GAP + END) + frame::controls_width(window) + px(END)
}

/// A glyph button of the strip.
fn strip_button(
    id: &'static str,
    icon: &str,
    label: String,
    t: &Theme,
) -> gpui::Stateful<gpui::Div> {
    icon_button(id, icon, true, t)
        .occlude()
        .tooltip(tip(label, t))
}

// A child can occlude the strip. Observe pointer exit during capture.
fn watch_exit(browser: gpui::Entity<Browser>) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let thaw = |this: &mut Browser, cx: &mut Context<Browser>| {
                this.tab_strip.thaw();
                cx.notify();
            };
            let view = browser.clone();
            window.on_mouse_event(move |e: &gpui::MouseMoveEvent, phase, _, cx| {
                if phase.capture() && !bounds.contains(&e.position) {
                    view.update(cx, thaw);
                }
            });
            window.on_mouse_event(move |_: &gpui::MouseExitEvent, phase, _, cx| {
                if phase.capture() {
                    browser.update(cx, thaw);
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

impl Browser {
    /// Scrolls the strip so the active tab is fully visible.
    pub(super) fn reveal_tab(&mut self) {
        self.tab_strip.revealing = true;
    }

    fn tab_ix(&self, key: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.key == key)
    }

    fn select_tab_key(&mut self, key: u64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.tab_ix(key) {
            self.select_tab(ix, window, cx);
        }
    }

    pub(in crate::ui) fn close_tab_key(
        &mut self,
        key: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = self.tab_ix(key) {
            self.close_tab(ix, false, window, cx);
        }
    }

    fn close_with_mouse(&mut self, key: u64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.tab_ix(key) {
            self.close_tab(ix, true, window, cx);
        }
    }

    fn drag_desk(
        &mut self,
        event: &DragMoveEvent<DraggedTab>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.drag(cx).key;
        let Some(from) = self.tab_ix(key) else { return };
        let strip = &self.tab_strip;
        let at = event.event.position;
        if !event.bounds.contains(&at) {
            return;
        }
        let x = f32::from(at.x - strip.scroll.bounds().left() - strip.scroll.offset().x);
        let pinned = self.pinned_count();
        let group = if from < pinned {
            0..pinned
        } else {
            pinned..self.tabs.len()
        };
        let to = drag_target(
            from,
            x,
            group.filter_map(|i| {
                let r = strip.desks.get(&self.tabs[i].key)?.target;
                Some((i, r.x + r.width / 2.))
            }),
        );
        if from != to {
            self.tabs[from].opener = None;
            self.tab = move_item(&mut self.tabs, from, to, self.tab);
            cx.notify();
        }
    }

    pub(in crate::ui) fn render_tab_bar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let shortcut = |label: &str, id| {
            super::super::keymap::keys_of(id, self.saved.settings.shortcuts())
                .first()
                .map_or_else(
                    || label.to_owned(),
                    |key| format!("{label} ({})", super::super::keymap::display(key)),
                )
        };
        let roots = self.roots();
        let trash = trash_files();
        let pinned = self.pinned_count();
        let inset = self.board_inset();
        let room = f32::from(
            window.viewport_size().width - self.sidebar_width() - inset - right_group_width(window),
        ) - BUTTON
            - GRAB_SPACE
            - 5. * ITEM_GAP;
        let labels: Vec<SharedString> = (0..self.tabs.len())
            .map(|ix| self.desk_label(ix, &roots).into())
            .collect();
        let strip = &mut self.tab_strip;
        if strip.room != room {
            strip.room = room;
            strip.thaw();
            strip.revealing = true;
        }
        let widths = strip.sizing.layout(room, self.tabs.len(), pinned, self.tab);
        let animate = motion::enabled(cx);
        let now = Instant::now();
        let mut moving = false;
        let browser = cx.entity();
        if std::mem::take(&mut strip.revealing) {
            // The scroll handle has the new child bounds only after layout.
            let view = browser.clone();
            window.on_next_frame(move |_, cx| {
                view.update(cx, |this, cx| {
                    this.tab_strip.reveal(this.tab);
                    cx.notify();
                });
            });
        }
        let dragging = strip.dragging.filter(|_| cx.has_active_drag());
        if dragging.is_some() {
            let at = window.mouse_position();
            let bounds = strip.scroll.bounds();
            if bounds.contains(&at) {
                let left = (bounds.left() + px(EDGE) - at.x).max(px(0.));
                let right = (at.x - bounds.right() + px(EDGE)).max(px(0.));
                moving |= strip.scroll_by((left - right) * 0.45);
            }
        }
        let several = self.tabs.len() > 1;
        let (ring, hover, ink) = (controls::ring(t), t.hover, t.fg);
        let scroll_x = f32::from(strip.scroll.offset().x);
        let mut x = 0.;
        let first = strip.chip.is_none();
        let mut chip = None;
        let mut desks = Vec::with_capacity(self.tabs.len());
        for (i, (tab, label)) in self.tabs.iter().zip(labels).enumerate() {
            let on = i == self.tab;
            let key = tab.key;
            let dir = &tab.panes[tab.active].pane.dir;
            let width = widths.width(tab.pinned, on);
            let target = Rect {
                x,
                y: theme::STRIP_TOP.into(),
                width,
                height: DESK_H,
            };
            let new_desk = !first && !strip.desks.contains_key(&key);
            let start = if new_desk {
                Rect {
                    width: 0.,
                    ..target
                }
            } else {
                target
            };
            if on && new_desk {
                strip.chip = Some(SpringRect::new(start));
            }
            let desk = strip.desks.entry(key).or_insert_with(|| DeskMotion {
                label: label.clone(),
                spring: SpringRect::new(start),
                target,
            });
            desk.label = label.clone();
            desk.target = target;
            let mut step = |spring: &mut SpringRect| {
                if animate {
                    spring.set(target);
                } else {
                    spring.jump(target);
                }
                let rect = spring.step(now);
                moving |= !spring.settled();
                rect
            };
            let shown = step(&mut desk.spring);
            if on {
                chip = Some(step(
                    strip.chip.get_or_insert_with(|| SpringRect::new(target)),
                ));
            }
            let closable = several && !tab.pinned && (on || width >= HOVER_CLOSE);
            let group = SharedString::from(format!("tab-{key}"));
            let browser = browser.clone();
            let paths = tab
                .panes
                .iter()
                .map(|p| location_text(&p.pane.dir, &trash))
                .collect::<Vec<_>>()
                .join("\n");
            let icon = (tab.pinned || width < if closable { 74. } else { 50. }).then(|| {
                roots
                    .iter()
                    .find(|r| r.path == *dir)
                    .map_or("folder", |r| r.icon)
            });
            let trailing = if closable {
                CLOSE + CLOSE_PAD + 4.
            } else {
                DESK_PAD
            };
            let name_room = shown.width - DESK_PAD - trailing;
            let contents = div()
                .absolute()
                .left(px(shown.x - x))
                .h_full()
                .w(px(shown.width))
                .overflow_hidden()
                .flex()
                .items_center()
                .map(|d| {
                    if let Some(icon) = icon {
                        d.when(closable, |d| d.pr(px(CLOSE)))
                            .justify_center()
                            .child(line_icon(
                                icon,
                                CONTROL_GLYPH,
                                if on { t.fg } else { t.fg2 },
                            ))
                    } else if name_room >= 12. {
                        d.pl(px(DESK_PAD))
                            .child(desk_name(label.clone(), name_room, on, window))
                    } else {
                        d
                    }
                })
                .when(i + 1 < self.tabs.len() && !on && i + 1 != self.tab, |d| {
                    d.child(
                        div()
                            .absolute()
                            .right_0()
                            .top(px((DESK_H - 16.) / 2.))
                            .w(px(1.))
                            .h(px(16.))
                            .bg(t.line)
                            .group_hover(group.clone(), |s| s.invisible()),
                    )
                });
            let close = div()
                .id(("close-tab", key))
                .group("close-tab")
                .absolute()
                .right(px(CLOSE_PAD))
                .top(px((DESK_H - CLOSE) / 2.))
                .flex()
                .items_center()
                .justify_center()
                .size(px(CLOSE))
                .rounded_full()
                .hover(move |s| s.bg(hover))
                .when(!on, |d| {
                    d.invisible().group_hover(group.clone(), |s| s.visible())
                })
                .tooltip(tip_below(
                    shortcut("Close Desk", "close-desk"),
                    theme::TAB_BAR_H,
                    t,
                ))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .child(
                    line_icon("close", CONTROL_GLYPH, t.fg2)
                        .relative()
                        .left(px(shown.x + shown.width - x - width))
                        .group_hover("close-tab", move |s| s.text_color(ink)),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.close_with_mouse(key, window, cx);
                }));
            let slot = div()
                .id(("tab", key))
                .group(group)
                .relative()
                .flex_none()
                .h(px(DESK_H))
                .w(px(width))
                .rounded(px(7.))
                .when(on, |d| d.tab_index(0))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .focus({
                    let ring = ring.clone();
                    move |s| s.shadow(vec![ring])
                })
                .when(dragging.is_none(), |d| {
                    d.tooltip(tip_below(paths, theme::TAB_BAR_H, t))
                })
                .cursor_default()
                .map(|d| {
                    if on {
                        d.text_color(t.fg).font_weight(STRONG)
                    } else {
                        d.text_color(t.fg2).hover(move |s| s.bg(hover))
                    }
                })
                .when(dragging == Some(key), |d| d.opacity(0.35))
                .child(contents)
                .when(closable, |d| {
                    d.child(close.opacity(((shown.width - CLOSE) / CLOSE).clamp(0., 1.)))
                })
                .on_drag(
                    DraggedTab {
                        key,
                        label,
                        width,
                        icon,
                        theme: t.clone(),
                    },
                    move |tab, _, window, cx| {
                        browser.update(cx, |this, cx| {
                            this.tab_strip.thaw();
                            this.tab_strip.dragging = Some(tab.key);
                            this.select_tab_key(tab.key, window, cx);
                            cx.notify();
                        });
                        cx.new(|_| tab.clone())
                    },
                )
                .on_click(
                    cx.listener(move |this, _, window, cx| this.select_tab_key(key, window, cx)),
                )
                .on_mouse_up(
                    MouseButton::Middle,
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_with_mouse(key, window, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.open_desk_menu(key, e.position, window, cx);
                    }),
                );
            desks.push(slot);
            x += width + GAP;
        }
        // The departing label paints above the moving chip. It can extend
        // past the shortened list when the last desk closes.
        let mut leaving = Vec::new();
        strip.departing.retain_mut(|desk| {
            if !animate {
                return false;
            }
            let r = desk.spring.step(now);
            if r.width < 1. {
                return false;
            }
            moving = true;
            leaving.push(
                div()
                    .absolute()
                    .top(px(r.y))
                    .left(px(r.x + scroll_x))
                    .w(px(r.width))
                    .h(px(r.height))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .flex()
                    .items_center()
                    .text_color(t.fg2)
                    .opacity((r.width / 80.).min(1.))
                    .child(div().ml(px(DESK_PAD)).child(desk.label.clone())),
            );
            true
        });
        if moving {
            window.request_animation_frame();
        }
        let glass = t.glass(false).0;
        let fade = |left: bool| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .w(px(EDGE))
                .map(|d| if left { d.left_0() } else { d.right_0() })
                .bg(linear_gradient(
                    if left { 90. } else { 270. },
                    linear_color_stop(glass, 0.),
                    linear_color_stop(glass.opacity(0.), 1.),
                ))
        };
        let chip = chip.map(|r| {
            div()
                .absolute()
                .left(px(r.x + scroll_x))
                .top(px(r.y))
                .w(px(r.width))
                .h(px(r.height))
                .rounded(px(7.))
                .bg(t.window_bg)
                .shadow(surface::sheet(t))
        });

        div()
            .id("tab-bar")
            // Forgets a tab drag that ended anywhere, dropped or not, so a
            // later drag of files cannot dim a tab.
            .on_mouse_up(MouseButton::Left, cx.listener(Self::end_tab_drag))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::end_tab_drag))
            .on_drag_move(cx.listener(Self::drag_desk))
            .when(strip.sizing.frozen(), |d| d.child(watch_exit(browser)))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(ITEM_GAP))
            .h(theme::TAB_BAR_H)
            .pt(theme::STRIP_TOP)
            .pb(theme::ROW_GAP)
            // Desks start where the board does.
            .pl(inset)
            .pr(px(END))
            .text_size(px(14.))
            .child(frame::drag_surface())
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_shrink()
                    .min_w_0()
                    .max_w(px(room.max(0.)))
                    // Fills the strip's padding, so the chip's shadow isn't cut.
                    .mt(-theme::STRIP_TOP)
                    .mb(-theme::ROW_GAP)
                    .h(theme::TAB_BAR_H)
                    .overflow_hidden()
                    // The one field covers the desks while it is open.
                    .opacity(1. - self.field.shown())
                    .children(chip)
                    .child(
                        super::super::scroll::horizontal(
                            div()
                                .id("tab-list")
                                .occlude()
                                .flex()
                                .flex_shrink()
                                .min_w_0()
                                .h_full()
                                .pt(theme::STRIP_TOP)
                                .items_start()
                                .gap(px(GAP))
                                .children(desks),
                            Some(&strip.scroll),
                            t.fg2,
                        )
                        .without_bars(),
                    )
                    .when(scroll_x < -0.5, |d| d.child(fade(true)))
                    .when(
                        scroll_x + f32::from(strip.scroll.max_offset().width) > 0.5,
                        |d| d.child(fade(false)),
                    ),
            )
            .when(!leaving.is_empty(), |d| {
                d.child(
                    div()
                        .absolute()
                        .left(inset)
                        .top_0()
                        .h_full()
                        .w(px(room.max(0.)))
                        .overflow_hidden()
                        .children(leaving),
                )
            })
            .child(
                strip_button("new-tab", "add", shortcut("New Desk", "new-desk"), t)
                    .opacity(1. - self.field.shown())
                    .on_click(cx.listener(|this, _, window, cx| this.new_tab(window, cx))),
            )
            .child(div().flex_1().h_full().min_w(px(GRAB_SPACE)))
            .child(self.render_notice(cx))
            .child(
                strip_button("settings", "prefs", shortcut("Settings", "settings"), t).on_click(
                    |_, window, cx| window.dispatch_action(Box::new(OpenPreferences), cx),
                ),
            )
            .child(
                strip_button("find", "search", shortcut("Find", "find"), t)
                    .capture_any_mouse_down(cx.listener(Self::press_find_button))
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(Find), cx)),
            )
            .child(frame::controls(window, t).ml(px(END)))
    }

    fn end_tab_drag(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.tab_strip.dragging.take().is_some() {
            self.reveal_tab();
            cx.notify();
        }
    }
}
