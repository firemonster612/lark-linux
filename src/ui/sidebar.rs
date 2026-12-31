//! The places column, written on the window's glass: favorites, drives,
//! cloud and network, saved searches, then tags and Trash. Groups are told
//! apart by space alone. The current place sits on a paper chip.
//!
//! Dragged folders pin to Favorites: on the line between two favorites, or
//! below the last, they go there, and on the "Drop to pin" slot that opens
//! at the end of the group while files are dragged they go last.
//!
//! Every place is a tab stop. Up and Down move between places, Escape returns
//! to the files, and Enter or Space opens the focused place. A right-click on
//! a favorite offers its actions, Remove from Favorites among them. The right
//! edge drags to resize.

use std::path::PathBuf;

use gpui::{
    canvas, div, point, prelude::*, px, rgb, transparent_black, AnyElement, App, Context, Div,
    ElementId, ExternalPaths, FontWeight, KeyDownEvent, MouseButton, PathBuilder, Pixels,
    SharedString, Stateful, Window,
};

use crate::browse::format;
use crate::browse::pane::Pick;
use crate::browse::places;
use crate::browse::settings::Tag;
use crate::browse::{recent, tagged};
use lark::ops::Drive;

use super::browser::{trash_files, Browser};
use super::drag::{dragging_files, DraggedFiles};
use super::motion::Presence;
use super::theme::{self, Theme};
use super::widgets::controls::STRONG;
use super::widgets::nav_row::{glyph_in, glyph_ink, nav_glyph, nav_label, nav_row, NAV_ROW_H};
use super::widgets::{line_icon, tip};

mod resize;

/// Room right of the places, before the board's gap.
pub(super) const PAD_R: f32 = 4.;
const DRIVE_H: f32 = 44.;
/// The space between groups, which stand in for headings.
const GROUP_GAP: f32 = 16.;

impl Browser {
    pub(super) fn render_sidebar(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let settings = &self.saved.settings;
        let region = self.regions.sidebar();

        let mut groups: Vec<Vec<AnyElement>> = vec![self.favorite_rows(cx)];
        if settings.show_drives {
            groups.push(
                self.drives
                    .iter()
                    .enumerate()
                    .map(|(i, drive)| self.drive_row(i, drive, cx).into_any_element())
                    .collect(),
            );
        }
        let devices = &super::preferences::controls::DEVICES;
        if settings.shows(devices.id, devices.on) {
            groups.push(self.render_devices(cx));
        }
        let mut remote = self.render_cloud(cx);
        remote.extend(self.render_network(cx));
        groups.push(remote);
        groups.push(self.render_saved_searches(cx));
        let mut last = Vec::new();
        if settings.show_tags {
            last.push(self.tag_strip(cx).into_any_element());
        }
        last.push(self.trash_row(cx).into_any_element());
        groups.push(last);

        // The places run the window's full height. The first sits level with
        // the desks, and the empty glass above and below moves the window.
        let glass = || div().relative().child(super::frame::drag_surface());
        let mut places = div()
            .id("places")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .pl(px(8.))
            .pr(px(PAD_R))
            .child(glass().flex_none().h(theme::STRIP_TOP));
        for (i, group) in groups.into_iter().filter(|g| !g.is_empty()).enumerate() {
            places = places
                .when(i > 0, |d| d.child(div().flex_none().h(px(GROUP_GAP))))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .flex_col()
                        .gap(theme::ROW_GAP)
                        .children(group),
                );
        }
        places = places.child(glass().flex_1().min_h(px(8.)));

