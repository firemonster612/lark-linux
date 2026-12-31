//! Folder tile headers, file tallies and empty states.

mod trail;

use gpui::{
    div, img, point, prelude::*, px, AnyElement, App, BoxShadow, ClickEvent, Context, Div,
    ElementId, FontWeight, Hsla, MouseButton, MouseDownEvent, Pixels, Stateful, Window,
};

use crate::assets;
use crate::browse::format;
use crate::browse::pane::Status;
use crate::browse::search::Scope;
use crate::browse::view::View;

use super::browser::Browser;
use super::motion;
use super::preferences::controls;
use super::surface;
use super::theme::{self, Theme};
use super::widgets::icon_button::{button_frame, icon_button};
use super::widgets::{line_icon, tip};

pub(super) use trail::Trail;

pub(super) fn tool(
    icon: &'static str,
    label: &'static str,
    enabled: bool,
    browser: &Browser,
) -> Stateful<Div> {
    let t = &browser.theme;
    let button = if icon == "more" {
        button_frame(icon, enabled, t)
            .text_color(t.fg2)
            .text_size(px(17.))
            .child("•••")
    } else {
        icon_button(icon, icon, enabled, t)
    };
    button.when(browser.menu.is_none(), |d| d.tooltip(tip(label, t)))
}

fn header() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(1.))
        .h(px(42.))
        .my(px(6.))
        .mx(px(8.))
        .text_size(px(13.))
}

/// Folder entries carry the directory's own size, not their contents, so
/// only files count toward the total. `None` when no file is selected.
fn selection_tally(n: usize, bytes: Option<u64>) -> String {
    match bytes {
        Some(bytes) => format!("{n} selected, {}", format::size(bytes)),
        None => format!("{n} selected"),
    }
}

struct HeaderFit {
    short: bool,
    more: bool,
    trail: f32,
}

/// Reserve the full title before offering room to any ancestor. After
/// dropping ancestors, shorten the tally and finally fold the tools.
fn fit_header(room: f32, title: f32, tools: usize, tally: f32, count: f32) -> HeaderFit {
    let buttons = if tools == 0 {
        0.
    } else {
        30. * tools as f32 + 4.
    };
    let short = room < title + buttons + tally;
    let more = tools > 1 && room < title + buttons + count;
    let available = room - if short { count } else { tally } - if more { 34. } else { buttons };
    HeaderFit {
        short,
        more,
        trail: if short {
            available.min(title)
        } else {
            available
        },
    }
}

