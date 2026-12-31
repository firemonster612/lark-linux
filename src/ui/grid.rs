//! Icons view: a virtualized grid. Each list item is one row of cells.
//!
//! Cells fill the width as in `designs/CANOPY-SPEC.md` §6. The icon size preference
//! scales the spec's sizes, which are given at the default 72 px icon size.
//! Each cell holds its artwork, its name and a muted second line with the
//! file's size or the folder's item count. A selected item gets an ink
//! outline around its artwork and an inverted chip behind its name.

use std::ops::Range;
use std::path::Path;

use gpui::{div, prelude::*, px, uniform_list, AnyElement, Context, Div, Window};

use crate::browse::format;
use crate::browse::listing::Entry;

use super::browser::Browser;
use super::widgets::{tip, Mark, FACT_SIZE};

/// The icon size at which the spec's sizes apply as they are.
const BASE_ICON: f32 = 72.;
/// Space above the first row.
const MARGIN: f32 = 6.;
/// Gaps between cells.
const GAP_X: f32 = 4.;
const GAP_Y: f32 = 6.;
/// Room in a cell below its artwork, and around the artwork.
const BELOW_ART: f32 = 66.;
/// The selection outline: its gap from the artwork and its width.
const RING_GAP: f32 = 4.;
const RING_W: f32 = 2.;
/// Corner radius of the box the outline follows.
const THUMB_R: f32 = 3.;

/// Cell geometry for the pane's width and the icon size preference.
#[derive(Clone, Copy)]
struct GridLayout {
    cols: usize,
    pad: f32,
    /// Column and row pitch.
    pitch_x: f32,
    pitch_y: f32,
    scale: f32,
}

impl GridLayout {
    fn cell_w(&self) -> f32 {
        self.pitch_x - GAP_X
    }

    fn cell_h(&self) -> f32 {
        self.pitch_y - GAP_Y
    }

    /// The box an entry's artwork fits in: wider for pictures, a little
    /// shorter for folders and shorter again for other files.
    fn art_bounds(&self, picture: bool, is_dir: bool) -> (f32, f32) {
        let tall = match (picture, is_dir) {
            (true, _) => 104.,
            (false, true) => 100.,
            (false, false) => 92.,
        };
        let w = (170. * self.scale).min(self.pitch_x - 30.);
        let h = (tall * self.scale).min(self.pitch_y - BELOW_ART);
        (w, h)
    }
}

impl Browser {
    pub(super) fn grid_columns(&self) -> usize {
        self.grid_layout().cols
    }

    pub(super) fn grid_row_height(&self) -> f32 {
        self.grid_layout().pitch_y
    }

    fn grid_layout(&self) -> GridLayout {
        let w = f32::from(self.content_width);
        let scale = f32::from(self.saved.settings.icon_size) / BASE_ICON;
        let pad = if w > 720. { 19. } else { 10. };
        let min_pitch = if w > 800. { 184. } else { 161. } * scale;
        let cols = (((w - 2. * pad) / min_pitch).floor() as usize).max(1);
        GridLayout {
            cols,
            pad,
            pitch_x: ((w - 2. * pad - 8.) / cols as f32).max(min_pitch),
            pitch_y: (104. * scale).round() + BELOW_ART,
            scale,
        }
    }

