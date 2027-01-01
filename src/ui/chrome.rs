//! Folder tile headers, file tallies and empty states.

mod trail;

use std::path::Path;

use gpui::{
    div, img, point, prelude::*, px, rgb, transparent_black, AnyElement, App, BoxShadow,
    ClickEvent, Context, Div, ElementId, FontWeight, Hsla, MouseButton, MouseDownEvent, Pixels,
    Stateful, Window,
};

use crate::assets;
use crate::browse::format;
use crate::browse::pane::Status;
use crate::browse::search::Scope;
use crate::browse::settings::Tag;
use crate::browse::view::View;
use crate::browse::{recent, tagged};

use super::browser::{trash_files, Browser};
use super::grid::SIDE;
use super::preferences::controls;
use super::surface;
use super::theme::{self, Theme};
use super::widgets::icon_button::{icon_button, icon_toggle, BUTTON};
use super::widgets::{line_icon, tip, tip_below};
use super::{keymap, motion};

pub(super) use trail::Trail;

pub(super) fn tool(
    icon: &'static str,
    label: &'static str,
    enabled: bool,
    browser: &Browser,
) -> Stateful<Div> {
    let t = &browser.theme;
    icon_button(icon, icon, enabled, t).when(browser.menu.is_none(), |d| d.tooltip(tip(label, t)))
}

/// A tile header with its margins.
pub(super) const HEADER_H: f32 = BAR_H + 2. * BAR_GAP;
const BAR_H: f32 = 42.;
const BAR_GAP: f32 = 6.;
/// Between the header's parts, between two tools, and between the tools that
/// change the view and the ones that open and close tiles.
const PART_GAP: f32 = 4.;
const TOOL_GAP: f32 = 2.;
const GROUP_GAP: f32 = 10.;
/// What a tally adds to its text: padding, and on the selection's the mark
/// that it opens a menu.
const COUNT_PAD: f32 = 8.;
const MENU_MARK: f32 = 10.;
const TALLY_SIZE: f32 = 12.5;
/// GPUI centers each text in its line, which leaves the small text's baseline
/// 1 px above that of the 18 px title beside it.
const SMALL_DOWN: f32 = 1.;

/// The header's ends line up with the files below it.
fn header() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(PART_GAP))
        .h(px(BAR_H))
        .my(px(BAR_GAP))
        .mx(px(SIDE))
        .text_size(px(13.))
}

