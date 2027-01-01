//! The window's root entity: browsing state, workers and actions.

use super::feedback::Notice;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, Context, FocusHandle, MouseButton, NavigationDirection, Subscription,
    Task, UniformListScrollHandle, Window,
};

use crate::browse::listing::{Entry, Listing};
use crate::browse::pane::{Pick, Status};
use crate::browse::places::{self, Place};
use crate::browse::tagged;
use crate::browse::view::View;
use lark::ops::Drive;

use super::actions::Ops;
use super::editing::{self, Edit};
use super::menu::Menu;
use super::panes::{PaneId, PaneView, Tab};
use super::preview::Preview;
use super::settings::{Loaded, Saved};
use super::sidebar::drive_glyph;
use super::surprises::Surprises;
use super::theme::{self, Theme};
use super::thumbs::Thumbs;
use super::watch::Watch;
use super::*;

/// A Miller column for a folder other than the pane's own.
pub(super) enum Column {
    /// Dropping the column drops its read.
    Loading {
        _read: Task<()>,
    },
    Ready {
        listing: Arc<Listing>,
        visible: Vec<usize>,
    },
    Failed(String),
}

/// Where to scroll the file view once its layout is known.
#[derive(Clone, Copy)]
pub(super) enum PendingScroll {
    /// Put this visible index at the top.
    Top(usize),
    /// Bring the lead to the top, unless it is in view.
    Lead,
    /// Scroll just far enough to show the lead, as when the selection moves.
    Nearest,
}

pub struct Browser {
    blur: Option<super::blur::Blur>,
    /// The desktop shows through the glass, as of the last frame.
    pub(super) blurred: bool,
    pub(super) theme: Theme,
    pub(super) preferences: Option<preferences::Preferences>,
    pub(super) app_actions_state: app_actions::State,
    sidebar_px: gpui::Pixels,
    pub(super) trail: chrome::Trail,
    pub(super) regions: regions::Regions,
    pub(super) favorites: Vec<Place>,
    pub(super) drives: Vec<Drive>,
    pub(super) trash_count: Option<usize>,
    /// Open tabs; `Browser` derefs to a pane of one of them (see `panes`).
    pub(super) tabs: Vec<Tab>,
    pub(super) tab: usize,
    pub(super) tab_strip: super::panes::TabStrip,
    /// Where the window's desks are saved for the next start.
    pub(super) session: super::panes::Session,
    /// The pane `with_pane` is acting on, as (tab, pane) indices.
    pub(super) cursor: Option<(usize, usize)>,
    pub(super) last_pane_id: PaneId,
    pub(super) saved: Saved,
    pub(super) thumbs: Thumbs,
    pub(super) preview: Preview,
    pub(super) field: field::Field,
    pub(super) notice: Option<Notice>,
    pub(super) notice_ids: u64,
    title: String,
    pub(super) ops: Ops,
    pub(super) tray: super::tray::Tray,
    /// The rename or location edit in progress.
    pub(super) edit: Option<Edit>,
    pub(super) edit_focus: FocusHandle,
    pub(super) menu: Option<Menu>,
    pub(super) menu_exit: Option<super::menu::MenuExit>,
    pub(super) surprises: Surprises,
    pub(super) watch: Watch,
    pub(super) cloud: super::cloud::Cloud,
    pub(super) devices: super::devices::Devices,
    pub(super) network: super::network::Network,
    pub(super) searches: super::search::Searches,
    pub(super) batch: Option<super::batch::BatchRename>,
    pub(super) properties: Option<super::properties::Properties>,
    pub(super) archive: Option<super::archive::ArchiveDialog>,
    _subscriptions: Vec<Subscription>,
}

mod drives;
mod navigation;
mod selection;

