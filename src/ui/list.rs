//! List view: a keyboard sortable header over a virtualized list of rows
//! with artwork, a middle-shortened name and metadata columns. Rows and
//! padding follow `designs/CANOPY-SPEC.md` §6. A selected row fills with ink.
//!
//! Columns come from `ColumnLayout`: drag a header's left edge to resize
//! it, drag a header onto another to move it before that one, and
//! right-click the header row to show or hide columns. Name takes the room
//! left, and columns drop from the right when it would go below
//! `NAME_MIN`.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use gpui::{
    div, prelude::*, px, uniform_list, AnyElement, Context, CursorStyle, DragMoveEvent, EmptyView,
    Hsla, MouseButton, Render, Stateful, Window,
};

use crate::browse::format;
use crate::browse::list_columns::{Column, ColumnLayout, NAME_MIN};
use crate::browse::view::SortKey;

use super::browser::Browser;
use super::panes::PaneId;
use super::properties::unix::user_name;
use super::theme::{self, Theme};
use super::widgets::{item_row, line_icon, tip, Mark, FACT_SIZE, ROW_ART_W};
use super::{MoveEnd, MoveHome, MoveLeft, MoveRight, Open, TogglePreview};

const HEADER_H: f32 = 30.;
/// Space between the header and the first row.
const HEADER_GAP: f32 = 3.;
/// Row padding before the artwork and after the metadata, and the gap
/// between the artwork and the name.
const ROW_PAD_L: f32 = 14.;
const ROW_PAD_R: f32 = 10.;
const ART_GAP: f32 = 10.;
/// Space between the name and the metadata.
const META_GAP: f32 = 6.;
/// The grip on a header's left edge that resizes it.
const GRIP: f32 = 8.;

/// The columns shown at one width.
#[derive(Clone)]
struct Layout {
    /// Padding at either side of the list.
    pad: f32,
    /// Room for Name and the columns after it.
    room: f32,
    /// The columns after Name, with their widths.
    columns: Vec<(Column, f32)>,
}

impl Layout {
    /// Fits `layout` in a tile `width` wide. The Name cell holds the artwork
    /// and the name.
    fn fit(layout: &ColumnLayout, width: f32, many_folders: bool) -> Self {
        let pad = if width > 720. { 19. } else { 10. };
        let room = row_width(width, pad) - ROW_PAD_L - META_GAP - ROW_PAD_R;
        Layout {
            pad,
            room,
            columns: layout.fit(room, many_folders),
        }
    }

    fn meta_w(&self) -> f32 {
        self.columns.iter().map(|&(_, w)| w).sum()
    }

    fn shows(&self, column: Column) -> bool {
        column == Column::Name || self.columns.iter().any(|&(c, _)| c == column)
    }

    /// Whether a shown column needs facts the listing doesn't read.
    fn needs_facts(&self) -> bool {
        self.columns.iter().any(|&(c, _)| {
            matches!(
                c,
                Column::Created | Column::Accessed | Column::Permissions | Column::Owner
            )
        })
    }
}

/// uniform_list lays rows out at their intrinsic width, so each row gets
/// its width explicitly. The right side keeps room for the scrollbar.
fn row_width(width: f32, pad: f32) -> f32 {
    width - 2. * pad - 12.
}

/// What the optional columns show beyond the listing, read on a worker for
/// rows on screen.
#[derive(Clone, Default)]
pub(super) struct Facts {
    created: Option<SystemTime>,
    accessed: Option<SystemTime>,
    mode: u32,
    owner: String,
}

/// Facts by path for one folder generation. `None` is asked or unreadable.
#[derive(Default)]
pub(super) struct FactCache {
    generation: u64,
    facts: HashMap<PathBuf, Option<Facts>>,
}

/// A header being resized by its left edge, in tile `pane`. Every tile's
/// header sees the drag, so the others ignore it.
#[derive(Clone, Copy)]
struct Resize {
    pane: PaneId,
    column: Column,
}

/// A header being dragged to a new place, drawn as a lifted label.
#[derive(Clone)]
struct Moving {
    column: Column,
    theme: Theme,
}

impl Render for Moving {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(5.))
            .bg(t.window_bg)
            .shadow(super::surface::float(t))
            .font_family(theme::FONT)
            .text_size(px(FACT_SIZE))
            .text_color(t.fg)
            .child(self.column.label())
    }
}

