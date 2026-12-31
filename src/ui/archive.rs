//! Archive dialogs: compress the selection, browse an archive's contents
//! and extract it into a new folder beside it. `lark::archive` does the
//! work on a worker. While a job runs the dialog shows its progress; Cancel
//! stops it and removes what it wrote, Hide lets it finish in the background.

mod compress;
mod contents;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{div, prelude::*, px, AnyElement, Context, KeyDownEvent, SharedString, Window};
use lark::archive::{self, Format, Progress};

use super::browser::Browser;
use super::text_field::TextField;
use super::theme::Theme;
use super::widgets::controls as ui;
use super::widgets::dialog::{self, Modal};
use compress::Compress;
use contents::Contents;

const SHEET_W: f32 = 540.;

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
        self.open_archive_dialog(Stage::Contents(Contents::new(path.clone())), window, cx);
        let archive = path.clone();
        self.run(
            move || archive::list(&archive),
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
        let name = file_name(&archive);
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
                let text = format!("Extracted {name} to {}", file_name(&out));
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
        let modal = Modal::open(previous, &fallback, window, cx);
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
            Some(dialog) => dialog.stage.set_error(Some(message)),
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

    fn archive_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.archive.as_mut() else {
            return;
        };
        cx.stop_propagation();
        let key = event.keystroke.key.as_str();
        if dialog.job.is_some() {
            if key == "escape" {
                self.close_archive(cx);
            }
            return;
        }
        match &mut dialog.stage {
            Stage::Compress(_) => self.compress_key(event, cx),
            Stage::Contents(_) => self.contents_key(event, window, cx),
            Stage::Extract { .. } => {
                if matches!(key, "escape" | "enter") {
                    self.close_archive(cx);
                }
            }
        }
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
        let viewport = window.viewport_size();
        let focused = dialog.modal.focus.is_focused(window);
        let t = &self.theme;
        let parts = match (&dialog.job, &dialog.stage) {
            (Some(job), _) => job_parts(job, t, cx),
            (None, Stage::Compress(c)) => self.compress_parts(c, focused, cx),
            (None, Stage::Contents(c)) => self.contents_parts(c, viewport.height, cx),
            (None, Stage::Extract { archive, error }) => Parts {
                title: format!("Extract {}", file_name(archive)),
                body: Vec::new(),
                status: error.clone().unwrap_or_default().into(),
                status_error: true,
                buttons: vec![ui::button("archive-close", "Close", true, true, t)
                    .on_click(cx.listener(|this, _, _, cx| this.close_archive(cx)))
                    .into_any_element()],
            },
        };
        let sheet = div()
            .id("archive")
            .key_context("Archive")
            .track_focus(&dialog.modal.focus)
            .flex()
            .flex_col()
            .on_key_down(cx.listener(Self::archive_key))
            .child(dialog::title(parts.title, t))
            .child(dialog::body(
                div().id("archive-body").children(parts.body),
                None,
                t,
            ))
            .child(dialog::actions(
                Some(dialog::status(parts.status, parts.status_error, t)),
                parts.buttons,
            ));
        Some(dialog::frame(
            &dialog.modal,
            p,
            SHEET_W,
            sheet,
            cx.listener(|this, _, _, cx| this.close_archive(cx)),
            window,
            t,
        ))
    }
}

/// What a dialog stage puts in the shared card.
struct Parts {
    title: String,
    body: Vec<AnyElement>,
    status: SharedString,
    status_error: bool,
    buttons: Vec<AnyElement>,
}

/// A progress bar with Hide and Cancel.
fn job_parts(job: &Job, t: &Theme, cx: &mut Context<Browser>) -> Parts {
    let fraction = job.progress.fraction();
    let bar = div()
        .mt(px(4.))
        .h(px(4.))
        .w_full()
        .rounded(px(2.))
        .bg(t.fg.opacity(0.12))
        .child(
            div()
                .h_full()
                .rounded(px(2.))
                .bg(t.accent)
                .w(gpui::relative(fraction.unwrap_or(0.))),
        );
    let status = match fraction {
        Some(f) => format!("{}% done", (f * 100.).floor()),
        None => "Starting…".into(),
    };
    Parts {
        title: job.label.clone(),
        body: vec![bar.into_any_element()],
        status: status.into(),
        status_error: false,
        buttons: vec![
            ui::button("archive-hide", "Hide", false, true, t)
                .on_click(cx.listener(|this, _, _, cx| this.close_archive(cx)))
                .into_any_element(),
            ui::button("archive-cancel", "Cancel", false, true, t)
                .on_click(cx.listener(|this, _, _, cx| this.cancel_archive_job(cx)))
                .into_any_element(),
        ],
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}