impl Browser {
    pub fn new(
        dir: PathBuf,
        pick: Pick,
        error: Option<String>,
        loaded: Loaded,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let home = places::home();
        let edit_focus = cx.focus_handle();
        let mut subscriptions = editing::watch_focus(&edit_focus, window, cx);
        // An open menu acts on the selection, which the preview can move.
        subscriptions.push(cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.dismiss_menu_in(window, cx);
            }
        }));
        let unreadable = loaded.error.clone();
        let saved = Saved::new(loaded, window, cx);
        let first = PaneView::new(0, dir, pick, saved.display(), cx);
        window.focus(&first.files_focus);
        let mut this = Browser {
            blur: super::blur::Blur::new(window),
            blurred: false,
            theme: theme::daylight(),
            preferences: None,
            app_actions_state: Default::default(),
            sidebar_px: px(0.),
            trail: chrome::Trail::default(),
            regions: regions::Regions::new(cx),
            favorites: places::favorites(&home),
            drives: Vec::new(),
            trash_count: None,
            tabs: vec![Tab::new(first)],
            tab: 0,
            tab_strip: Default::default(),
            session: Default::default(),
            cursor: None,
            last_pane_id: 0,
            saved,
            thumbs: Thumbs::default(),
            preview: Preview::new(cx),
            field: field::Field::new(cx),
            notice: None,
            notice_ids: 0,
            title: String::new(),
            ops: Ops::default(),
            tray: Default::default(),
            edit: None,
            edit_focus,
            menu: None,
            menu_exit: None,
            surprises: Surprises::new(cx),
            watch: Watch::default(),
            cloud: Default::default(),
            devices: Default::default(),
            network: Default::default(),
            searches: Default::default(),
            batch: None,
            properties: None,
            archive: None,
            _subscriptions: subscriptions,
        };
        this.load_places(cx);
        this.start_settings(unreadable, cx);
        this.start_watching(cx);
        this.load_cloud(cx);
        this.watch_cloud(cx);
        this.load_network(cx);
        this.watch_devices(cx);
        if let Some(error) = error {
            this.show_notice(error, true, cx);
        }
        this
    }

    // ----- State queries -----

    pub(super) fn sidebar_width(&self) -> gpui::Pixels {
        self.sidebar_px
    }

    /// The room left of the board. Beside the places it makes their gap to
    /// the board a tile gap, so the places read as one more column. Without
    /// them it is the window margin.
    pub(super) fn board_inset(&self) -> gpui::Pixels {
        if self.sidebar_px > px(0.) {
            px(super::panes::TILE_GAP - super::sidebar::PAD_R)
        } else {
            px(12.)
        }
    }

    pub(super) fn view(&self) -> View {
        self.saved.settings.view(&self.pane.dir)
    }

    /// Roots that breadcrumbs and Miller columns start from.
    pub(super) fn roots(&self) -> Vec<Place> {
        let mut roots = vec![self.favorites[0].clone()];
        for d in &self.drives {
            if let Some(m) = d.mount.as_ref().filter(|m| m.as_path() != Path::new("/")) {
                roots.push(Place {
                    label: d.name.clone(),
                    path: m.clone(),
                    icon: drive_glyph(d),
                });
            }
        }
        roots.push(Place {
            label: "Trash".into(),
            path: trash_files(),
            icon: "trash",
        });
        roots.extend(self.remote_roots());
        roots.extend(tagged::roots());
        roots.push(crate::browse::recent::root());
        roots
    }

    /// Connected cloud and network locations, whose parents are hidden mount
    /// or cache folders.
    fn remote_roots(&self) -> impl Iterator<Item = Place> + '_ {
        self.cloud
            .roots()
            .into_iter()
            .chain(self.network.roots())
            .chain(self.devices.roots())
    }

    /// The lead when it is the only selected entry.
    pub(super) fn single_lead(&self) -> Option<&Entry> {
        (self.pane.selected.len() == 1)
            .then(|| self.pane.lead_entry())
            .flatten()
    }

    /// Whether an overlay owns the keyboard instead of the browser.
    pub(super) fn modal_open(&self) -> bool {
        self.preferences.as_ref().is_some_and(|p| p.modal.is_open())
            || self.cloud.dialog_open()
            || self.network.dialog_open()
            || self.searches.is_open()
            || self.batch.as_ref().is_some_and(|b| b.modal.is_open())
            || self.properties.as_ref().is_some_and(|p| p.modal.is_open())
            || self.archive.as_ref().is_some_and(|a| a.modal.is_open())
            || self.ops.dialog.as_ref().is_some_and(|d| d.modal.is_open())
    }

    /// Whether the pane shows search results. A home search does even
    /// before a name is typed.
    pub(super) fn searching(&self) -> bool {
        !self.pane.filter.is_empty() || self.pane.home_search.is_some()
    }

    /// Message for a search that found nothing.
    pub(super) fn no_matches(&self) -> String {
        match self.pane.filter.as_str() {
            "" => "No matches".into(),
            filter => format!("No names contain \"{filter}\""),
        }
    }

    /// Visible index of the first item on screen.
    pub(super) fn scroll_top(&self) -> usize {
        let offset = -f32::from(self.list_scroll.0.borrow().base_handle.offset().y);
        let row = (offset / self.row_height()).round().max(0.) as usize;
        match self.view() {
            View::Icons => row * self.grid_columns(),
            View::List | View::Columns => row,
        }
    }

    fn row_height(&self) -> f32 {
        match self.view() {
            View::Icons => self.grid_row_height(),
            View::List | View::Columns => f32::from(theme::ROW_H),
        }
    }

    pub(super) fn rows_per_page(&self) -> usize {
        full_rows(self.view(), self.content_height.into(), self.row_height())
    }

    // ----- Filter -----

    pub(super) fn set_filter(&mut self, text: String, cx: &mut Context<Self>) {
        let display = self.display;
        let generation = self.pane.generation();
        self.pane.set_filter(text, display);
        if self.pane.generation() != generation {
            self.after_begin(cx);
            return;
        }
        self.pending_scroll = Some(PendingScroll::Top(0));
        self.selection_changed(cx);
    }

    pub(super) fn leave_filter(
        &mut self,
        clear: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if clear {
            self.set_filter(String::new(), cx);
        }
        if !clear && self.pane.lead.is_none() && !self.pane.visible.is_empty() {
            self.pane.move_to(0, false);
            self.selection_changed(cx);
        }
        window.focus(&self.files_focus);
        cx.notify();
    }

    // ----- View -----

    pub(super) fn set_view(&mut self, view: View, cx: &mut Context<Self>) {
        // Icons and List trade places item by item. See `tiles/switch.rs`.
        if view != self.view() && (view == View::Columns || self.view() == View::Columns) {
            self.slide.fade_in();
        }
        let dir = self.pane.dir.clone();
        self.saved.settings.set_view(&dir, view);
        self.save_settings(cx);
        if self.saved.settings.remember_views {
            self.view_changed(cx);
        } else {
            self.every_view_changed(cx);
        }
    }

    /// Lays out the pane's current view again after it changed.
    pub(super) fn view_changed(&mut self, cx: &mut Context<Self>) {
        self.pending_scroll = Some(PendingScroll::Lead);
        self.scroll_columns_to_end = true;
        self.sync_columns(cx);
        cx.notify();
    }

    /// Before the pane renders: applies its pending scrolls now that its
    /// size is known, and drops images from a folder it has left.
    pub(super) fn prepare_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_pending_scroll();
        if self.scroll_columns_to_end && self.view() == View::Columns {
            self.scroll_columns_to_end = false;
            self.reveal_columns();
        }
        let left = self.image_cache_generation != self.pane.generation();
        self.image_cache_generation = self.pane.generation();
        self.image_cache.update(cx, |cache, cx| {
            if left {
                cache.clear(window, cx);
            } else {
                cache.begin_frame(window, cx);
            }
        });
    }

    /// Applies a pending scroll now that the layout width is known.
    fn apply_pending_scroll(&mut self) {
        let Some(scroll) = self.pending_scroll.take() else {
            return;
        };
        let per_row = match self.view() {
            View::Icons => self.grid_columns(),
            View::List | View::Columns => 1,
        };
        match scroll {
            PendingScroll::Top(pos) if pos < per_row => scroll_to_start(&self.list_scroll),
            PendingScroll::Top(pos) => self
                .list_scroll
                .scroll_to_item_strict(pos / per_row, gpui::ScrollStrategy::Top),
            PendingScroll::Lead => match self.pane.lead_position() {
                Some(pos) if pos < per_row => scroll_to_start(&self.list_scroll),
                Some(pos) => self
                    .list_scroll
                    .scroll_to_item(pos / per_row, gpui::ScrollStrategy::Top),
                None => {}
            },
            PendingScroll::Nearest => {
                if let Some(pos) = self.pane.lead_position() {
                    scroll_nearest(&self.list_scroll, pos / per_row, self.row_height());
                }
            }
        }
    }
}

