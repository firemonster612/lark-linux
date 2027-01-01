//! Icons view: a virtualized grid. Each list item is one row of cells.
//!
//! Cells fill the width as in `designs/CANOPY-SPEC.md` §6. The icon size preference
//! scales the artwork and the least cell width, which are given at the default
//! 72 px icon size. Each cell holds its artwork, its name and a muted second
//! line with the file's size or the folder's item count. The cell itself is
//! the plate that tints when the item is selected, so a large selection reads
//! as even tiles.

use std::ops::Range;
use std::path::Path;

use gpui::{div, prelude::*, px, uniform_list, AnyElement, Context, Div, Hsla, Window};

use crate::browse::format;
use crate::browse::listing::Entry;

use super::browser::Browser;
use super::widgets::{lead_ring, strength, tip, Mark, FACT_SIZE, PLATE_R};

/// The icon size at which the spec's sizes apply as they are.
const BASE_ICON: f32 = 72.;
/// Space above the first row and below the last. GPUI's list adds the top one
/// twice.
pub(super) const MARGIN: f32 = 4.;
/// Space beside the cells. The header and List rows keep the same one.
pub(super) const SIDE: f32 = 12.;
/// Between two cells, both ways.
const GAP: f32 = 4.;
/// The narrowest column pitch at the default icon size, and at any.
const MIN_PITCH: f32 = 148.;
const LEAST_PITCH: f32 = 112.;
/// Padding inside a cell, and between the artwork and the name.
pub(super) const PAD: f32 = 8.;
const NAME_H: f32 = 20.;
const FACT_H: f32 = 16.;
/// A cell's name, second line and bottom padding.
pub(super) const CAPTION_H: f32 = NAME_H + FACT_H + PAD;
/// The tallest artwork.
const ART_H: f32 = 88.;
/// Everything in a cell but its artwork.
const AROUND_ART: f32 = 2. * PAD + CAPTION_H;
/// The box around a name being typed stands this far out of the name's line.
const RENAME_OUT: f32 = (super::editing::RENAME_H - NAME_H) / 2.;

/// Cell geometry for the pane's width and the icon size preference.
#[derive(Clone, Copy)]
struct GridLayout {
    cols: usize,
    cell_w: f32,
    cell_h: f32,
}

impl GridLayout {
    fn new(width: f32, icon_size: u16) -> Self {
        let scale = f32::from(icon_size) / BASE_ICON;
        let min_pitch = (MIN_PITCH * scale).max(LEAST_PITCH);
        // The gap after the last cell falls outside the grid.
        let room = width - 2. * SIDE + GAP;
        let cols = ((room / min_pitch).floor() as usize).max(1);
        GridLayout {
            cols,
            cell_w: (room / cols as f32).max(min_pitch) - GAP,
            cell_h: (ART_H * scale).round() + AROUND_ART,
        }
    }
}

/// How every cell in one frame is drawn.
#[derive(Clone, Copy)]
struct CellStyle {
    layout: GridLayout,
    /// The pane is the active one in an active window.
    active: bool,
    /// The file list has keyboard focus.
    focused: bool,
    /// The second line on a selected cell.
    selected_fg2: Hsla,
}

/// The box an entry's artwork fits in within its cell. Files stand a little
/// shorter than folders and pictures, as their page fills its icon to the
/// edges. `icon_size` is the preference.
pub(super) fn art_bounds(
    picture: bool,
    is_dir: bool,
    icon_size: u16,
    (cell_w, cell_h): (f32, f32),
) -> (f32, f32) {
    let scale = f32::from(icon_size) / BASE_ICON;
    let tall = if picture || is_dir { ART_H } else { 80. };
    (cell_w - 2. * PAD, (tall * scale).min(cell_h - AROUND_ART))
}

impl Browser {
    pub(super) fn grid_columns(&self) -> usize {
        self.grid_layout().cols
    }

    pub(super) fn grid_row_height(&self) -> f32 {
        self.grid_layout().cell_h + GAP
    }

    fn grid_layout(&self) -> GridLayout {
        GridLayout::new(self.content_width.into(), self.saved.settings.icon_size)
    }

    pub(super) fn render_grid(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let style = CellStyle {
            layout: self.grid_layout(),
            active: window.is_window_active() && self.is_active_pane(),
            focused: self.files_focus.is_focused(window),
            selected_fg2: self.theme.selected_fg2(),
        };
        let cols = style.layout.cols;
        let rows = self.pane.visible.len().div_ceil(cols);
        let id = self.pane_id;

        let grid = uniform_list(
            "icons",
            rows,
            cx.processor(move |this, range: Range<usize>, window, cx| {
                this.with_pane(id, |this| {
                    this.request_thumbs(range.start * cols..range.end * cols, cx);
                    range
                        .map(|row| this.grid_row(row, &style, window, cx))
                        .collect()
                })
                .unwrap_or_default()
            }),
        )
        .size_full()
        .pt(px(MARGIN))
        .pb(px(MARGIN));
        super::scroll::list(grid, Some(&self.list_scroll), self.theme.fg).into_any_element()
    }

