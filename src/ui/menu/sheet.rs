//! Drawing a menu: the sheet that grows from its corner, its rows, tiles
//! and submenus.

use std::path::PathBuf;

use gpui::{
    deferred, div, prelude::*, px, rgb, rgba, Context, Corner, Div, FontWeight, Hsla, MouseButton,
    MouseDownEvent, ScrollHandle, SharedString, Stateful, Window,
};

use crate::assets;
use crate::ui::surface;
use crate::ui::theme::Theme;
use crate::ui::widgets::controls::{segment, track, STRONG};
use crate::ui::widgets::{text_width, tip};

use super::keys::Step;
use super::{
    floating, place, Anchor, Browser, Level, Look, MenuChoose, MenuClose, MenuDown, MenuEnd,
    MenuHome, MenuLeft, MenuRight, MenuUp, Row, Stop, CHOICE, GROUP_H, HEADING_H, ICON_GAP,
    ICON_SLOT, ITEM_H, LIT, MARGIN, MENU_W, MIN_W, PAD, PRESSED, RADIUS, SORT_W, TILES_H,
};

const DISABLED: f32 = 0.5;
/// Inside a row, before its icon and after its shortcut.
const ROW_PAD: f32 = 10.;
const LABEL: f32 = 13.5;
const SMALL: f32 = 12.;
/// The share of its size a sheet still grows by as it fades in.
const GROWTH: f32 = 0.1;