impl Browser {
    /// The List columns of the pane's folder.
    pub(super) fn list_columns(&self) -> &ColumnLayout {
        self.saved.settings.columns(&self.pane.dir)
    }

    /// Whether the pane lists items from many folders: search results, a
    /// tag or Recent. Only these show the Path column.
    pub(super) fn many_folders(&self) -> bool {
        self.pane.home_search.is_some() || self.in_tag_location()
    }

    fn change_list_columns(
        &mut self,
        change: impl FnOnce(&mut ColumnLayout),
        cx: &mut Context<Self>,
    ) {
        let dir = self.pane.dir.clone();
        let mut layout = self.list_columns().clone();
        change(&mut layout);
        self.saved.settings.set_columns(&dir, layout);
        self.save_settings(cx);
        cx.notify();
    }

    pub(super) fn toggle_list_column(&mut self, column: Column, cx: &mut Context<Self>) {
        self.change_list_columns(|l| l.toggle(column), cx);
    }

    pub(super) fn reset_list_columns(&mut self, cx: &mut Context<Self>) {
        self.change_list_columns(|l| *l = ColumnLayout::default(), cx);
    }

    pub(super) fn render_list(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = &self.theme;
        let width = f32::from(self.content_width);
        let layout = Layout::fit(self.list_columns(), width, self.many_folders());
        let header = self.list_header(&layout, window, cx);

        let id = self.pane_id;
        let style = RowStyle {
            active: window.is_window_active() && self.is_active_pane(),
            focused: self.files_focus.is_focused(window),
            width: row_width(width, layout.pad),
            folder_line: self.many_folders() && !layout.shows(Column::Path),
            layout: layout.clone(),
        };
        let rows = uniform_list(
            "list",
            self.pane.visible.len(),
            cx.processor(move |this, range: Range<usize>, window, cx| {
                this.with_pane(id, |this| {
                    this.request_thumbs(range.clone(), cx);
                    if style.layout.needs_facts() {
                        this.request_facts(range.clone(), cx);
                    }
                    range
                        .map(|pos| this.list_row(pos, &style, window, cx))
                        .collect()
                })
                .unwrap_or_default()
            }),
        )
        .flex_1()
        .pl(px(layout.pad + 2.))
        .pt(px(HEADER_GAP))
        .pb(px(12.));

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .pl(px(layout.pad + 2. + ROW_PAD_L))
                    .w(px(width - layout.pad - 2. - ROW_PAD_R - 8.))
                    .child(header),
            )
            .child(super::scroll::list(rows, Some(&self.list_scroll), t.fg))
            .into_any_element()
    }

    /// The column header. Clicking a sortable column sorts by it, and
    /// clicking the sorted column flips the order. With the header focused,
    /// Left and Right, Home and End pick the sort column, and Enter or Space
    /// flips it.
    fn list_header(
        &self,
        layout: &Layout,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let t = &self.theme;
        let sort = self.pane.sort(self.display.sort);
        let focus = self.regions.sort(self.pane_id);
        let focused = focus.is_focused(window);
        let arrow = |color: Hsla| {
            let icon = if sort.ascending {
                "sort-up"
            } else {
                "sort-down"
            };
            line_icon(icon, 10., color)
        };
        let accent = t.accent;
        // The focus ring reaches outside the label, so it takes no room. A
        // header dropped on another moves before it, or first on Name.
        let button = |id: usize, column: Column| {
            let key = column.sort_key();
            let on = key == Some(sort.key);
            div()
                .id(("sort", id))
                .relative()
                .h_full()
                .flex()
                .items_center()
                .gap(px(4.))
                .whitespace_nowrap()
                .text_color(if on { t.fg } else { t.fg2 })
                .when_some(key, |d, key| {
                    d.hover(|d| d.text_color(t.fg))
                        .on_click(cx.listener(move |this, _, _, cx| this.set_sort(key, cx)))
                })
                .when(focused && on, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(3.))
                            .bottom(px(3.))
                            .left(px(-5.))
                            .right(px(-5.))
                            .rounded(px(4.))
                            .border_2()
                            .border_color(t.accent),
                    )
                })
                .drag_over::<Moving>(move |s, _, _, _| s.text_color(accent))
                .on_drop(cx.listener(move |this, moving: &Moving, _, cx| {
                    let before = match column {
                        Column::Name => this.list_columns().columns().nth(1).map(|(c, _)| c),
                        other => Some(other),
                    };
                    this.change_list_columns(|l| l.place(moving.column, before), cx);
                }))
        };

        // The name column, with a marker on its right when the sorted
        // column is hidden at this width.
        let sorted = Column::ALL
            .into_iter()
            .find(|c| c.sort_key() == Some(sort.key))
            .unwrap_or(Column::Name);
        let hidden_sort = (!layout.shows(sorted)).then(|| {
            button(Column::ALL.len(), sorted)
                .flex_none()
                .mr(px(10.))
                .child(format!("Sort by {}", sorted.label()))
                .child(arrow(t.fg2))
        });
        let name = div()
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                button(0, Column::Name)
                    .flex_1()
                    .child("Name")
                    .when(sort.key == SortKey::Name, |d| d.child(arrow(t.fg))),
            )
            .children(hidden_sort);
        let ink = t.fg;
        let pane = self.pane_id;
        let fixed = layout.columns.iter().enumerate().map(|(i, &(column, w))| {
            let grip = div()
                .id(("column-grip", i))
                .group("column-grip")
                .absolute()
                .left(px(-GRIP / 2. - 4.))
                .top(px(6.))
                .bottom(px(6.))
                .w(px(GRIP))
                .flex()
                .justify_center()
                .cursor(CursorStyle::ResizeLeftRight)
                // Keeps a click on the grip from sorting.
                .occlude()
                .child(
                    div()
                        .w(px(1.))
                        .h_full()
                        .group_hover("column-grip", move |d| d.bg(ink.opacity(0.5))),
                )
                .on_drag(Resize { pane, column }, |_, _, _, cx| cx.new(|_| EmptyView));
            let moving = Moving {
                column,
                theme: t.clone(),
            };
            let header = button(i + 1, column)
                .size_full()
                .pr(px(8.))
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(column.label()),
                )
                .when(column.sort_key() == Some(sort.key), |d| {
                    d.child(arrow(t.fg))
                })
                // Marks the drag as no file drag, so file drop targets such
                // as the Favorites pin ignore it. See `dragging_files`.
                .cursor_default()
                .on_drag(moving, |moving, _, _, cx| cx.new(|_| moving.clone()));
            // The grip sits beside the header, not in it.
            div()
                .relative()
                .flex_none()
                .w(px(w))
                .h_full()
                .child(header)
                .child(grip)
        });

        let step = move |this: &mut Self, by: isize, cx: &mut Context<Self>| {
            let width = f32::from(this.content_width);
            let layout = Layout::fit(this.list_columns(), width, this.many_folders());
            let keys: Vec<SortKey> = std::iter::once(Column::Name)
                .chain(layout.columns.iter().map(|&(c, _)| c))
                .filter_map(Column::sort_key)
                .collect();
            let at = keys
                .iter()
                .position(|&k| k == this.pane.sort(this.display.sort).key)
                .unwrap_or(0) as isize;
            let to = (at + by).clamp(0, keys.len() as isize - 1) as usize;
            if to as isize != at {
                this.set_sort(keys[to], cx);
            }
        };
        let flip = |this: &mut Self, cx: &mut Context<Self>| {
            let key = this.pane.sort(this.display.sort).key;
            if key != SortKey::Recent {
                this.set_sort(key, cx);
            }
        };
        let widths = layout.columns.clone();
        let room = layout.room;
        div()
            .id(("sort-header", self.pane_id as usize))
            .key_context("Sort")
            .track_focus(&focus)
            .flex()
            .items_center()
            .h(px(HEADER_H))
            .text_size(px(FACT_SIZE))
            // These shadow the file list's bindings while the header has focus.
            .on_action(cx.listener(move |this, _: &MoveLeft, _, cx| step(this, -1, cx)))
            .on_action(cx.listener(move |this, _: &MoveRight, _, cx| step(this, 1, cx)))
            .on_action(cx.listener(move |this, _: &MoveHome, _, cx| step(this, -9, cx)))
            .on_action(cx.listener(move |this, _: &MoveEnd, _, cx| step(this, 9, cx)))
            .on_action(cx.listener(move |this, _: &Open, _, cx| flip(this, cx)))
            .on_action(cx.listener(move |this, _: &TogglePreview, _, cx| flip(this, cx)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_list_columns_menu(e.position, window, cx);
                }),
            )
            // A column's right edge stays put while its left edge follows
            // the pointer.
            .on_drag_move(cx.listener(move |this, e: &DragMoveEvent<Resize>, _, cx| {
                let Resize { pane: from, column } = *e.drag(cx);
                if from != pane {
                    return;
                }
                let Some(at) = widths.iter().position(|&(c, _)| c == column) else {
                    return;
                };
                let after: f32 = widths[at + 1..].iter().map(|&(_, w)| w).sum();
                let right = f32::from(e.bounds.right()) - after;
                // Growing stops where Name would go below its minimum, so
                // no column drops and the right edge stays put.
                let others: f32 = widths.iter().map(|&(_, w)| w).sum::<f32>() - widths[at].1;
                let width = right - f32::from(e.event.position.x);
                this.change_list_columns(|l| l.resize(column, width, room - NAME_MIN - others), cx);
            }))
            .child(name)
            .children(fixed)
    }

    /// Reads the facts of rows `positions` not read yet, on a worker.
    fn request_facts(&mut self, positions: Range<usize>, cx: &mut Context<Self>) {
        let generation = self.pane.generation();
        let id = self.pane_id;
        let end = positions.end.min(self.pane.visible.len());
        let start = positions.start.min(end);
        let paths: Vec<PathBuf> = self.pane.visible[start..end]
            .iter()
            .map(|&ix| self.pane.entry(ix).path.clone())
            .collect();
        let cache = &mut self.facts;
        if cache.generation != generation {
            *cache = FactCache {
                generation,
                facts: HashMap::new(),
            };
        }
        let wanted: Vec<PathBuf> = paths
            .into_iter()
            .filter(|p| !cache.facts.contains_key(p))
            .collect();
        if wanted.is_empty() {
            return;
        }
        for path in &wanted {
            cache.facts.insert(path.clone(), None);
        }
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { read_facts(wanted) })
                .await;
            this.update(cx, |this, cx| {
                this.with_pane(id, |this| {
                    if this.facts.generation == generation {
                        this.facts.facts.extend(read);
                    }
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Row `pos`, laid out as `style` says.
    fn list_row(
        &self,
        pos: usize,
        style: &RowStyle,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let ix = self.pane.visible[pos];
        let entry = self.pane.entry(ix);
        let mark = Mark::new(
            self.pane.selected.contains(&ix),
            style.active,
            style.focused && self.pane.lead == Some(ix),
        );
        let muted = t.fg2;
        let facts = self.facts.facts.get(&entry.path).cloned().flatten();
        let date = |time: Option<SystemTime>| time.map(format::date).unwrap_or_default();

        let fixed = style.layout.columns.iter().map(|&(column, w)| {
            let cell = div()
                .flex_none()
                .w(px(w))
                .pr(px(8.))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap();
            let text = match column {
                Column::Tags => {
                    return cell
                        .flex()
                        .items_center()
                        .children(self.tag_dots(&entry.path))
                }
                Column::Modified => date(entry.modified),
                Column::Size => self
                    .measured_size(&entry.path)
                    .map_or_else(|| self.amount(entry, ix), |size| format::size(size.bytes)),
                Column::Kind => entry.kind().to_string(),
                Column::Type => mime_type(&entry.path, entry.is_dir),
                Column::Created => date(facts.as_ref().and_then(|f| f.created)),
                Column::Accessed => date(facts.as_ref().and_then(|f| f.accessed)),
                Column::Permissions => facts
                    .as_ref()
                    .map(|f| permissions(f.mode, entry.is_dir))
                    .unwrap_or_default(),
                Column::Owner => facts.as_ref().map(|f| f.owner.clone()).unwrap_or_default(),
                Column::Path => folder_of(&entry.path),
                Column::Name => String::new(),
            };
            cell.child(text)
        });

        let renaming = self.is_active_pane() && self.renaming() == Some(entry.path.as_path());
        let (name, cut) = if renaming {
            let field = div().flex_1().min_w_0().child(self.rename_field(false, cx));
            (field, false)
        } else {
            let room = style.width
                - ROW_PAD_L
                - ROW_ART_W
                - ART_GAP
                - META_GAP
                - style.layout.meta_w()
                - ROW_PAD_R;
            let (label, cut) = self.item_name(window, entry, room, mark.weight());
            let name = div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .child(label.relative().child(self.switch.name(ix)))
                .when(style.folder_line, |d| {
                    d.flex().flex_col().child(
                        div()
                            .text_size(px(11.))
                            .line_height(px(14.))
                            .text_color(muted)
                            .text_ellipsis()
                            .child(folder_of(&entry.path)),
                    )
                });
            (name, cut)
        };

        let content = div()
            .pl(px(ROW_PAD_L))
            .pr(px(ROW_PAD_R))
            .child(
                self.row_art(entry)
                    .relative()
                    .child(self.switch.art(ix))
                    .children(self.cloud_badge(entry, false))
                    .when(self.switch.active(), |d| d.opacity(0.)),
            )
            .child(
                name.ml(px(ART_GAP))
                    .mr(px(META_GAP))
                    .when(self.switch.active(), |d| d.opacity(0.)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .text_size(px(12.5))
                    .text_color(muted)
                    .children(fixed),
            );
        item_row(("row", ix), mark, style.width, t, content)
            .opacity(self.switch.details())
            .when(cut, |row| row.tooltip(tip(entry.name.clone(), t)))
            .map(|row| self.item_mouse(row, pos, cx))
    }
}

/// How every row in one frame is drawn.
#[derive(Clone)]
struct RowStyle {
    /// The pane is the active one in an active window.
    active: bool,
    /// The file list has keyboard focus.
    focused: bool,
    width: f32,
    /// Items from many folders name their folder under the name when no
    /// Path column shows it.
    folder_line: bool,
    layout: Layout,
}

fn folder_of(path: &Path) -> String {
    path.parent()
        .map(|dir| dir.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn mime_type(path: &Path, is_dir: bool) -> String {
    if is_dir {
        return "inode/directory".into();
    }
    mime_guess::from_path(path).first().map_or_else(
        || "application/octet-stream".into(),
        |m| m.essence_str().to_owned(),
    )
}

/// `mode` as `ls -l` shows it, such as "drwxr-xr-x".
fn permissions(mode: u32, is_dir: bool) -> String {
    let mut out = String::with_capacity(10);
    out.push(if is_dir { 'd' } else { '-' });
    for shift in [6, 3, 0] {
        let bits = (mode >> shift) & 0o7;
        out.push(if bits & 4 != 0 { 'r' } else { '-' });
        out.push(if bits & 2 != 0 { 'w' } else { '-' });
        out.push(if bits & 1 != 0 { 'x' } else { '-' });
    }
    out
}

/// Blocking: the facts of each of `paths`, following links.
fn read_facts(paths: Vec<PathBuf>) -> Vec<(PathBuf, Option<Facts>)> {
    use std::os::unix::fs::MetadataExt;
    let mut owners: HashMap<u32, String> = HashMap::new();
    paths
        .into_iter()
        .map(|path| {
            let meta = std::fs::metadata(&path).or_else(|_| std::fs::symlink_metadata(&path));
            let facts = meta.ok().map(|meta| Facts {
                created: meta.created().ok(),
                accessed: meta.accessed().ok(),
                mode: meta.mode(),
                owner: owners
                    .entry(meta.uid())
                    .or_insert_with(|| user_name(meta.uid()))
                    .clone(),
            });
            (path, facts)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_keeps_its_minimum_as_the_tile_narrows() {
        let layout = ColumnLayout::default();
        let keys = |w: f32| -> Vec<Column> {
            Layout::fit(&layout, w, false)
                .columns
                .iter()
                .map(|&(c, _)| c)
                .collect()
        };
        assert_eq!(keys(900.), [Column::Kind, Column::Size, Column::Modified]);
        assert_eq!(keys(550.), [Column::Kind, Column::Size]);
        assert!(keys(300.).is_empty());
        for w in [300., 450., 600., 900.] {
            let fitted = Layout::fit(&layout, w, false);
            let name =
                row_width(w, fitted.pad) - ROW_PAD_L - META_GAP - ROW_PAD_R - fitted.meta_w();
            assert!(fitted.columns.is_empty() || name >= NAME_MIN, "{w}: {name}");
        }
    }

    #[test]
    fn permissions_read_like_ls() {
        assert_eq!(permissions(0o100644, false), "-rw-r--r--");
        assert_eq!(permissions(0o40755, true), "drwxr-xr-x");
        assert_eq!(user_name(0), "root");
    }
}
