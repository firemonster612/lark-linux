//! Popup menus: actions on the selected items, on the folder when a
//! right-click lands on its background, on a place, on a folder in a tile's
//! trail, and the sort and view options. A menu belongs to the pane it
//! opened on. It owns the keyboard while open: arrows, Home and End move,
//! Enter and Space choose, Escape and Tab close.
//!
//! A menu is a paper sheet that grows out of the corner it opened from, by
//! size and opacity, and shrinks back into it when it closes. It flips to
//! stay inside the window.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    actions, div, point, prelude::*, px, AnyWindowHandle, BoxShadow, Context, Corner, Div,
    FocusHandle, MouseDownEvent, Pixels, Point, ScrollHandle, SharedString, Stateful, Window,
};

use crate::assets;
use crate::browse::pane::Pick;
use crate::browse::settings::Tag;
use crate::browse::view::{SortKey, View};

use super::actions::{trash_spot, Clip, TrashSpot};
use super::browser::Browser;
use super::motion::{Presence, QUICK};
use super::panes::{NewTab, PaneId};
use super::theme::Theme;

actions!(
    lark,
    [
        CopyToOther,
        MoveToOther,
        OpenMenu,
        MenuUp,
        MenuDown,
        MenuLeft,
        MenuRight,
        MenuHome,
        MenuEnd,
        MenuChoose,
        MenuClose,
    ]
);

const MENU_W: f32 = 256.;
/// The slot before every row's label, whether or not it holds an icon.
const ICON_SLOT: f32 = 16.;
const ICON_GAP: f32 = 8.;
const PAD: f32 = 5.;
const ITEM_H: f32 = 28.;
const TAGS_H: f32 = 30.;
const RULE_H: f32 = 9.;
const HEADING_H: f32 = 26.;
/// Space kept between a menu and the window edge.
const MARGIN: f32 = 8.;

/// The float shadow and hairline of paper that floats over the window:
/// menus and the one field.
pub(super) fn floating(t: &Theme) -> Vec<BoxShadow> {
    let mut shadows = super::surface::float(t);
    // Dark palettes already edge every float.
    if !t.dark {
        shadows.push(super::surface::ring(t.line, 1.));
    }
    shadows
}

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = lark, no_json)]
pub(super) struct TextMenu {
    pub position: Point<Pixels>,
    pub text: SharedString,
    pub link: Option<String>,
}

#[derive(Clone)]
enum Kind {
    Text(TextMenu),
    Items,
    Cloud(String),
    Drive(lark::ops::Drive),
    Server(super::network::Address),
    SavedSearch(String),
    Place(PathBuf),
    Background,
    Templates,
    ViewOptions {
        more: bool,
    },
    Crumb(Crumb),
    /// A desk in the top strip, by tab key.
    Desk(u64),
    /// The List view's column header.
    ListColumns,
}

/// A folder in a tile's trail.
#[derive(Clone)]
pub(super) struct Crumb {
    pub dir: PathBuf,
    /// The menu is for the pane's own folder.
    pub current: bool,
    /// Folders a "…" segment stands for, outermost first, with their labels.
    pub folded: Vec<(String, PathBuf)>,
}

pub(super) struct Menu {
    kind: Kind,
    /// The Lark window, or its preview for a text menu there.
    window: AnyWindowHandle,
    pane_id: PaneId,
    position: Point<Pixels>,
    corner: Corner,
    focus: FocusHandle,
    /// Takes focus back when the menu closes.
    restore: FocusHandle,
    /// The stop the keyboard or pointer is on, as an index into `stops`.
    highlight: Option<usize>,
    /// Scrolls rows when the menu is taller than the window allows.
    scroll: ScrollHandle,
    dropbox: Vec<super::cloud::Verb>,
    apps: Vec<Rc<desktop::Application>>,
    shift: bool,
    alt: bool,
    capabilities: file_commands::Capabilities,
    submenu: Option<Submenu>,
    hover_task: Option<gpui::Task<()>>,
    presence: Presence,
}

/// A closed menu drawn until it has shrunk back into its corner.
pub(super) struct MenuExit {
    window: AnyWindowHandle,
    rows: Vec<Row>,
    position: Point<Pixels>,
    corner: Corner,
    highlight: Option<usize>,
    presence: Presence,
}

type Run = Rc<dyn Fn(&mut Browser, &mut Window, &mut Context<Browser>)>;

/// One control the keyboard can reach.
struct Stop {
    look: Look,
    enabled: bool,
    /// View options stay open while their toggles change.
    keep_open: bool,
    run: Run,
}