impl Browser {
    /// The open menu, or the one shrinking away after it closed.
    pub(in crate::ui) fn render_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Deferred> {
        let here = window.window_handle();
        if let Some(menu) = &self.menu {
            if menu.window != here {
                return None;
            }
            let Some((rows, highlight)) = self.menu_stops() else {
                // The pane closed under the menu.
                self.menu = None;
                return None;
            };
            let menu = self.menu.as_mut()?;
            let p = menu.presence.tick(window, cx).unwrap_or(1.);
            let anchor = menu.anchor;
            let (focus, scroll) = (menu.focus.clone(), menu.scroll.clone());
            let list = self.menu_rows_view(&rows, highlight, Level::Main, &scroll, cx);
            let card = self
                .menu_sheet(list, &rows, anchor, p, window)
                .key_context("Menu")
                .track_focus(&focus)
                .occlude()
                .on_modifiers_changed(cx.listener(
                    |this, event: &gpui::ModifiersChangedEvent, _, cx| {
                        if let Some(menu) = &mut this.menu {
                            menu.shift = event.modifiers.shift;
                            menu.alt = event.modifiers.alt;
                            cx.notify();
                        }
                    },
                ))
                .on_action(cx.listener(|this, _: &MenuLeft, _, cx| this.menu_side(false, cx)))
                .on_action(cx.listener(|this, _: &MenuRight, _, cx| this.menu_side(true, cx)))
                .on_action(cx.listener(|this, _: &MenuUp, _, cx| this.move_highlight(Step::Up, cx)))
                .on_action(
                    cx.listener(|this, _: &MenuDown, _, cx| this.move_highlight(Step::Down, cx)),
                )
                .on_action(
                    cx.listener(|this, _: &MenuHome, _, cx| this.move_highlight(Step::First, cx)),
                )
                .on_action(
                    cx.listener(|this, _: &MenuEnd, _, cx| this.move_highlight(Step::Last, cx)),
                )
                .on_action(
                    cx.listener(|this, _: &MenuChoose, window, cx| {
                        this.choose_highlight(window, cx)
                    }),
                )
                .on_action(
                    cx.listener(|this, _: &MenuClose, window, cx| this.dismiss_menu(window, cx)),
                )
                .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    let inside = this
                        .menu
                        .as_ref()
                        .and_then(|m| m.submenu.as_ref())
                        .is_some_and(|sub| sub.scroll.bounds().contains(&event.position));
                    if !inside {
                        this.dismiss_menu(window, cx);
                    }
                }));
            let child = self.render_submenu(&rows, window, cx);
            let menus = div().absolute().size_full().child(card).children(child);
            return Some(deferred(menus).with_priority(2));
        }
        let exit = self.menu_exit.as_mut().filter(|e| e.window == here)?;
        let Some(p) = exit.presence.tick(window, cx) else {
            self.menu_exit = None;
            return None;
        };
        let exit = self.menu_exit.take()?;
        let list = self.menu_rows_view(
            &exit.rows,
            exit.highlight,
            Level::Exiting,
            &ScrollHandle::new(),
            cx,
        );
        let sheet = self.menu_sheet(list, &exit.rows, exit.anchor, p, window);
        self.menu_exit = Some(exit);
        Some(deferred(sheet).with_priority(2))
    }

    /// The paper sheet at progress `p` of its way in from the corner, with
    /// the rows pinned to that corner inside it. With the anchor's `top`
    /// set, what doesn't fit the window scrolls.
    pub(super) fn menu_sheet(
        &self,
        list: impl IntoElement,
        rows: &[Row],
        anchor: Anchor,
        p: f32,
        window: &Window,
    ) -> Stateful<Div> {
        let t = &self.theme;
        let viewport = window.viewport_size();
        let width = width(rows, window);
        let window = (f32::from(viewport.width), f32::from(viewport.height));
        let content: f32 = rows.iter().map(Row::height).sum::<f32>() + 2. * PAD;
        let height = content.min(window.1 - 2. * MARGIN);
        let ([left, mut top, right, mut bottom], grows_from) =
            place(anchor.at, anchor.corner, (width, height), window);
        if let Some(from) = anchor.top {
            top = from.max(MARGIN);
            bottom = (from + content).min(window.1 - MARGIN);
        }
        let height = bottom - top;
        // Each edge moves to its place, away from the corner.
        let (ox, oy) = match grows_from {
            Corner::TopLeft => (left, top),
            Corner::TopRight => (right, top),
            Corner::BottomLeft => (left, bottom),
            Corner::BottomRight => (right, bottom),
        };
        let share = 1. - GROWTH * (1. - p);
        let lerp = |from: f32, to: f32| from + (to - from) * share;
        let (l, r) = (lerp(ox, left), lerp(ox, right));
        let (tp, b) = (lerp(oy, top), lerp(oy, bottom));
        div()
            .id("menu")
            .absolute()
            .left(px(l))
            .top(px(tp))
            .w(px(r - l))
            .h(px(b - tp))
            .opacity(p)
            .overflow_hidden()
            .rounded(px(RADIUS))
            .bg(t.window_bg)
            .shadow(floating(t))
            .text_color(t.fg)
            .text_size(px(LABEL))
            .child(
                div()
                    .absolute()
                    .map(|d| match grows_from {
                        Corner::TopLeft => d.top_0().left_0(),
                        Corner::TopRight => d.top_0().right_0(),
                        Corner::BottomLeft => d.bottom_0().left_0(),
                        Corner::BottomRight => d.bottom_0().right_0(),
                    })
                    .w(px(width))
                    .h(px(height))
                    .child(list),
            )
    }

    /// The rows, scrolling when the window is too short for them. Without
    /// `live` they draw only, for a menu on its way out.
    pub(super) fn menu_rows_view(
        &self,
        rows: &[Row],
        highlight: Option<usize>,
        level: Level,
        scroll: &ScrollHandle,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let mut next = 0;
        let mut elements = Vec::new();
        for row in rows {
            let element = match row {
                Row::Stop(stop) => {
                    next += 1;
                    self.render_stop(stop, next - 1, highlight == Some(next - 1), level, cx)
                }
                Row::Group(icon, label, stops) => {
                    let first = next;
                    let buttons: Vec<_> = stops
                        .iter()
                        .map(|stop| {
                            next += 1;
                            self.render_stop(stop, next - 1, highlight == Some(next - 1), level, cx)
                        })
                        .collect();
                    // The dots carry no names, so the label names the one in use.
                    let lit = highlight.and_then(|at| stops.get(at.checked_sub(first)?));
                    let label = match lit.map(|stop| &stop.look) {
                        Some(Look::Tag { tag, .. }) => tag.name(),
                        _ => label,
                    };
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(ICON_GAP))
                        .h(px(GROUP_H))
                        .pl(px(ROW_PAD))
                        .pr(px(2.))
                        .child(icon_slot(Some(assets::icon(icon)), t))
                        .child(div().flex_1().min_w_0().truncate().child(label))
                        .child(track(t).flex_none().children(buttons))
                        .into_any_element()
                }
                Row::Tiles(tiles) => div()
                    .flex()
                    .flex_none()
                    .gap(px(2.))
                    .h(px(TILES_H))
                    .pb(px(4.))
                    .children(tiles.iter().map(|stop| {
                        next += 1;
                        self.render_stop(stop, next - 1, highlight == Some(next - 1), level, cx)
                    }))
                    .into_any_element(),
                Row::Separator => div()
                    .flex_none()
                    .h(px(1.))
                    .mx(px(8.))
                    .my(px(4.))
                    .bg(t.line)
                    .into_any_element(),
                Row::Heading(text) => div()
                    .flex()
                    .flex_none()
                    .items_end()
                    .h(px(HEADING_H))
                    .px(px(ROW_PAD))
                    .pb(px(4.))
                    .text_size(px(SMALL))
                    .text_color(t.fg2)
                    .child(*text)
                    .into_any_element(),
            };
            elements.push(element);
        }
        crate::ui::scroll::vertical(
            div()
                .id("menu-rows")
                .size_full()
                .p(px(PAD))
                .flex()
                .flex_col()
                .children(elements),
            Some(scroll),
            t.fg,
        )
    }

    fn render_stop(
        &self,
        stop: &Stop,
        ix: usize,
        highlighted: bool,
        level: Level,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = &self.theme;
        let live = level != Level::Exiting;
        let branch = stop.branch();
        let lit = highlighted && stop.enabled;
        let base = match &stop.look {
            Look::Item {
                icon,
                label,
                keys,
                current,
                ..
            } => div()
                .id(("menu-stop", ix))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(ICON_GAP))
                .h(px(ITEM_H))
                .px(px(ROW_PAD))
                .rounded(px(RADIUS - PAD))
                .when(*current, |d| d.font_weight(STRONG))
                .child(icon_slot(icon.clone(), t))
                .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                .when(branch.is_some(), |d| {
                    d.child(crate::ui::widgets::line_icon("chevron", 14., t.fg2))
                })
                .when(!keys.is_empty(), |d| {
                    d.child(
                        div()
                            .flex_none()
                            .text_size(px(SMALL))
                            .text_color(t.fg2)
                            .child(keys.clone()),
                    )
                }),
            Look::Tile {
                icon,
                name,
                tooltip,
            } => div()
                .id(("menu-stop", ix))
                .flex()
                .flex_col()
                .flex_auto()
                .items_center()
                .justify_center()
                .gap(px(4.))
                .min_w(px(44.))
                .px(px(4.))
                .rounded(px(RADIUS - PAD))
                .text_size(px(11.5))
                .line_height(px(14.))
                .whitespace_nowrap()
                .child(icon_slot(Some(icon.clone()), t))
                .child(*name)
                .when(live, |d| d.tooltip(tip(tooltip.clone(), t))),
            Look::Choice { label, on } => segment(("menu-stop", ix), *label, *on, true, t)
                .h(px(CHOICE))
                .px(px(7.))
                .rounded(px(4.))
                .text_size(px(SMALL))
                .when(lit && !on, |d| d.text_color(t.fg)),
            Look::Tag { tag, on } => {
                let color: Hsla = rgb(tag.color()).into();
                let rings = vec![surface::ring(t.fg, 3.5), surface::ring(t.window_bg, 2.)];
                div()
                    .id(("menu-stop", ix))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(CHOICE))
                    .rounded(px(4.))
                    .child(
                        div()
                            .size(px(12.))
                            .rounded_full()
                            .bg(color)
                            .border_1()
                            .border_color(rgba(0x0000001a))
                            .when(*on, |d| d.shadow(rings)),
                    )
            }
        };
        let ink = t.fg;
        let chosen = matches!(stop.look, Look::Choice { on: true, .. });
        let ring = lit && chosen && self.menu.as_ref().is_some_and(|menu| menu.by_keys);
        base.when(lit && !chosen, |d| d.bg(ink.opacity(LIT)))
            .when(ring, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(4.))
                        .border_2()
                        .border_color(t.focus),
                )
            })
            .when(live && stop.enabled, |d| {
                d.active(move |s| s.bg(ink.opacity(PRESSED)))
            })
            .when(!stop.enabled, |d| d.opacity(DISABLED))
            .when(live, |d| {
                d.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    this.hover_menu(ix, branch, level, *hovered, cx);
                }))
            })
            // The sheet has the keyboard already, and its keys with it.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .when(live && stop.enabled, |d| {
                let (run, keep_open) = (stop.run.clone(), stop.keep_open);
                d.on_click(cx.listener(move |this, _, window, cx| {
                    this.choose(run.clone(), keep_open, window, cx)
                }))
            })
            .into_any_element()
    }
}

