//! Columns view: ancestor folders left of the pane's folder, then the selected
//! folder's contents or a preview of the selected file.
//!
//! Folder columns share the pane's width evenly, so none is cut in half, and
//! the view scrolls to keep the pane's folder and the column after it in view.
//! While a drag is active, each drop target hides the targets behind it from
//! the pointer, so only the column or folder row that would take the drop
//! lights up.

use std::path::{Path, PathBuf};

use gpui::{
    div, point, prelude::*, px, uniform_list, AnyElement, Context, Div, ElementId, FontWeight,
    MouseButton, Pixels, Stateful, UniformListScrollHandle, Window,
};

use crate::browse::format;
use crate::browse::listing::Entry;
use crate::browse::pane::Status;

use super::browser::{Browser, Column};
use super::chrome::Nothing;
use super::widgets::{item_row, line_icon, strength, tip, Mark, NAME_SIZE, ROW_ART_W};

/// Folder columns narrower than this make the view show fewer of them.
const COLUMN_MIN_W: f32 = 190.;
const PREVIEW_W: f32 = 280.;
/// The box a picture fits in on the preview, and the square for an icon.
const PREVIEW_ART: (f32, f32) = (240., 200.);
const PREVIEW_ICON: f32 = 128.;
/// Padding inside each column, around its rows.
const COLUMN_PAD: f32 = 6.;
/// The file area's height that rows don't get: the padding and the top border.
pub(super) const AROUND_ROWS: f32 = 2. * COLUMN_PAD + 1.;
/// Row padding at either end and the gap between its parts.
pub(super) const ROW_PAD: f32 = 8.;
pub(super) const ROW_GAP: f32 = 8.;
const CHEVRON: f32 = 10.;

/// What follows the pane's own column.
enum Trailing {
    None,
    /// The selected folder's contents.
    Folder(Entry),
    /// The selected file, shown while the inspector is hidden and the pane is
    /// not split, since those have no room for it.
    Preview(Entry),
}

/// The columns the pane shows now and how wide each folder column is.
struct Layout {
    /// Hidden while filtering, which shows the matches alone.
    ancestors: Vec<PathBuf>,
    trailing: Trailing,
    width: Pixels,
}

impl Layout {
    fn folder_count(&self) -> usize {
        self.ancestors.len() + 1 + usize::from(matches!(self.trailing, Trailing::Folder(_)))
    }

    /// How far the columns scroll in a view `view_width` wide.
    fn scroll_range(&self, view_width: Pixels) -> Pixels {
        let preview = match self.trailing {
            Trailing::Preview(_) => px(PREVIEW_W),
            _ => px(0.),
        };
        let total = self.width * self.folder_count() as f32 + preview;
        (total - view_width).max(px(0.))
    }

    /// Horizontal scroll offset that puts the pane's folder at the left
    /// edge, or as far left as the columns after it allow.
    fn reveal_offset(&self, view_width: Pixels) -> Pixels {
        let current = self.width * self.ancestors.len() as f32;
        current.min(self.scroll_range(view_width))
    }

    /// Whether ancestor `index` is in view at `scrolled`. A column just past
    /// either edge counts, since a glide or a wheel notch still moves the
    /// columns after this is asked.
    fn in_view(&self, index: usize, scrolled: Pixels, view_width: Pixels) -> bool {
        let scrolled = scrolled.min(self.scroll_range(view_width));
        let left = self.width * index as f32 - scrolled;
        left > -2. * self.width && left < view_width + self.width
    }
}