        div()
            .id("sidebar")
            .track_focus(&region)
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                this.sidebar_key(e, &region, window, cx)
            }))
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .w(self.sidebar_width())
            .h_full()
            .text_size(px(13.5))
            .text_color(t.fg)
            .child(super::scroll::vertical(places, None, t.fg2))
            .children(self.render_tray(window, cx))
            .child(self.sidebar_edge(cx))
    }

    /// A thin target across the top edge of a favorite row, or the bottom
    /// edge of the last one, that pins dropped folders before `before`, or
    /// last. A line marks it under the cursor. It covers the row's edge, so
    /// the row's middle still copies or moves into the folder.
    fn pin_slot(&self, i: usize, before: Option<PathBuf>, cx: &mut Context<Self>) -> Stateful<Div> {
        let group = SharedString::from(format!("pin-slot-{i}"));
        let accent = self.theme.accent;
        // The row's 2px border sits outside the insets, so -7px would center
        // the 10px slot on the row's outer edge. This centers it in the gap.
        let edge = px(-7.) - theme::ROW_GAP / 2.;
        let slot = div()
            .id(("pin-slot", i))
            .group(group.clone())
            .absolute()
            .left(px(-2.))
            .right(px(-2.))
            .h(px(10.))
            .flex()
            .items_center()
            .rounded(px(3.))
            .occlude()
            .map(|d| {
                if before.is_some() {
                    d.top(edge)
                } else {
                    d.bottom(edge)
                }
            })
            // A ring capping the line's start, as in KDE's insertion marks.
            .child(
                div()
                    .flex_none()
                    .size(px(7.))
                    .rounded_full()
                    .border_2()
                    .border_color(transparent_black())
                    .group_drag_over::<DraggedFiles>(group.clone(), move |s| s.border_color(accent))
                    .group_drag_over::<ExternalPaths>(group.clone(), move |s| {
                        s.border_color(accent)
                    }),
            )
            .child(
                div()
                    .h(px(2.))
                    .flex_1()
                    .rounded_full()
                    .group_drag_over::<DraggedFiles>(group.clone(), move |s| s.bg(accent))
                    .group_drag_over::<ExternalPaths>(group, move |s| s.bg(accent)),
            );
        self.pin_target(slot, before, cx)
    }

    /// The favorites, then the "Drop to pin" slot.
    fn favorite_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let home = places::home();
        let dragging = dragging_files(cx);
        let pinned = self.pinned_places();
        let last = pinned.len().saturating_sub(1);
        // Recent sits under Home, or first when Home isn't pinned.
        let recent_at = pinned
            .iter()
            .position(|p| p.path == home)
            .map_or(0, |i| i + 1);
        let mut rows: Vec<AnyElement> = pinned
            .into_iter()
            .enumerate()
            .map(|(i, place)| {
                // Home goes by the user's name, as in the breadcrumbs of other desktops.
                let name = match home.file_name() {
                    Some(user) if place.path == home => user.to_string_lossy().into_owned(),
                    _ => place.label,
                };
                let dir = place.path.clone();
                let on = self.is_current(&place.path);
                let row = self
                    .place_row(("fav", i).into(), place.icon, name, on)
                    .text_size(px(14.));
                let row = self.sidebar_drop_target(row, place.path.clone(), cx);
                self.opens(row, place.path.clone(), cx)
                    .when(dragging, |row| {
                        row.child(self.pin_slot(i, Some(place.path), cx))
                            .when(i == last, |row| row.child(self.pin_slot(i + 1, None, cx)))
                    })
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                            this.open_place_menu(dir.clone(), e.position, window, cx)
                        }),
                    )
                    .into_any_element()
            })
            .collect();
        rows.insert(recent_at, self.recent_row(cx).into_any_element());
        rows.push(
            PinSlot {
                shown: dragging,
                slot: self.drop_to_pin(cx),
            }
            .into_any_element(),
        );
        rows
    }

    /// A dashed slot that pins dropped folders last.
    fn drop_to_pin(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = &self.theme;
        let ink = t.fg;
        let slot = div()
            .id("drop-to-pin")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .h(px(NAV_ROW_H))
            .px(px(10.))
            .rounded(px(6.))
            .border_1()
            .border_dashed()
            .border_color(t.fg2)
            .text_color(t.fg2)
            .child("Drop to pin")
            .drag_over::<DraggedFiles>(move |s, _, _, _| s.border_color(ink).text_color(ink))
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.border_color(ink).text_color(ink));
        self.pin_target(slot, None, cx)
    }

    /// A mounted drive opens and takes drops. An unmounted one mounts on
    /// click. Both show a ring of used space around the drive's glyph.
    fn drive_row(&self, i: usize, drive: &Drive, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = &self.theme;
        let id: ElementId = ("drive", i).into();
        let show_space = self.saved.settings.show_storage;
        let transfer = self.transfer_detail(i);
        let progress = transfer.as_ref().and_then(|d| d.progress);
        let undo = transfer.as_ref().and_then(|d| d.undo);
        let used = progress.or_else(|| drive.space.filter(|_| show_space).map(|s| s.used()));
        let on = drive.mount.as_ref().is_some_and(|m| self.is_current(m));
        let detail = transfer.as_ref().map(|d| d.text.clone()).or_else(|| {
            drive
                .space
                .filter(|_| show_space)
                .map(|space| usage(space.total, space.free))
        });
        let text = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .child(nav_label(drive.name.clone()))
            .children(detail.map(|d| {
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap(px(4.))
                    .child(
                        nav_label(d)
                            .mt(px(1.))
                            .text_size(px(12.))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(if transfer.is_some() { t.fg } else { t.fg2 }),
                    )
                    .when_some(undo, |row, order| {
                        row.child(
                            div()
                                .id(("drive-undo", order))
                                .tab_index(0)
                                .flex_none()
                                .flex()
                                .items_center()
                                .h(px(20.))
                                .px(px(6.))
                                .rounded(px(5.))
                                .text_size(px(12.))
                                .font_weight(STRONG)
                                .hover(|s| s.bg(t.hover))
                                .focus(|s| s.underline())
                                .child("Undo")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    window.focus(&this.files_focus);
                                    this.undo_order(order, cx);
                                })),
                        )
                    })
            }));
        let row = self
            .row_base(id, on)
            .h(px(DRIVE_H))
            .gap(px(9.))
            .pl(px(2.))
            .pr(px(2.))
            .child(gauge(drive_glyph(drive), used, progress.is_some(), t))
            .child(text)
            .on_mouse_down(gpui::MouseButton::Right, {
                let drive = drive.clone();
                cx.listener(move |b, event: &gpui::MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    b.open_drive_menu(drive.clone(), event.position, w, cx);
                })
            });
        let d = drive.clone();
        let Some(mount) = &drive.mount else {
            return row
                .opacity(0.5)
                .tooltip(tip("Click to mount", t))
                .on_click(cx.listener(move |this, _, _, cx| this.mount(d.clone(), cx)));
        };
        let row = self.sidebar_drop_target(row, mount.clone(), cx);
        if progress.is_some() {
            return row.tooltip(tip("Show transfers", t)).on_click(cx.listener(
                |this, _, window, cx| {
                    this.toggle_queue(cx);
                    window.focus(&this.files_focus);
                },
            ));
        }
        self.opens(row, mount.clone(), cx)
            .when_some(drive.space, |row, space| {
                let free = format!(
                    "{} free of {}",
                    format::size(space.free),
                    format::size(space.total)
                );
                row.tooltip(tip(free, t))
            })
            .when(drive.can_eject && transfer.is_none(), |row| {
                let name = drive.name.clone();
                row.child(
                    self.row_button(("eject", i).into(), "eject", 14.)
                        .tooltip(tip(format!("Eject {name}"), t))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.eject(d.clone(), cx);
                        })),
                )
            })
    }

    /// The six tags as color dots. A click shows every file with that tag,
    /// and the shown tag wears a ring.
    fn tag_strip(&self, cx: &mut Context<Self>) -> Div {
        let t = &self.theme;
        let (accent, hover) = (t.accent, t.hover);
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(NAV_ROW_H))
            .px(px(3.))
            .gap(px(2.))
            .children(Tag::ALL.into_iter().map(|tag| {
                let path = tagged::location(tag);
                let on = self.is_current(&path);
                let dot = div()
                    .size(px(11.))
                    .rounded_full()
                    .bg(rgb(tag.color()))
                    .border_1()
                    .border_color(gpui::hsla(0., 0., 0., 0.1));
                let button = div()
                    .id(("tag", tag as usize))
                    .focusable()
                    .tab_index(0)
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(26.))
                    .rounded_full()
                    .border_2()
                    .border_color(if on { t.fg } else { transparent_black() })
                    .hover(move |s| s.bg(hover))
                    .focus(move |s| s.border_color(accent))
                    .tooltip(tip(tag.name(), t))
                    .child(dot);
                self.opens(button, path, cx)
            }))
    }

    /// Files opened lately, in Lark or other apps.
    fn recent_row(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let place = recent::root();
        let on = self.is_current(&place.path);
        let row = self.place_row("recent".into(), place.icon, place.label, on);
        self.opens(row, place.path, cx)
    }

    fn trash_row(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let path = trash_files();
        let count = self.trash_count.filter(|&n| n > 0);
        let icon = if count.is_some() {
            "trash-full"
        } else {
            "trash"
        };
        let row = self.place_row("trash".into(), icon, "Trash", self.is_current(&path));
        let row = self.sidebar_drop_target(row, path.clone(), cx);
        self.opens(row, path.clone(), cx)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                    this.open_place_menu(path.clone(), e.position, window, cx);
                }),
            )
            .children(count.map(|n| self.aside(n.to_string())))
    }

    /// Up and Down step through the places without leaving the sidebar,
    /// Escape returns to the files. On the sidebar itself, reached with F6,
    /// Down or Enter goes to the first place.
    fn sidebar_key(
        &mut self,
        e: &KeyDownEvent,
        region: &gpui::FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let m = &e.keystroke.modifiers;
        if m.alt || m.control || m.platform || m.shift {
            return;
        }
        let on_region = region.is_focused(window);
        let from = window.focused(cx);
        match e.keystroke.key.as_str() {
            "escape" => window.focus(&self.files_focus),
            "down" => window.focus_next(),
            "enter" | "space" if on_region => window.focus_next(),
            "up" if !on_region => window.focus_prev(),
            _ => return,
        }
        // Stepping past either end would leave the sidebar.
        if !region.contains_focused(window, cx) && e.keystroke.key != "escape" {
            if let Some(from) = from {
                window.focus(&from);
            }
        }
        cx.stop_propagation();
    }

    /// Small muted text at the end of a row, such as a count or a protocol.
    pub(super) fn aside(&self, text: impl Into<SharedString>) -> Div {
        div()
            .flex_none()
            .pl(px(6.))
            .text_size(px(12.))
            .font_weight(FontWeight::NORMAL)
            .text_color(self.theme.fg2)
            .child(text.into())
    }

    /// A small button at the end of a row, such as Eject.
    pub(super) fn row_button(&self, id: ElementId, icon: &str, size: f32) -> Stateful<Div> {
        let t = &self.theme;
        let hover = t.hover;
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(28.))
            .rounded(px(5.))
            .hover(move |s| s.bg(hover))
            .child(line_icon(icon, size, t.fg2))
    }

    /// The parts every place shares, from the shared navigation row.
    pub(super) fn row_base(&self, id: ElementId, on: bool) -> Stateful<Div> {
        nav_row(id, on, &self.theme)
    }

    /// A place: its glyph and its name, on the chip when `on`. Callers add
    /// what follows the name, such as an aside or a button.
    pub(super) fn place_row(
        &self,
        id: ElementId,
        icon: &'static str,
        name: impl Into<SharedString>,
        on: bool,
    ) -> Stateful<Div> {
        self.place_with_detail(id, icon, name.into(), on, None)
    }

    pub(super) fn place_with_detail(
        &self,
        id: ElementId,
        icon: &'static str,
        name: SharedString,
        on: bool,
        detail: Option<String>,
    ) -> Stateful<Div> {
        self.row_base(id, on)
            .when(detail.is_some(), |row| row.h(px(DRIVE_H)))
            .child(nav_glyph(icon, on, &self.theme))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(nav_label(name))
                    .children(detail.map(|text| self.aside(text).pl_0())),
            )
    }

    /// A quiet row at the end of a group, such as Add Account.
    pub(super) fn quiet_row(
        &self,
        id: ElementId,
        icon: &'static str,
        name: &'static str,
    ) -> Stateful<Div> {
        let t = &self.theme;
        self.row_base(id, false)
            .text_color(t.fg2)
            .child(glyph_in(icon, t.fg2))
            .child(nav_label(name).flex_1().min_w_0())
    }

    /// Makes a sidebar row take dropped files into `dest`, outlined in the
    /// accent color while files hover over it.
    pub(super) fn sidebar_drop_target(
        &self,
        row: Stateful<Div>,
        dest: PathBuf,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = &self.theme;
        let (soft, accent) = (t.accent.opacity(0.17), t.accent);
        self.drop_target(row, dest, soft, cx)
            .drag_over::<DraggedFiles>(move |s, _, _, _| s.border_color(accent))
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.border_color(accent))
    }

    /// Whether the active pane shows the folder `path` itself, not a search
    /// in it, which its saved search marks instead.
    fn is_current(&self, path: &std::path::Path) -> bool {
        self.pane.dir == path && self.pane.search.is_none()
    }

    /// Makes `row` open `path` in the active pane on click.
    fn opens(&self, row: Stateful<Div>, path: PathBuf, cx: &mut Context<Self>) -> Stateful<Div> {
        row.on_click(cx.listener(move |this, _, window, cx| {
            if this.pane.dir != path {
                this.navigate(path.clone(), Pick::Nothing, cx);
            }
            window.focus(&this.files_focus);
        }))
    }
}

