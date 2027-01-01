use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, uniform_list, AnyElement, Context, Div, PathPromptOptions, Window,
};
use lark::ops::{self, Change, DeleteSnapshot, FolderSize, Placed, UsageRow};

use crate::ui::watch::DirWatch;
use crate::ui::widgets::body_text;
use crate::ui::widgets::controls as ui;
use crate::ui::widgets::dialog::{self, Dialog, Modal, Sheet};

use super::{selection_roots, touched, what, Browser};
use crate::browse::format;

const USAGE_ROW_H: f32 = 30.;
/// The window's height less the room for Disk usage's rows: the dialog's
/// margins, title, column names and buttons.
const USAGE_CHROME: f32 = 220.;
/// Disk usage's columns beside the name.
const USAGE_BAR_W: f32 = 128.;
const USAGE_SIZE_W: f32 = 80.;

pub(in crate::ui) struct FileDialog {
    pub modal: Modal,
    stage: Stage,
}

impl Drop for FileDialog {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl FileDialog {
    fn cancel(&self) {
        if let Stage::Usage { cancel, .. } = &self.stage {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl Dialog for FileDialog {
    const NAME: &'static str = "FileDialog";
    const WIDTH: f32 = dialog::SMALL;

    fn modal(b: &mut Browser) -> Option<&mut Modal> {
        b.ops.dialog.as_mut().map(|d| &mut d.modal)
    }

    /// Deleting for good needs its own button pressed.
    fn submit(b: &mut Browser, _: &mut Window, cx: &mut Context<Browser>) {
        match b.ops.dialog.as_ref().map(|d| &d.stage) {
            Some(Stage::Launch { .. }) => b.launch_confirmed(cx),
            Some(Stage::Usage { .. }) => b.close_file_dialog(cx),
            Some(Stage::Delete { .. }) | None => {}
        }
    }

    fn close(b: &mut Browser, _: &mut Window, cx: &mut Context<Browser>) {
        b.close_file_dialog(cx);
    }
}

/// Starts the application a launch dialog asked about.
type Launch = Box<dyn FnOnce(&mut Browser, &mut Context<Browser>)>;

enum Stage {
    /// An application that starts once for each of `count` files.
    Launch {
        name: String,
        count: usize,
        launch: Option<Launch>,
    },
    Delete {
        empty_trash: bool,
        count: usize,
        names: Vec<String>,
        selection: Option<(Vec<PathBuf>, DeleteSnapshot)>,
    },
    Usage {
        name: String,
        cancel: Arc<AtomicBool>,
        rows: Option<Result<Vec<UsageRow>, String>>,
        skipped: u64,
    },
}

#[derive(Default)]
pub(super) struct Sizes {
    measured: HashMap<PathBuf, (FolderSize, HashSet<PathBuf>)>,
    pending: HashMap<PathBuf, Arc<AtomicBool>>,
    watch: Option<DirWatch>,
}

impl Sizes {
    fn sync(&self) {
        if let Some(watch) = &self.watch {
            watch.set(
                self.measured
                    .values()
                    .flat_map(|(_, dirs)| dirs.iter().cloned())
                    .collect(),
            );
        }
    }
}

impl Drop for Sizes {
    fn drop(&mut self) {
        for cancel in self.pending.values() {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

pub(in crate::ui) fn trash_listing() -> crate::browse::listing::Listing {
    use crate::browse::listing::read_entry;
    crate::browse::listing::Listing {
        entries: ops::trash_items()
            .iter()
            .filter_map(|path| read_entry(path))
            .collect(),
        free_bytes: None,
    }
}

impl Browser {
    fn open_file_dialog(&mut self, stage: Stage, window: &mut Window, cx: &mut Context<Self>) {
        let fallback = self.files_focus.clone();
        let previous = self.ops.dialog.as_mut().map(|d| &mut d.modal);
        let mut modal = Modal::open(previous, &fallback, window, cx);
        if matches!(stage, Stage::Delete { .. }) {
            // Cancel, so a stray Enter keeps the files.
            modal.focus_first();
        }
        self.ops.dialog = Some(FileDialog { modal, stage });
        cx.notify();
    }

    fn close_file_dialog(&mut self, cx: &mut Context<Self>) {
        if let Some(dialog) = &mut self.ops.dialog {
            dialog.cancel();
            dialog.modal.close();
            cx.notify();
        }
    }

    pub(in crate::ui) fn confirm_delete(
        &mut self,
        empty_trash: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = selection_roots(self.selected_paths());
        if !empty_trash && paths.is_empty() {
            return;
        }
        self.open_file_dialog(
            Stage::Delete {
                empty_trash,
                count: 0,
                names: Vec::new(),
                selection: None,
            },
            window,
            cx,
        );
        let focus = self
            .ops
            .dialog
            .as_ref()
            .map(|dialog| dialog.modal.focus.clone());
        self.run(
            move || {
                let paths = if empty_trash {
                    ops::trash_items()
                } else {
                    paths
                };
                let expected = DeleteSnapshot::capture(&paths);
                (paths, expected)
            },
            move |this, (paths, expected), cx| {
                let Some(dialog) = this
                    .ops
                    .dialog
                    .as_mut()
                    .filter(|d| d.modal.is_open() && Some(&d.modal.focus) == focus.as_ref())
                else {
                    return;
                };
                if let Stage::Delete {
                    count,
                    names,
                    selection,
                    ..
                } = &mut dialog.stage
                {
                    *count = paths.len();
                    *names = paths.iter().take(4).map(|p| format::file_name(p)).collect();
                    *selection = Some((paths, expected));
                }
                cx.notify();
            },
            cx,
        );
    }

    fn delete_confirmed(&mut self, cx: &mut Context<Self>) {
        let Some(FileDialog {
            stage: Stage::Delete { selection, .. },
            ..
        }) = &mut self.ops.dialog
        else {
            return;
        };
        let Some((paths, expected)) = selection.take() else {
            return;
        };
        self.close_file_dialog(cx);
        if paths.is_empty() {
            return;
        }
        self.run(
            move || ops::delete_permanently(expected),
            move |this, batch, cx| {
                if !batch.done.is_empty() {
                    this.ops.redo.clear();
                    this.ops.history_revision += 1;
                    this.settings_deleted(batch.done.iter().map(|(path, _)| path.as_path()), cx);
                }
                let kept = batch.failed.len() + batch.skipped.len();
                let mut text = format!("Permanently deleted {}.", format::items(batch.done.len()));
                if kept > 0 {
                    text.push_str(&format!(" Kept {}.", format::items(kept)));
                    if let Some(failure) = batch.failed.iter().find(|f| !f.changed) {
                        text.push(' ');
                        text.push_str(&failure.error);
                    }
                }
                this.show_notice(text, kept > 0, cx);
                this.refresh_after(&touched(&batch, &super::trash_files()), Vec::new(), cx);
            },
            cx,
        );
    }

    pub(in crate::ui) fn confirm_launch(
        &mut self,
        name: String,
        count: usize,
        launch: Launch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stage = Stage::Launch {
            name,
            count,
            launch: Some(launch),
        };
        self.open_file_dialog(stage, window, cx);
    }

    fn launch_confirmed(&mut self, cx: &mut Context<Self>) {
        let Some(FileDialog {
            stage: Stage::Launch { launch, .. },
            ..
        }) = &mut self.ops.dialog
        else {
            return;
        };
        if let Some(launch) = launch.take() {
            self.close_file_dialog(cx);
            launch(self, cx);
        }
    }

    pub(in crate::ui) fn selected_folder(&self) -> Option<&Path> {
        if self.pane.selected.is_empty() && self.writable() {
            Some(&self.pane.dir)
        } else {
            self.single_lead()
                .filter(|entry| entry.is_dir && !self.in_trash())
                .map(|entry| entry.path.as_path())
        }
    }

    pub(in crate::ui) fn disk_usage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = self.selected_folder().map(Path::to_path_buf) else {
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.open_file_dialog(
            Stage::Usage {
                name: format::file_name(&folder),
                cancel: cancel.clone(),
                rows: None,
                skipped: 0,
            },
            window,
            cx,
        );
        let work = cancel.clone();
        let path = folder.clone();
        self.run(
            move || ops::usage_report(&path, &work).map_err(|e| e.to_string()),
            move |this, result, cx| {
                let Some(FileDialog {
                    stage:
                        Stage::Usage {
                            cancel: active,
                            rows,
                            skipped,
                            ..
                        },
                    ..
                }) = &mut this.ops.dialog
                else {
                    return;
                };
                if !Arc::ptr_eq(active, &cancel) || cancel.load(Ordering::Relaxed) {
                    return;
                }
                *rows = Some(result.map(|report| {
                    *skipped = report.total.skipped;
                    this.ops
                        .sizes
                        .measured
                        .insert(folder, (report.total, report.directories));
                    report.rows
                }));
                this.watch_sizes(cx);
                cx.notify();
            },
            cx,
        );
    }

    pub(in crate::ui) fn render_file_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Some(p) = self.ops.dialog.as_mut()?.modal.tick(window, cx) else {
            self.ops.dialog = None;
            return None;
        };
        let current = self.ops.dialog.as_ref()?;
        let t = &self.theme;
        let close = |label, primary| {
            ui::button("file-dialog-close", label, primary, true, t)
                .on_click(cx.listener(|this, _, _, cx| this.close_file_dialog(cx)))
        };
        let sheet = match &current.stage {
            Stage::Launch { name, count, .. } => {
                let open = ui::button("launch-confirm", "Open", true, true, t)
                    .on_click(cx.listener(|this, _, _, cx| this.launch_confirmed(cx)));
                Sheet::new(dialog::title(
                    format!("Open {} in {name}?", format::items(*count)),
                    t,
                ))
                .row(body_text(
                    "launch",
                    format!("{name} starts once for each item."),
                    t,
                ))
                .buttons([close("Cancel", false), open])
            }
            Stage::Delete {
                empty_trash,
                count,
                names,
                selection,
            } => {
                let title = match selection {
                    Some(_) if *empty_trash && *count > 0 => {
                        format!("Delete {} in Trash permanently?", format::items(*count))
                    }
                    _ if *empty_trash => "Empty Trash?".into(),
                    None => "Delete permanently?".into(),
                    Some(_) => format!("Delete {} permanently?", format::items(*count)),
                };
                let sheet = Sheet::new(dialog::title(title, t));
                let (sheet, blocked) = if selection.is_none() {
                    (sheet.row(ui::note("Reading items…", t)), "Reading items…")
                } else if *count == 0 {
                    (sheet.row(ui::note("Trash is empty.", t)), "Trash is empty")
                } else {
                    let rest = (*count > names.len())
                        .then(|| format!("and {} more", *count - names.len()));
                    let list = div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .children(
                            names
                                .iter()
                                .enumerate()
                                .map(|(i, name)| body_text(("name", i), name.clone(), t)),
                        )
                        .children(rest.map(|rest| div().text_color(t.fg2).child(rest)));
                    (
                        sheet.row(list).row(ui::note("This can't be undone.", t)),
                        "",
                    )
                };
                let enabled = blocked.is_empty();
                let label = if *empty_trash {
                    "Empty Trash"
                } else {
                    "Delete permanently"
                };
                let confirm = ui::danger_button("delete-confirm", label, enabled, t)
                    .why(blocked, t)
                    .when(enabled, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| this.delete_confirmed(cx)))
                    });
                let cancel = close("Cancel", false).track_focus(&current.modal.first());
                sheet.buttons([cancel, confirm])
            }
            Stage::Usage {
                name,
                rows,
                skipped,
                ..
            } => {
                let mut sheet = Sheet::new(dialog::title(format!("Disk usage of {name}"), t));
                sheet = match rows {
                    None => sheet.row(ui::note("Calculating…", t)),
                    Some(Err(error)) => sheet.row(ui::failure(error.clone(), t)),
                    Some(Ok(rows)) if rows.is_empty() => {
                        sheet.row(ui::note("This folder is empty.", t))
                    }
                    Some(Ok(rows)) => {
                        let room = f32::from(window.viewport_size().height) - USAGE_CHROME;
                        let height = (rows.len() as f32 * USAGE_ROW_H).min(room.max(96.));
                        let list = uniform_list(
                            "usage-rows",
                            rows.len(),
                            cx.processor(|this, range: Range<usize>, _, _| this.usage_rows(range)),
                        )
                        .size_full();
                        sheet.row(
                            div()
                                .flex_none()
                                .h(px(height))
                                .child(crate::ui::scroll::list(list, None, t.fg)),
                        )
                    }
                };
                if let Some(text) = unread(*skipped) {
                    sheet = sheet.status(text, false, t);
                }
                sheet.buttons([match rows {
                    None => close("Cancel", false),
                    Some(_) => close("Done", true),
                }])
            }
        };
        Some(sheet.show::<FileDialog>(&current.modal, p, window, cx, t))
    }

    fn usage_rows(&self, range: Range<usize>) -> Vec<Div> {
        let t = &self.theme;
        let Some(FileDialog {
            stage:
                Stage::Usage {
                    rows: Some(Ok(rows)),
                    ..
                },
            ..
        }) = &self.ops.dialog
        else {
            return Vec::new();
        };
        let max = rows.first().map_or(1, |row| row.size.bytes.max(1));
        let shown = rows.iter().enumerate().take(range.end).skip(range.start);
        shown
            .map(|(i, row)| {
                let fraction = row.size.bytes as f32 / max as f32;
                div()
                    .flex()
                    .w_full()
                    .items_center()
                    .gap(px(12.))
                    .h(px(USAGE_ROW_H))
                    .child(div().flex_1().min_w_0().truncate().child(body_text(
                        ("usage-name", i),
                        format::file_name(&row.path),
                        t,
                    )))
                    .child(ui::meter(fraction, t).flex_none().w(px(USAGE_BAR_W)))
                    .child(
                        div()
                            .flex_none()
                            .w(px(USAGE_SIZE_W))
                            .text_right()
                            .child(body_text(
                                ("usage-size", i),
                                format::size(row.size.bytes),
                                t,
                            )),
                    )
            })
            .collect()
    }

    pub(in crate::ui) fn size_pending(&self, path: &Path) -> bool {
        self.ops.sizes.pending.contains_key(path)
    }

    pub(in crate::ui) fn measured_size(&self, path: &Path) -> Option<FolderSize> {
        self.ops.sizes.measured.get(path).map(|(size, _)| *size)
    }

    pub(in crate::ui) fn calculate_size(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if let Some(cancel) = self.ops.sizes.pending.remove(&path) {
            cancel.store(true, Ordering::Relaxed);
            cx.notify();
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.ops.sizes.pending.insert(path.clone(), cancel.clone());
        let target = path.clone();
        let work = cancel.clone();
        cx.notify();
        self.run(
            move || ops::measure_folder(&target, &work),
            move |this, result, cx| {
                let pending = &mut this.ops.sizes.pending;
                if !pending
                    .get(&path)
                    .is_some_and(|active| Arc::ptr_eq(active, &cancel))
                {
                    return;
                }
                pending.remove(&path);
                match result {
                    Ok((size, dirs)) => {
                        let mut text = format!(
                            "{} · {}, {} files",
                            format::file_name(&path),
                            format::size(size.bytes),
                            size.files
                        );
                        if let Some(unread) = unread(size.skipped) {
                            text = format!("{text}. {unread}");
                        }
                        this.ops.sizes.measured.insert(path, (size, dirs));
                        this.watch_sizes(cx);
                        this.show_notice(text, false, cx);
                    }
                    Err(e) => this.show_notice(format!("Could not calculate size. {e}"), true, cx),
                }
                cx.notify();
            },
            cx,
        );
    }

    fn watch_sizes(&mut self, cx: &mut Context<Self>) {
        if self.ops.sizes.watch.is_none() {
            if let Ok((watch, changed)) = DirWatch::start() {
                self.ops.sizes.watch = Some(watch);
                cx.spawn(async move |this, cx| {
                    while let Ok(changed) = changed.recv().await {
                        if this
                            .update(cx, |this, cx| this.invalidate_sizes(&changed, cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                })
                .detach();
            }
        }
        self.ops.sizes.sync();
    }

    pub(super) fn invalidate_sizes(&mut self, changed: &[PathBuf], cx: &mut Context<Self>) {
        let sizes = &mut self.ops.sizes;
        let old = sizes.measured.len();
        sizes.measured.retain(|root, (_, dirs)| {
            !changed
                .iter()
                .any(|path| path.starts_with(root) || dirs.contains(path))
        });
        if old != sizes.measured.len() {
            sizes.sync();
            cx.notify();
        }
    }

    pub(in crate::ui) fn template_files(&self) -> &[PathBuf] {
        &self.ops.templates
    }

    pub(in crate::ui) fn set_template_files(&mut self, files: Vec<PathBuf>) {
        self.ops.templates = files;
    }

    pub(in crate::ui) fn create_file(
        &mut self,
        template: Option<PathBuf>,
        text: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.writable() {
            return;
        }
        let dest = self.pane.dir.clone();
        let parent = dest.clone();
        let pane = self.pane_id;
        let generation = self.pane.generation();
        let order = self.history_order();
        self.run(
            move || {
                let name = template
                    .as_deref()
                    .and_then(Path::file_name)
                    .unwrap_or_else(|| {
                        OsStr::new(if text {
                            "New Text File.txt"
                        } else {
                            "New File"
                        })
                    });
                ops::create_file(&dest, name, template.as_deref())
                    .map(|path| Placed::new(path.clone(), path))
            },
            move |this, result, cx| match result {
                Ok(placed) => {
                    let path = placed.to.clone();
                    this.record_history(order, vec![Change::Trash(placed)]);
                    let rename = this.pane_id == pane && this.pane.generation() == generation;
                    if rename {
                        this.pane.filter.clear();
                        this.rename_when_shown(path.clone(), cx);
                    }
                    this.refresh_after(&[parent], if rename { vec![path] } else { Vec::new() }, cx);
                }
                Err(error) => this.show_notice(error, true, cx),
            },
            cx,
        );
    }

    pub(in crate::ui) fn link_allowed(&self) -> bool {
        self.single_lead()
            .is_some_and(|entry| super::trash_spot(&entry.path) == super::TrashSpot::Outside)
    }

    pub(in crate::ui) fn create_link(&mut self, pick_destination: bool, cx: &mut Context<Self>) {
        if !self.link_allowed() {
            return;
        }
        let Some(source) = self.single_lead().map(|entry| entry.path.clone()) else {
            return;
        };
        if !pick_destination {
            if let Some(dest) = source.parent().map(Path::to_path_buf) {
                self.link_into(source, dest, cx);
            }
            return;
        }
        let folder = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Create link here".into()),
        });
        cx.spawn(async move |this, cx| match folder.await {
            Ok(Ok(Some(dirs))) => {
                if let Some(dest) = dirs.into_iter().next() {
                    this.update(cx, |this, cx| this.link_into(source, dest, cx))
                        .ok();
                }
            }
            Ok(Err(e)) => {
                this.update(cx, |this, cx| this.show_notice(e.to_string(), true, cx))
                    .ok();
            }
            _ => {}
        })
        .detach();
    }

    fn link_into(&mut self, source: PathBuf, dest: PathBuf, cx: &mut Context<Self>) {
        if super::trash_spot(&dest) != super::TrashSpot::Outside {
            return self.show_notice("Choose a folder outside the Trash.".into(), true, cx);
        }
        let parent = dest.clone();
        let order = self.history_order();
        self.run(
            move || ops::create_link(&source, &dest).map(|path| Placed::new(path.clone(), path)),
            move |this, result, cx| match result {
                Ok(placed) => {
                    let path = placed.to.clone();
                    this.record_history(order, vec![Change::Trash(placed)]);
                    this.show_notice(
                        format!("Created link {}", what(std::slice::from_ref(&path))),
                        false,
                        cx,
                    );
                    this.refresh_after(&[parent], vec![path], cx);
                }
                Err(error) => this.show_notice(error, true, cx),
            },
            cx,
        );
    }
}

/// "Couldn't read 3 items", or `None` when a measured folder read whole.
pub(in crate::ui) fn unread(skipped: u64) -> Option<String> {
    (skipped > 0).then(|| format!("Couldn't read {}", format::items(skipped as usize)))
}
