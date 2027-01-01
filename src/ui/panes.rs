//! A tab is a desk with up to two folder panes and its own details and
//! transfer queue. Each folder pane keeps its own folder, history,
//! selection, scrolling and focus. The clipboard, undo, edits and settings
//! stay shared.
//!
//! `Browser` derefs to the pane its methods act on: the active pane of the
//! active tab, or the pane named by `with_pane` while that pane renders or
//! takes a worker's result. A click anywhere in a pane activates it first, so
//! the handlers inside act on the pane that was clicked.

use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::path::PathBuf;

use gpui::{
    actions, div, prelude::*, px, App, Context, Div, Entity, FocusHandle, Pixels, ScrollHandle,
    Stateful, UniformListScrollHandle, Window,
};

use crate::browse::pane::{Display, Pane, Pick};
use crate::browse::places::{self, Place};

use super::browser::{Browser, Column, PendingScroll};
use super::chrome::HEADER_H;
use super::thumbs::ThumbCache;
use super::{motion::Rect, surface, theme};
use gpui::{CursorStyle, DragMoveEvent, EmptyView};

#[path = "tiles.rs"]
mod tiles;
pub(super) use tiles::GAP as TILE_GAP;
use tiles::{Board, Divider, Part, Tile};

mod activation;
mod closed;
mod session;
mod strip;

pub(super) use session::Session;
pub(super) use strip::right_group_width;
pub use strip::TabStrip;

actions!(
    lark,
    [
        NewTab,
        CloseTab,
        ReopenClosedTab,
        NextTab,
        PreviousTab,
        ToggleSplit,
        OpenBeside
    ]
);

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = lark, no_json)]
pub(super) struct SelectDesk(pub usize);

/// Space below a folder tile's file area.
const PAD_B: f32 = 6.;

/// Names a pane across tab changes, so a worker's result reaches the pane
/// that asked for it.
pub(super) type PaneId = u64;

/// One pane: its browsing state and the view state that goes with it.
pub struct PaneView {
    pub(super) pane_id: PaneId,
    pub(super) pane: Pane,
    /// Restored with its desk, which hasn't been shown yet.
    pub(super) unread: bool,
    /// The generation whose folders a worker is counting items in.
    pub(super) counting: Option<u64>,
    pub(super) display: Display,
    pub(super) columns: HashMap<PathBuf, Column>,
    pub(super) column_scrolls: HashMap<PathBuf, UniformListScrollHandle>,
    pub(super) files_focus: FocusHandle,
    pub(super) list_scroll: UniformListScrollHandle,
    pub(super) columns_scroll: ScrollHandle,
    pub(super) pending_scroll: Option<PendingScroll>,
    pub(super) scroll_columns_to_end: bool,
    /// Size of the file area at the last render, for grid and paging math.
    pub(super) content_width: Pixels,
    pub(super) content_height: Pixels,
    /// The bottom of the tile's header in the window, which its tips clear.
    pub(super) head_bottom: Pixels,
    pub(super) slide: tiles::page::PageSlide,
    pub(super) switch: tiles::switch::Switch,
    pub(super) painted: std::rc::Rc<tiles::page::Painted>,
    pub(super) hovered: bool,
    pub(super) image_cache: Entity<ThumbCache>,
    pub(super) image_cache_generation: u64,
    /// The List view's optional columns read these per row.
    pub(super) facts: super::list::FactCache,
}

impl PaneView {
    pub(super) fn new(
        pane_id: PaneId,
        dir: PathBuf,
        pick: Pick,
        display: Display,
        cx: &mut Context<Browser>,
    ) -> Self {
        PaneView {
            pane_id,
            pane: Pane::new(dir, pick),
            unread: false,
            counting: None,
            display,
            columns: HashMap::new(),
            column_scrolls: HashMap::new(),
            files_focus: cx.focus_handle().tab_stop(true),
            list_scroll: UniformListScrollHandle::new(),
            columns_scroll: ScrollHandle::new(),
            pending_scroll: None,
            scroll_columns_to_end: true,
            content_width: px(800.),
            slide: tiles::page::PageSlide::default(),
            switch: Default::default(),
            painted: Default::default(),
            hovered: false,
            content_height: px(560.),
            head_bottom: px(0.),
            image_cache: ThumbCache::new(cx),
            image_cache_generation: 0,
            facts: Default::default(),
        }
    }
}