fn drive_glyph(drive: &Drive) -> &'static str {
    if drive.mount.as_deref() == Some(std::path::Path::new("/")) {
        "drive-root"
    } else if drive.device.to_string_lossy().contains("mmcblk") {
        "sd-card"
    } else if drive.can_eject {
        "removable"
    } else {
        "drive"
    }
}

/// Used space as "412 of 1000 GB", both in one unit. Terabyte drives
/// below 10 TB count in GB, as their labels do.
pub(super) fn usage(total: u64, free: u64) -> String {
    const KB: f64 = format::BYTES_PER_KB as f64;
    const MB: f64 = KB * KB;
    const GB: f64 = MB * KB;
    const TB: f64 = GB * KB;
    let (scale, unit) = [(10. * TB, TB, "TB"), (GB, GB, "GB"), (MB, MB, "MB")]
        .into_iter()
        .find(|&(limit, _, _)| total as f64 >= limit)
        .map_or((KB, "kB"), |(_, scale, unit)| (scale, unit));
    let number = |bytes: u64| {
        let value = bytes as f64 / scale;
        if value < 10. && value.fract() > 0.05 {
            format!("{value:.1}")
        } else {
            format!("{value:.0}")
        }
    };
    let used = total.saturating_sub(free);
    format!("{} of {} {unit}", number(used), number(total))
}