enum Look {
    Item {
        /// A line icon's path, from `assets::icon` or `assets::named_icon`.
        icon: Option<SharedString>,
        branch: Option<Branch>,
        label: SharedString,
        keys: SharedString,
        /// The current choice of a set, such as the sort.
        current: bool,
    },
    /// One of a row of choices, such as the sort fields.
    Tile {
        icon: SharedString,
        tooltip: String,
    },
    Choice {
        label: &'static str,
        on: bool,
    },
    Tag {
        tag: Tag,
        on: bool,
    },
}

enum Row {
    Stop(Stop),
    /// Stops laid out side by side: tags, or choices after an icon key
    /// and a label.
    Group(Option<(&'static str, &'static str)>, Vec<Stop>),
    Tiles(Vec<Stop>),
    Separator,
    Heading(&'static str),
}

impl Row {
    fn height(&self) -> f32 {
        match self {
            Row::Stop(_) => ITEM_H,
            Row::Group(None, _) => TAGS_H,
            Row::Group(Some(_), _) => ITEM_H,
            Row::Tiles(_) => 46.,
            Row::Separator => RULE_H,
            Row::Heading(_) => HEADING_H,
        }
    }
}

impl Row {
    fn stops(&self) -> &[Stop] {
        match self {
            Self::Stop(stop) => std::slice::from_ref(stop),
            Self::Group(_, stops) | Self::Tiles(stops) => stops,
            _ => &[],
        }
    }
}

fn stops(rows: &[Row]) -> impl Iterator<Item = &Stop> {
    rows.iter().flat_map(Row::stops)
}

mod desktop;
pub(super) use desktop::spawn_reaped;
mod rows;
mod tiles;
use tiles::tile_range;
mod admin;
mod file_commands;
mod iso;
mod keys;
use keys::Step;
mod sheet;
mod submenu;
mod wallpaper;
use submenu::{Branch, Submenu};

#[derive(Clone, Copy, PartialEq)]
enum Level {
    Main,
    Child,
    Exiting,
}

/// Where a menu of `size` sits for a requested corner at `at`, flipped to
/// stay inside `window`: its final rectangle as (left, top, right, bottom),
/// and the corner it grows from.
fn place(
    at: Point<Pixels>,
    corner: Corner,
    size: (f32, f32),
    window: (f32, f32),
) -> ([f32; 4], Corner) {
    let (x, y) = (f32::from(at.x), f32::from(at.y));
    let (w, h) = size;
    let mut right = matches!(corner, Corner::TopRight | Corner::BottomRight);
    let mut bottom = matches!(corner, Corner::BottomLeft | Corner::BottomRight);
    // Flip only toward a side with room; with none, clamp below.
    let (fits_right, fits_left) = (x + w <= window.0 - MARGIN, x - w >= MARGIN);
    if (right && !fits_left && fits_right) || (!right && !fits_right && fits_left) {
        right = !right;
    }
    let (fits_below, fits_above) = (y + h <= window.1 - MARGIN, y - h >= MARGIN);
    if (bottom && !fits_above && fits_below) || (!bottom && !fits_below && fits_above) {
        bottom = !bottom;
    }
    let left = if right { x - w } else { x }.clamp(MARGIN, (window.0 - MARGIN - w).max(MARGIN));
    let top = if bottom { y - h } else { y }.clamp(MARGIN, (window.1 - MARGIN - h).max(MARGIN));
    let grows_from = match (right, bottom) {
        (false, false) => Corner::TopLeft,
        (true, false) => Corner::TopRight,
        (false, true) => Corner::BottomLeft,
        (true, true) => Corner::BottomRight,
    };
    ([left, top, left + w, top + h], grows_from)
}

impl Browser {
    // ----- Opening and closing -----

    /// Right-click on the entry at visible position `pos`. Keeps the
    /// selection when the entry is part of it, else selects only the entry.
    pub(super) fn item_menu(
        &mut self,
        pos: usize,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.files_focus);
        if self.pane.press(pos, false, false) {
            self.selection_changed(cx);
        }
        self.open_menu(
            Kind::Items,
            event.position,
            Corner::TopLeft,
            false,
            window,
            cx,
        );
    }