impl Browser {
    pub(super) fn render_pane_head(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.is_active_pane();
        let filter = self.searching();
        let width = f32::from(self.content_width);
        let pane = self.pane_id;
        let region = self.regions.trail(pane);
        let show_tools = active || self.hovered || region.contains_focused(window, cx);
        let back = self.can_step_back();
        let split = self.is_split();
        let list = self.view() == View::Icons;
        let editing = active && self.editing_location();
        let (n, mut tally) = self.tally_text(filter);
        let title = crate::browse::places::folder_label(&self.pane.dir, &self.roots());
        let title_width = if editing || filter {
            160.
        } else {
            trail::text_width(&title, px(18.), FontWeight::BOLD, cx) + 52.
        };
        let on = |id| controls::shown(&self.saved.settings, id);
        let back_button = on("header.back");
        let view = on("header.view");
        let beside = on("header.beside");
        let details = on("header.details");
        let tools = if show_tools {
            1 + [view, beside, details, split]
                .into_iter()
                .filter(|v| *v)
                .count()
        } else {
            0
        };
        let measure = |s: &str| trail::text_width(s, px(12.5), FontWeight::SEMIBOLD, cx) + 18.;
        let room = width - 20. - if back_button { 31. } else { 0. };
        let count = n.to_string();
        let fit = fit_header(room, title_width, tools, measure(&tally), measure(&count));
        if fit.short {
            tally = count;
        }
        let location = if editing {
            self.location_field(cx)
        } else if filter {
            self.search_title(title, cx)
        } else {
            self.render_trail(fit.trail, cx)
        };
        let compact = fit.more;
        let tools = div()
            .flex()
            .items_center()
            .flex_none()
            .mr(px(4.))
            .when(compact, |d| {
                d.child(tool("more", "More", true, self).on_click(
                    cx.listener(|this, _, window, cx| this.open_view_options(true, window, cx)),
                ))
            })
            .when(!compact, |d| {
                d.when(view, |d| {
                    d.child(
                        tool(
                            if list { "view-list" } else { "view-icons" },
                            if list { "List view" } else { "Icon view" },
                            true,
                            self,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_view(if list { View::List } else { View::Icons }, cx)
                        })),
                    )
                })
                .child(tool("sort", "Sort and view options", true, self).on_click(
                    cx.listener(|this, _, window, cx| this.open_view_options(false, window, cx)),
                ))
                .when(beside, |d| {
                    d.child(
                        tool("split", "Open beside (Ctrl+Enter)", !split, self).when(!split, |d| {
                            d.on_click(cx.listener(|this, _, window, cx| {
                                this.beside_from_header(window, cx)
                            }))
                        }),
                    )
                })
                .when(details, |d| {
                    d.child(
                        tool("details", "Details (Ctrl+I)", true, self)
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_inspector(cx))),
                    )
                })
                .when(split, |d| {
                    d.child(
                        tool("close", "Close tile", true, self).on_click(cx.listener(
                            move |this, _, window, cx| {
                                if let Some(ix) = this.tabs[this.tab]
                                    .panes
                                    .iter()
                                    .position(|p| p.pane_id == pane)
                                {
                                    this.close_folder(ix, window, cx);
                                }
                            },
                        )),
                    )
                })
            });
        header()
            .id("tile-header")
            .track_focus(&region.tab_stop(false))
            .when(back_button, |d| {
                d.child(tool("back", "Back (Alt+Left)", back, self).when(back, |d| {
                    d.on_click(cx.listener(|this, _, _, cx| this.go_back(cx)))
                }))
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .child(location),
            )
            .when(show_tools, |d| d.child(tools))
            .child(self.tally(tally, filter, cx))
    }

    fn search_title(&self, folder: String, cx: &mut Context<Self>) -> AnyElement {
        let pane = &self.pane;
        let scope = match pane.search.as_ref().map(|s| s.scope) {
            Some(Scope::Subfolders) => format!("in {folder} and subfolders"),
            Some(Scope::Home) => "in Home".into(),
            None if pane.home_search.is_some() => "in Home".into(),
            _ => format!("in {folder}"),
        };
        let query = if pane.filter.is_empty() {
            pane.search
                .as_ref()
                .map(|s| s.summary())
                .unwrap_or_default()
        } else {
            format!("“{}”", pane.filter)
        };
        let title = format!("Results for {query}");
        let t = &self.theme;
        let line = || {
            div()
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
        };
        div()
            .id("search-title")
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(8.))
            .px(px(6.))
            .tooltip(tip(format!("{title} {scope}"), t))
            .on_click(cx.listener(|b, _, window, cx| b.find(window, cx)))
            .child(line_icon("search", 20., t.fg2))
            .child(
                line()
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(17.))
                    .child(title),
            )
            .child(line().text_color(t.fg2).child(scope))
            .into_any_element()
    }

    pub(super) fn beside_from_header(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = self
            .pane
            .lead_entry()
            .filter(|e| e.is_dir)
            .map_or_else(|| self.pane.dir.clone(), |e| e.path.clone());
        self.open_beside(dir, window, cx)
    }

    pub(super) fn details_header(&self, cx: &mut Context<Self>) -> Div {
        header()
            .justify_end()
            .child(
                tool("close", "Close details", true, self).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.toggle_inspector(cx);
                        window.focus(&this.files_focus);
                    },
                )),
            )
    }

    fn tally_text(&self, filter: bool) -> (usize, String) {
        let selection = !filter && !self.pane.selected.is_empty();
        let n = if selection {
            self.pane.selected.len()
        } else {
            self.pane.visible.len()
        };
        let tally = if selection {
            let bytes = self
                .pane
                .selected
                .iter()
                .map(|&ix| self.pane.entry(ix))
                .filter(|entry| !entry.is_dir)
                .map(|entry| entry.size)
                .reduce(u64::saturating_add);
            selection_tally(n, bytes)
        } else if filter {
            if n == 1 {
                "1 match".into()
            } else {
                format!("{n} matches")
            }
        } else {
            format::items(n)
        };
        (n, tally)
    }

    fn tally(&self, text: String, filtering: bool, cx: &mut Context<Self>) -> AnyElement {
        let pane = &self.pane;
        let t = &self.theme;
        let count = div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(28.))
            .px(px(8.))
            .whitespace_nowrap();
        if filtering || pane.selected.is_empty() {
            // The drive gauges are offscreen when a narrow window hides Places.
            let free = pane
                .listing
                .as_ref()
                .and_then(|l| l.free_bytes)
                .filter(|_| self.sidebar_width() == px(0.) && self.saved.settings.show_storage)
                .filter(|_| {
                    !self
                        .cloud
                        .roots()
                        .iter()
                        .any(|r| pane.dir.starts_with(&r.path))
                });
            let hint = if filtering && !pane.filter.is_empty() {
                Some(format!(
                    "Names containing \"{}\". Escape shows all.",
                    pane.filter
                ))
            } else {
                free.map(|bytes| format!("{} free", format::size(bytes)))
            };
            return count
                .id("item-count")
                .when_some(hint, |d, hint| d.tooltip(tip(hint, t)))
                .text_size(px(12.))
                .text_color(t.fg2)
                .child(text)
                .into_any_element();
        }
        let bounds = std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::<Pixels>::default()));
        let painted = bounds.clone();
        count
            .id("selection-tally")
            .relative()
            .tab_index(0)
            .rounded(px(5.))
            .text_size(px(12.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.fg)
            .hover(|d| d.bg(t.hover))
            .focus(|d| d.bg(t.ring))
            .when(self.menu.is_none(), |d| {
                d.tooltip(tip("Actions for the selection", t))
            })
            .on_mouse_down(MouseButton::Left, keep_focus)
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.open_selection_menu(
                    bounds.get().bottom_right(),
                    event.mouse_position().is_none(),
                    window,
                    cx,
                )
            }))
            .child(
                gpui::canvas(move |b, _, _| painted.set(b), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .child(text)
            .into_any_element()
    }

    /// Message for a folder with nothing to show.
    pub(super) fn render_empty(&self) -> AnyElement {
        let t = &self.theme;
        let pane = &self.pane;
        let message = match &pane.status {
            Status::Loading => return div().into_any_element(),
            Status::Failed(e) => format!("Can't open this folder. {e}"),
            Status::Ready if self.searching() => self.no_matches(),
            Status::Ready if !pane.entries().is_empty() => {
                "This folder only has hidden items".into()
            }
            Status::Ready => "This folder is empty".into(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .text_color(t.fg2)
            .child(
                img(assets::folder_art(None, 96))
                    .size(px(64.))
                    .opacity(0.45),
            )
            .child(div().max_w(px(360.)).text_center().child(message))
            .into_any_element()
    }
}

/// The ring around a focused field, spreading out as focus arrives. It goes
/// before the field in a `relative` wrapper the field fills, so the field's
/// opaque background covers its middle and the field's own element state
/// never moves. Render it only while focused: it replays each time it
/// returns, and again whenever `id` changes.
pub(super) fn focus_halo(id: impl Into<ElementId>, ring: Hsla, t: &Theme, _: &App) -> AnyElement {
    // A soft drop under the ring in light schemes; dark ones read flat.
    let depth = (!t.dark).then(|| BoxShadow {
        color: gpui::hsla(0.61, 0.4, 0.15, 0.1),
        offset: point(px(0.), px(1.)),
        blur_radius: px(3.),
        spread_radius: px(0.),
    });
    let id = id.into();
    gpui::canvas(
        move |_, window, cx| {
            let presence = window.use_keyed_state(id, cx, |_, _| motion::Presence::hidden());
            presence.update(cx, |presence, cx| {
                presence.show();
                presence.tick(window, cx).unwrap_or_default()
            })
        },
        move |bounds, p, window, _| {
            let mut shadows = vec![surface::ring(ring.opacity(p), 3. * p)];
            shadows.extend(depth);
            window.paint_shadows(bounds, gpui::Corners::all(theme::FIELD_R), &shadows);
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

/// Keeps a pointer press from moving keyboard focus onto a control, so keys
/// keep going to the files. Tab and F6 still reach the control.
fn keep_focus(_: &MouseDownEvent, window: &mut Window, _: &mut App) {
    window.prevent_default();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn header_gives_up_ancestors_then_tally_then_full_tools() {
        let fit = |room| fit_header(room, 120., 4, 130., 26.);
        let wide = fit(500.);
        assert!(wide.trail > 120. && !wide.short && !wide.more);
        let preview = fit(350.);
        assert!(preview.trail == 120. && preview.short && !preview.more);
        let narrow = fit(220.);
        assert!(narrow.trail == 120. && narrow.short && narrow.more);
        assert!(fit(170.).trail < 120.);
    }

    #[test]
    fn selection_tally_matches_the_file_row_size() {
        let bytes = 230_323;
        let row_size = format::size(bytes);
        assert_eq!(row_size, "230 kB");
        assert_eq!(
            selection_tally(1, Some(bytes)),
            format!("1 selected, {row_size}")
        );
        assert_eq!(selection_tally(2, None), "2 selected");
    }
}