/// A 28px ring of the `used` share around a drive's glyph. The arc starts
/// at the top and runs clockwise. Without a share only the track shows.
pub(super) fn gauge(icon: &'static str, used: Option<f32>, live: bool, t: &Theme) -> Div {
    let (track, arc) = (t.line, if live { t.accent } else { t.fg2 });
    let used = used.map(|u| u.clamp(0., 1.));
    let ring = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            const R: f32 = 12.5;
            const WIDTH: f32 = 2.2;
            let center = bounds.center();
            let at = |turn: f32| {
                let angle = turn * std::f32::consts::TAU;
                center + point(px(R * angle.sin()), px(-R * angle.cos()))
            };
            let radii = point(px(R), px(R));
            let stroke = |from: f32, to: f32| {
                let mut path = PathBuilder::stroke(px(WIDTH));
                path.move_to(at(from));
                // Half turns at most, so a full circle stays well defined.
                let mut start = from;
                while start < to {
                    let end = (start + 0.5).min(to);
                    path.arc_to(radii, px(0.), false, true, at(end));
                    start = end;
                }
                path.build().ok()
            };
            if let Some(path) = stroke(0., 1.) {
                window.paint_path(path, track);
            }
            let Some(used) = used.filter(|&u| u > 0.005) else {
                return;
            };
            if let Some(path) = stroke(0., used) {
                window.paint_path(path, arc);
            }
            // Round caps.
            for turn in [0., used] {
                if let Some(cap) = dot(at(turn), WIDTH / 2.) {
                    window.paint_path(cap, arc);
                }
            }
        },
    );
    div()
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(28.))
        .child(ring.absolute().inset_0())
        .child(line_icon(icon, 12., glyph_ink(t)))
}

