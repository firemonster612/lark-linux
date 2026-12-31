//! Drawing a menu: the sheet that grows from its corner, its rows, tiles
//! and submenus.

use std::path::PathBuf;

use gpui::{
    deferred, div, prelude::*, px, rgb, rgba, Context, Corner, Div, Hsla, MouseDownEvent, Pixels,
    Point, ScrollHandle, SharedString, Stateful, Window,
};

use crate::assets;
use crate::ui::surface;
use crate::ui::theme::Theme;
use crate::ui::widgets::tip;

use super::keys::Step;
use super::{
    floating, place, Browser, Level, Look, MenuChoose, MenuClose, MenuDown, MenuEnd, MenuHome,
    MenuLeft, MenuRight, MenuUp, Row, Stop, HEADING_H, ICON_GAP, ICON_SLOT, ITEM_H, MARGIN, MENU_W,
    PAD, TAGS_H,
};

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
            let (position, corner) = (menu.position, menu.corner);
            let (focus, scroll) = (menu.focus.clone(), menu.scroll.clone());
            let list = self.menu_rows_view(&rows, highlight, Level::Main, &scroll, cx);
            let card = self
                .menu_sheet(list, &rows, position, corner, p, window)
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
        let sheet = self.menu_sheet(list, &exit.rows, exit.position, exit.corner, p, window);
        self.menu_exit = Some(exit);
        Some(deferred(sheet).with_priority(2))
    }

    /// The paper sheet at progress `p` of its growth from the corner, with
    /// the rows pinned to that corner inside it.
    pub(super) fn menu_sheet(
        &self,
        list: impl IntoElement,
        rows: &[Row],
        position: Point<Pixels>,
        corner: Corner,
        p: f32,
        window: &Window,
    ) -> Stateful<Div> {
        let t = &self.theme;
        let viewport = window.viewport_size();
        let window = (f32::from(viewport.width), f32::from(viewport.height));
        let content: f32 = rows.iter().map(Row::height).sum::<f32>() + 2. * PAD;
        let height = content.min(window.1 - 2. * MARGIN);
        // The folder menu has four sort choices beside its row label.
        let width = if rows
            .iter()
            .any(|r| matches!(r,Row::Group(Some(_),choices) if choices.len()>3))
        {
            300.
        } else {
            MENU_W
        };
        let width = width.min(window.0 - 2. * MARGIN);
        let ([left, top, right, bottom], grows_from) =
            place(position, corner, (width, height), window);
        // Each edge moves from the corner point to its place.
        let (ox, oy) = match grows_from {
            Corner::TopLeft => (left, top),
            Corner::TopRight => (right, top),
            Corner::BottomLeft => (left, bottom),
            Corner::BottomRight => (right, bottom),
        };
        let lerp = |from: f32, to: f32| from + (to - from) * p;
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
            .rounded(px(6.))
            .bg(t.window_bg)
            .shadow(floating(t))
            .text_color(t.fg)
            .text_size(px(13.5))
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
                Row::Group(label, stops) => {
                    let buttons: Vec<_> = stops
                        .iter()
                        .map(|stop| {
                            next += 1;
                            self.render_stop(stop, next - 1, highlight == Some(next - 1), level, cx)
                        })
                        .collect();
                    match label {
                        None => div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .h(px(TAGS_H))
                            .px(px(4.))
                            .children(buttons)
                            .into_any_element(),
                        Some((icon, label)) => div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(1.))
                            .h(px(ITEM_H))
                            .pl(px(10.))
                            .pr(px(2.))
                            .child(icon_slot(Some(assets::icon(icon)), t).mr(px(ICON_GAP - 1.)))
                            .child(div().flex_1().child(*label))
                            .children(buttons)
                            .into_any_element(),
                    }
                }
                Row::Tiles(tiles) => div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_around()
                    .h(px(row.height()))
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
                    .px(px(10.))
                    .pb(px(3.))
                    .text_size(px(12.))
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
                .px(px(10.))
                .rounded(px(5.))
                .when(*current, |d| d.font_weight(gpui::FontWeight(650.)))
                .child(icon_slot(icon.clone(), t))
                .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                .when(branch.is_some(), |d| {
                    d.child(crate::ui::widgets::line_icon("chevron", 14., t.fg2))
                })
                .when(!keys.is_empty(), |d| {
                    d.child(
                        div()
                            .flex_none()
                            .text_size(px(12.))
                            .text_color(t.fg2)
                            .child(keys.clone()),
                    )
                }),
            Look::Tile { icon, tooltip } => div()
                .id(("menu-stop", ix))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(38.))
                .rounded(px(5.))
                .child(icon_slot(Some(icon.clone()), t))
                .when(live, |d| d.tooltip(tip(tooltip.clone(), t))),
            Look::Choice { label, on } => div()
                .id(("menu-stop", ix))
                .flex()
                .items_center()
                .h(px(24.))
                .px(px(5.))
                .rounded(px(5.))
                .text_size(px(12.))
                .text_color(if *on { t.fg } else { t.fg2 })
                .when(*on, |d| d.font_weight(gpui::FontWeight(650.)))
                .child(*label),
            Look::Tag { tag, on } => {
                let color: Hsla = rgb(tag.color()).into();
                let rings = vec![surface::ring(t.fg, 3.5), surface::ring(t.window_bg, 2.)];
                div()
                    .id(("menu-stop", ix))
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(30.))
                    .h(px(26.))
                    .rounded(px(5.))
                    .child(
                        div()
                            .size(px(12.))
                            .rounded_full()
                            .bg(color)
                            .border_1()
                            .border_color(rgba(0x0000001a))
                            .when(*on, |d| d.shadow(rings)),
                    )
                    .tooltip(tip(
                        format!("{} {}", if *on { "Remove" } else { "Tag" }, tag.name()),
                        t,
                    ))
            }
        };
        let hover = t.hover;
        base.when(lit, |d| d.bg(hover))
            .when(!stop.enabled, |d| d.opacity(0.38))
            .when(live, |d| {
                d.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    this.hover_menu(ix, branch, level, *hovered, cx);
                }))
            })
            .when(live && stop.enabled, |d| {
                let (run, keep_open) = (stop.run.clone(), stop.keep_open);
                d.on_click(cx.listener(move |this, _, window, cx| {
                    this.choose(run.clone(), keep_open, window, cx)
                }))
            })
            .into_any_element()
    }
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