impl Browser {
    pub(super) fn render_columns(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let layout = self.column_layout();
        // A new or resized view refits its scroll position to the new widths.
        let last_width = self.columns_scroll.bounds().size.width;
        if (f32::from(last_width) - f32::from(self.content_width)).abs() > 2. {
            self.columns_scroll
                .set_offset(point(-layout.reveal_offset(self.content_width), px(0.)));
        }
        let active = window.is_window_active() && self.is_active_pane();
        let focused = self.files_focus.is_focused(window);
        let w = layout.width;
        let mut row = div()
            .id("columns")
            .flex()
            .size_full()
            .border_t_1()
            .border_color(self.theme.line);
        let ancestors = layout.ancestors.iter();
        let onward = layout.ancestors.iter().skip(1).chain([&self.pane.dir]);
        let scrolled = -self.columns_scroll.offset().x;
        for (i, (dir, highlight)) in ancestors.zip(onward).enumerate() {
            row = row.child(if layout.in_view(i, scrolled, self.content_width) {
                self.other_column(dir.clone(), Some(highlight.clone()), w, cx)
            } else {
                div().flex_none().w(w).into_any_element()
            });
        }
        row = row.child(self.current_column(active, focused, w, cx));
        let row = match layout.trailing {
            Trailing::None => row,
            Trailing::Folder(e) => row.child(self.other_column(e.path, None, w, cx)),
            Trailing::Preview(e) => {
                if let Some(pos) = self.pane.lead_position() {
                    self.request_thumbs(pos..pos + 1, cx);
                }
                row.child(self.preview_column(&e, cx))
            }
        };
        super::scroll::horizontal(row, Some(&self.columns_scroll), self.theme.fg).into_any_element()
    }

    /// Scrolls the columns so the pane's folder and the column after it are
    /// in view. Call when the pane's folder or selection changes.
    pub(super) fn reveal_columns(&self) {
        let offset = self.column_layout().reveal_offset(self.content_width);
        self.columns_scroll.set_offset(point(-offset, px(0.)));
    }

    /// Keeps the current column's scroll position for when its folder shows
    /// as another column. Call before the pane leaves its folder.
    pub(super) fn keep_column_scroll(&mut self) {
        let handle = UniformListScrollHandle::new();
        let offset = self.list_scroll.0.borrow().base_handle.offset();
        handle.0.borrow().base_handle.set_offset(offset);
        let dir = self.pane.dir.clone();
        self.column_scrolls.insert(dir, handle);
    }

    fn column_layout(&self) -> Layout {
        let ancestors = if self.searching() {
            Vec::new()
        } else {
            self.column_chain()
        };
        let view = f32::from(self.content_width);
        let room_for_preview =
            !self.preview.inspector && !self.is_split() && view - PREVIEW_W >= COLUMN_MIN_W;
        let trailing = match self.single_lead() {
            Some(e) if e.is_dir => Trailing::Folder(e.clone()),
            Some(e) if room_for_preview => Trailing::Preview(e.clone()),
            _ => Trailing::None,
        };
        let mut layout = Layout {
            ancestors,
            trailing,
            width: px(0.),
        };
        let room = match layout.trailing {
            Trailing::Preview(_) => view - PREVIEW_W,
            _ => view,
        };
        let shown = ((room / COLUMN_MIN_W).floor() as usize).clamp(1, layout.folder_count());
        layout.width = px(room / shown as f32);
        layout
    }