/// A filled circle of `radius` around `center`.
fn dot(center: gpui::Point<Pixels>, radius: f32) -> Option<gpui::Path<Pixels>> {
    let mut path = PathBuilder::fill();
    let radii = point(px(radius), px(radius));
    path.move_to(center - point(px(radius), px(0.)));
    path.arc_to(
        radii,
        px(0.),
        false,
        true,
        center + point(px(radius), px(0.)),
    );
    path.arc_to(
        radii,
        px(0.),
        false,
        true,
        center - point(px(radius), px(0.)),
    );
    path.close();
    path.build().ok()
}

/// The "Drop to pin" slot, which opens while files are dragged and closes
/// after. It keeps its presence between frames, so it needs the window.
#[derive(IntoElement)]
struct PinSlot {
    shown: bool,
    slot: Stateful<Div>,
}

impl RenderOnce for PinSlot {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let presence = window.use_keyed_state("drop-to-pin", cx, |_, _| Presence::hidden());
        let progress = presence.update(cx, |p, cx| {
            p.set(self.shown);
            p.tick(window, cx)
        });
        // Takes back the gap before it, so it adds no space while closed.
        div().mt(-theme::ROW_GAP).when_some(progress, |d, p| {
            d.h((px(NAV_ROW_H) + theme::ROW_GAP) * p)
                .pt(theme::ROW_GAP)
                .overflow_hidden()
                .opacity(p)
                .child(self.slot)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_reads_in_the_total_unit() {
        assert_eq!(usage(1_000_000_000_000, 588_000_000_000), "412 of 1000 GB");
        assert_eq!(usage(64_000_000_000, 43_000_000_000), "21 of 64 GB");
        assert_eq!(usage(2_000_000_000_000, 800_000_000_000), "1200 of 2000 GB");
        assert_eq!(usage(16_000_000_000_000, 4_000_000_000_000), "12 of 16 TB");
        assert_eq!(usage(4_000_000_000, 4_000_000_000), "0 of 4 GB");
    }
}