/// Scrolls to the very top, margin included, where a folder too short to scroll
/// rests. Scrolling to the first row would hide the margin above it.
fn scroll_to_start(list: &UniformListScrollHandle) {
    let list = &list.0.borrow().base_handle;
    list.set_offset(gpui::point(list.offset().x, px(0.)));
}

/// Shows `row` at the edge it is past: the top when it is above the view,
/// else the bottom. Leaves the list alone while the row is in view.
fn scroll_nearest(list: &UniformListScrollHandle, row: usize, row_height: f32) {
    let scrolled = -f32::from(list.0.borrow().base_handle.offset().y);
    if row == 0 {
        return scroll_to_start(list);
    }
    let strategy = if row as f32 * row_height < scrolled {
        gpui::ScrollStrategy::Top
    } else {
        gpui::ScrollStrategy::Bottom
    };
    list.scroll_to_item(row, strategy);
}

/// How many rows a file area `height` tall shows whole, at least one.
fn full_rows(view: View, height: f32, row_height: f32) -> usize {
    let around = match view {
        View::Icons => 2. * super::grid::MARGIN,
        View::List => super::list::AROUND_ROWS,
        View::Columns => super::columns::AROUND_ROWS,
    };
    (((height - around) / row_height).floor() as usize).max(1)
}

