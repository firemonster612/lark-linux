//! The one field. Typing in a folder tile, Ctrl+F or the strip's search
//! glyph drops it from the top strip, with results on a sheet below: files
//! in the tile, folders to go to, a search of all of Home and commands. The
//! tile filters to the text as it changes. The field owns every key while
//! open. Enter runs the highlighted result, or keeps the filter when none
//! is highlighted. Escape puts the tile back as it was.

mod commands;
mod results;

use std::path::{Path, PathBuf};

use gpui::{
    deferred, div, img, prelude::*, px, AnyElement, ClipboardItem, Context, FocusHandle,
    KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Point, ScrollHandle, SharedString, Window,
};

use crate::browse::places;
use crate::browse::tagged;
use crate::browse::{format, kind::file_type};

use super::browser::Browser;
use super::menu::floating;
use super::motion::Presence;
use super::panes::PaneId;
use super::text_field::{FieldKey, TextField};
use super::theme;
use super::widgets::{line_icon, CONTROL_GLYPH, ROW_ART_H, ROW_ART_W};
pub(super) use commands::COMMANDS;
use results::{Group, Pick, Sources};

const FIELD_H: f32 = 38.;
const RESULTS_TOP: f32 = 44.;
const ROW_H: f32 = 36.;
const LABEL_H: f32 = 27.;
const PAD: f32 = 6.;
/// Folders visited this session that Go to remembers.
const RECENT: usize = 20;
/// Entries read from a typed path's folder, at most.
const LISTED: usize = 4096;

pub(super) struct Field {
    presence: Presence,
    /// How far open it is this frame. The desks fade by it.
    shown: f32,
    focus: FocusHandle,
    text: TextField,
    /// The tile it filters.
    pane: PaneId,
    highlight: Option<usize>,
    /// The tile's scroll offset when the field opened, for Escape.
    scroll: Point<Pixels>,
    /// The results as last drawn, kept for the exit and for Enter.
    groups: Vec<Group>,
    /// A typed path's folder and its subfolders, `None` while reading.
    listing: Option<(PathBuf, Option<Vec<PathBuf>>)>,
    /// Folders the active tile showed this session, most recent first.
    recent: Vec<PathBuf>,
    results_scroll: ScrollHandle,
}

impl Field {
    pub fn new(cx: &mut Context<Browser>) -> Self {
        Field {
            presence: Presence::hidden(),
            shown: 0.,
            focus: cx.focus_handle(),
            text: TextField::default(),
            pane: 0,
            highlight: None,
            scroll: Point::default(),
            groups: Vec::new(),
            listing: None,
            recent: Vec::new(),
            results_scroll: ScrollHandle::new(),
        }
    }

    /// How far open the field is, from 0 to 1.
    pub fn shown(&self) -> f32 {
        self.shown
    }
}

impl Browser {
    // ----- Opening and closing -----

    /// A printable key in a folder tile opens the field holding it, after
    /// any filter the tile kept. Space, Ctrl and Alt keys pass by.
    pub(super) fn type_to_find(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        let m = key.modifiers;
        if m.control || m.alt || m.platform || m.function || key.key == "space" {
            return;
        }
        let Some(typed) = key
            .key_char
            .as_deref()
            .filter(|c| !c.is_empty() && !c.chars().any(char::is_control))
        else {
            return;
        };
        cx.stop_propagation();
        let text = format!("{}{typed}", self.pane.filter);
        self.open_field(TextField::at_end(text), window, cx);
    }

