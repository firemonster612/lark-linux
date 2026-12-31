//! Copy and move through the queue: from the clipboard, a drop or the tray,
//! and what a finished transfer leaves for undo, the clipboard and the panes.

use std::path::{Path, PathBuf};

use gpui::Context;
use lark::ops::{Batch, Change, Control, MoveSources, Placed};

use crate::browse::format;
use crate::ui::browser::{trash_files, Browser};
use crate::ui::panes::PaneId;

use super::folder_move::{self, PendingTransfer};
use super::queue::Transfer;
use super::{failure_text, folder_name, selection_roots, touched, what, Again, Clip};

/// Only reveal a result if the receiving pane still shows the same selection.
struct Destination {
    id: PaneId,
    generation: u64,
    selected: Vec<PathBuf>,
}

/// The identities of items to move, read on a thread from the moment the move
/// is queued, so an item replaced while the move waits stays where it is.
struct Capture(std::thread::JoinHandle<MoveSources>);

impl Capture {
    fn start(paths: Vec<PathBuf>) -> Self {
        Self(std::thread::spawn(move || MoveSources::capture(&paths)))
    }

    /// A failed capture knows no items, so the move leaves them all.
    fn wait(self) -> MoveSources {
        self.0.join().unwrap_or_else(|_| MoveSources::capture(&[]))
    }
}

impl Browser {
    /// Copies or moves `clip.paths` into `dest` through the queue. Only a
    /// transfer `from_clip` updates the clipboard when it finishes.
    pub(in crate::ui) fn transfer(
        &mut self,
        clip: Clip,
        dest: PathBuf,
        from_clip: bool,
        cx: &mut Context<Self>,
    ) {
        let clip = Clip {
            paths: selection_roots(clip.paths),
            cut: clip.cut,
        };
        self.run_transfer(
            PendingTransfer {
                clip,
                dest,
                clipboard: from_clip.then_some(self.ops.clip_epoch),
                expected: from_clip.then(|| self.ops.clip_sources.clone()).flatten(),
                new_folder: None,
            },
            cx,
        );
    }

    pub(in crate::ui) fn transfer_from_tray(
        &mut self,
        clip: Clip,
        dest: PathBuf,
        mut expected: MoveSources,
        cx: &mut Context<Self>,
    ) {
        let paths = selection_roots(clip.paths);
        expected.retain(&paths);
        if dest == trash_files() {
            self.trash_paths_checked(paths, Some(expected), cx);
        } else {
            self.run_transfer(
                PendingTransfer {
                    clip: Clip {
                        paths,
                        cut: clip.cut,
                    },
                    dest,
                    clipboard: None,
                    expected: Some(expected),
                    new_folder: None,
                },
                cx,
            );
        }
    }

    pub(super) fn run_transfer(&mut self, pending: PendingTransfer, cx: &mut Context<Self>) {
        let PendingTransfer {
            clip,
            dest,
            clipboard,
            expected,
            new_folder,
        } = pending;
        let receiver = self.tabs[self.tab]
            .panes
            .iter()
            .filter(|p| p.pane.dir == dest)
            .max_by_key(|p| (p.pane_id == self.pane_id) == clipboard.is_some())
            .map(|p| Destination {
                id: p.pane_id,
                generation: p.pane.generation(),
                selected: p
                    .pane
                    .selected_entries()
                    .iter()
                    .map(|e| e.path.clone())
                    .collect(),
            });
        let verb = if clip.cut { "Moving" } else { "Copying" };
        let transfer = Transfer {
            what: format!("{verb} {}", format::items(clip.paths.len())),
            first: clip
                .paths
                .first()
                .map(|p| folder_name(p))
                .unwrap_or_default(),
            dest: dest.clone(),
            resolved_dest: None,
            undoable: true,
        };
        let (sources, cut, to) = (clip.paths.clone(), clip.cut, dest.clone());
        let capture = (cut && expected.is_none()).then(|| Capture::start(sources.clone()));
        let folder = new_folder.clone();
        self.start_job(
            transfer,
            Control::new(None),
            move |control, report| {
                let expected = expected.or_else(|| capture.map(Capture::wait));
                let (batch, placed, created) = folder_move::transfer(
                    &sources,
                    &to,
                    cut,
                    expected.as_ref(),
                    folder.as_ref(),
                    control,
                    report,
                );
                (batch, placed, expected, created)
            },
            move |this, order, drive_path, (batch, placed, expected, created), cx| {
                let pending = PendingTransfer {
                    clip,
                    dest,
                    clipboard,
                    expected,
                    new_folder,
                };
                this.transferred(
                    order,
                    pending,
                    (batch, placed, created),
                    receiver,
                    drive_path,
                    cx,
                )
            },
            cx,
        );
    }

