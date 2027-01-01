//! File actions: new folder, copy, cut and paste, Trash, putting items back,
//! and Ctrl+Z, which takes back copies, moves and trashing in the order they
//! were started. Transfers run one at a time from a queue, with
//! progress, Pause and Cancel, and ask whether to keep both or skip items whose
//! names are taken. `lark::ops` does the work on workers. Results reread the
//! folders they touched, and failures stay with Retry until dismissed.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gpui::{actions, prelude::*, Context, Div, FutureExt, Stateful};
use lark::ops::{self, Batch, Change, Conflict, Control, MoveSources, Placed, Restored};

mod clipboard;
pub(super) mod dialogs;
mod folder_move;
mod history;
mod queue;
mod transfer;
mod transfers;
mod trash;
use crate::browse::format;
use crate::browse::pane::Pick;
use crate::browse::tagged;
use folder_move::{folder_identity_at, NewFolderMove, PendingTransfer};
use queue::{Job, Queue, Transfer};
use transfers::Flash;
pub(super) use trash::{trash_spot, TrashSpot};

use super::browser::{trash_files, Browser};
use super::panes::PaneId;

actions!(
    lark,
    [
        NewFolder,
        Rename,
        EditLocation,
        HoldSelection,
        DropTray,
        CopySelection,
        CutSelection,
        Paste,
        MoveToTrash,
        DeletePermanently,
        Undo,
        Redo,
    ]
);

// Their keys are bound in `keymap.rs`, with every other binding.

/// Items copied or cut, waiting for a paste.
#[derive(Clone)]
pub(super) struct Clip {
    pub paths: Vec<PathBuf>,
    pub cut: bool,
}

/// Spawns a queued job's worker once it reaches the front.
type Starter = Box<dyn FnOnce(&mut Context<Browser>)>;

/// What Ctrl+Z takes back, in the order the actions started.
struct UndoEntry {
    order: u64,
    action: &'static str,
    changes: Vec<Change>,
}

/// A failure kept as a card until it is retried or dismissed.
struct Failed {
    id: u64,
    text: String,
    label: &'static str,
    again: Again,
}

enum Again {
    Transfer(PendingTransfer),
    Trash(Vec<PathBuf>, MoveSources),
    /// Takes back the undo entry of this order again.
    History {
        order: u64,
        redo: bool,
    },
}

const NOTHING_TO_PASTE: &str = "Nothing to paste. Copy or cut items first.";

/// Failure cards kept at once; older ones give way.
const MAX_FAILED: usize = 3;

#[derive(Default)]
pub(super) struct Ops {
    clip: Option<Clip>,
    /// The paths of a cut `clip`, which every cell of a frame looks up.
    cut: HashSet<PathBuf>,
    clip_epoch: u64,
    can_paste_system: bool,
    clip_sources: Option<MoveSources>,
    /// The URI list Lark last published, including its unique marker.
    owned: Option<Vec<u8>>,
    clip_publishing: Option<async_channel::Receiver<()>>,
    /// Oldest action first.
    undo: Vec<UndoEntry>,
    redo: Vec<UndoEntry>,
    replaying: bool,
    history_revision: u64,
    pub(super) dialog: Option<dialogs::FileDialog>,
    sizes: dialogs::Sizes,
    templates: Vec<PathBuf>,
    jobs: Queue<Starter>,
    flashes: Vec<Flash>,
    queue_status: String,
    last_job: u64,
    failed: Vec<Failed>,
    ids: u64,
}

impl Ops {
    pub(super) fn clip(&self) -> Option<&Clip> {
        self.clip.as_ref()
    }

    /// The only way to change `clip`, so `cut` always matches it.
    fn set_clip(&mut self, clip: Option<Clip>) {
        self.cut = match &clip {
            Some(clip) if clip.cut => clip.paths.iter().cloned().collect(),
            _ => HashSet::new(),
        };
        self.clip = clip;
    }

    pub(super) fn is_cut(&self, path: &Path) -> bool {
        self.cut.contains(path)
    }