/// The width of two groups of tools.
fn tools_width(groups: [usize; 2]) -> f32 {
    let group = |n: usize| n as f32 * (BUTTON + TOOL_GAP) - TOOL_GAP;
    match groups {
        [0, 0] => 0.,
        [n, 0] | [0, n] => group(n),
        [a, b] => group(a) + GROUP_GAP + group(b),
    }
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

/// What a header's tally takes: what it says, the same cut to a number, and
/// the item count it goes back to when nothing is selected.
struct TallyWidths {
    full: f32,
    short: f32,
    resting: f32,
}

/// Reserves the full title before offering room to any ancestor. Without
/// room for it, the tools and the resting tally, folds the tools into one.
/// Folding goes by the resting tally so that selecting a file doesn't move the
/// tools. Only then does the tally shorten to its number, and last the title.
fn fit_header(room: f32, title: f32, tools: f32, tally: TallyWidths) -> HeaderFit {
    let folded = BUTTON + PART_GAP;
    let more = tools > folded && room < title + tools + tally.resting;
    let room = room - if more { folded } else { tools };
    let short = room < title + tally.full;
    let available = room - if short { tally.short } else { tally.full };
    HeaderFit {
        short,
        more,
        trail: if short || more {
            available.min(title)
        } else {
            available
        },
    }
}

impl Browser {
    /// `label` with the first key of the command `id`, for a tooltip.
    pub(super) fn with_key(&self, label: &str, id: &str) -> String {
        keymap::keys_of(id, self.saved.settings.shortcuts())
            .first()
            .map_or_else(
                || label.to_owned(),
                |key| format!("{label} ({})", keymap::display(key)),
            )
    }

    /// Shows `label` below the header while the pointer rests on `control`,
    /// unless a menu is open.
    fn header_tip(&self, control: Stateful<Div>, label: String) -> Stateful<Div> {
        control.when(self.menu.is_none(), |d| {
            d.tooltip(tip_below(label, self.head_bottom, &self.theme))
        })
    }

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
        let editing = active && self.editing_location();
        let (short, mut tally) = self.tally_text(filter);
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
        let tools_w = if show_tools {
            let tiles = [beside, details, split].into_iter().filter(|v| *v).count();
            tools_width([1 + usize::from(view), tiles]) + PART_GAP
        } else {
            0.
        };
        let measure = |s: &str| {
            trail::text_width(s, px(TALLY_SIZE), FontWeight::SEMIBOLD, cx) + 2. * COUNT_PAD + 2.
        };
        let widths = if filter || self.pane.selected.is_empty() {
            TallyWidths {
                full: measure(&tally),
                short: measure(&short),
                resting: measure(&tally),
            }
        } else {
            let mark = PART_GAP + MENU_MARK;
            TallyWidths {
                full: measure(&tally) + mark,
                short: measure(&short) + mark,
                resting: measure(&format::items(self.pane.visible.len())),
            }
        };
        let back_w = if back_button { BUTTON + PART_GAP } else { 0. };
        let room = width - 2. * SIDE - back_w - PART_GAP;
        let fit = fit_header(room, title_width, tools_w, widths);
        let whole = fit.short.then(|| std::mem::replace(&mut tally, short));
        let location = if editing {
            self.location_field(cx)
        } else if filter {
            self.search_title(title, cx)
        } else {
            self.render_trail(fit.trail, cx)
        };
        let tools = show_tools.then(|| {
            if fit.more {
                self.header_tip(
                    icon_button("more", "more", true, &self.theme),
                    "More".into(),
                )
                .on_click(
                    cx.listener(|this, _, window, cx| this.open_view_options(true, window, cx)),
                )
                .into_any_element()
            } else {
                self.header_tools(view, beside, details, cx)
                    .into_any_element()
            }
        });
        let back_label = if back {
            self.with_key("Back", "go-back")
        } else {
            "No earlier folder".into()
        };
        header()
            .id("tile-header")
            .track_focus(&region.tab_stop(false))
            .when(back_button, |d| {
                let button = icon_button("back", "back", back, &self.theme);
                d.child(self.header_tip(button, back_label).when(back, |d| {
                    d.on_click(cx.listener(|this, _, _, cx| this.go_back(cx)))
                }))
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .when(editing, |d| d.mr(px(PART_GAP)))
                    .child(location),
            )
            .children(tools)
            .when(!tally.is_empty(), |d| {
                d.child(self.tally(tally, whole, filter, cx))
            })
    }

    /// The tile's tools: how it shows its files, then the tiles beside it.
    fn header_tools(&self, view: bool, beside: bool, details: bool, cx: &mut Context<Self>) -> Div {
        let t = &self.theme;
        let split = self.is_split();
        let pane = self.pane_id;
        let group = || div().flex().flex_none().gap(px(TOOL_GAP));
        let (to, icon, label) = if self.view() == View::Icons {
            let label = self.with_key("List view", "view-list");
            (View::List, "view-list", label)
        } else {
            let label = self.with_key("Icon view", "view-icons");
            (View::Icons, "view-icons", label)
        };
        let show = group()
            .when(view, |d| {
                d.child(
                    self.header_tip(icon_button("view", icon, true, t), label)
                        .on_click(cx.listener(move |this, _, _, cx| this.set_view(to, cx))),
                )
            })
            .child(
                self.header_tip(
                    icon_button("sort", "sort", true, t),
                    "Sort and view options".into(),
                )
                .on_click(
                    cx.listener(|this, _, window, cx| this.open_view_options(false, window, cx)),
                ),
            );
        let tiles = group()
            .when(beside, |d| {
                let button = icon_toggle("split", "split", split, t);
                d.child(self.header_tip(button, self.beside_label()).on_click(
                    cx.listener(|this, _, window, cx| this.beside_from_header(window, cx)),
                ))
            })
            .when(details, |d| {
                let on = self.preview.inspector;
                let label = if on { "Close details" } else { "Details" };
                let button = icon_toggle("details", "details", on, t);
                d.child(
                    self.header_tip(button, self.with_key(label, "details"))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_inspector(cx))),
                )
            })
            .when(split, |d| {
                let button = icon_button("close", "close", true, t);
                d.child(
                    self.header_tip(button, "Close tile".into())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(ix) = this.tabs[this.tab]
                                .panes
                                .iter()
                                .position(|p| p.pane_id == pane)
                            {
                                this.close_folder(ix, window, cx);
                            }
                        })),
                )
            });
        div()
            .flex()
            .flex_none()
            .gap(px(GROUP_GAP))
            .child(show)
            .when(beside || details || split, |d| d.child(tiles))
    }

    /// What the Open beside tool does now, with the key that does the same.
    fn beside_label(&self) -> String {
        if self.is_split() {
            return self.with_key("Close the other tile", "split");
        }
        match self.pane.lead_entry().filter(|e| e.is_dir) {
            Some(folder) => {
                let name = format::shorten(&folder.name, 32);
                self.with_key(&format!("Open {name} beside"), "open-beside")
            }
            None => self.with_key("Open this folder beside", "split"),
        }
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
            .tooltip(tip_below(format!("{title} {scope}"), self.head_bottom, t))
            .on_click(cx.listener(|b, _, window, cx| b.find(window, cx)))
            .child(line_icon("search", 20., t.fg2))
            .child(
                line()
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(18.))
                    .child(title),
            )
            .child(
                line()
                    .relative()
                    .top(px(SMALL_DOWN))
                    .text_color(t.fg2)
                    .child(scope),
            )
            .into_any_element()
    }

    /// Opens the lead folder, or else this one, in a second tile. With two
    /// tiles, closes the other one.
    pub(super) fn beside_from_header(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_split() {
            return self.toggle_split(window, cx);
        }
        let dir = self
            .pane
            .lead_entry()
            .filter(|e| e.is_dir)
            .map_or_else(|| self.pane.dir.clone(), |e| e.path.clone());
        self.open_beside(dir, window, cx)
    }

    pub(super) fn details_header(&self, bottom: Pixels, cx: &mut Context<Self>) -> Div {
        let label = self.with_key("Close details", "details");
        self.companion_header(label, bottom, Self::toggle_inspector, cx)
    }

    pub(super) fn queue_header(&self, bottom: Pixels, cx: &mut Context<Self>) -> Div {
        self.companion_header("Close queue".into(), bottom, Self::toggle_queue, cx)
    }

    /// The header of a tile without files: a button that closes it and gives
    /// the files the keyboard. Its bottom edge is at `bottom` in the window.
    fn companion_header(
        &self,
        label: String,
        bottom: Pixels,
        close: fn(&mut Self, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> Div {
        let t = &self.theme;
        header().justify_end().child(
            icon_button("close", "close", true, t)
                .when(self.menu.is_none(), |d| {
                    d.tooltip(tip_below(label, bottom, t))
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    close(this, cx);
                    window.focus(&this.files_focus);
                })),
        )
    }

    /// What the tally says in a narrow header, and with room for all of it.
    /// Nothing for a folder that can't be read.
    fn tally_text(&self, filter: bool) -> (String, String) {
        if let Status::Failed(_) = self.pane.status {
            return Default::default();
        }
        if self.pane.status == Status::Loading {
            let searching = self.pane.search.is_some() || self.pane.home_search.is_some();
            let doing = if searching {
                "Searching…"
            } else {
                "Loading…"
            };
            return ("…".into(), doing.into());
        }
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
        (n.to_string(), tally)
    }

    /// The tally as `text`, and in `whole` what that was cut from.
    fn tally(
        &self,
        text: String,
        whole: Option<String>,
        filtering: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane = &self.pane;
        let t = &self.theme;
        // Level with the trail's small text.
        let text = div().relative().top(px(SMALL_DOWN)).child(text);
        let count = div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(BUTTON))
            .whitespace_nowrap()
            .text_size(px(TALLY_SIZE));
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
            let hints: Vec<_> = whole.into_iter().chain(hint).collect();
            return count
                .id("item-count")
                .px(px(COUNT_PAD))
                .when(!hints.is_empty(), |d| {
                    d.tooltip(tip_below(hints.join("\n"), self.head_bottom, t))
                })
                .text_color(t.fg2)
                .child(text)
                .into_any_element();
        }
        let bounds = std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::<Pixels>::default()));
        let painted = bounds.clone();
        let chip = count
            .id("selection-tally")
            .relative()
            .tab_index(0)
            .gap(px(PART_GAP))
            .px(px(COUNT_PAD - 2.))
            .rounded(px(5.))
            .border_2()
            .border_color(transparent_black())
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.fg)
            .bg(t.hover)
            .hover(|d| d.bg(t.line))
            .active(|d| d.bg(t.pressed()))
            .focus(|d| d.border_color(t.focus));
        let label = whole.unwrap_or_else(|| "Actions for the selection".into());
        self.header_tip(chip, label)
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
            .child(line_icon("sort-down", MENU_MARK, t.fg2))
            .into_any_element()
    }

    /// The file area of a pane with nothing to show.
    pub(super) fn render_empty(&self) -> AnyElement {
        div()
            .size_full()
            .children(self.nothing_shown().map(|n| n.render(&self.theme)))
            .into_any_element()
    }

    /// Why the pane shows no files, unless it has some or still loads them.
    pub(super) fn nothing_shown(&self) -> Option<Nothing> {
        let pane = &self.pane;
        match &pane.status {
            Status::Loading => None,
            Status::Failed(e) => Some(Nothing::failed(e)),
            Status::Ready if !pane.visible.is_empty() => None,
            Status::Ready if self.searching() => Some(Nothing {
                art: Art::Line("search"),
                message: self.no_matches(),
            }),
            Status::Ready => Some(Nothing::inside(&pane.dir, !pane.entries().is_empty())),
        }
    }
}