    /// Ctrl+F and the strip's search glyph: the field with the tile's
    /// filter selected, so typing replaces it.
    pub(super) fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.pane.filter.clone();
        let len = text.len();
        self.open_field(TextField::new(text, 0..len), window, cx);
    }

    fn open_field(&mut self, text: TextField, window: &mut Window, cx: &mut Context<Self>) {
        if self.edit.is_some() {
            return;
        }
        self.close_menu(cx);
        if !self.field.presence.is_shown() {
            self.refresh_paste_availability(cx);
            self.field.pane = self.pane_id;
            let scroll = self.list_scroll.0.borrow().base_handle.offset();
            self.field.scroll = scroll;
            self.field.listing = None;
        }
        self.field.text = text;
        self.field.presence.show();
        window.focus(&self.field.focus);
        self.field_changed(cx);
    }

    /// Closes the field and keeps the filter. The tile takes the keyboard
    /// unless something else took it already.
    fn close_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.field.presence.hide();
        if self.field.focus.is_focused(window) {
            if let Some(files) = self.with_pane(self.field.pane, |this| this.files_focus.clone()) {
                window.focus(&files);
            }
        }
        cx.notify();
    }

    /// A press on the strip's search button closes an open field. It stops
    /// there: the press would also close the field as one outside it, and its
    /// click would then open the field again.
    pub(super) fn press_find_button(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.button == MouseButton::Left && self.field.presence.is_shown() {
            cx.stop_propagation();
            self.close_field(window, cx);
        }
    }

    /// Escape: clears the filter and puts back the selection and scroll
    /// position the tile had when the field opened.
    fn cancel_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let scroll = self.field.scroll;
        self.with_pane(self.field.pane, |this| {
            if !this.pane.filter.is_empty() {
                this.set_filter(String::new(), cx);
            }
            this.pending_scroll = None;
            this.list_scroll.0.borrow().base_handle.set_offset(scroll);
        });
        self.close_field(window, cx);
    }

    // ----- Text and keys -----

    /// Filters the tile to the text, or for a path, lists its folder.
    fn field_changed(&mut self, cx: &mut Context<Self>) {
        let text = self.field.text.text().to_string();
        let path = results::path_query(&text, &places::home());
        let filter = if path.is_some() { String::new() } else { text };
        self.with_pane(self.field.pane, |this| {
            if this.pane.filter != filter {
                this.set_filter(filter, cx);
            }
        });
        if let Some((dir, _)) = path {
            self.list_path(dir, cx);
        }
        self.field.highlight = None;
        cx.notify();
    }

    fn list_path(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if self.field.listing.as_ref().is_some_and(|(d, _)| *d == dir) {
            return;
        }
        self.field.listing = Some((dir.clone(), None));
        let read = dir.clone();
        self.run(
            move || subfolders(&read),
            move |this, children, cx| {
                if let Some((_, slot)) = this.field.listing.as_mut().filter(|(d, _)| *d == dir) {
                    *slot = Some(children);
                    cx.notify();
                }
            },
            cx,
        );
    }

    fn field_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // The field owns every key that reaches it, used or not.
        cx.stop_propagation();
        let key = &event.keystroke;
        if matches!(key.key.as_str(), "up" | "down") && !key.modifiers.modified() {
            let count = results::count(&self.field.groups);
            self.field.highlight = step(self.field.highlight, count, key.key == "down");
            if let Some(ix) = self.field.highlight {
                let labels = self.field_labels_through(ix);
                self.field.results_scroll.scroll_to_item(ix + labels);
            }
            return cx.notify();
        }
        let before = self.field.text.text().to_string();
        let paste = || cx.read_from_clipboard().and_then(|c| c.text());
        match self.field.text.key(key, paste) {
            FieldKey::Submit => return self.submit_field(window, cx),
            FieldKey::Cancel => return self.cancel_field(window, cx),
            FieldKey::Copied(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            FieldKey::Changed | FieldKey::Ignored => {}
        }
        if self.field.text.text() != before {
            self.field_changed(cx);
        } else {
            cx.notify();
        }
    }

    /// Group labels drawn before row `ix`, for scrolling it into view.
    fn field_labels_through(&self, ix: usize) -> usize {
        let mut rows = 0;
        let mut labels = 0;
        for group in &self.field.groups {
            labels += 1;
            rows += group.rows.len();
            if ix < rows {
                break;
            }
        }
        labels
    }

    /// Enter: runs the highlighted result. With none, a path goes to its
    /// first folder and other text stays as the tile's filter.
    fn submit_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_path = results::path_query(self.field.text.text(), &places::home()).is_some();
        let at = self.field.highlight.or(is_path.then_some(0));
        match at.and_then(|ix| results::row(&self.field.groups, ix)) {
            Some(row) => self.pick(row.pick.clone(), window, cx),
            None => {
                self.close_field(window, cx);
                self.with_pane(self.field.pane, |this| this.leave_filter(false, window, cx));
            }
        }
    }

    fn pick(&mut self, pick: Pick, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.field.pane;
        match pick {
            Pick::File(path) => {
                self.with_pane(id, |this| {
                    let display = this.display;
                    this.pane.pick_field_file(&path, display);
                    this.selection_changed(cx);
                });
                self.close_field(window, cx);
            }
            Pick::Folder(dir) => {
                self.with_pane(id, |this| {
                    this.navigate(dir, crate::browse::pane::Pick::Nothing, cx)
                });
                self.close_field(window, cx);
            }
            Pick::Everywhere(_) => {
                self.close_field(window, cx);
                self.with_pane(id, |this| {
                    if this.pane.search.is_none() {
                        this.pane.change_scope(true);
                        this.after_begin(cx);
                    }
                });
            }
            Pick::Command(i) => {
                // The text found the command; the tile goes back as it was.
                self.cancel_field(window, cx);
                self.activate_pane(id, window, cx);
                if self.pane_id == id {
                    (COMMANDS[i].run)(self, window, cx);
                }
            }
        }
    }

    // ----- Results -----

    /// The groups for the current text, from the active tile.
    fn field_groups(&self) -> Vec<Group> {
        let text = self.field.text.text();
        let roots = self.roots();
        let label = |p: &Path| places::folder_label(p, &roots);
        if let Some((dir, partial)) = results::path_query(text, &places::home()) {
            let children = self
                .field
                .listing
                .as_ref()
                .filter(|(d, _)| *d == dir)
                .and_then(|(_, c)| c.as_deref())
                .unwrap_or_default();
            return results::path_groups(&dir, &partial, children, &label);
        }
        let pane = &self.pane;
        let visible = || pane.visible.iter().map(|&ix| pane.entry(ix));
        let files = visible()
            .filter(|e| !e.is_dir)
            .take(4)
            .map(|e| (e.name.as_str(), e.path.as_path(), format::size(e.size)))
            .collect();
        let mut folders: Vec<PathBuf> = self.favorites.iter().map(|p| p.path.clone()).collect();
        folders.extend(roots.iter().map(|r| r.path.clone()));
        folders.extend(self.field.recent.iter().cloned());
        folders.extend(visible().filter(|e| e.is_dir).map(|e| e.path.clone()));
        let commands = COMMANDS
            .iter()
            .enumerate()
            .filter(|(_, c)| (c.shown)(self))
            .map(|(i, c)| (i, c.name, super::keymap::shown(c.keys).to_string()))
            .collect();
        results::groups(&Sources {
            text,
            here: label(&pane.dir),
            current: &pane.dir,
            files,
            folders,
            commands,
            label: &label,
        })
    }

    /// Remembers the active tile's folder for Go to.
    fn note_visit(&mut self) {
        let dir = &self.pane.dir;
        if tagged::is_virtual(dir) || self.field.recent.first() == Some(dir) {
            return;
        }
        let dir = dir.clone();
        let recent = &mut self.field.recent;
        recent.retain(|d| *d != dir);
        recent.insert(0, dir);
        recent.truncate(RECENT);
    }

    // ----- Rendering -----

    /// The field over the top strip and its results below, while open or
    /// leaving. It grows down from the strip and leaves the same way.
    pub(super) fn render_field(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.note_visit();
        // Another tile or control took the keyboard: keep the filter.
        if self.field.presence.is_shown()
            && (self.pane_id != self.field.pane || !self.field.focus.is_focused(window))
        {
            self.field.presence.hide();
        }
        let progress = self.field.presence.tick(window, cx);
        self.field.shown = progress.unwrap_or_default();
        let p = progress?;
        let open = self.field.presence.is_shown();
        if open {
            self.field.groups = self.field_groups();
        }

        let t = &self.theme;
        let viewport = window.viewport_size();
        // From the board's left edge to a tile gap before Settings.
        let left = self.sidebar_width() + self.board_inset();
        let right = super::panes::right_group_width(window) + px(super::panes::TILE_GAP);
        let width = (viewport.width - left - right).max(px(240.));
        let groups = &self.field.groups;
        let content =
            results::count(groups) as f32 * ROW_H + groups.len() as f32 * LABEL_H + 2. * PAD;
        let room = f32::from(viewport.height - theme::STRIP_TOP) - RESULTS_TOP - 12.;
        let height = content.min(room).min(640.);

        let input = div()
            .absolute()
            .top(px(-14. * (1. - p)))
            .left_0()
            .w_full()
            .h(px(FIELD_H))
            .opacity(p)
            .flex()
            .items_center()
            .gap(px(10.))
            .pl(px(12.))
            .pr(px(6.))
            .rounded(px(6.))
            .bg(t.window_bg)
            .shadow(floating(t))
            .text_size(px(14.5))
            .text_color(t.fg)
            .when(open, |d| d.occlude())
            .child(line_icon("search", CONTROL_GLYPH, t.fg2))
            .child(
                self.field
                    .text
                    .render(
                        t,
                        open,
                        "Find files, folders and commands",
                        cx,
                        |this: &mut Self| Some(&mut this.field.text),
                    )
                    .flex_1()
                    .min_w_0()
                    .h(px(22.))
                    .cursor_text()
                    .when(open, |d| {
                        d.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &MouseDownEvent, window, cx| {
                                let (x, shift) = (event.position.x, event.modifiers.shift);
                                this.field.text.mouse_down(x, event.click_count, shift);
                                window.focus(&this.field.focus);
                                cx.notify();
                            }),
                        )
                    }),
            )
            .child(
                div()
                    .id("field-close")
                    .group("field-close")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(30.))
                    .rounded(px(5.))
                    .hover(|d| d.bg(t.hover))
                    .child(
                        line_icon("close", CONTROL_GLYPH, t.fg2)
                            .group_hover("field-close", |d| d.text_color(t.fg)),
                    )
                    .when(open, |d| {
                        d.on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.cancel_field(window, cx)),
                            )
                    }),
            );

        let mut rows: Vec<AnyElement> = Vec::new();
        let mut ix = 0;
        for group in groups {
            rows.push(
                div()
                    .flex()
                    .flex_none()
                    .items_end()
                    .h(px(LABEL_H))
                    .px(px(10.))
                    .pb(px(3.))
                    .text_size(px(12.))
                    .text_color(t.fg2)
                    .child(group.label.clone())
                    .into_any_element(),
            );
            for row in &group.rows {
                rows.push(self.field_row(row, ix, open, cx));
                ix += 1;
            }
        }
        let results = (!groups.is_empty()).then(|| {
            div()
                .absolute()
                .top(px(RESULTS_TOP))
                .left_0()
                .w_full()
                .h(px(height * p))
                .opacity(p)
                .overflow_hidden()
                .rounded(px(6.))
                .bg(t.window_bg)
                .shadow(floating(t))
                .when(open, |d| d.occlude())
                .child(super::scroll::vertical(
                    div()
                        .id("field-results")
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .h(px(height))
                        .p(px(PAD))
                        .flex()
                        .flex_col()
                        .text_size(px(13.5))
                        .text_color(t.fg)
                        .children(rows),
                    Some(&self.field.results_scroll),
                    t.fg,
                ))
        });

        let field = div()
            .id("field")
            .absolute()
            .left(left)
            .top(theme::STRIP_TOP)
            .w(width)
            .h(px(RESULTS_TOP + height))
            .when(open, |d| {
                d.key_context("Field TextInput")
                    .track_focus(&self.field.focus)
                    .on_key_down(cx.listener(Self::field_key))
                    .on_mouse_down_out(
                        cx.listener(|this, _, window, cx| this.close_field(window, cx)),
                    )
            })
            .child(input)
            .children(results);
        Some(deferred(field).with_priority(1).into_any_element())
    }

    fn field_row(
        &self,
        row: &results::Row,
        ix: usize,
        open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = &self.theme;
        let hot = self.field.highlight == Some(ix);
        let glyph = |name: &str| line_icon(name, CONTROL_GLYPH, t.fg2).into_any_element();
        // Folders and files look as they do in list rows.
        let theme_art =
            |path: SharedString| img(path).size(px(ROW_ART_H)).flex_none().into_any_element();
        let art_px = theme::art_px(ROW_ART_H);
        let art = match &row.pick {
            Pick::File(path) => match self.pane.entries().iter().find(|e| e.path == *path) {
                Some(e) => self.row_art(e).into_any_element(),
                None => theme_art(crate::assets::file_art(&file_type(&row.title), art_px)),
            },
            Pick::Folder(path) => {
                let emblem = places::emblem(path, &self.favorites);
                theme_art(crate::assets::folder_art(emblem, art_px))
            }
            Pick::Everywhere(_) => glyph("search"),
            Pick::Command(i) => glyph(COMMANDS[*i].glyph),
        };
        div()
            .id(("field-row", ix))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .h(px(ROW_H))
            .px(px(10.))
            .rounded(px(5.))
            .border_1()
            .border_color(if hot {
                t.line
            } else {
                gpui::transparent_black()
            })
            .when(hot, |d| d.bg(t.hover))
            .hover(|d| d.bg(t.hover))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .w(px(ROW_ART_W))
                    .h(px(ROW_ART_H))
                    .child(art),
            )
            .child(div().flex_1().min_w_0().truncate().child(row.title.clone()))
            .child(
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(t.fg2)
                    .child(row.hint.clone()),
            )
            .when(open, |d| {
                let pick = row.pick.clone();
                d.on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.pick(pick.clone(), window, cx)),
                    )
            })
            .into_any_element()
    }
}

/// The next highlight for Up or Down among `count` rows, wrapping.
fn step(at: Option<usize>, count: usize, down: bool) -> Option<usize> {
    if count == 0 {
        return None;
    }
    Some(match (at, down) {
        (None, true) => 0,
        (None, false) => count - 1,
        (Some(i), true) => (i + 1) % count,
        (Some(i), false) => (i + count - 1) % count,
    })
}

/// Blocking: the folders in `dir`, following links, from its first entries.
fn subfolders(dir: &Path) -> Vec<PathBuf> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    read.flatten()
        .take(LISTED)
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_wraps_both_ways() {
        assert_eq!(step(None, 3, true), Some(0));
        assert_eq!(step(None, 3, false), Some(2));
        assert_eq!(step(Some(2), 3, true), Some(0));
        assert_eq!(step(Some(0), 3, false), Some(2));
        assert_eq!(step(Some(1), 0, true), None);
    }
}
