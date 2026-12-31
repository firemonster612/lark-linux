use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, relative, AnyElement, Context, KeyDownEvent, PathPromptOptions, Window,
};
use lark::ops::{self, Change, DeleteSnapshot, FolderSize, Placed, UsageRow};

use crate::ui::watch::DirWatch;
use crate::ui::widgets::body_text;
use crate::ui::widgets::controls as ui;
use crate::ui::widgets::dialog::{self, Modal};

use super::{folder_name, selection_roots, touched, what, Browser};
use crate::browse::format;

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

enum Stage {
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
        let modal = Modal::open(previous, &fallback, window, cx);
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
                    *names = paths.iter().take(4).map(|p| folder_name(p)).collect();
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
                name: folder_name(&folder),
                cancel: cancel.clone(),
                rows: None,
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
        let close = |label| {
            ui::button("file-dialog-close", label, false, true, t)
                .on_click(cx.listener(|this, _, _, cx| this.close_file_dialog(cx)))
        };
        let mut body = div().id("file-dialog-body").flex().flex_col().gap(px(8.));
        let (title, buttons, width) = match &current.stage {
            Stage::Delete {
                empty_trash,
                count,
                names,
                selection,
            } => {
                let title = if *empty_trash {
                    "Empty Trash".into()
                } else if selection.is_none() {
                    "Delete permanently".into()
                } else {
                    format!("Delete {} permanently?", format::items(*count))
                };
                if selection.is_none() {
                    body = body.child(body_text("reading", "Reading items…", t));
                } else if *count == 0 {
                    body = body.child(body_text("empty", "Trash is empty.", t));
                } else {
                    if *empty_trash {
                        body = body.child(body_text(
                            "confirm",
                            format!("Permanently delete {}?", format::items(*count)),
                            t,
                        ));
                    }
                    body = body.children(names.iter().enumerate().map(|(i, name)| {
                        div()
                            .truncate()
                            .child(body_text(("name", i), name.clone(), t))
                    }));
                    if *count > names.len() {
                        body = body.child(body_text(
                            "rest",
                            format!("And {} more", *count - names.len()),
                            t,
                        ));
                    }
                    body = body.child(ui::note("This cannot be undone.", t));
                }
                let confirm = ui::button(
                    "delete-confirm",
                    "Delete permanently",
                    true,
                    selection.is_some() && *count > 0,
                    t,
                )
                .on_click(cx.listener(|this, _, _, cx| this.delete_confirmed(cx)));
                (title, vec![close("Cancel"), confirm], 430.)
            }
            Stage::Usage { name, rows, .. } => {
                body = match rows {
                    None => body.child(body_text("calculating", "Calculating…", t)),
                    Some(Err(error)) => body.child(ui::note(error.clone(), t)),
                    Some(Ok(rows)) if rows.is_empty() => {
                        body.child(body_text("empty", "This folder is empty.", t))
                    }
                    Some(Ok(rows)) => {
                        let max = rows.first().map_or(1, |row| row.size.bytes.max(1));
                        body.child(
                            div()
                                .flex()
                                .gap(px(12.))
                                .text_color(t.fg2)
                                .child(div().flex_1().child("Name"))
                                .child(div().w(px(100.)).text_right().child("Size")),
                        )
                        .children(rows.iter().enumerate().map(|(i, row)| {
                            let fraction = row.size.bytes as f32 / max as f32;
                            div()
                                .flex()
                                .items_center()
                                .gap(px(12.))
                                .child(div().flex_1().min_w_0().truncate().child(body_text(
                                    ("usage-name", i),
                                    folder_name(&row.path),
                                    t,
                                )))
                                .child(
                                    div().w(px(125.)).h(px(6.)).rounded_full().bg(t.line).child(
                                        div()
                                            .w(relative(fraction))
                                            .h_full()
                                            .rounded_full()
                                            .bg(t.accent),
                                    ),
                                )
                                .child(div().w(px(100.)).text_right().child(body_text(
                                    ("usage-size", i),
                                    format::size(row.size.bytes),
                                    t,
                                )))
                        }))
                    }
                };
                (
                    format!("Disk usage · {name}"),
                    vec![close(if rows.is_none() { "Cancel" } else { "Done" })],
                    550.,
                )
            }
        };
        let sheet = div()
            .id("file-dialog")
            .key_context("FileDialog")
            .track_focus(&current.modal.focus)
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close_file_dialog(cx);
                    cx.stop_propagation();
                }
            }))
            .child(dialog::title(title, t))
            .child(dialog::body(body, None, t))
            .child(dialog::actions(None, buttons));
        Some(dialog::frame(
            &current.modal,
            p,
            width,
            sheet,
            cx.listener(|this, _, _, cx| this.close_file_dialog(cx)),
            window,
            t,
        ))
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
                        let text = format!(
                            "{} · {}, {} files",
                            folder_name(&path),
                            format::size(size.bytes),
                            size.files
                        );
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