/// What stands in for the files of a place that has none.
#[derive(Debug, PartialEq)]
pub(super) struct Nothing {
    art: Art,
    message: String,
}

#[derive(Debug, PartialEq)]
enum Art {
    /// The icon theme's folder, or its icon for a known place.
    Folder(Option<&'static str>),
    Tag(Tag),
    Line(&'static str),
}

impl Nothing {
    pub(super) fn failed(error: &str) -> Self {
        Nothing {
            art: Art::Line("cloud-error"),
            message: format!("Can't open this folder. {error}"),
        }
    }

    /// For the folder `dir`, which may still hold hidden items.
    pub(super) fn inside(dir: &Path, hidden_items: bool) -> Self {
        let (art, message) = if hidden_items {
            (
                Art::Folder(None),
                "This folder only has hidden items".into(),
            )
        } else if dir == trash_files() {
            (Art::Folder(Some("trash")), "Trash is empty".into())
        } else if dir == recent::location() {
            (Art::Folder(Some("recent")), "No recent files".into())
        } else if let Some(tag) = tagged::tag_at(dir) {
            (Art::Tag(tag), format!("No files tagged {}", tag.name()))
        } else {
            (Art::Folder(None), "This folder is empty".into())
        };
        Nothing { art, message }
    }

    /// The art over its line, centered in the room there is.
    pub(super) fn render(self, t: &Theme) -> Div {
        let art = match self.art {
            Art::Folder(place) => img(assets::folder_art(place, 96))
                .size(px(64.))
                .opacity(0.6)
                .into_any_element(),
            Art::Tag(tag) => div()
                .size(px(36.))
                .rounded_full()
                .bg(rgb(tag.color()))
                .into_any_element(),
            Art::Line(icon) => line_icon(icon, 40., t.fg2).into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            // Centers the pair by eye, a little above the middle.
            .pb(px(24.))
            .text_size(px(13.5))
            .text_color(t.fg2)
            .child(art)
            .child(div().max_w(px(360.)).text_center().child(self.message))
    }
}

/// The ring around a focused field, spreading out as focus arrives. It goes
/// before the field in a `relative` wrapper the field fills, so the field's
/// opaque background covers its middle and the field's own element state
/// never moves. Render it only while focused: it replays each time it
/// returns, and again whenever `id` changes.
pub(super) fn focus_halo(id: impl Into<ElementId>, ring: Hsla, t: &Theme) -> AnyElement {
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
    fn header_gives_up_ancestors_then_tools_then_the_words_of_the_tally() {
        // Tools take 138, a folded one 34, and "3 items" 60.
        let tools = tools_width([2, 2]) + PART_GAP;
        let fit = |room, full| {
            let tally = TallyWidths {
                full,
                short: 26.,
                resting: 60.,
            };
            fit_header(room, 120., tools, tally)
        };
        let wide = fit(500., 60.);
        assert!(wide.trail > 120. && !wide.short && !wide.more);
        let folded = fit(300., 60.);
        assert!(folded.trail == 120. && !folded.short && folded.more);
        let narrow = fit(200., 60.);
        assert!(narrow.trail == 120. && narrow.short && narrow.more);
        assert!(fit(170., 60.).trail < 120.);
        // A selection's longer tally shortens before the tools move.
        let selected = fit(350., 130.);
        assert!(selected.trail == 120. && selected.short && !selected.more);
    }

    #[test]
    fn each_empty_place_says_what_it_lacks() {
        let says = |dir: &Path, hidden| Nothing::inside(dir, hidden).message;
        let folder = Path::new("/home/u/Music");
        assert_eq!(says(folder, false), "This folder is empty");
        assert_eq!(says(folder, true), "This folder only has hidden items");
        assert_eq!(says(&trash_files(), false), "Trash is empty");
        assert_eq!(
            says(&trash_files().join("old"), false),
            "This folder is empty"
        );
        assert_eq!(says(&recent::location(), false), "No recent files");
        assert_eq!(
            says(&tagged::location(Tag::Work), false),
            "No files tagged Work"
        );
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