    pub(super) fn running_id(&self) -> Option<u64> {
        self.jobs.iter().next().map(|job| job.id)
    }

    pub(super) fn failure_id(&self) -> Option<u64> {
        self.failed.first().map(|f| f.id)
    }

    /// A fresh id, which also orders actions by when they started.
    fn next_id(&mut self) -> u64 {
        self.ids += 1;
        self.ids
    }

    fn push_undo(&mut self, order: u64, action: &'static str, changes: Vec<Change>) {
        if changes.is_empty() {
            return;
        }
        self.redo.clear();
        self.history_revision += 1;
        insert_undo(
            &mut self.undo,
            UndoEntry {
                order,
                action,
                changes,
            },
        );
    }

    fn take_undo(&mut self, order: u64) -> Option<UndoEntry> {
        let at = self.undo.iter().position(|u| u.order == order)?;
        Some(self.undo.remove(at))
    }

    fn record_restored(&mut self, order: u64, restored: &Restored) {
        if restored.is_empty() {
            return;
        }
        for entry in self
            .undo
            .iter_mut()
            .take_while(|entry| entry.order < order)
            .chain(&mut self.redo)
        {
            for change in &mut entry.changes {
                change.update(restored);
            }
        }
    }
}

fn insert_undo(stack: &mut Vec<UndoEntry>, entry: UndoEntry) {
    const LIMIT: usize = 100;
    let at = stack.partition_point(|u| u.order <= entry.order);
    stack.insert(at, entry);
    if stack.len() > LIMIT {
        stack.remove(0);
    }
}

/// How often a running transfer's progress is drawn.
const SAMPLE: Duration = Duration::from_millis(100);

/// Bytes copied so far, shared between a transfer worker and the UI.
#[derive(Default)]
struct Progress {
    done: AtomicU64,
    total: AtomicU64,
}