    fn transferred(
        &mut self,
        order: u64,
        mut pending: PendingTransfer,
        (mut batch, placed, created): (Batch, Vec<Placed>, Option<Placed>),
        receiver: Option<Destination>,
        drive_path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let mut expected = pending.expected.take();
        if let Some(folder) = &mut pending.new_folder {
            folder.record_cleanup &= created.is_none();
        }
        let PendingTransfer {
            clip,
            dest,
            clipboard,
            new_folder,
            ..
        } = &pending;
        // Items that failed without a copy, or that a cancel skipped, can go again.
        let retrying: Vec<_> = batch
            .failed
            .iter()
            .filter(|f| f.copy.is_none() && !f.changed)
            .map(|f| &f.source)
            .chain(&batch.skipped)
            .collect();
        let again: Vec<PathBuf> = clip
            .paths
            .iter()
            .filter(|root| expected.as_ref().is_none_or(|sources| sources.knows(root)))
            .filter(|root| retrying.iter().any(|path| path.starts_with(root)))
            .cloned()
            .collect();
        if let Some(sources) = &mut expected {
            sources.retain(&again);
        }
        // A finished cut empties the clipboard, keeping just those items.
        let current = *clipboard == Some(self.ops.clip_epoch)
            && self
                .ops
                .clip
                .as_ref()
                .is_some_and(|c| c.cut && c.paths == clip.paths);
        if clip.cut && current {
            self.ops.clip_sources = expected.clone();
            self.ops.clip = (!again.is_empty()).then(|| Clip {
                paths: again.clone(),
                cut: true,
            });
        }
        let displaced_count = batch.displaced.len();
        let undo_touches: Vec<_> = batch
            .displaced
            .iter()
            .chain(&batch.merged)
            .map(|p| (p.from.clone(), p.to.clone()))
            .collect();
        let kind = if clip.cut {
            Change::Move
        } else {
            Change::Trash
        };
        let changes: Vec<_> = batch
            .merged
            .drain(..)
            .rev()
            .map(Change::RestoreMerged)
            .chain(placed.into_iter().rev().map(kind))
            .chain(batch.displaced.drain(..).rev().map(Change::Restore))
            .chain(created.into_iter().map(Change::TrashMerged))
            .collect();
        let can_undo = !changes.is_empty();
        self.ops
            .push_undo(order, if clip.cut { "Move" } else { "Copy" }, changes);
        let (verb, past) = if clip.cut {
            ("move", "moved")
        } else {
            ("copy", "copied")
        };
        let failure = failure_text(&batch, verb, "");
        let text = if !batch.skipped.is_empty() {
            let total =
                batch.done.len() + batch.failed.len() + batch.skipped.len() + batch.existing.len();
            let stopped = if batch.done.is_empty() && batch.failed.is_empty() && !can_undo {
                format!("{} cancelled. No files changed.", capitalize(verb))
            } else {
                let n = batch.done.len();
                format!("Stopped. {n} of {total} {past} to {}.", folder_name(dest))
            };
            Some((stopped, "Restart"))
        } else {
            failure.clone().map(|text| (text, "Retry"))
        };
        match text {
            Some((mut text, label)) if !again.is_empty() => {
                if label == "Restart" {
                    if let Some(failure) = failure {
                        text = format!("{text} {failure}");
                    }
                }
                let again = Again::Transfer(pending.for_retry(again, expected));
                self.add_failed(text, label, again, cx);
            }
            Some((text, _)) => self.show_notice(text, true, cx),
            None => {
                let sources: Vec<PathBuf> = batch.done.iter().map(|(s, _)| s.clone()).collect();
                let renamed = batch
                    .done
                    .iter()
                    .any(|(from, to)| from.file_name() != to.file_name());
                let mut text = Vec::new();
                if !sources.is_empty() || batch.existing.is_empty() {
                    text.push(format!(
                        "{} {} to {}",
                        capitalize(past),
                        what(&sources),
                        folder_name(dest)
                    ));
                }
                if renamed {
                    text.push("Kept both versions".into());
                }
                if !batch.existing.is_empty() {
                    text.push(format!(
                        "Skipped {} already in {}",
                        what(&batch.existing),
                        folder_name(dest)
                    ));
                }
                let on_drive = self.drive_for(&drive_path).is_some();
                if !sources.is_empty() || can_undo {
                    let status = format!(
                        "{} {}",
                        capitalize(past),
                        format::items(sources.len().max(undo_touches.len()))
                    );
                    self.ops.queue_status = status.clone();
                    self.flash_drive(drive_path, status, can_undo.then_some(order), cx);
                }
                if !on_drive || renamed || !batch.existing.is_empty() {
                    self.post_notice(
                        text.join(". "),
                        false,
                        (can_undo && !on_drive).then_some(order),
                        cx,
                    );
                }
            }
        }
        let created_folder = new_folder.as_ref().filter(|_| {
            can_undo
                && batch.failed.is_empty()
                && batch.skipped.is_empty()
                && batch.existing.is_empty()
        });
        let (displaced, merged) = undo_touches.split_at(displaced_count);
        self.settings_moved(displaced, cx);
        if clip.cut {
            self.settings_moved(&batch.done, cx);
        }
        self.settings_moved(merged, cx);
        let pick: Vec<_> = batch.done.iter().map(|(_, to)| to.clone()).collect();
        let mut touched = touched(&batch, dest);
        if !undo_touches.is_empty() {
            touched.push(trash_files());
            touched.extend(
                undo_touches
                    .iter()
                    .flat_map(|(from, to)| [from, to])
                    .filter_map(|path| path.parent().map(Path::to_path_buf)),
            );
        }
        self.invalidate_sizes(&touched, cx);
        for id in self.pane_ids() {
            self.with_pane(id, |this| {
                let reveal = receiver.as_ref().is_some_and(|r| {
                    r.id == id
                        && r.generation == this.pane.generation()
                        && r.selected == this.selected_paths()
                });
                if let Some(folder) = created_folder.filter(|folder| {
                    folder.pane == id && folder.parent == this.pane.dir && this.edit.is_none()
                }) {
                    this.pane.filter.clear();
                    this.rename_when_shown(dest.clone(), cx);
                    this.refresh_pane_after(
                        std::slice::from_ref(&folder.parent),
                        std::slice::from_ref(dest),
                        cx,
                    );
                } else {
                    this.refresh_pane_after(&touched, if reveal { &pick } else { &[] }, cx);
                }
            });
        }
    }
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    chars
        .next()
        .map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lark::ops::{self, Conflict};
    use std::sync::Arc;