    /// Right-click on the folder background.
    pub(super) fn background_menu(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.files_focus);
        self.pane.clear_selection();
        self.selection_changed(cx);
        self.open_menu(
            Kind::Background,
            event.position,
            Corner::TopLeft,
            false,
            window,
            cx,
        );
    }

    /// Shift+F10 or the Menu key in the files: the selection's menu, or the
    /// folder's when nothing is selected.
    fn keyboard_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kind = if self.pane.selected.is_empty() {
            Kind::Background
        } else {
            Kind::Items
        };
        let at = self.keyboard_anchor();
        self.open_menu(kind, at, Corner::TopLeft, true, window, cx);
    }

    /// The tile header's Sort button. A click opens the menu below the
    /// pointer. A key press, with the pointer away from the header, opens it
    /// at the window's right edge with the first control highlighted.
    pub(super) fn open_view_options(
        &mut self,
        more: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mouse = window.mouse_position();
        let header_bottom = super::theme::TAB_BAR_H + px(54.);
        let from_keyboard = mouse.y > header_bottom;
        let x = if from_keyboard {
            window.viewport_size().width - px(12.)
        } else {
            mouse.x + px(16.)
        };
        let at = point(x, header_bottom - px(4.));
        self.open_menu(
            Kind::ViewOptions { more },
            at,
            Corner::TopRight,
            from_keyboard,
            window,
            cx,
        );
    }

    fn open_menu(
        &mut self,
        kind: Kind,
        position: Point<Pixels>,
        corner: Corner,
        from_keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.pane_id;
        self.open_menu_on(pane, kind, position, corner, window, cx);
        if from_keyboard {
            self.move_highlight(Step::First, cx);
        }
    }

    fn open_menu_on(
        &mut self,
        pane_id: PaneId,
        kind: Kind,
        position: Point<Pixels>,
        corner: Corner,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = cx.focus_handle();
        let restore = window
            .focused(cx)
            .unwrap_or_else(|| self.files_focus.clone());
        window.focus(&focus);
        self.take_menu();
        // A new menu grows from its own corner; the old one is gone at once.
        self.menu_exit = None;
        if matches!(kind, Kind::Items) {
            self.load_app_actions(cx);
            self.load_open_with(focus.clone(), self.selected_paths(), cx);
            self.load_menu_capabilities(focus.clone(), cx);
            self.refresh_peers(cx);
        } else if matches!(kind, Kind::Background) && self.writable() {
            self.load_open_with(focus.clone(), vec![self.pane.dir.clone()], cx);
        }
        let mut presence = Presence::hidden_with(QUICK);
        presence.show();
        let text_menu = matches!(kind, Kind::Text(_));
        self.menu = Some(Menu {
            kind,
            window: window.window_handle(),
            pane_id,
            position,
            corner,
            focus,
            restore,
            highlight: None,
            scroll: ScrollHandle::new(),
            dropbox: Vec::new(),
            apps: Vec::new(),
            shift: window.modifiers().shift,
            alt: window.modifiers().alt,
            capabilities: file_commands::Capabilities::default(),
            submenu: None,
            hover_task: None,
            presence,
        });
        if !text_menu {
            self.load_dropbox_verbs(cx);
            self.refresh_paste_availability(cx);
        }
        cx.notify();
    }

    /// Removes the menu and the app actions loaded for it. Its rows stay
    /// on screen while it shrinks away.
    fn take_menu(&mut self) -> Option<Menu> {
        let rows = self.menu_stops().map(|(rows, _)| rows);
        self.app_actions_state = Default::default();
        let mut menu = self.menu.take()?;
        if let Some(rows) = rows {
            menu.presence.hide();
            self.menu_exit = Some(MenuExit {
                window: menu.window,
                rows,
                position: menu.position,
                corner: menu.corner,
                highlight: menu.highlight,
                presence: std::mem::replace(&mut menu.presence, Presence::hidden()),
            });
        }
        Some(menu)
    }

    /// Drops the menu without moving focus, for callers that move it.
    pub(super) fn close_menu(&mut self, cx: &mut Context<Self>) {
        if self.take_menu().is_some() {
            cx.notify();
        }
    }

    /// Closes the menu and gives focus back to what had it.
    fn dismiss_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = self.take_menu() {
            if menu.focus.is_focused(window) {
                window.focus(&menu.restore);
            }
            cx.notify();
        }
    }

    /// Under the lead item in the Icons and List views, else near the top
    /// left of the files.
    fn keyboard_anchor(&self) -> Point<Pixels> {
        let fallback = point(
            self.sidebar_width() + px(24.),
            super::theme::TAB_BAR_H + px(54.) + super::theme::PANE_HEAD_H + px(24.),
        );
        let state = self.list_scroll.0.borrow();
        let bounds = state.base_handle.bounds();
        let (Some(size), Some(pos)) = (state.last_item_size, self.pane.lead_position()) else {
            return fallback;
        };
        let (row, x) = match self.view() {
            View::Icons => {
                let cols = self.grid_columns().max(1);
                let cell = bounds.size.width / cols as f32;
                (pos / cols, cell * (pos % cols) as f32 + cell / 2.)
            }
            View::List => (pos, px(40.)),
            View::Columns => return fallback,
        };
        let y = state.base_handle.offset().y + size.item.height * (row + 1) as f32;
        let y = y.clamp(px(0.), bounds.size.height);
        bounds.origin + point(x, y)
    }

    /// The menu of the desk with tab key `key`.
    pub(super) fn open_desk_menu(
        &mut self,
        key: u64,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_menu(Kind::Desk(key), at, Corner::TopLeft, false, window, cx);
    }

    /// Shows and hides the List view's columns.
    pub(super) fn open_list_columns_menu(
        &mut self,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_menu(Kind::ListColumns, at, Corner::TopLeft, false, window, cx);
    }

    pub(super) fn open_drive_menu(
        &mut self,
        target: lark::ops::Drive,
        at: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_menu(Kind::Drive(target), at, Corner::TopLeft, false, w, cx);
    }

    pub(super) fn open_server_menu(
        &mut self,
        target: super::network::Address,
        at: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_menu(Kind::Server(target), at, Corner::TopLeft, false, w, cx);
    }

    pub(super) fn open_saved_search_menu(
        &mut self,
        target: String,
        at: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_menu(Kind::SavedSearch(target), at, Corner::TopLeft, false, w, cx);
    }

    pub(super) fn open_place_menu(
        &mut self,
        path: PathBuf,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_menu(Kind::Place(path), at, Corner::TopLeft, false, window, cx);
    }

    /// The menu of a folder in pane `pane`'s trail. A `keyboard` menu starts
    /// with its first item highlighted and gives focus back to the segment.
    pub(super) fn open_crumb_menu(
        &mut self,
        pane: PaneId,
        crumb: Crumb,
        at: Point<Pixels>,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_menu_on(pane, Kind::Crumb(crumb), at, Corner::TopLeft, window, cx);
        if keyboard {
            self.move_highlight(Step::First, cx);
        }
    }

    /// The folder whose trail menu is open in `pane`.
    pub(super) fn crumb_menu_dir(&self, pane: PaneId) -> Option<&Path> {
        match &self.menu.as_ref().filter(|m| m.pane_id == pane)?.kind {
            Kind::Crumb(crumb) => Some(&crumb.dir),
            _ => None,
        }
    }

    pub(super) fn on_menu_actions(
        &self,
        root: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        root.on_action(
            cx.listener(|this, _: &CopyToOther, _, cx| this.send_to_other_pane(false, cx)),
        )
        .on_action(cx.listener(|this, _: &MoveToOther, _, cx| this.send_to_other_pane(true, cx)))
        .on_action(cx.listener(|this, _: &OpenMenu, window, cx| this.keyboard_menu(window, cx)))
        .on_action(
            cx.listener(|this, menu: &TextMenu, window, cx| this.open_text_menu(menu, window, cx)),
        )
    }

    pub(super) fn open_text_menu(
        &mut self,
        menu: &TextMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kind = Kind::Text(menu.clone());
        self.open_menu(kind, menu.position, Corner::TopLeft, false, window, cx);
    }

    /// Closes the menu of a window that lost the keyboard.
    pub(super) fn dismiss_menu_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let here = window.window_handle();
        if self.menu.as_ref().is_some_and(|menu| menu.window == here) {
            self.dismiss_menu(window, cx);
        }
    }

    /// Drops the menu of a window that has closed.
    pub(super) fn forget_menu(&mut self, window: AnyWindowHandle) {
        self.menu.take_if(|menu| menu.window == window);
        self.menu_exit.take_if(|exit| exit.window == window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: (f32, f32) = (1280., 800.);

    #[test]
    fn menus_open_at_the_pointer_and_flip_at_the_edges() {
        let at = |x: f32, y: f32| point(px(x), px(y));
        let size = (240., 300.);
        assert_eq!(
            place(at(100., 100.), Corner::TopLeft, size, WINDOW),
            ([100., 100., 340., 400.], Corner::TopLeft)
        );
        assert_eq!(
            place(at(1200., 100.), Corner::TopLeft, size, WINDOW),
            ([960., 100., 1200., 400.], Corner::TopRight)
        );
        assert_eq!(
            place(at(100., 700.), Corner::TopLeft, size, WINDOW),
            ([100., 400., 340., 700.], Corner::BottomLeft)
        );
        // Too short both ways: it keeps inside the window.
        let (rect, _) = place(at(100., 200.), Corner::TopLeft, (240., 700.), WINDOW);
        assert_eq!(rect, [100., 92., 340., 792.]);
    }
}
