//! An archive's contents, browsed one folder at a time. Nothing is
//! extracted until Extract; entries Lark would refuse are named up front.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    div, img, prelude::*, px, uniform_list, Context, FontWeight, KeyDownEvent, Pixels,
    ScrollStrategy, UniformListScrollHandle, Window,
};
use lark::archive::{self, Item, Kind, Progress};

use super::{Browser, Stage};
use crate::assets;
use crate::browse::format;
use crate::browse::kind::file_type;
use crate::ui::theme;
use crate::ui::widgets::controls as ui;
use crate::ui::widgets::dialog::{self, Sheet};
use crate::ui::widgets::{body_text, fit_name, text_width, tip, Mark};

const ROW_H: f32 = 30.;
const ROW_MX: f32 = 4.;
const ROW_PX: f32 = 8.;
const ROW_GAP: f32 = 8.;
const ROW_ART: f32 = 18.;

pub(super) struct Contents {
    pub(super) archive: PathBuf,
    /// Stops the listing when the dialog closes.
    pub(super) reading: Arc<Progress>,
    listing: Listing,
    /// The folder shown, "" for the top.
    folder: String,
    rows: Vec<Item>,
    lead: Option<usize>,
    scroll: UniformListScrollHandle,
    pub(super) error: Option<String>,
}

enum Listing {
    Loading,
    Failed(String),
    Ready {
        items: Vec<Item>,
        /// Why Extract would be refused.
        problem: Option<String>,
        total: u64,
    },
}

impl Drop for Contents {
    fn drop(&mut self) {
        self.reading.cancel();
    }
}

impl Contents {
    pub(super) fn new(archive: PathBuf) -> Self {
        Contents {
            archive,
            reading: Arc::default(),
            listing: Listing::Loading,
            folder: String::new(),
            rows: Vec::new(),
            lead: None,
            scroll: UniformListScrollHandle::new(),
            error: None,
        }
    }

    pub(super) fn loaded(&mut self, result: Result<Vec<Item>, String>) {
        self.listing = match result {
            Ok(items) => Listing::Ready {
                problem: archive::problem(&items),
                total: items.iter().map(|i| i.size).sum(),
                items,
            },
            Err(error) => Listing::Failed(error),
        };
        self.show("");
    }

    /// Shows `folder`, selecting the row at `pick` when it's there.
    fn show(&mut self, folder: &str) {
        let Listing::Ready { items, .. } = &self.listing else {
            return;
        };
        let from = std::mem::replace(&mut self.folder, folder.to_string());
        self.rows = archive::children(items, folder);
        let back = self.rows.iter().position(|row| row.path == from);
        self.lead = back.or((!self.rows.is_empty()).then_some(0));
        self.reveal();
    }

    fn up(&mut self) {
        if !self.folder.is_empty() {
            let parent = self
                .folder
                .rsplit_once('/')
                .map_or_else(String::new, |(parent, _)| parent.to_owned());
            self.show(&parent);
        }
    }

    /// Opens the folder at `row`.
    fn open(&mut self, row: usize) {
        if let Some(item) = self.rows.get(row).filter(|i| i.kind == Kind::Folder) {
            let path = item.path.clone();
            self.show(&path);
        }
    }

    /// Opens the highlighted folder.
    pub(super) fn open_lead(&mut self) {
        if let Some(lead) = self.lead {
            self.open(lead);
        }
    }

    fn step(&mut self, by: isize) {
        let last = self.rows.len().saturating_sub(1) as isize;
        if !self.rows.is_empty() {
            let at = self.lead.map_or(0, |lead| lead as isize + by);
            self.lead = Some(at.clamp(0, last) as usize);
            self.reveal();
        }
    }

    fn reveal(&self) {
        if let Some(lead) = self.lead {
            self.scroll.scroll_to_item(lead, ScrollStrategy::Center);
        }
    }

    fn can_extract(&self) -> bool {
        matches!(self.listing, Listing::Ready { problem: None, .. })
    }
}

impl Browser {
    fn contents(&mut self) -> Option<&mut Contents> {
        match &mut self.archive.as_mut()?.stage {
            Stage::Contents(c) => Some(c),
            _ => None,
        }
    }