    #[test]
    fn queued_move_keeps_items_replaced_while_waiting_or_at_the_name_prompt() {
        let dir = std::env::temp_dir().join(format!("lark-queued-move-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (src, dest) = (dir.join("src"), dir.join("dest"));
        for d in [&src, &dest] {
            std::fs::create_dir_all(d).unwrap();
        }
        let (a, b) = (src.join("a"), src.join("b"));
        for (path, text) in [(&a, "a"), (&b, "b"), (&dest.join("b"), "taken")] {
            std::fs::write(path, text).unwrap();
        }
        let replace = |path: &Path| {
            let mut saved = path.as_os_str().to_owned();
            saved.push(".saved");
            std::fs::rename(path, saved).unwrap();
            std::fs::write(path, "replacement").unwrap();
        };

        let capture = Capture::start(vec![a.clone(), b.clone()]);
        while !capture.0.is_finished() {
            std::thread::yield_now();
        }
        replace(&a);
        let control = Arc::new(Control::new(None));
        let worker = {
            let (control, sources, dest) =
                (control.clone(), vec![a.clone(), b.clone()], dest.clone());
            std::thread::spawn(move || {
                let expected = capture.wait();
                ops::transfer_tracked(&sources, &dest, true, Some(&expected), &control, |_, _| {}).0
            })
        };
        while control.taken().is_none() {
            std::thread::yield_now();
        }
        replace(&b);
        control.choose_for(Conflict::KeepBoth, true);
        let batch = worker.join().unwrap();

        assert!(batch.done.is_empty());
        assert!(batch.failed.iter().all(|f| f.changed));
        assert_eq!(batch.failed.len(), 2);
        for path in [&a, &b] {
            assert_eq!(std::fs::read_to_string(path).unwrap(), "replacement");
        }
        assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