pub(super) struct Tab {
    /// Names the tab across reordering, for drags and animations.
    key: u64,
    /// Return here on close until the user switches desks or navigates.
    pub(super) opener: Option<u64>,
    /// Pinned desks stay at the left of the strip and don't close.
    pub pinned: bool,
    pub panes: Vec<PaneView>,
    /// Index in `panes` of the pane that takes keys and actions.
    pub active: usize,
    /// Whether the inspector is open, while another tab is showing. The
    /// current tab's state lives in `Browser::preview`.
    inspector: bool,
    /// A photo with unsaved marks, while the preview doesn't show it.
    pub(super) marked: Option<super::preview::Slot>,
    pub queue: bool,
    board: Board,
    closing: Option<(PaneId, PathBuf, tiles::page::Snapshot)>,
}

impl Tab {
    /// Names the tab across reordering, for menus and queued events.
    pub(super) fn key(&self) -> u64 {
        self.key
    }

    pub(super) fn new(pane: PaneView) -> Self {
        Self::with_panes(vec![pane])
    }

    /// `panes` must not be empty. The first pane's ID becomes the tab's key,
    /// since pane IDs are never reused.
    fn with_panes(panes: Vec<PaneView>) -> Self {
        Tab {
            key: panes[0].pane_id,
            opener: None,
            pinned: false,
            panes,
            active: 0,
            inspector: false,
            marked: None,
            queue: false,
            board: Board::default(),
            closing: None,
        }
    }
}

impl Deref for Browser {
    type Target = PaneView;

    fn deref(&self) -> &PaneView {
        let (tab, pane) = self.current_slot();
        &self.tabs[tab].panes[pane]
    }
}

impl DerefMut for Browser {
    fn deref_mut(&mut self) -> &mut PaneView {
        let (tab, pane) = self.current_slot();
        &mut self.tabs[tab].panes[pane]
    }
}

impl Browser {
    /// Tab and pane indices of the pane `self` derefs to.
    pub(super) fn current_slot(&self) -> (usize, usize) {
        self.cursor
            .unwrap_or((self.tab, self.tabs[self.tab].active))
    }

    /// True when the pane being acted on is the one that takes keys.
    pub(super) fn is_active_pane(&self) -> bool {
        self.current_slot() == (self.tab, self.tabs[self.tab].active)
    }

    pub(super) fn is_split(&self) -> bool {
        self.tabs[self.tab].panes.len() > 1
    }

    /// A desk's name: its active folder.
    pub(super) fn desk_label(&self, ix: usize, roots: &[Place]) -> String {
        let tab = &self.tabs[ix];
        places::folder_label(&tab.panes[tab.active].pane.dir, roots)
    }

    /// Every open pane, in every tab.
    pub(super) fn pane_ids(&self) -> Vec<PaneId> {
        self.tabs
            .iter()
            .flat_map(|t| &t.panes)
            .map(|p| p.pane_id)
            .collect()
    }

    /// Runs `f` with `self` dereferencing to pane `id`, or returns `None`
    /// when that pane has closed. `f` must not open or close panes.
    pub(super) fn with_pane<R>(&mut self, id: PaneId, f: impl FnOnce(&mut Self) -> R) -> Option<R> {
        let slot = self.tabs.iter().enumerate().find_map(|(t, tab)| {
            let p = tab.panes.iter().position(|p| p.pane_id == id)?;
            Some((t, p))
        })?;
        let outer = self.cursor.replace(slot);
        let result = f(self);
        self.cursor = outer;
        Some(result)
    }

    /// Opens `dir` in pane `id` once slow work such as a connection finishes,
    /// unless that pane has opened another folder since `generation`.
    pub(super) fn navigate_unless_moved(
        &mut self,
        id: PaneId,
        generation: u64,
        dir: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.with_pane(id, |this| {
            if this.pane.generation() == generation {
                this.navigate(dir, Pick::Nothing, cx);
            }
        });
    }

    /// A pane on `dir` with the current pane's sort and hidden-file setting,
    /// ready to be read with `after_begin`.
    fn new_pane(&mut self, dir: PathBuf, cx: &mut Context<Self>) -> PaneView {
        self.new_pane_picking(dir, Pick::Nothing, cx)
    }