    pub(super) fn render_grid(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let layout = self.grid_layout();
        let cols = layout.cols;
        let rows = self.pane.visible.len().div_ceil(cols);
        let active = window.is_window_active() && self.is_active_pane();
        let focused = self.files_focus.is_focused(window);
        let id = self.pane_id;

        let grid = uniform_list(
            "icons",
            rows,
            cx.processor(move |this, range: Range<usize>, window, cx| {
                this.with_pane(id, |this| {
                    this.request_thumbs(range.start * cols..range.end * cols, cx);
                    range
                        .map(|row| this.grid_row(row, &layout, active, focused, window, cx))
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
        layout: &GridLayout,
        active: bool,
        focused: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let end = ((row + 1) * layout.cols).min(self.pane.visible.len());
        div()
            .flex()
            .gap(px(GAP_X))
            .pl(px(layout.pad + GAP_X / 2.))
            .h(px(layout.pitch_y))
            .children(
                (row * layout.cols..end)
                    .map(|pos| self.grid_cell(pos, layout, active, focused, window, cx)),
            )
    }

    fn grid_cell(
        &self,
        pos: usize,
        layout: &GridLayout,
        active: bool,
        focused: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        let ix = self.pane.visible[pos];
        let entry = self.pane.entry(ix);
        let mark = Mark::new(
            self.pane.selected.contains(&ix),
            active,
            focused && self.pane.lead == Some(ix),
        );
        let (cell_w, cell_h) = (layout.cell_w(), layout.cell_h());

        let picture = self.thumbs.get(&entry.path, entry.modified).is_some();
        let (max_w, max_h) = layout.art_bounds(picture, entry.is_dir);
        let (art, art_w, art_h) = self.item_art(entry, max_w, max_h);
        // The outline sits RING_GAP outside the artwork. Unmarked, a hover
        // draws it one pixel wide in the rule color.
        let (ring_w, ring) = match (mark.ink(t), mark) {
            (Some(ink), _) => (RING_W, Some(ink)),
            (None, Mark::Focus) => (RING_W, Some(t.accent)),
            _ => (1., None),
        };
        let out = RING_GAP + ring_w;
        let line = t.line;
        let thumb = div()
            .absolute()
            .left(px(((cell_w - art_w) / 2.).round()))
            .top(px(((cell_h - 48. - art_h) / 2. + 2.).round()))
            .w(px(art_w))
            .h(px(art_h))
            .child(self.switch.art(ix))
            .child(art)
            .children(self.cloud_badge(entry, true))
            .child(
                div()
                    .absolute()
                    .top(px(-out))
                    .bottom(px(-out))
                    .left(px(-out))
                    .right(px(-out))
                    .rounded(px(THUMB_R + out))
                    .border(px(ring_w))
                    .map(|d| match ring {
                        Some(color) => d.border_color(color),
                        None => d
                            .border_color(gpui::transparent_black())
                            .group_hover("item", move |s| s.border_color(line)),
                    }),
            );

        let name_w = cell_w - 8.;
        let (name, cut) = if self.is_renaming(&entry.path) {
            let field = div().w_full().child(self.rename_field(true, cx));
            (field.into_any_element(), false)
        } else {
            let (label, cut) = self.item_name(window, entry, name_w - 12., mark.weight());
            let chip = label
                .relative()
                .child(self.switch.name(ix))
                .max_w_full()
                .px(px(6.))
                .rounded(px(4.))
                .when_some(mark.fill(t), |d, fill| d.bg(fill));
            (chip.into_any_element(), cut)
        };

        div()
            .id(("cell", ix))
            .group("item")
            .relative()
            .flex_none()
            .w(px(cell_w))
            .h(px(cell_h))
            .when(self.is_cut(&entry.path), |cell| cell.opacity(0.45))
            .when(cut, |cell| cell.tooltip(tip(entry.name.clone(), t)))
            .map(|cell| self.item_mouse(cell, pos, cx))
            .child(thumb.when(self.switch.active(), |d| d.opacity(0.)))
            .child(
                div()
                    .absolute()
                    .left(px(4.))
                    .when(self.switch.active(), |d| d.opacity(0.))
                    .top(px(cell_h - 42.))
                    .w(px(name_w))
                    .flex()
                    .justify_center()
                    .child(name),
            )
            .child(
                div()
                    .absolute()
                    .left(px(10.))
                    .opacity(self.switch.details())
                    .top(px(cell_h - 21.))
                    .w(px(cell_w - 20.))
                    .text_center()
                    .text_size(px(FACT_SIZE))
                    .line_height(px(16.))
                    .text_color(t.fg2)
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(self.amount(entry, ix)),
            )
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

    fn is_cut(&self, path: &Path) -> bool {
        self.ops
            .clip
            .as_ref()
            .is_some_and(|clip| clip.cut && clip.paths.iter().any(|p| p == path))
    }
}
