//! The Compress form: a name, a format, and where the archive goes.

use std::path::PathBuf;

use gpui::{
    div, prelude::*, px, ClipboardItem, Context, KeyDownEvent, MouseButton, MouseDownEvent,
};
use lark::archive::{self, Format};

use super::{file_name, Browser, Parts};
use crate::ui::text_field::{FieldKey, TextField};
use crate::ui::widgets::controls as ui;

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
    fn submit_compress(&mut self, cx: &mut Context<Self>) {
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
        let name = file_name(&dest);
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

    pub(super) fn compress_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(c) = self.compress_form() else {
            return;
        };
        if event.keystroke.key == "tab" {
            // Tab steps through the formats; the name is the only field.
            let step = if event.keystroke.modifiers.shift {
                2
            } else {
                1
            };
            let at = Format::ALL.iter().position(|&f| f == c.format).unwrap_or(0);
            let next = Format::ALL[(at + step) % Format::ALL.len()];
            return self.set_compress_format(next, cx);
        }
        let before = c.name.text().to_string();
        let paste = || cx.read_from_clipboard().and_then(|item| item.text());
        let result = c.name.key(&event.keystroke, paste);
        if c.name.text() != before {
            c.error = None;
        }
        match result {
            FieldKey::Changed => cx.notify(),
            FieldKey::Copied(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                cx.notify();
            }
            FieldKey::Submit => self.submit_compress(cx),
            FieldKey::Cancel => self.close_archive(cx),
            FieldKey::Ignored => {}
        }
    }

    pub(super) fn compress_parts(
        &self,
        c: &Compress,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> Parts {
        let t = &self.theme;
        let field = ui::input("archive-name", focused, false, t)
            .flex_1()
            .child(c.name.render(t, focused, "Archive", cx, |this: &mut Self| {
                this.compress_form().map(|c| &mut c.name)
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let Some(dialog) = this.archive.as_ref() else {
                        return;
                    };
                    let focus = dialog.modal.focus.clone();
                    if let Some(c) = this.compress_form() {
                        let (x, shift) = (event.position.x, event.modifiers.shift);
                        c.name.mouse_down(x, event.click_count, shift);
                    }
                    window.focus(&focus);
                    cx.notify();
                }),
            );
        let name_row = div().flex().items_center().gap(px(8.)).child(field).child(
            div()
                .flex_none()
                .text_color(t.fg2)
                .child(format!(".{}", c.format.extension())),
        );
        let formats = ui::segments(t).children(Format::ALL.map(|format| {
            ui::segment(format.label(), format.label(), c.format == format, t)
                .on_click(cx.listener(move |this, _, _, cx| this.set_compress_format(format, cx)))
        }));
        let body = div()
            .flex()
            .flex_col()
            .child(ui::field_label("Name", t))
            .child(name_row)
            .child(ui::field_label("Format", t).pt(px(16.)))
            .child(div().flex().child(formats));

        let items = match c.sources.len() {
            1 => file_name(&c.sources[0]),
            n => format!("{n} items"),
        };
        let can_submit = !c.name.text().trim().is_empty();
        Parts {
            title: format!("Compress {items}"),
            body: vec![body.into_any_element()],
            status: c
                .error
                .clone()
                .unwrap_or_else(|| format!("Saves in {}", file_name(&c.dir)))
                .into(),
            status_error: c.error.is_some(),
            buttons: vec![
                ui::button("archive-cancel", "Cancel", false, true, t)
                    .on_click(cx.listener(|this, _, _, cx| this.close_archive(cx)))
                    .into_any_element(),
                ui::button("archive-compress", "Compress", true, can_submit, t)
                    .when(can_submit, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| this.submit_compress(cx)))
                    })
                    .into_any_element(),
            ],
        }
    }
}