    /// Like `new_pane`, selecting `pick` once the folder loads.
    fn new_pane_picking(&mut self, dir: PathBuf, pick: Pick, cx: &mut Context<Self>) -> PaneView {
        self.last_pane_id += 1;
        PaneView::new(self.last_pane_id, dir, pick, self.display, cx)
    }

    // ----- Actions -----

    pub(super) fn on_pane_actions(
        &self,
        root: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        root.on_action(cx.listener(|this, _: &OpenBeside, window, cx| {
            if let Some(entry) = this.pane.lead_entry().filter(|e| e.is_dir) {
                this.open_beside(entry.path.clone(), window, cx);
            } else {
                this.open(window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &NewTab, window, cx| this.new_tab(window, cx)))
        .on_action(
            cx.listener(|this, _: &CloseTab, window, cx| {
                this.close_tab(this.tab, false, window, cx)
            }),
        )
        .on_action(cx.listener(|this, _: &ReopenClosedTab, window, cx| this.reopen_tab(window, cx)))
        .on_action(cx.listener(|this, _: &NextTab, window, cx| this.step_tab(1, window, cx)))
        .on_action(cx.listener(|this, _: &PreviousTab, window, cx| this.step_tab(-1, window, cx)))
        .on_action(cx.listener(|this, desk: &SelectDesk, window, cx| {
            let index = if desk.0 == 9 {
                this.tabs.len() - 1
            } else {
                desk.0 - 1
            };
            if index < this.tabs.len() {
                this.select_tab(index, window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &ToggleSplit, window, cx| this.toggle_split(window, cx)))
    }

    /// Ctrl+T: opens a tab on the active pane's folder. It inherits the inspector.
    fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_tab(self.pane.dir.clone(), window, cx);
    }

    pub(super) fn open_tab(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.new_pane(dir, cx);
        self.park_companions(cx);
        self.tab_strip.thaw();
        let mut tab = Tab::new(pane);
        tab.opener = Some(self.tabs[self.tab].key);
        // A new desk never lands among the pinned ones.
        self.tab = (self.tab + 1).max(self.pinned_count());
        self.tabs.insert(self.tab, tab);
        self.after_begin(cx);
        self.reveal_tab();
        self.focus_active(window, cx);
    }

    /// Ctrl+W, a tab's close button or a middle click. The last tab and
    /// pinned tabs stay open.
    fn close_tab(&mut self, ix: usize, mouse: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs[ix].pinned {
            self.show_notice("Unpin the desk to close it".into(), false, cx);
            return;
        }
        if self.tabs.len() == 1 {
            return;
        }
        let current = ix == self.tab;
        let inspector = if current {
            self.preview.inspector
        } else {
            self.tabs[ix].inspector
        };
        let opener = self.tabs[ix]
            .opener
            .and_then(|key| self.tabs.iter().position(|tab| tab.key == key));
        let next = activation::active_after_close(self.tab, ix, self.tabs.len(), opener);
        self.tab_strip.closing(self.tabs[ix].key, mouse);
        if current {
            self.set_viewer_aside(cx);
        }
        let tab = self.tabs.remove(ix);
        self.tab_strip
            .remember(closed::ClosedTab::new(ix, &tab, inspector));
        self.tab = next;
        if current {
            self.restore_companions();
        }
        self.reveal_tab();
        self.focus_active(window, cx);
    }

    fn select_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix != self.tab {
            self.tabs[self.tab].opener = None;
            self.park_companions(cx);
            self.tab = ix;
            self.restore_companions();
            for pane in &mut self.tabs[ix].panes {
                pane.slide.fade_in();
            }
        }
        self.reveal_tab();
        self.focus_active(window, cx);
    }

    /// How many desks are pinned. They come first.
    pub(super) fn pinned_count(&self) -> usize {
        self.tabs.iter().take_while(|t| t.pinned).count()
    }

    /// Pins the desk `key` after the pinned ones, or unpins it to just after
    /// them.
    pub(super) fn toggle_pin(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(from) = self.tabs.iter().position(|t| t.key == key) else {
            return;
        };
        self.tab_strip.thaw();
        let count = self.pinned_count();
        let pinned = !self.tabs[from].pinned;
        self.tabs[from].opener = None;
        self.tabs[from].pinned = pinned;
        let to = if pinned { count } else { count - 1 };
        self.tab = activation::move_item(&mut self.tabs, from, to, self.tab);
        self.reveal_tab();
        cx.notify();
    }

    fn park_companions(&mut self, cx: &App) {
        self.tabs[self.tab].inspector = self.preview.inspector;
        self.set_viewer_aside(cx);
    }

    fn restore_companions(&mut self) {
        self.preview.inspector = self.tabs[self.tab].inspector;
    }

    /// Ctrl+Tab and Ctrl+Shift+Tab, wrapping around.
    fn step_tab(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let ix = (self.tab as isize + delta).rem_euclid(self.tabs.len() as isize);
        self.select_tab(ix as usize, window, cx);
    }

    /// F3 keeps the active location when returning to a single folder.
    pub(super) fn toggle_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_split() {
            self.close_folder(1 - self.tabs[self.tab].active, window, cx);
        } else {
            self.open_beside(self.pane.dir.clone(), window, cx);
        }
    }

    pub(super) fn close_folder(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_split() {
            return;
        }
        let id = self.tabs[self.tab].panes[index].pane_id;
        let Some(snapshot) = self.with_pane(id, |this| this.snapshot_page()) else {
            return;
        };
        let tab = &mut self.tabs[self.tab];
        let closed = tab.panes.remove(index);
        tab.closing = Some((closed.pane_id, closed.pane.dir, snapshot));
        tab.active = 0;
        self.focus_active(window, cx);
    }

    pub(super) fn open_beside(
        &mut self,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_split() {
            self.show_notice("Close a tile to make room".into(), false, cx);
            return;
        }
        let pane = self.new_pane(dir, cx);
        let id = pane.pane_id;
        let tab = &mut self.tabs[self.tab];
        if let Some((old, path, _)) = tab.closing.take() {
            if path == pane.pane.dir {
                tab.board.reopen(old, id);
            }
        }
        tab.opener = None;
        tab.panes.push(pane);
        tab.active = 1;
        self.after_begin(cx);
        self.focus_active(window, cx);
    }

    /// The existing context command can also send a folder to an open pane.
    pub(super) fn open_in_other_pane(
        &mut self,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_split() {
            self.focus_other_pane(window, cx);
            self.navigate(dir, Pick::Nothing, cx);
        } else {
            self.open_beside(dir, window, cx);
        }
    }

    /// Moves keyboard focus to the other pane of a split and activates it.
    pub(super) fn focus_other_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_split() {
            let tab = &mut self.tabs[self.tab];
            tab.active = 1 - tab.active;
            self.focus_active(window, cx);
        }
    }

    /// Makes pane `id` of the current tab the active one and focuses its
    /// files. Does nothing when it is already active, so a click inside the
    /// active pane keeps its focus where it lands.
    pub(super) fn activate_pane(
        &mut self,
        id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = &mut self.tabs[self.tab];
        let Some(ix) = tab.panes.iter().position(|p| p.pane_id == id) else {
            return;
        };
        if ix != tab.active {
            tab.active = ix;
            self.focus_active(window, cx);
        }
    }

    fn focus_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        window.focus(&self.files_focus);
        cx.notify();
    }

    // ----- Rendering -----

    pub(super) fn toggle_queue(&mut self, cx: &mut Context<Self>) {
        self.tabs[self.tab].queue = !self.tabs[self.tab].queue;
        cx.notify();
    }

    fn tiles(&self) -> Vec<Tile> {
        let panes = &self.tabs[self.tab].panes;
        let mut tiles: Vec<_> = panes.iter().map(|p| Tile::Folder(p.pane_id)).collect();
        if self.preview.inspector {
            tiles.push(Tile::Details);
        }
        if self.tabs[self.tab].queue {
            tiles.push(Tile::Queue);
        }
        tiles
    }

    pub(super) fn render_panes(
        &mut self,
        width: Pixels,
        height: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tiles = self.tiles();
        let tab = &mut self.tabs[self.tab];
        let frames = tab
            .board
            .frames(&tiles, width.into(), height.into(), window, cx);
        if !frames
            .iter()
            .any(|frame| frame.closing && matches!(frame.part, Part::Tile(Tile::Folder(_))))
        {
            tab.closing = None;
        }
        let mut board = div()
            .id("board")
            .relative()
            .flex_none()
            .w(width)
            .h(height)
            .on_drag_move(cx.listener(|this, event: &DragMoveEvent<Divider>, _, cx| {
                let position = event.event.position - event.bounds.origin;
                this.tabs[this.tab].board.drag(
                    *event.drag(cx),
                    position.x.into(),
                    position.y.into(),
                );
                cx.notify();
            }));
        for frame in frames {
            let r = frame.rect;
            if r.width <= 0. {
                continue;
            }
            let tile = positioned(r).opacity(frame.opacity).overflow_hidden();
            let head_bottom = theme::TAB_BAR_H + px(r.y + HEADER_H);
            match frame.part {
                Part::Divider(edge) => board = board.child(self.divider(edge, r)),
                Part::Tile(Tile::Folder(id)) => {
                    let tile = tile.rounded(px(6.));
                    if frame.closing {
                        let cells = self.tabs[self.tab]
                            .closing
                            .as_ref()
                            .filter(|(old, _, _)| *old == id)
                            .map(|(_, _, page)| page.render(self, window).top(px(HEADER_H)));
                        board = board.child(
                            tile.bg(self.theme.paper_low)
                                .shadow(surface::sheet(&self.theme))
                                .children(cells),
                        );
                    } else if let Some(sheet) = self.with_pane(id, |this| {
                        if this.is_active_pane()
                            && this.preview.inspector
                            && this.content_width != px(r.width)
                        {
                            this.pending_scroll = Some(PendingScroll::Lead);
                        }
                        this.content_width = px(r.width);
                        this.head_bottom = head_bottom;
                        let scope = this.render_scope(cx);
                        let scope_h = if scope.is_some() { 40. } else { 0. };
                        this.content_height = px((r.height - HEADER_H - PAD_B - scope_h).max(0.));
                        this.prepare_pane(window, cx);
                        let t = &this.theme;
                        let sheet = if this.is_active_pane() {
                            tile.bg(t.window_bg).shadow(surface::raise(t))
                        } else {
                            tile.bg(t.paper_low).shadow(surface::sheet(t))
                        };
                        sheet
                            .id(("pane", id))
                            .flex()
                            .flex_col()
                            .pb(px(PAD_B))
                            .capture_any_mouse_down(cx.listener(move |this, _, window, cx| {
                                this.activate_pane(id, window, cx)
                            }))
                            .on_hover(cx.listener(move |this, hover: &bool, _, cx| {
                                this.with_pane(id, |this| this.hovered = *hover);
                                cx.notify();
                            }))
                            .child(this.render_pane_head(window, cx))
                            .children(scope)
                            .child(this.render_files(window, cx))
                    }) {
                        board = board.child(sheet);
                    }
                }
                Part::Tile(Tile::Details) => {
                    if !frame.closing {
                        board = board.child(
                            tile.child(self.render_inspector(r, cx))
                                .child(self.details_header(head_bottom, cx)),
                        );
                    }
                }
                Part::Tile(Tile::Queue) => {
                    if !frame.closing {
                        board = board.child(tile.child(self.render_queue(head_bottom, cx)));
                    }
                }
            }
        }
        board
    }

    fn divider(&self, edge: Divider, r: Rect) -> impl IntoElement {
        let vertical = edge == Divider::Columns;
        let id = match edge {
            Divider::Columns => "column-divider",
            Divider::Row(0) => "left-divider",
            Divider::Row(_) => "right-divider",
        };
        let t = &self.theme;
        positioned(r)
            .id(id)
            .group(id)
            .flex()
            .items_center()
            .justify_center()
            .cursor(if vertical {
                CursorStyle::ResizeLeftRight
            } else {
                CursorStyle::ResizeUpDown
            })
            .on_drag(edge, |_, _, _, cx| cx.new(|_| EmptyView))
            .child(
                div()
                    .rounded(px(2.))
                    .bg(t.fg2.opacity(0.4))
                    .group_hover(id, |d| d.bg(t.fg.opacity(0.8)))
                    .w(px(if vertical { 2. } else { 32. }))
                    .h(px(if vertical { 32. } else { 2. })),
            )
    }
}

pub(super) fn positioned(rect: Rect) -> Div {
    div()
        .absolute()
        .left(px(rect.x))
        .top(px(rect.y))
        .w(px(rect.width))
        .h(px(rect.height))
}
