//! The Space preview for things with contents: a folder, an archive or a
//! CSV/TSV file, shown as a read-only, sortable table. Clicking a folder row
//! opens it and Up goes back, never above the previewed item. Loading runs on
//! a worker, and leaving a place drops its load.

mod table;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, uniform_list, AnyElement, Context, Pixels, SharedString, Task,
    UniformListScrollHandle, Window,
};
use lark::archive::Progress;

use self::table::{Items, Mark, Place, Table, MAX_ROWS};
use crate::browse::format;
use crate::browse::view::ListingOptions;
use crate::ui::theme::{self, Theme};
use crate::ui::widgets::icon_button::icon_button;
use crate::ui::widgets::{body_text, line_icon, tip};

use super::viewer_bar::{bar, FRAME_R};

const ROW_H: Pixels = px(28.);
const HEAD_H: Pixels = px(32.);
const CELL_PAD: f32 = 12.;
/// More room before the first column and after the last.
const EDGE: f32 = 4.;
const ICON: f32 = 16.;

enum State {
    Loading,
    Failed(String),
    Ready(Table),
}

pub(super) struct Collection {
    path: PathBuf,
    listing: ListingOptions,
    pub(super) theme: Theme,
    place: Place,
    /// The archive's listing, read once.
    items: Option<Items>,
    /// Stops reading an archive when the preview moves on.
    reading: Arc<Progress>,
    state: State,
    load: Task<()>,
    scroll: UniformListScrollHandle,
}

impl Drop for Collection {
    fn drop(&mut self) {
        self.reading.cancel();
    }
}