/// A sheet's width: the full width with tiles or choices in it, otherwise
/// what the longest row needs.
pub(super) fn width(rows: &[Row], window: &Window) -> f32 {
    let needs = |row: &Row| match row {
        Row::Tiles(_) => MENU_W,
        Row::Group(_, _, stops) => match stops.first().map(|stop| &stop.look) {
            Some(Look::Choice { .. }) if stops.len() > 3 => SORT_W,
            _ => MENU_W,
        },
        Row::Stop(Stop {
            look: Look::Item { label, keys, .. },
            ..
        }) => {
            let text = |text, size, weight| f32::from(text_width(window, text, size, weight));
            let label = text(label, LABEL, STRONG) + ICON_SLOT + ICON_GAP;
            // The gap before a shortcut keeps it apart from the label.
            let keys = if keys.is_empty() {
                // Room for the arrow of a submenu.
                ICON_SLOT + ICON_GAP
            } else {
                text(keys, SMALL, FontWeight::NORMAL) + 3. * ICON_GAP
            };
            (label + keys + 2. * (ROW_PAD + PAD))
                .ceil()
                .clamp(MIN_W, MENU_W)
        }
        _ => MIN_W,
    };
    let room = f32::from(window.viewport_size().width) - 2. * MARGIN;
    rows.iter().map(needs).fold(MIN_W, f32::max).min(room)
}

/// A row's icon in the text color, or the same room left empty, so labels
/// line up.
fn icon_slot(icon: Option<SharedString>, t: &Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(ICON_SLOT))
        .children(icon.map(|path| {
            if path.starts_with("theme/") {
                gpui::img(path).size(px(ICON_SLOT)).into_any_element()
            } else if path.starts_with('/') {
                gpui::img(PathBuf::from(path.as_ref()))
                    .size(px(ICON_SLOT))
                    .into_any_element()
            } else {
                gpui::svg()
                    .path(path)
                    .size(px(ICON_SLOT))
                    .text_color(t.fg)
                    .into_any_element()
            }
        }))
}