impl Browser {
    pub(super) fn on_file_actions(
        &self,
        root: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        root.on_action(cx.listener(|this, _: &NewFolder, _, cx| this.new_folder(cx)))
            .on_action(cx.listener(|this, _: &Rename, window, cx| {
                if this.pane.selected.len() > 1 && !this.in_trash() {
                    this.begin_batch(window, cx);
                } else {
                    this.begin_rename(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &EditLocation, _, cx| this.begin_location(cx)))
            .on_action(
                cx.listener(|this, _: &HoldSelection, window, cx| this.hold_selection(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &DropTray, window, cx| this.drop_here(false, window, cx)),
            )
            .on_action(cx.listener(|this, _: &CopySelection, _, cx| this.copy_selection(false, cx)))
            .on_action(cx.listener(|this, _: &CutSelection, _, cx| this.copy_selection(true, cx)))
            .on_action(cx.listener(|this, _: &Paste, _, cx| this.paste(cx)))
            .on_action(cx.listener(|this, _: &MoveToTrash, _, cx| this.move_to_trash(cx)))
            .on_action(cx.listener(|this, _: &DeletePermanently, window, cx| {
                this.confirm_delete(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Undo, _, cx| this.undo(cx)))
            .on_action(cx.listener(|this, _: &Redo, _, cx| this.redo(cx)))
    }

    pub(super) fn in_trash(&self) -> bool {
        trash_spot(&self.pane.dir) != TrashSpot::Outside
    }

    /// True in a tag location or Recent, which list paths from many
    /// folders but hold no files.
    pub(super) fn in_tag_location(&self) -> bool {
        tagged::is_virtual(&self.pane.dir)
    }

    pub(super) fn selected_paths(&self) -> Vec<PathBuf> {
        self.pane.selected_paths()
    }

    /// Runs blocking `work` on a worker, then `done` with its result.
    pub(super) fn run<R: Send + 'static>(
        &mut self,
        work: impl FnOnce() -> R + Send + 'static,
        done: impl FnOnce(&mut Self, R, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { work() }).await;
            this.update(cx, |this, cx| done(this, result, cx)).ok();
        })
        .detach();
    }

    /// Refreshes every pane, in every tab, after an operation changed the
    /// folders in `touched`.
    pub(super) fn refresh_after(
        &mut self,
        touched: &[PathBuf],
        pick: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.invalidate_sizes(touched, cx);
        for id in self.pane_ids() {
            self.with_pane(id, |this| this.refresh_pane_after(touched, &pick, cx));
        }
        self.load_places(cx);
    }

    /// Rereads the pane's folder when `touched` includes it, selecting the
    /// paths in `pick` that it holds, and refreshes columns.
    fn refresh_pane_after(
        &mut self,
        touched: &[PathBuf],
        pick: &[PathBuf],
        cx: &mut Context<Self>,
    ) {
        if self.pane.home_search.is_some() {
            self.reload_folder(None, cx);
        } else if touched.contains(&self.pane.dir) {
            let dir = &self.pane.dir;
            let pick: Vec<PathBuf> = pick
                .iter()
                .filter(|p| p.parent() == Some(dir.as_path()))
                .cloned()
                .collect();
            let pick = (!pick.is_empty()).then_some(Pick::Paths(pick));
            self.reload_folder(pick, cx);
        } else {
            self.columns.clear();
            self.sync_columns(cx);
        }
    }

    // ----- Clipboard -----

    pub(super) fn copy_selection(&mut self, cut: bool, cx: &mut Context<Self>) {
        let paths = selection_roots(self.selected_paths());
        if paths.is_empty() {
            return;
        }
        if cut && self.in_trash() {
            let text = "Put items back before moving them out of the Trash.";
            return self.show_notice(text.into(), true, cx);
        }
        let verb = if cut { "cut" } else { "copied" };
        let text = format!("{} {verb}. Paste with Ctrl+V.", what(&paths));
        self.ops.clip_epoch += 1;
        self.ops.clip_sources = None;
        self.ops.set_clip(Some(Clip { paths, cut }));
        self.publish_clip(cx);
        self.show_paste_hint(text, cx);
    }

    /// Pastes Lark's clip, or files another app copied. On Wayland this reads
    /// the system clipboard on a worker first.
    pub(super) fn paste(&mut self, cx: &mut Context<Self>) {
        if self.ops.clip.is_none() && !clipboard::available() {
            return self.show_notice(NOTHING_TO_PASTE.into(), false, cx);
        }
        if self.in_trash() {
            let text = "Items can't be pasted into the Trash. Use Move to Trash.";
            return self.show_notice(text.into(), true, cx);
        }
        if self.in_tag_location() || self.pane.home_search.is_some() {
            let text = "Open a folder before pasting.";
            return self.show_notice(text.into(), true, cx);
        }
        self.paste_into(self.pane.dir.clone(), cx);
    }

    pub(super) fn can_paste(&self) -> bool {
        if clipboard::available() && self.ops.clip_publishing.is_none() {
            self.ops.can_paste_system
        } else {
            self.ops
                .clip
                .as_ref()
                .is_some_and(|clip| !clip.paths.is_empty())
        }
    }

    pub(super) fn paste_into(&mut self, dest: PathBuf, cx: &mut Context<Self>) {
        self.end_paste_hint(cx);
        let read_system = clipboard::available();
        match self.ops.clip.clone() {
            Some(clip) if !read_system => self.transfer(clip, dest, true, cx),
            _ => self.paste_from_system(dest, cx),
        }
    }

    /// Queues `work`. Once earlier jobs finish, runs it on
    /// a worker under `control`, then `done` with the job's id, which orders it
    /// among actions.
    fn start_job<R: Send + 'static>(
        &mut self,
        transfer: Transfer,
        control: Control,
        work: impl FnOnce(&Control, &mut dyn FnMut(u64, u64)) -> R + Send + 'static,
        done: impl FnOnce(&mut Self, u64, PathBuf, R, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let id = self.ops.next_id();
        let control = Arc::new(control);
        let worker_control = control.clone();
        let dest = transfer.dest.clone();
        let start: Starter =
            Box::new(move |cx| Self::spawn_job(id, dest, worker_control, work, done, cx));
        self.ops.last_job = id;
        self.ops.queue_status.clear();
        self.ops.jobs.push(Job::new(id, transfer, control, start));
        self.start_next_job(cx);
        cx.notify();
    }

    fn start_next_job(&mut self, cx: &mut Context<Self>) {
        if let Some(start) = self.ops.jobs.next() {
            start(cx);
        }
    }

    fn spawn_job<R: Send + 'static>(
        id: u64,
        dest: PathBuf,
        control: Arc<Control>,
        work: impl FnOnce(&Control, &mut dyn FnMut(u64, u64)) -> R + Send + 'static,
        done: impl FnOnce(&mut Self, u64, PathBuf, R, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let progress = Arc::new(Progress::default());
        cx.spawn(async move |this, cx| {
            let drive_path = cx
                .background_executor()
                .spawn(async move { transfers::resolve_destination(dest) })
                .await;
            if this
                .update(cx, |this, cx| {
                    if let Some(job) = this.ops.jobs.get_mut(id) {
                        job.transfer.resolved_dest = Some(drive_path.clone());
                        cx.notify();
                    }
                })
                .is_err()
            {
                return;
            }
            let mut worker = pin!({
                let progress = progress.clone();
                cx.background_executor().spawn(async move {
                    work(&control, &mut |done, total| {
                        progress.done.store(done, Ordering::Relaxed);
                        progress.total.store(total, Ordering::Relaxed);
                    })
                })
            });
            let result = loop {
                let executor = cx.background_executor();
                if let Ok(result) = worker.as_mut().with_timeout(SAMPLE, executor).await {
                    break result;
                }
                let done = progress.done.load(Ordering::Relaxed);
                let total = progress.total.load(Ordering::Relaxed);
                let shown = this.update(cx, |this, cx| {
                    let on_screen = this.job_on_screen(id);
                    let Some(job) = this.ops.jobs.get_mut(id) else {
                        return;
                    };
                    if job.sample(std::time::Instant::now(), done, total, on_screen) {
                        cx.notify();
                    }
                    if !job.prompted && job.control.taken().is_some() {
                        job.prompted = true;
                        if !this.tabs[this.tab].queue {
                            this.toggle_queue(cx);
                        }
                        cx.notify();
                    }
                });
                // The transfer outlives its window.
                if shown.is_err() {
                    break worker.await;
                }
            };
            this.update(cx, |this, cx| {
                this.ops.jobs.finish(id);
                this.ops.queue_status.clear();
                done(this, id, drive_path, result, cx);
                this.start_next_job(cx);
                this.close_empty_queue_later(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ----- New folder -----

    pub(super) fn new_folder(&mut self, cx: &mut Context<Self>) {
        if self.in_trash() {
            let text = "New folders can't be made in the Trash.";
            return self.show_notice(text.into(), true, cx);
        }
        if self.in_tag_location() || self.pane.home_search.is_some() {
            let text = "Open a folder before creating a new folder.";
            return self.show_notice(text.into(), true, cx);
        }
        let dir = self.pane.dir.clone();
        let parent = dir.clone();
        let order = self.history_order();
        self.run(
            move || {
                ops::new_folder(&parent, "New Folder").map(|path| Placed::new(path.clone(), path))
            },
            move |this, result, cx| match result {
                Ok(placed) => {
                    let path = placed.to.clone();
                    this.record_history(order, vec![Change::Trash(placed)]);
                    if this.pane.dir == dir {
                        this.pane.filter.clear();
                        this.rename_when_shown(path.clone(), cx);
                    }
                    this.refresh_after(&[dir], vec![path], cx);
                }
                Err(e) => this.show_notice(e, true, cx),
            },
            cx,
        );
    }

    pub(super) fn move_to_new_folder(&mut self, cx: &mut Context<Self>) {
        if !self.writable() {
            return;
        }
        let paths = selection_roots(self.selected_paths());
        if paths.len() < 2 {
            return;
        }
        let clip = Clip {
            paths: paths.clone(),
            cut: true,
        };
        let dir = self.pane.dir.clone();
        let parent = dir.clone();
        let id = self.pane_id;
        self.run(
            move || {
                let sources = MoveSources::capture(&paths);
                let path = ops::new_folder(&parent, "New Folder")?;
                let identity = folder_identity_at(&path).ok_or("The new folder disappeared")?;
                Ok::<_, String>((path, identity, sources))
            },
            move |b, result, cx| match result {
                Ok((dest, identity, sources)) => b.run_transfer(
                    PendingTransfer {
                        clip,
                        dest,
                        clipboard: None,
                        expected: Some(sources),
                        new_folder: Some(NewFolderMove {
                            pane: id,
                            parent: dir,
                            identity,
                            record_cleanup: true,
                        }),
                    },
                    cx,
                ),
                Err(e) => b.show_notice(e, true, cx),
            },
            cx,
        );
    }

    // ----- Queue controls and retries -----

    /// A waiting job starts at once, already cancelled, so it reports that
    /// nothing changed and keeps its Restart or undo entry.
    fn cancel_job(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(start) = self.ops.jobs.cancel(id) {
            start(cx);
        }
        cx.notify();
    }

    fn pause_job(&mut self, id: u64, paused: bool, cx: &mut Context<Self>) {
        if let Some(job) = self.ops.jobs.get_mut(id) {
            job.control.set_paused(paused);
            cx.notify();
        }
    }

    fn choose_conflict(&mut self, id: u64, conflict: Conflict, cx: &mut Context<Self>) {
        if let Some(job) = self.ops.jobs.get_mut(id) {
            job.control.choose_for(conflict, job.apply_remaining);
            job.apply_remaining = false;
            cx.notify();
        }
    }

    fn add_failed(
        &mut self,
        text: String,
        label: &'static str,
        again: Again,
        cx: &mut Context<Self>,
    ) {
        let id = self.ops.next_id();
        self.ops.failed.push(Failed {
            id,
            text,
            label,
            again,
        });
        let extra = self.ops.failed.len().saturating_sub(MAX_FAILED);
        self.ops.failed.drain(..extra);
        cx.notify();
    }

    fn retry(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(at) = self.ops.failed.iter().position(|f| f.id == id) else {
            return;
        };
        match self.ops.failed.remove(at).again {
            Again::Transfer(pending) => self.run_transfer(pending, cx),
            Again::Trash(paths, expected) => self.trash_paths_checked(paths, Some(expected), cx),
            Again::History { order, redo } => self.history_by_order(order, redo, cx),
        }
    }
}

/// A recursive search can select both a folder and its contents. Operate
/// on each subtree once, without resolving symlinks or changing item order.
fn selection_roots(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    if paths.len() < 2 {
        return paths;
    }
    let selected: HashSet<_> = paths.iter().map(PathBuf::as_path).collect();
    let mut seen = HashSet::new();
    paths
        .iter()
        .filter(|p| {
            seen.insert(p.as_path())
                && !p
                    .ancestors()
                    .skip(1)
                    .any(|parent| selected.contains(parent))
        })
        .cloned()
        .collect()
}

/// The folders `batch` changed: `dest` and the parents of every path in it.
fn touched(batch: &Batch, dest: &Path) -> Vec<PathBuf> {
    let paths = batch
        .done
        .iter()
        .flat_map(|(from, to)| [from, to])
        .chain(batch.failed.iter().map(|f| &f.source));
    std::iter::once(dest)
        .chain(paths.filter_map(|p| p.parent()))
        .map(Path::to_path_buf)
        .collect()
}

/// Drops items put back from the Trash by hand from the undo list.
fn forget_restored(undo: &mut Vec<UndoEntry>, batch: &Batch) {
    let restored = batch.done.iter().map(|(from, _)| from.as_path()).collect();
    for entry in undo.iter_mut() {
        entry.changes.retain(|change| !change.restores(&restored));
    }
    undo.retain(|entry| !entry.changes.is_empty());
}

/// "Couldn't copy 2 of 5 items. <first error>", or the error alone for a
/// single item. `None` when nothing failed.
fn failure_text(batch: &Batch, verb: &str, suffix: &str) -> Option<String> {
    let first = batch.failed.first()?;
    let total = batch.done.len() + batch.failed.len();
    Some(if total == 1 {
        first.error.clone()
    } else {
        let failed = batch.failed.len();
        format!(
            "Couldn't {verb} {failed} of {total} items{suffix}. {}",
            first.error
        )
    })
}

/// "photo.jpg" for one path, "3 items" for more.
pub(super) fn what(paths: &[PathBuf]) -> String {
    match paths {
        [one] => format::file_name(one),
        _ => format::items(paths.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_search_results_transfer_only_once() {
        let paths = ["/a/b/file", "/ab", "/a", "/a/b", "/ab"];
        assert_eq!(
            selection_roots(paths.map(PathBuf::from).to_vec()),
            [PathBuf::from("/ab"), PathBuf::from("/a")]
        );
    }

    #[test]
    fn only_a_cut_marks_its_paths_and_a_new_clip_replaces_them() {
        let mut ops = Ops::default();
        let clip = |path: &str, cut| {
            Some(Clip {
                paths: vec![path.into()],
                cut,
            })
        };
        let marked = |ops: &Ops| ["/a/x", "/a/y"].map(|p| ops.is_cut(Path::new(p)));
        ops.set_clip(clip("/a/x", true));
        assert_eq!(marked(&ops), [true, false]);
        ops.set_clip(clip("/a/y", true));
        assert_eq!(marked(&ops), [false, true]);
        ops.set_clip(clip("/a/y", false));
        assert_eq!(marked(&ops), [false, false]);
        ops.set_clip(clip("/a/x", true));
        ops.set_clip(None);
        assert_eq!(marked(&ops), [false, false]);
    }

    #[test]
    fn partial_failures_name_the_first_error() {
        let mut batch = Batch::default();
        batch.done.push(("/a/x".into(), "/b/x".into()));
        assert_eq!(failure_text(&batch, "copy", ""), None);
        batch.failed.push(ops::Failure::new(
            Path::new("/a/y"),
            "Cannot copy /a/y: Permission denied".into(),
        ));
        assert_eq!(
            failure_text(&batch, "move", " to the Trash").unwrap(),
            "Couldn't move 1 of 2 items to the Trash. Cannot copy /a/y: Permission denied"
        );
        assert_eq!(
            touched(&batch, Path::new("/b"))[..2],
            ["/b", "/a"].map(PathBuf::from)
        );
    }

    #[test]
    fn undo_list_keeps_action_order_and_forgets_put_back_items() {
        let mut ops = Ops::default();
        let trash = |p: &[&str]| {
            p.iter()
                .map(|p| Change::Restore(Placed::new((*p).into(), (*p).into())))
                .collect()
        };
        let (first, second) = (ops.next_id(), ops.next_id());
        // The later action finishes first; Ctrl+Z still takes it back first.
        ops.push_undo(second, "Trash", trash(&["/t/b"]));
        ops.push_undo(first, "Trash", trash(&["/t/a", "/t/old"]));
        ops.push_undo(ops.ids + 1, "Trash", trash(&[]));
        let orders: Vec<u64> = ops.undo.iter().map(|u| u.order).collect();
        assert_eq!(orders, [first, second], "empty steps are dropped");

        let restored = |from: &str| Batch {
            done: vec![(from.into(), "/home/u/x".into())],
            ..Batch::default()
        };
        forget_restored(&mut ops.undo, &restored("/t/b"));
        forget_restored(&mut ops.undo, &restored("/t/old"));
        assert_eq!(ops.undo.len(), 1);
        assert!(
            matches!(&ops.undo[0].changes[..], [Change::Restore(p)] if p.to == Path::new("/t/a"))
        );
        assert!(ops.take_undo(second).is_none());
        assert!(ops.take_undo(first).is_some());
    }
}