    /// The shell of a folder column `width` wide. Items dropped on it land
    /// in `dir`, unless it is the pane's search.
    fn column_frame(&self, dir: PathBuf, width: Pixels, cx: &mut Context<Self>) -> Div {
        let frame = div()
            .flex_none()
            .w(width)
            .h_full()
            .border_r_1()
            .border_color(self.theme.line)
            .when(cx.has_active_drag(), |d| d.block_mouse_except_scroll());
        let frame = frame.when(dir != self.pane.dir, |d| {
            let folder = dir.clone();
            d.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event, window, cx| {
                    cx.stop_propagation();
                    this.navigate(folder.clone(), crate::browse::pane::Pick::Nothing, cx);
                    this.background_menu(event, window, cx);
                }),
            )
        });
        if dir == self.pane.dir {
            self.background_drop_target(frame, self.theme.ring, cx)
        } else {
            self.drop_target(frame, dir, self.theme.ring, cx)
        }
    }

    fn column_message(
        &self,
        dir: PathBuf,
        width: Pixels,
        nothing: Nothing,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.column_frame(dir, width, cx)
            .px(px(12.))
            .child(nothing.render(&self.theme))
            .into_any_element()
    }

    /// The pane's own folder, which owns selection and keyboard focus.
    fn current_column(
        &self,
        active: bool,
        focused: bool,
        width: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane = &self.pane;
        let dir = pane.dir.clone();
        if pane.status == Status::Loading {
            return self.column_frame(dir, width, cx).into_any_element();
        }
        if let Some(nothing) = self.nothing_shown() {
            return self.column_message(dir, width, nothing, cx);
        }
        let (id, editing) = (self.pane_id, self.is_active_pane());
        let list = uniform_list(
            column_list_id(&dir),
            pane.visible.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                this.with_pane(id, |this| {
                    this.request_thumbs(range.clone(), cx);
                    let dragging = cx.has_active_drag();
                    range
                        .map(|pos| {
                            let ix = this.pane.visible[pos];
                            let mark = Mark::new(
                                this.pane.selected.contains(&ix),
                                active,
                                focused && this.pane.lead == Some(ix),
                            );
                            let entry = this.pane.entry(ix);
                            let is_dir = entry.is_dir;
                            let rename = (editing && this.renaming() == Some(entry.path.as_path()))
                                .then(|| this.rename_field(cx));
                            let row = this.column_row(entry, mark, width, rename, window);
                            this.item_mouse(row, pos, cx)
                                .when(dragging && is_dir, |row| row.block_mouse_except_scroll())
                        })
                        .collect()
                })
                .unwrap_or_default()
            }),
        )
        .size_full()
        .p(px(COLUMN_PAD));
        let list = super::scroll::list(list, Some(&self.list_scroll), self.theme.fg);
        self.column_frame(dir, width, cx)
            .child(list)
            .into_any_element()
    }

    /// An ancestor folder, with the path onward marked, or the selected
    /// folder's contents. Clicking an entry opens `dir` with it selected.
    fn other_column(
        &self,
        dir: PathBuf,
        highlight: Option<PathBuf>,
        width: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = match self.columns.get(&dir) {
            None | Some(Column::Loading { .. }) => {
                return self.column_frame(dir, width, cx).into_any_element()
            }
            Some(Column::Failed(e)) => {
                let nothing = Nothing::failed(e);
                return self.column_message(dir, width, nothing, cx);
            }
            Some(Column::Ready { visible, listing }) if visible.is_empty() => {
                let nothing = Nothing::inside(&dir, !listing.entries.is_empty());
                return self.column_message(dir, width, nothing, cx);
            }
            Some(Column::Ready { visible, .. }) => visible.len(),
        };
        let scroll = self.column_scrolls.get(&dir).cloned();
        let pane_id = self.pane_id;
        let list_dir = dir.clone();
        let list = uniform_list(
            column_list_id(&dir),
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                this.with_pane(pane_id, |this| {
                    this.other_column_rows(&list_dir, highlight.as_ref(), width, range, window, cx)
                })
                .unwrap_or_default()
            }),
        )
        .size_full()
        .p(px(COLUMN_PAD));
        let list = super::scroll::list(list, scroll.as_ref(), self.theme.fg);
        self.column_frame(dir, width, cx)
            .child(list)
            .into_any_element()
    }

    /// Rows `range` of the column for `dir`. Each entry drags alone and
    /// leaves the pane's selection as it is.
    fn other_column_rows(
        &self,
        dir: &Path,
        highlight: Option<&PathBuf>,
        width: Pixels,
        range: std::ops::Range<usize>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let Some(Column::Ready { listing, visible }) = self.columns.get(dir) else {
            return Vec::new();
        };
        let dragging = cx.has_active_drag();
        range
            .filter_map(|pos| {
                let entry = &listing.entries[*visible.get(pos)?];
                let mark = Mark::new(Some(&entry.path) == highlight, false, false);
                let (dir, path, is_dir) = (dir.to_path_buf(), entry.path.clone(), entry.is_dir);
                let row = self.column_row(entry, mark, width, None, window);
                let row = self
                    .drag_source(row, entry.clone(), cx)
                    .when(is_dir, |row| {
                        self.drop_target(row, path.clone(), self.theme.ring, cx)
                            .when(dragging, |row| row.block_mouse_except_scroll())
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event, window, cx| {
                            cx.stop_propagation();
                            this.column_mouse_down(
                                dir.clone(),
                                path.clone(),
                                is_dir,
                                event,
                                window,
                                cx,
                            );
                        }),
                    );
                Some(row)
            })
            .collect()
    }

    /// A row for `entry` in a column `column_w` wide, in the list's style,
    /// showing `rename` in place of the name when given. Its ID stays the
    /// same when its folder moves between columns, so a press that opens the
    /// folder can still start a drag.
    fn column_row(
        &self,
        entry: &Entry,
        mark: Mark,
        column_w: Pixels,
        rename: Option<AnyElement>,
        window: &Window,
    ) -> Stateful<Div> {
        let t = &self.theme;
        // uniform_list lays rows out at their intrinsic width, so each row
        // fills the column explicitly: less the border and padding.
        let row_w = f32::from(column_w) - 1. - 2. * COLUMN_PAD;
        let (name, cut) = match rename {
            Some(field) => (field, false),
            None => {
                let chevron = if entry.is_dir { ROW_GAP + CHEVRON } else { 0. };
                let room = row_w - 2. * ROW_PAD - ROW_ART_W - ROW_GAP - chevron;
                let (label, cut) = self.item_name(window, entry, room, mark.weight());
                (label.into_any_element(), cut)
            }
        };
        let strength = strength(self.ops.is_cut(&entry.path));
        let content = div()
            .gap(px(ROW_GAP))
            .px(px(ROW_PAD))
            .child(
                self.row_art(entry)
                    .relative()
                    .opacity(strength)
                    .children(self.cloud_badge(entry, false)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .opacity(strength)
                    .child(name),
            )
            .when(entry.is_dir, |d| {
                d.child(line_icon("chevron", CHEVRON, t.fg2))
            });
        let id = ElementId::Name(entry.path.to_string_lossy().into_owned().into());
        item_row(id, mark, row_w, t, content)
            .when(cut, |row| row.tooltip(tip(entry.name.clone(), t)))
    }

    /// The selected file beside its folder's column. Items dropped on it
    /// land in the pane's folder, unless the pane shows a search.
    fn preview_column(&self, entry: &Entry, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let (max_w, max_h) = match self.thumbs.get(&entry.path, entry.modified) {
            Some(_) => PREVIEW_ART,
            None => (PREVIEW_ICON, PREVIEW_ICON),
        };
        let (art, art_w, art_h) = self.item_art(entry, max_w, max_h);
        let fact = |text: String| div().text_size(px(12.)).text_color(t.fg2).child(text);
        let column = div()
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .w(px(PREVIEW_W))
            .h_full()
            .px(px(20.))
            .pb(px(24.))
            .gap(px(4.))
            .text_center()
            .when(cx.has_active_drag(), |d| d.block_mouse_except_scroll())
            .child(
                div()
                    .flex_none()
                    .mb(px(12.))
                    .w(px(art_w))
                    .h(px(art_h))
                    .child(art),
            )
            // As wide as its text, so the column centers it.
            .child(
                div()
                    .max_w_full()
                    .text_size(px(NAME_SIZE))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(entry.name.clone()),
            )
            .child(fact(if entry.broken {
                entry.kind().into()
            } else {
                format!("{}, {}", entry.kind(), format::size(entry.size))
            }))
            .children(
                entry
                    .modified
                    .map(|m| fact(format!("Modified {}", format::date(m)))),
            );
        self.background_drop_target(column, t.ring, cx)
    }
}

/// The same for a folder's list whether it is the pane's folder or another
/// column, so rows keep their IDs as the pane moves along the chain.
fn column_list_id(dir: &Path) -> ElementId {
    ElementId::Name(format!("column:{}", dir.display()).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_columns_near_the_view_are_drawn() {
        // Ten ancestors and the pane's folder, 200 px each, in 600 px.
        let layout = Layout {
            ancestors: vec![PathBuf::new(); 10],
            trailing: Trailing::None,
            width: px(200.),
        };
        let view = px(600.);
        let drawn = |scrolled: f32| -> Vec<usize> {
            (0..10)
                .filter(|&i| layout.in_view(i, px(scrolled), view))
                .collect()
        };
        assert_eq!(drawn(0.), [0, 1, 2, 3]);
        assert_eq!(drawn(700.), [2, 3, 4, 5, 6, 7]);
        // Scrolled to the end: 8 and 9 show beside the pane's folder.
        assert_eq!(drawn(1600.), [7, 8, 9]);
        // An offset left over from a longer chain is pulled back first.
        assert_eq!(drawn(9000.), [7, 8, 9]);
    }
}