impl Render for Browser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.capture_geometry(window);
        self.read_shown_desk(cx);
        self.sync_watch();
        self.sync_feedback_focus(window, cx);
        self.advance_transfers(window, cx);
        self.request_tray_thumbs(cx);
        let viewport = window.viewport_size();
        let show_sidebar = viewport.width >= px(760.);
        self.sidebar_px = if show_sidebar {
            px(self.saved.settings.sidebar_width as f32)
        } else {
            px(0.)
        };
        let translucent = self.saved.settings.translucent_window;
        self.blurred = self.blur.as_mut().is_some_and(|blur| {
            blur.update(window, translucent);
            translucent && blur.supported()
        });
        let inset = self.board_inset();
        let width = viewport.width - self.sidebar_px - inset - px(12.);
        let height = viewport.height - theme::TAB_BAR_H - px(12.);
        self.regions.sync(&self.tabs[self.tab], show_sidebar, cx);
        self.focus_edit(window);
        self.sync_region_focus(window);
        self.place_preview(window, cx);
        self.sync_preview(cx);
        let title = self.desk_label(self.tab, &self.roots());
        if title != self.title {
            window.set_window_title(&format!("{title} — Lark"));
            self.title = title;
        }

        // The desk strip and field need the same presence value this frame.
        let field = self.render_field(window, cx);
        let t = &self.theme;
        super::frame::glass(window, t, self.blurred)
            .id("lark")
            .key_context(if self.modal_open() {
                "Modal"
            } else {
                "Browser"
            })
            .on_modifiers_changed(|_, window, cx| {
                if cx.has_active_drag() {
                    window.refresh();
                }
            })
            .flex()
            .flex_col()
            .map(|root| self.on_region_actions(root, cx))
            .map(|root| self.on_settings_actions(root, cx))
            .map(|root| self.on_menu_actions(root, cx))
            .map(|root| self.on_file_actions(root, cx))
            .map(|root| self.on_pane_actions(root, cx))
            .on_action(cx.listener(|this, _: &GoBack, _, cx| this.go_back(cx)))
            .on_action(cx.listener(|this, _: &GoForward, _, cx| this.go_forward(cx)))
            .on_action(cx.listener(|this, _: &GoUp, _, cx| this.go_up(cx)))
            .on_action(cx.listener(|this, _: &ViewIcons, _, cx| this.set_view(View::Icons, cx)))
            .on_action(cx.listener(|this, _: &ViewList, _, cx| this.set_view(View::List, cx)))
            .on_action(cx.listener(|this, _: &ViewColumns, _, cx| this.set_view(View::Columns, cx)))
            .on_action(cx.listener(|this, _: &ToggleHidden, _, cx| this.toggle_hidden_files(cx)))
            .on_action(cx.listener(|this, _: &Find, window, cx| this.find(window, cx)))
            .on_action(
                cx.listener(|this, _: &FindFiles, window, cx| this.open_search_dialog(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Reload, _, cx| this.reload(cx)))
            .on_action(cx.listener(|this, _: &ToggleInspector, window, cx| {
                if this.regions.inspector().contains_focused(window, cx) {
                    window.focus(&this.files_focus);
                }
                this.toggle_inspector(cx);
            }))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, _, cx| this.go_back(cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, _, cx| this.go_forward(cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when(show_sidebar, |d| d.child(self.render_sidebar(window, cx)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(self.render_tab_bar(window, cx))
                            .child(
                                div()
                                    .ml(inset)
                                    .child(self.render_panes(width, height, window, cx)),
                            ),
                    ),
            )
            .when(super::frame::floats(window), |d| {
                d.children(super::frame::resize_handles())
            })
            .children(self.tray_flights(window, cx))
            .child(self.render_failures(cx))
            .children(field)
            .children(self.render_menu(window, cx))
            .children(self.render_preferences(window, cx))
            .children(self.render_surprise(window))
            .children(self.render_cloud_dialog(window, cx))
            .children(self.render_network_dialog(window, cx))
            .children(self.render_search_dialog(window, cx))
            .children(self.render_batch(window, cx))
            .children(self.render_properties(window, cx))
            .children(self.render_archive(window, cx))
            .children(self.render_file_dialog(window, cx))
    }
}

impl Browser {
    /// A pane's file area: focus target for keyboard browsing, holding one view.
    pub(super) fn render_files(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let body = match (&self.pane.status, self.pane.visible.is_empty(), self.view()) {
            (Status::Ready, false, View::Icons) => self.render_grid(window, cx),
            (Status::Ready, false, View::List) => self.render_list(window, cx),
            (_, _, View::Columns) => self.render_columns(window, cx),
            _ => self.render_empty(),
        };
        let body = self.animated_page(body, window, cx);
        div()
            .id("files")
            .key_context("Files")
            .track_focus(&self.files_focus)
            .flex_1()
            .min_w_0()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .map(|files| self.background_drop_target(files, self.theme.hover, cx))
            .on_key_down(cx.listener(Self::type_to_find))
            .on_action(cx.listener(|this, _: &Open, window, cx| this.open(window, cx)))
            .on_action(cx.listener(|this, _: &TogglePreview, _, cx| this.toggle_preview(cx)))
            .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.move_selection(0, -1, false, cx)))
            .on_action(
                cx.listener(|this, _: &MoveDown, _, cx| this.move_selection(0, 1, false, cx)),
            )
            .on_action(
                cx.listener(|this, _: &MoveLeft, _, cx| this.move_selection(-1, 0, false, cx)),
            )
            .on_action(
                cx.listener(|this, _: &MoveRight, _, cx| this.move_selection(1, 0, false, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ExtendUp, _, cx| this.move_selection(0, -1, true, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ExtendDown, _, cx| this.move_selection(0, 1, true, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ExtendLeft, _, cx| this.move_selection(-1, 0, true, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ExtendRight, _, cx| this.move_selection(1, 0, true, cx)),
            )
            .on_action(cx.listener(|this, _: &MoveHome, _, cx| {
                this.pane.move_to(0, false);
                this.selection_changed(cx);
            }))
            .on_action(cx.listener(|this, _: &MoveEnd, _, cx| {
                let last = this.pane.visible.len().saturating_sub(1);
                this.pane.move_to(last, false);
                this.selection_changed(cx);
            }))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| {
                let rows = this.rows_per_page() as isize;
                this.move_selection(0, -rows, false, cx);
            }))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| {
                let rows = this.rows_per_page() as isize;
                this.move_selection(0, rows, false, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| {
                this.pane.select_all();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                if this.menu.is_some() {
                    this.close_menu(cx);
                } else if this.preview.open {
                    this.toggle_preview(cx);
                } else if this.preview.inspector && !this.searching() {
                    this.toggle_inspector(cx);
                } else if this.tabs[this.tab].queue && !this.searching() {
                    this.toggle_queue(cx);
                } else if !this.searching() {
                    this.pane.clear_selection();
                    this.selection_changed(cx);
                } else if this.pane.filter.is_empty() && this.pane.search.is_some() {
                    this.end_search(cx);
                    window.focus(&this.files_focus);
                } else {
                    // Typed text goes first; an advanced search survives it.
                    if this.pane.filter.is_empty() {
                        this.pane.change_scope(false);
                        this.after_begin(cx);
                    }
                    this.leave_filter(true, window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.files_focus);
                    if this.view() != View::Columns {
                        this.pane.clear_selection();
                        this.selection_changed(cx);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event, window, cx| this.background_menu(event, window, cx)),
            )
            .child(body)
    }
}

pub(super) fn trash_files() -> PathBuf {
    lark::ops::trash_dir().join("files")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::test_window;
    use gpui::{point, ScrollStrategy};

    #[test]
    fn a_page_holds_only_rows_that_fit_whole() {
        // 640 px less List's 30 px header, 4 px gap and 12 px below the rows.
        assert_eq!(full_rows(View::List, 640., 40.), 14);
        assert_eq!(full_rows(View::List, 646., 40.), 15);
        assert_eq!(full_rows(View::Columns, 640., 40.), 15);
        assert_eq!(full_rows(View::Icons, 640., 152.), 4);
        assert_eq!(full_rows(View::List, 20., 40.), 1);
    }

    #[test]
    fn a_folder_that_scrolls_opens_at_its_top_margin_and_comes_back_to_it() {
        if !test_window::alone("ui::browser::tests::a_folder_that_scrolls_opens_at_its_top_margin_and_comes_back_to_it") {
            return;
        }
        let names: Vec<_> = (100..400).map(|n| format!("{n}.txt")).collect();
        let dir = test_window::folder(&names.iter().map(String::as_str).collect::<Vec<_>>());
        let mut app = gpui::TestAppContext::single();
        let (browser, window) = test_window::open(&mut app, dir);
        let scrolled = |window: &mut gpui::VisualTestContext| {
            browser.read_with(window, |browser, _| {
                let list = browser.list_scroll.0.borrow();
                assert!(list.base_handle.max_offset().height > px(0.));
                -f32::from(list.base_handle.offset().y)
            })
        };
        assert_eq!(scrolled(window), 0.);
        window.simulate_keystrokes("end");
        assert!(scrolled(window) > 0.);
        window.simulate_keystrokes("home");
        assert_eq!(scrolled(window), 0.);
    }

    #[test]
    fn a_moved_lead_enters_from_the_edge_it_is_past() {
        let list = UniformListScrollHandle::new();
        list.0
            .borrow()
            .base_handle
            .set_offset(point(px(0.), px(-400.)));
        let strategy = |row| {
            scroll_nearest(&list, row, 40.);
            list.0.borrow().deferred_scroll_to_item.unwrap().strategy
        };
        assert_eq!(strategy(9), ScrollStrategy::Top);
        assert_eq!(strategy(25), ScrollStrategy::Bottom);
    }
}
