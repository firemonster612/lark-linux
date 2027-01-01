//! Archive dialogs: compress the selection, browse an archive's contents
//! and extract it into a new folder beside it. `lark::archive` does the
//! work on a worker. While a job runs the dialog shows its progress; Cancel
//! stops it and removes what it wrote, Hide lets it finish in the background.

mod compress;
mod contents;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{prelude::*, px, AnyElement, Context, KeyDownEvent, Window};
use lark::archive::{self, Format, Progress};

use crate::browse::format;

use super::browser::Browser;
use super::text_field::TextField;
use super::theme::Theme;
use super::widgets::controls as ui;
use super::widgets::dialog::{self, Dialog, Modal, Sheet};
use compress::Compress;
use contents::Contents;

/// True for archives Lark can browse.
pub(super) fn supported(path: &Path) -> bool {
    Format::of(path).is_some()
}

pub(super) struct ArchiveDialog {
    stage: Stage,
    /// The job this dialog shows, while it runs.
    job: Option<Job>,
    pub(super) modal: Modal,
}

impl Dialog for ArchiveDialog {
    const NAME: &'static str = "Archive";
    const WIDTH: f32 = dialog::FORM;

    fn modal(b: &mut Browser) -> Option<&mut Modal> {
        b.archive.as_mut().map(|d| &mut d.modal)
    }

    fn text(b: &mut Browser, _: usize) -> Option<&mut TextField> {
        b.compress_form().map(|c| &mut c.name)
    }

    fn edited(b: &mut Browser, _: usize, _: &mut Context<Browser>) {
        if let Some(c) = b.compress_form() {
            c.error = None;
        }
    }

    fn submit(b: &mut Browser, _: &mut Window, cx: &mut Context<Browser>) {
        let Some(dialog) = b.archive.as_mut().filter(|d| d.job.is_none()) else {
            return;
        };
        match &mut dialog.stage {
            Stage::Compress(_) => b.submit_compress(cx),
            Stage::Contents(c) => {
                c.open_lead();
                cx.notify();
            }
            Stage::Extract { .. } => b.close_archive(cx),
        }
    }

    /// A running job carries on and reports by notice.
    fn close(b: &mut Browser, _: &mut Window, cx: &mut Context<Browser>) {
        b.close_archive(cx);
    }

    fn key(
        b: &mut Browser,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Browser>,
    ) -> bool {
        match b.archive.as_ref().map(|d| (&d.job, &d.stage)) {
            Some((None, Stage::Contents(_))) => b.contents_key(e, window, cx),
            _ => false,
        }
    }
}

enum Stage {
    Compress(Compress),
    Contents(Contents),
    /// Extraction started from a menu, showing only progress or an error.
    Extract {
        archive: PathBuf,
        error: Option<String>,
    },
}

impl Stage {
    fn set_error(&mut self, message: Option<String>) {
        match self {
            Stage::Compress(c) => c.error = message,
            Stage::Contents(c) => c.error = message,
            Stage::Extract { error, .. } => *error = message,
        }
    }
}

struct Job {
    label: String,
    progress: Arc<Progress>,
}

