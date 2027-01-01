//! The Compress form: a name, a format, and where the archive goes.

use std::path::PathBuf;

use gpui::{div, prelude::*, px, Context, Window};
use lark::archive::{self, Format};

use super::{ArchiveDialog, Browser};
use crate::browse::format;
use crate::ui::text_field::TextField;
use crate::ui::widgets::controls as ui;
use crate::ui::widgets::dialog::{self, text_box, Modal, Sheet, TextBox};

pub(super) struct Compress {
    sources: Vec<PathBuf>,
    /// The folder the archive goes in: the first item's.
    dir: PathBuf,
    /// Without extension; starts empty until the suggestion arrives.
    pub(super) name: TextField,
    format: Format,
    pub(super) error: Option<String>,
}

impl Compress {
    pub(super) fn new(sources: Vec<PathBuf>) -> Self {
        let dir = sources[0].parent().map(PathBuf::from).unwrap_or_default();
        Compress {
            sources,
            dir,
            name: TextField::default(),
            format: Format::Zip,
            error: None,
        }
    }

    /// The archive path for the typed name, or why it can't be used.
    fn destination(&self) -> Result<PathBuf, String> {
        let typed = self.name.text().trim();
        // Accept a name typed with this format's extension.
        let name = match Format::of(typed.as_ref()) {
            Some(f) if f == self.format => archive::stem(typed),
            _ => typed,
        };
        if name.is_empty() {
            return Err("Enter a name for the archive.".into());
        }
        if name.contains(['/', '\\', '\0']) || name == "." || name == ".." {
            return Err("Names can't contain / or \\.".into());
        }
        Ok(self.dir.join(format!("{name}.{}", self.format.extension())))
    }
}

impl Browser {
    pub(super) fn submit_compress(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.compress_form() else {
            return;
        };
        let dest = match c.destination() {
            Ok(dest) => dest,
            Err(error) => {
                c.error = Some(error);
                return cx.notify();
            }
        };
        let (sources, format, folder) = (c.sources.clone(), c.format, c.dir.clone());
        let name = format::file_name(&dest);
        self.start_archive_job(
            format!("Compressing to {name}"),
            move |progress| archive::compress(&sources, &dest, format, progress).map(|()| dest),
            move |this, dest, cx| {
                this.show_notice(format!("Compressed to {name}"), false, cx);
                this.refresh_after(&[folder], vec![dest], cx);
            },
            cx,
        );
    }

    fn set_compress_format(&mut self, format: Format, cx: &mut Context<Self>) {
        if let Some(c) = self.compress_form() {
            c.format = format;
            c.error = None;
            cx.notify();
        }
    }

    pub(super) fn compress_sheet(
        &self,
        c: &Compress,
        modal: &Modal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Sheet {
        let t = &self.theme;
        let look = TextBox {
            placeholder: "Archive",
            invalid: c.error.is_some(),
            ..TextBox::default()
        };
        let name = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(text_box::<ArchiveDialog>(0, &c.name, look, modal, window, cx, t).flex_1())
            .child(
                div()
                    .flex_none()
                    .text_color(t.fg2)
                    .child(format!(".{}", c.format.extension())),
            );
        let formats = ui::segments(
            "archive-format",
            Format::ALL.map(|format| (format, format.label())),
            c.format,
            cx.listener(|this, format: &Format, _, cx| this.set_compress_format(*format, cx)),
            t,
        );
        let items = match c.sources.len() {
            1 => format::file_name(&c.sources[0]),
            n => format!("{n} items"),
        };
        let named = !c.name.text().trim().is_empty();
        let sheet = Sheet::new(dialog::title(format!("Compress {items}"), t))
            .row(ui::row("Name", name, t))
            .rows(c.error.clone().map(|e| ui::under(ui::failure(e, t))))
            .row(ui::row("Format", div().flex().child(formats), t));
        sheet
            .status(format!("Saves in {}", format::file_name(&c.dir)), false, t)
            .buttons([
                ui::button("archive-cancel", "Cancel", false, true, t)
                    .on_click(cx.listener(|this, _, _, cx| this.close_archive(cx))),
                ui::button("archive-compress", "Compress", true, named, t)
                    .why("Enter a name for the archive", t)
                    .when(named, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| this.submit_compress(cx)))
                    }),
            ])
    }
}