    /// Keys that browse the archive. Returns whether `event` was one.
    pub(super) fn contents_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(c) = self.contents() else {
            return false;
        };
        let key = &event.keystroke;
        match key.key.as_str() {
            "up" if key.modifiers.alt => c.up(),
            "up" => c.step(-1),
            "down" => c.step(1),
            "home" => c.step(isize::MIN / 2),
            "end" => c.step(isize::MAX / 2),
            "pageup" => c.step(-10),
            "pagedown" => c.step(10),
            "right" => c.open_lead(),
            "backspace" | "left" => c.up(),
            "e" if key.modifiers.control && c.can_extract() => self.extract_archive(window, cx),
            _ => return false,
        }
        cx.notify();
        true
    }

    pub(super) fn contents_sheet(
        &self,
        c: &Contents,
        viewport_h: Pixels,
        cx: &mut Context<Self>,
    ) -> Sheet {
        let t = &self.theme;
        let list_h = (f32::from(viewport_h) - 260.).clamp(120., 380.);
        let mut crumbs = vec![format::file_name(&c.archive)];
        crumbs.extend(
            c.folder
                .split('/')
                .filter(|p| !p.is_empty())
                .map(String::from),
        );
        let nested = !c.folder.is_empty();
        let path_bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .ml(px(-8.))
            .text_size(px(13.))
            .text_color(t.fg2)
            .child(
                ui::glyph_button("archive-up", "up", nested, t)
                    .why("This is the top of the archive", t)
                    .when(nested, |d| {
                        d.tooltip(tip("Parent folder", t)).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Some(c) = this.contents() {
                                    c.up();
                                    cx.notify();
                                }
                            },
                        ))
                    }),
            )
            .child(div().min_w_0().truncate().child(body_text(
                "archive-path",
                crumbs.join(" / "),
                t,
            )));

        let body = match &c.listing {
            Listing::Loading => message("Reading the archive…", t.fg2, t),
            Listing::Failed(error) => message(error, t.error, t),
            Listing::Ready { .. } if c.rows.is_empty() => {
                message("This folder is empty.", t.fg2, t)
            }
            Listing::Ready { .. } => {
                let rows = uniform_list(
                    "archive-rows",
                    c.rows.len(),
                    cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
                        range
                            .filter_map(|ix| this.contents_row(ix, window, cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .size_full()
                .py(px(4.));
                crate::ui::scroll::list(rows, Some(&c.scroll), t.fg).into_any_element()
            }
        };
        let list = ui::well(list_h, t).child(body);

        let (status, status_error) = match (&c.error, &c.listing) {
            (Some(error), _) => (error.clone(), true),
            (
                None,
                Listing::Ready {
                    problem: Some(problem),
                    ..
                },
            ) => (problem.clone(), true),
            (None, Listing::Ready { items, total, .. }) => {
                let files = items.iter().filter(|i| i.kind == Kind::File).count();
                let files = format::items(files).replace("item", "file");
                (format!("{files}, {}", format::size(*total)), false)
            }
            (None, _) => (String::new(), false),
        };
        let can_extract = c.can_extract();
        let mut sheet = Sheet::new(dialog::title(format::file_name(&c.archive), t))
            .row(path_bar)
            .row(list);
        if !status.is_empty() {
            sheet = sheet.status(status, status_error, t);
        }
        sheet.buttons([
            ui::button("archive-close", "Close", false, true, t)
                .on_click(cx.listener(|this, _, _, cx| this.close_archive(cx))),
            ui::button("archive-extract", "Extract", true, can_extract, t)
                .why("This archive can't be extracted", t)
                .when(can_extract, |d| {
                    d.on_click(cx.listener(|this, _, window, cx| this.extract_archive(window, cx)))
                }),
        ])
    }

    /// One entry: its icon, name and size. Click selects; double-click opens
    /// a folder.
    fn contents_row(
        &mut self,
        ix: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let t = &self.theme;
        let c = match self.archive.as_ref().map(|d| &d.stage) {
            Some(Stage::Contents(c)) => c,
            _ => return None,
        };
        let item = c.rows.get(ix)?;
        let mark = Mark::new(c.lead == Some(ix), true, false);
        let art_px = theme::art_px(ROW_ART);
        let art = match item.kind {
            Kind::Folder => assets::folder_art(None, art_px),
            _ => assets::file_art(&file_type(item.name()), art_px),
        };
        let pencil = if mark == Mark::Selected {
            t.selected_fg2()
        } else {
            t.fg2
        };
        let unsafe_entry = item.escapes || matches!(item.kind, Kind::Link | Kind::Other);
        let detail = match item.kind {
            Kind::File => format::size(item.size),
            Kind::Folder => String::new(),
            Kind::Link => "Link".into(),
            Kind::Other => "Special file".into(),
        };
        // Cut to the list's last painted width, less the row's margin,
        // padding, icon, gaps and size, at the weight it is drawn at.
        let list_w = f32::from(c.scroll.0.borrow().base_handle.bounds().size.width);
        let detail_w = f32::from(text_width(window, &detail, 12., FontWeight::NORMAL));
        let room = list_w - 2. * (ROW_MX + ROW_PX) - ROW_ART - 2. * ROW_GAP - detail_w;
        let name = if list_w > 0. {
            fit_name(
                window,
                item.name(),
                item.kind == Kind::Folder,
                room,
                mark.weight(),
            )
        } else {
            item.name().to_string().into()
        };
        Some(
            div()
                .id(("archive-row", ix))
                .w_full()
                .flex()
                .items_center()
                .gap(px(ROW_GAP))
                .h(px(ROW_H))
                .mx(px(ROW_MX))
                .px(px(ROW_PX))
                .rounded(px(5.))
                .text_size(px(13.5))
                .text_color(t.fg)
                .font_weight(mark.weight())
                .map(|d| match mark.fill(t) {
                    Some(fill) => d.bg(fill),
                    None => d.hover(|d| d.bg(t.hover)),
                })
                .child(img(art).size(px(ROW_ART)).flex_none())
                .child(div().flex_1().min_w_0().overflow_hidden().child(name))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(12.))
                        .font_weight(gpui::FontWeight::NORMAL)
                        .text_color(if unsafe_entry { t.error } else { pencil })
                        .child(detail),
                )
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                    if let Some(c) = this.contents() {
                        c.lead = Some(ix);
                        if event.click_count() == 2 {
                            c.open(ix);
                        }
                        cx.notify();
                    }
                }))
                .into_any_element(),
        )
    }
}

fn message(text: &str, color: gpui::Hsla, t: &theme::Theme) -> gpui::AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .px(px(20.))
        .text_size(px(13.))
        .text_color(color)
        .child(body_text("archive-message", text.to_string(), t))
        .into_any_element()
}