impl Browser {
    /// Asks for a name and format, then compresses the selection beside
    /// its first item.
    pub(super) fn compress_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sources = self.selected_paths();
        if sources.is_empty() {
            return;
        }
        if self.in_trash() {
            let text = "Items in the Trash can't be compressed. Put them back first.";
            return self.show_notice(text.into(), true, cx);
        }
        self.open_archive_dialog(Stage::Compress(Compress::new(sources.clone())), window, cx);
        self.run(
            move || archive::suggest_name(&sources, Format::Zip),
            |this, name, cx| {
                // Typing before the suggestion arrives keeps what was typed.
                if let Some(c) = this.compress_form().filter(|c| c.name.text().is_empty()) {
                    let len = name.len();
                    c.name = TextField::new(name, 0..len);
                    cx.notify();
                }
            },
            cx,
        );
    }

    /// Lists the selected archive's contents.
    pub(super) fn browse_archive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.selected_archive(supported, cx) else {
            return;
        };
        let contents = Contents::new(path.clone());
        let reading = contents.reading.clone();
        self.open_archive_dialog(Stage::Contents(contents), window, cx);
        let archive = path.clone();
        self.run(
            move || archive::list(&archive, &reading),
            move |this, result, cx| {
                if let Some(Stage::Contents(c)) = this.archive.as_mut().map(|d| &mut d.stage) {
                    if c.archive == path {
                        c.loaded(result.map_err(|e| e.to_string()));
                        cx.notify();
                    }
                }
            },
            cx,
        );
    }

    /// Extracts the archive the open dialog shows, else the selected one,
    /// beside it.
    pub(super) fn extract_archive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = match self.archive.as_ref().map(|d| &d.stage) {
            Some(Stage::Contents(c)) => Some(c.archive.clone()),
            _ => None,
        };
        let archive = match shown {
            Some(archive) => archive,
            None => {
                let Some(archive) = self.selected_archive(archive::extractable, cx) else {
                    return;
                };
                let stage = Stage::Extract {
                    archive: archive.clone(),
                    error: None,
                };
                self.open_archive_dialog(stage, window, cx);
                archive
            }
        };
        if self.in_trash() {
            let text = "Archives in the Trash can't be extracted. Put them back first.";
            return self.archive_failed(text.into(), cx);
        }
        let name = format::file_name(&archive);
        let folder = archive.parent().map(Path::to_path_buf).unwrap_or_default();
        let order = self.history_order();
        self.start_archive_job(
            format!("Extracting {name}"),
            move |progress| {
                let placed = archive::extract(&archive, progress)?;
                Ok((placed.to.clone(), archive::extraction_undo(placed)))
            },
            move |this, (out, undo), cx| {
                if let Some(undo) = undo {
                    this.record_history(order, vec![undo]);
                }
                let text = format!("Extracted {name} to {}", format::file_name(&out));
                this.show_notice(text, false, cx);
                this.refresh_after(&[folder], vec![out], cx);
            },
            cx,
        );
    }

    /// The selected archive, or a notice saying why there is none.
    fn selected_archive(
        &mut self,
        accepts: impl Fn(&Path) -> bool,
        cx: &mut Context<Self>,
    ) -> Option<PathBuf> {
        let path = self
            .single_lead()
            .filter(|e| !e.is_dir && accepts(&e.path))
            .map(|e| e.path.clone());
        if path.is_none() {
            let text = "Select one supported archive.";
            self.show_notice(text.into(), true, cx);
        }
        path
    }

    fn open_archive_dialog(&mut self, stage: Stage, window: &mut Window, cx: &mut Context<Self>) {
        // One dialog replacing another keeps the original focus.
        let fallback = self.files_focus.clone();
        let previous = self.archive.as_mut().map(|d| &mut d.modal);
        let mut modal = Modal::open(previous, &fallback, window, cx);
        if matches!(stage, Stage::Compress(_)) {
            modal.focus_first();
        }
        self.menu = None;
        self.archive = Some(ArchiveDialog {
            stage,
            job: None,
            modal,
        });
        cx.notify();
    }

    /// Closes the dialog. A running job carries on and reports by notice.
    fn close_archive(&mut self, cx: &mut Context<Self>) {
        if let Some(dialog) = &mut self.archive {
            dialog.modal.close();
            cx.notify();
        }
    }

    fn compress_form(&mut self) -> Option<&mut Compress> {
        match &mut self.archive.as_mut()?.stage {
            Stage::Compress(c) => Some(c),
            _ => None,
        }
    }

    /// Shows `message` in the dialog, or as a notice when it's closed.
    fn archive_failed(&mut self, message: String, cx: &mut Context<Self>) {
        match self.archive.as_mut().filter(|d| d.modal.is_open()) {
            Some(dialog) => {
                dialog.stage.set_error(Some(message));
                if matches!(dialog.stage, Stage::Compress(_)) {
                    dialog.modal.focus_first();
                }
            }
            None => self.show_notice(message, true, cx),
        }
        cx.notify();
    }

    /// Runs `work` on a worker, showing its progress in the dialog. On
    /// success the dialog closes and `done` runs. Errors stay in the dialog
    /// if it still shows this job, else they become a notice.
    fn start_archive_job<T: Send + 'static>(
        &mut self,
        label: String,
        work: impl FnOnce(&Progress) -> Result<T, archive::Error> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let progress = Arc::new(Progress::default());
        if let Some(dialog) = &mut self.archive {
            dialog.stage.set_error(None);
            dialog.modal.focus_sheet();
            dialog.job = Some(Job {
                label,
                progress: progress.clone(),
            });
        }
        self.tick_archive_job(progress.clone(), cx);
        let shared = progress.clone();
        self.run(
            move || work(&shared),
            move |this, result, cx| {
                let shown = this.shows_archive_job(&progress);
                if shown {
                    if let Some(dialog) = &mut this.archive {
                        dialog.job = None;
                    }
                }
                match result {
                    Ok(value) => {
                        if shown {
                            this.close_archive(cx);
                        }
                        done(this, value, cx);
                    }
                    Err(archive::Error::Cancelled) => {}
                    Err(e) if shown => this.archive_failed(e.to_string(), cx),
                    Err(e) => this.show_notice(e.to_string(), true, cx),
                }
                cx.notify();
            },
            cx,
        );
    }

    fn shows_archive_job(&self, progress: &Arc<Progress>) -> bool {
        self.archive
            .as_ref()
            .filter(|d| d.modal.is_open())
            .and_then(|d| d.job.as_ref())
            .is_some_and(|job| Arc::ptr_eq(&job.progress, progress))
    }

    /// Redraws the progress bar while the dialog shows this job.
    fn tick_archive_job(&mut self, progress: Arc<Progress>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let shown = this
                .update(cx, |this, cx| {
                    let shown = this.shows_archive_job(&progress);
                    if shown {
                        cx.notify();
                    }
                    shown
                })
                .unwrap_or(false);
            if !shown {
                break;
            }
        })
        .detach();
    }

    fn cancel_archive_job(&mut self, cx: &mut Context<Self>) {
        if let Some(job) = self.archive.as_ref().and_then(|d| d.job.as_ref()) {
            job.progress.cancel();
        }
        self.close_archive(cx);
    }

    pub(super) fn render_archive(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Some(p) = self.archive.as_mut()?.modal.tick(window, cx) else {
            self.archive = None;
            return None;
        };
        let dialog = self.archive.as_ref()?;
        let t = &self.theme;
        let sheet = match (&dialog.job, &dialog.stage) {
            (Some(job), _) => job_sheet(job, t, cx),
            (None, Stage::Compress(c)) => self.compress_sheet(c, &dialog.modal, window, cx),
            (None, Stage::Contents(c)) => self.contents_sheet(c, window.viewport_size().height, cx),
            (None, Stage::Extract { archive, error }) => {
                let title = format!("Extract {}", format::file_name(archive));
                Sheet::new(dialog::title(title, t))
                    .rows(error.clone().map(|error| ui::failure(error, t)))
                    .buttons([ui::button("archive-close", "Close", true, true, t)
                        .on_click(cx.listener(|this, _, _, cx| this.close_archive(cx)))])
            }
        };
        Some(sheet.show::<ArchiveDialog>(&dialog.modal, p, window, cx, t))
    }
}

/// A progress bar with Hide and Cancel.
fn job_sheet(job: &Job, t: &Theme, cx: &mut Context<Browser>) -> Sheet {
    let fraction = job.progress.fraction();
    let status = match fraction {
        Some(f) => format!("{}% done", (f * 100.).floor()),
        None => "Starting…".into(),
    };
    Sheet::new(dialog::title(job.label.clone(), t))
        .row(ui::meter(fraction.unwrap_or(0.), t).flex_none().my(px(4.)))
        .status(status, false, t)
        .buttons([
            ui::button("archive-cancel", "Cancel", false, true, t)
                .on_click(cx.listener(|this, _, _, cx| this.cancel_archive_job(cx))),
            ui::button("archive-hide", "Hide", false, true, t)
                .on_click(cx.listener(|this, _, _, cx| this.close_archive(cx))),
        ])
}