impl Collection {
    /// Archive, CSV and TSV files. Folders use this viewer too.
    pub(super) fn supports(path: &Path) -> bool {
        lark::archive::Format::of(path).is_some()
            || path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                ["csv", "tsv", "tab"]
                    .iter()
                    .any(|x| e.eq_ignore_ascii_case(x))
            })
    }

    pub(super) fn new(
        path: PathBuf,
        is_dir: bool,
        listing: ListingOptions,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let place = Place::root(&path, is_dir);
        let mut this = Collection {
            path,
            listing,
            theme,
            place: place.clone(),
            items: None,
            reading: Arc::default(),
            state: State::Loading,
            load: Task::ready(()),
            scroll: UniformListScrollHandle::new(),
        };
        this.go(place, cx);
        this
    }

    fn go(&mut self, place: Place, cx: &mut Context<Self>) {
        self.place = place.clone();
        self.state = State::Loading;
        let (path, items, listing) = (self.path.clone(), self.items.clone(), self.listing);
        let reading = self.reading.clone();
        self.load = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { table::load(&path, &place, items, listing, &reading) })
                .await;
            this.update(cx, |this, cx| {
                this.state = match result {
                    Ok((table, items)) => {
                        this.items = this.items.take().or(items);
                        State::Ready(table)
                    }
                    Err(message) => State::Failed(message),
                };
                this.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
                cx.notify();
            })
            .ok();
        });
        cx.notify();
    }

    fn sort(&mut self, column: usize, cx: &mut Context<Self>) {
        if let State::Ready(table) = &mut self.state {
            table.sort_by(column);
            cx.notify();
        }
    }

    fn open(&mut self, row: usize, cx: &mut Context<Self>) {
        if let State::Ready(table) = &self.state {
            if let Some(Mark::Folder(place)) = table.rows.get(row).map(|r| r.mark.clone()) {
                self.go(place, cx);
            }
        }
    }

    /// Up, where this is, and how much it holds. A table is only itself, and
    /// the window names it already.
    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let up = self.place.up(&self.path);
        let count = match &self.state {
            State::Ready(table) if table.truncated => format!("First {}", format::items(MAX_ROWS)),
            State::Ready(table) => format::items(table.rows.len()),
            _ => String::new(),
        };
        let place = (self.place != Place::Table).then(|| {
            let back = icon_button("collection-up", "up", up.is_some(), t)
                .tooltip(tip("Up", t))
                .when_some(up, |b, up| {
                    b.on_click(cx.listener(move |this, _, _, cx| this.go(up.clone(), cx)))
                });
            let label = body_text("location", self.place.label(&self.path), t);
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(4.))
                .child(back)
                .child(div().min_w_0().truncate().text_color(t.fg).child(label))
        });
        bar(t).pr(px(CELL_PAD + EDGE)).children(place).child(
            div()
                .flex_none()
                .when(self.place == Place::Table, |d| {
                    d.pl(px(CELL_PAD + EDGE - 5.))
                })
                .child(body_text("count", count, t)),
        )
    }

    fn header(&self, table: &Table, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let listing = table.listing.is_some();
        div()
            .flex()
            .flex_none()
            .w_full()
            .h(HEAD_H)
            .px(px(EDGE))
            .border_b_1()
            .border_color(t.line)
            .text_size(px(12.))
            .text_color(t.fg2)
            .children(table.columns.iter().enumerate().map(|(i, column)| {
                let arrow = match table.sort {
                    Some((c, false)) if c == i => Some("sort-up"),
                    Some((c, true)) if c == i => Some("sort-down"),
                    _ => None,
                };
                cell(i == 0 && listing, column.width)
                    .id(("collection-head", i))
                    .gap(px(4.))
                    .cursor_pointer()
                    .hover(|d| d.text_color(t.fg))
                    .child(div().min_w_0().truncate().child(column.title.clone()))
                    .when_some(arrow, |d, a| d.child(line_icon(a, 12., t.fg2)))
                    .on_click(cx.listener(move |this, _, _, cx| this.sort(i, cx)))
            }))
    }

    fn rows(&self, table: &Table, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let list = uniform_list(
            "collection-rows",
            table.rows.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                let State::Ready(table) = &this.state else {
                    return Vec::new();
                };
                let t = &this.theme;
                let marks = table.listing.is_some();
                range
                    .filter_map(|i| Some((i, table.rows.get(i)?)))
                    .map(|(i, row)| {
                        let folder = matches!(row.mark, Mark::Folder(_));
                        div()
                            .id(i)
                            .flex()
                            .w_full()
                            .h(ROW_H)
                            .px(px(EDGE))
                            .border_b_1()
                            .border_color(t.line.opacity(0.5))
                            .when(folder, |d| {
                                d.cursor_pointer()
                                    .hover(|d| d.bg(t.hover))
                                    .active(|d| d.bg(t.line))
                                    .on_click(cx.listener(move |this, _, _, cx| this.open(i, cx)))
                            })
                            .children(row.cells.iter().enumerate().map(|(c, text)| {
                                let column = &table.columns[c];
                                cell(c == 0 && marks, column.width)
                                    .when(c == 0 && marks, |d| {
                                        d.child(if folder {
                                            line_icon("folder", ICON, t.accent).into_any_element()
                                        } else {
                                            div().w(px(ICON)).flex_none().into_any_element()
                                        })
                                    })
                                    .when(c > 0 && marks, |d| d.text_color(t.fg2))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .child(SharedString::from(text.clone())),
                                    )
                            }))
                            .into_any_element()
                    })
                    .collect()
            }),
        )
        .flex_1();
        crate::ui::scroll::list(list, Some(&self.scroll), t.fg).into_any_element()
    }
}

/// One cell. A listing's names `grow` to fill the row. A table's columns keep
/// to their text, so its cells stay near each other.
fn cell(grow: bool, width: f32) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(CELL_PAD))
        .min_w(px(width))
        .w(px(width))
        .map(|d| if grow { d.flex_1() } else { d.flex_none() })
        .overflow_hidden()
}

impl Render for Collection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.clone();
        let message = |text: SharedString, color| {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(color)
                .child(body_text("collection-message", text, &t))
                .into_any_element()
        };
        let body = match &self.state {
            State::Loading => message("Loading…".into(), t.fg2),
            State::Failed(text) => message(text.clone().into(), t.error),
            State::Ready(table) if table.rows.is_empty() => message("Empty".into(), t.fg2),
            State::Ready(table) => {
                let inner = div().id("collection-table").flex_1().min_h_0().child(
                    div()
                        .flex()
                        .flex_col()
                        .h_full()
                        .min_w_full()
                        .w(px(table.width() + 2. * EDGE))
                        .child(self.header(table, cx))
                        .child(self.rows(table, cx)),
                );
                crate::ui::scroll::horizontal(inner, None, t.fg).into_any_element()
            }
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(FRAME_R))
            .bg(t.window_bg)
            .text_color(t.fg)
            .font_family(theme::FONT)
            .text_size(theme::TEXT)
            .child(body)
            .child(self.toolbar(cx))
    }
}