    fn grid_row(
        &self,
        row: usize,
        style: &CellStyle,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let GridLayout { cols, cell_h, .. } = style.layout;
        let end = ((row + 1) * cols).min(self.pane.visible.len());
        div()
            .flex()
            .gap(px(GAP))
            .pl(px(SIDE))
            .h(px(cell_h + GAP))
            .children((row * cols..end).map(|pos| self.grid_cell(pos, style, window, cx)))
    }

    fn grid_cell(
        &self,
        pos: usize,
        style: &CellStyle,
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
        let plate = mark.fill(t);
        let GridLayout { cell_w, cell_h, .. } = style.layout;

        let picture = self.thumbs.get(&entry.path, entry.modified).is_some();
        let icon_size = self.saved.settings.icon_size;
        let (max_w, max_h) = art_bounds(picture, entry.is_dir, icon_size, (cell_w, cell_h));
        let (art, art_w, art_h) = self.item_art(entry, max_w, max_h);
        // While the view switches, the layer above draws the art and names.
        let strength = strength(self.ops.is_cut(&entry.path));
        let (shown, facts) = if self.switch.active() {
            (0., self.switch.details())
        } else {
            (strength, strength)
        };
        let thumb = div()
            .absolute()
            .left(px(((cell_w - art_w) / 2.).round()))
            .top(px(PAD + ((cell_h - AROUND_ART - art_h) / 2.).round()))
            .w(px(art_w))
            .h(px(art_h))
            .opacity(shown)
            .child(self.switch.art(ix))
            .child(art)
            .children(self.cloud_badge(entry, true));

        let name_w = cell_w - 2. * PAD;
        let renaming = self.is_renaming(&entry.path);
        let (name, cut) = if renaming {
            (self.rename_field(cx), false)
        } else {
            let (label, cut) = self.item_name(window, entry, name_w, mark.weight());
            let label = label.relative().child(self.switch.name(ix)).max_w_full();
            (label.into_any_element(), cut)
        };
        let hover = t.hover;

        div()
            .id(("cell", ix))
            .relative()
            .flex_none()
            .w(px(cell_w))
            .h(px(cell_h))
            .rounded(px(PLATE_R))
            .map(|cell| match plate {
                Some(fill) => cell.bg(fill.opacity(self.switch.details())),
                None => cell.hover(move |s| s.bg(hover)),
            })
            .when(mark == Mark::Focus, |cell| cell.child(lead_ring(t)))
            .when(cut, |cell| cell.tooltip(tip(entry.name.clone(), t)))
            .map(|cell| self.item_mouse(cell, pos, cx))
            .child(thumb)
            .child(
                div()
                    .absolute()
                    .left(px(PAD))
                    .top(px(cell_h
                        - CAPTION_H
                        - if renaming { RENAME_OUT } else { 0. }))
                    .w(px(name_w))
                    .opacity(shown)
                    .flex()
                    .justify_center()
                    .text_center()
                    .child(name),
            )
            .children((!renaming).then(|| {
                div()
                    .absolute()
                    .left(px(PAD))
                    .top(px(cell_h - PAD - FACT_H))
                    .w(px(name_w))
                    .opacity(facts)
                    .text_center()
                    .text_size(px(FACT_SIZE))
                    .line_height(px(FACT_H))
                    .text_color(if plate.is_some() {
                        style.selected_fg2
                    } else {
                        t.fg2
                    })
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(self.second_line(entry, ix))
            }))
    }

    /// What Icons says under a name.
    pub(super) fn second_line(&self, entry: &Entry, ix: usize) -> String {
        if entry.broken {
            entry.kind().into()
        } else {
            self.amount(entry, ix)
        }
    }

    /// A file's size, or a folder's item count once it is known.
    pub(super) fn amount(&self, entry: &Entry, ix: usize) -> String {
        if entry.is_dir {
            self.pane
                .counts
                .get(ix)
                .copied()
                .flatten()
                .map(|n| format::items(n as usize))
                .unwrap_or_default()
        } else {
            format::size(entry.size)
        }
    }

    fn is_renaming(&self, path: &Path) -> bool {
        self.is_active_pane() && self.renaming() == Some(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_fill_the_width_and_keep_their_least_size() {
        for (width, cols) in [(1036., 6), (896., 5), (480., 3), (408., 2), (100., 1)] {
            let layout = GridLayout::new(width, 72);
            assert_eq!(layout.cols, cols, "{width}");
            assert!(layout.cell_w >= MIN_PITCH - GAP);
            let used = cols as f32 * (layout.cell_w + GAP) - GAP + 2. * SIDE;
            assert!(cols == 1 || (used - width).abs() < 0.01, "{width}: {used}");
        }
        assert_eq!(GridLayout::new(896., 144).cols, 2);
    }
}
