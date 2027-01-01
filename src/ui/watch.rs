//! Refreshes the folders on screen when something outside Lark changes them.
//!
//! A worker thread watches those folders with inotify and reports which ones
//! changed once they have been quiet for a moment. The browser rereads each in
//! place, so scroll, selection and a rename in progress survive. Lark's own
//! operations reload with their own selection; the reread that their events
//! cause afterwards finds the same entries and keeps that selection.

use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use gpui::Context;

use crate::browse::listing::read_listing;
use crate::browse::pane::{visible_order, Status};
use crate::browse::tags;

use super::browser::{Browser, Column};
use super::panes::{PaneId, PaneView};

/// How long a folder must be quiet before it is reported.
const QUIET: Duration = Duration::from_millis(150);
/// Longest a folder that keeps changing waits to be reported.
const MAX_WAIT: Duration = Duration::from_secs(1);
/// How often a pane that is loading or renaming checks whether it is free.
const RETRY: Duration = Duration::from_millis(300);

const MASK: u32 = libc::IN_CREATE
    | libc::IN_DELETE
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO
    | libc::IN_CLOSE_WRITE
    | libc::IN_ATTRIB
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF
    | libc::IN_ONLYDIR;

/// The handle to the watching thread. Dropping it stops the thread.
pub(super) struct DirWatch {
    dirs: Option<mpsc::Sender<HashSet<PathBuf>>>,
    wake: Arc<File>,
}

impl DirWatch {
    /// Starts the thread. The receiver yields batches of changed folders.
    pub(super) fn start() -> io::Result<(Self, async_channel::Receiver<Vec<PathBuf>>)> {
        // SAFETY: plain syscalls; each returned descriptor is owned once.
        let inotify = unsafe { owned(libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC)) }?;
        let wake = unsafe { owned(libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC)) }?;
        let wake = Arc::new(wake);
        let (dirs, wanted) = mpsc::channel();
        let (changed, changes) = async_channel::unbounded();
        let worker = Worker {
            inotify,
            wake: wake.clone(),
            wanted,
            changed,
            dirs: HashSet::new(),
            watches: HashMap::new(),
        };
        std::thread::Builder::new()
            .name("lark-watch".into())
            .spawn(move || worker.run())?;
        let watch = DirWatch {
            dirs: Some(dirs),
            wake,
        };
        Ok((watch, changes))
    }

    /// Watches exactly `dirs` from now on.
    pub(super) fn set(&self, dirs: HashSet<PathBuf>) {
        if self.dirs.as_ref().is_some_and(|d| d.send(dirs).is_ok()) {
            self.poke();
        }
    }

    fn poke(&self) {
        let _ = (&*self.wake).write(&1u64.to_ne_bytes());
    }
}

impl Drop for DirWatch {
    fn drop(&mut self) {
        // The worker exits when it wakes to a closed channel.
        self.dirs = None;
        self.poke();
    }
}

/// Wraps a new descriptor, or the error when the call returned -1.
unsafe fn owned(fd: libc::c_int) -> io::Result<File> {
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(File::from(OwnedFd::from_raw_fd(fd)))
}

fn remove_watch(inotify: &File, wd: libc::c_int) {
    // SAFETY: a plain syscall. It fails harmlessly for a watch already gone.
    unsafe { libc::inotify_rm_watch(inotify.as_raw_fd(), wd) };
}

struct Worker {
    inotify: File,
    wake: Arc<File>,
    wanted: mpsc::Receiver<HashSet<PathBuf>>,
    changed: async_channel::Sender<Vec<PathBuf>>,
    dirs: HashSet<PathBuf>,
    /// The paths each watch stands for. Links to one folder share its watch.
    watches: HashMap<libc::c_int, Vec<PathBuf>>,
}

impl Worker {
    fn run(mut self) {
        let mut changed = HashSet::new();
        let (mut first, mut last) = (Instant::now(), Instant::now());
        loop {
            let due = (last + QUIET).min(first + MAX_WAIT);
            let timeout = if changed.is_empty() {
                -1
            } else {
                due.saturating_duration_since(Instant::now()).as_millis() as libc::c_int + 1
            };
            let mut fds =
                [self.inotify.as_raw_fd(), self.wake.as_raw_fd()].map(|fd| libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                });
            // SAFETY: `fds` is a valid array of two pollfds.
            unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout) };
            if fds[1].revents != 0 {
                let _ = (&*self.wake).read(&mut [0; 8]);
                if !self.update_watches() {
                    return;
                }
            }
            if fds[0].revents != 0 {
                let was_empty = changed.is_empty();
                self.read_events(&mut changed);
                if !changed.is_empty() {
                    last = Instant::now();
                    if was_empty {
                        first = last;
                    }
                }
            }
            let due = (last + QUIET).min(first + MAX_WAIT);
            if !changed.is_empty() && Instant::now() >= due {
                // A folder that was replaced is watched again before its reread.
                self.add_watches();
                let batch = changed.drain().collect();
                if self.changed.send_blocking(batch).is_err() {
                    return;
                }
            }
        }
    }

    /// Applies the newest wanted set. False once the browser is gone.
    fn update_watches(&mut self) -> bool {
        let mut wanted = None;
        loop {
            match self.wanted.try_recv() {
                Ok(dirs) => wanted = Some(dirs),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return false,
            }
        }
        let Some(wanted) = wanted else {
            return true;
        };
        self.dirs = wanted;
        let inotify = &self.inotify;
        self.watches.retain(|&wd, dirs| {
            dirs.retain(|dir| self.dirs.contains(dir));
            if dirs.is_empty() {
                remove_watch(inotify, wd);
            }
            !dirs.is_empty()
        });
        self.add_watches();
        true
    }

    /// Watches the wanted folders that have no watch and exist.
    fn add_watches(&mut self) {
        let watched: HashSet<PathBuf> = self.watches.values().flatten().cloned().collect();
        for dir in self.dirs.difference(&watched) {
            let Ok(path) = CString::new(dir.as_os_str().as_bytes()) else {
                continue;
            };
            // SAFETY: `path` is NUL-terminated. Fails for virtual places such
            // as tag locations, which then go unwatched.
            let wd =
                unsafe { libc::inotify_add_watch(self.inotify.as_raw_fd(), path.as_ptr(), MASK) };
            if wd >= 0 {
                self.watches.entry(wd).or_default().push(dir.clone());
            }
        }
    }

    /// Adds the folders named by pending events to `changed`.
    fn read_events(&mut self, changed: &mut HashSet<PathBuf>) {
        const HEADER: usize = std::mem::size_of::<libc::inotify_event>();
        let mut buf = [0u8; 16 * 1024];
        while let Ok(n @ 1..) = (&self.inotify).read(&mut buf) {
            let mut at = 0;
            while at + HEADER <= n {
                // SAFETY: the kernel writes whole events; the header fits.
                let event: libc::inotify_event =
                    unsafe { std::ptr::read_unaligned(buf[at..].as_ptr().cast()) };
                at += HEADER + event.len as usize;
                if event.mask & libc::IN_Q_OVERFLOW != 0 {
                    changed.extend(self.watches.values().flatten().cloned());
                } else if event.mask & (libc::IN_IGNORED | libc::IN_MOVE_SELF) != 0 {
                    // The folder is gone, no longer wanted, or under another path,
                    // where its watch would follow it.
                    if let Some(dirs) = self.watches.remove(&event.wd) {
                        remove_watch(&self.inotify, event.wd);
                        changed.extend(dirs);
                    }
                } else {
                    changed.extend(self.watches.get(&event.wd).into_iter().flatten().cloned());
                }
            }
        }
    }
}

/// The browser's side of watching. Folders are tracked per pane, since two
/// panes may show the same folder in different states.
#[derive(Default)]
pub(super) struct Watch {
    worker: Option<DirWatch>,
    /// Folders the worker was last asked to watch.
    watched: HashSet<PathBuf>,
    /// Folders that changed and still need a reread.
    stale: HashSet<(PaneId, PathBuf)>,
    /// Folders being reread, or waiting for their pane to be free.
    busy: HashSet<(PaneId, PathBuf)>,
}

/// What a stale folder needs now.
enum Reread {
    Pane,
    Column,
    Later,
    Skip,
}

/// The folders pane `p` shows: its own and its Miller columns.
fn shown(p: &PaneView) -> impl Iterator<Item = &PathBuf> {
    std::iter::once(&p.pane.dir).chain(p.columns.keys())
}

impl Watch {
    /// Asks for every folder again on the next render. One that was missing may
    /// be back.
    pub(super) fn renew(&mut self) {
        self.watched.clear();
    }
}

impl Browser {
    /// Starts the worker and rereads the folders it reports.
    pub(super) fn start_watching(&mut self, cx: &mut Context<Self>) {
        let (worker, changes) = match DirWatch::start() {
            Ok(started) => started,
            Err(e) => return eprintln!("lark: cannot watch folders for changes: {e}"),
        };
        self.watch.worker = Some(worker);
        cx.spawn(async move |this, cx| {
            while let Ok(dirs) = changes.recv().await {
                if this
                    .update(cx, |this, cx| this.dirs_changed(&dirs, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    /// Points the worker at the folders of every open pane. Cheap when they
    /// are unchanged, so it runs on every render.
    pub(super) fn sync_watch(&mut self) {
        let recent = crate::browse::recent::location();
        let data = crate::browse::recent::file().and_then(|path| path.parent().map(Path::to_owned));
        let dirs: HashSet<PathBuf> = self
            .panes()
            .flat_map(shown)
            .filter_map(|dir| {
                if *dir == recent {
                    data.clone()
                } else {
                    Some(dir.clone())
                }
            })
            .collect();
        if dirs != self.watch.watched {
            if let Some(worker) = &self.watch.worker {
                worker.set(dirs.clone());
            }
            self.watch.watched = dirs;
        }
    }

    fn panes(&self) -> impl Iterator<Item = &PaneView> {
        let panes = self.tabs.iter().flat_map(|t| &t.panes);
        panes.filter(|p| !p.unread)
    }

    fn dirs_changed(&mut self, dirs: &[PathBuf], cx: &mut Context<Self>) {
        let recent = crate::browse::recent::location();
        let recent_changed = crate::browse::recent::file()
            .and_then(|file| {
                file.parent()
                    .map(|parent| dirs.iter().any(|dir| dir == parent))
            })
            .unwrap_or(false);
        let keys: Vec<(PaneId, PathBuf)> = self
            .panes()
            .flat_map(|p| {
                shown(p)
                    .filter(|d| dirs.contains(d) || (recent_changed && **d == recent))
                    .map(|d| (p.pane_id, d.clone()))
            })
            .collect();
        for key in keys {
            self.watch.stale.insert(key.clone());
            self.reread(key, cx);
        }
    }

    /// Rereads a stale folder that is still on screen, one read at a time.
    /// A pane's own folder waits while it loads or one of its items is
    /// being renamed.
    fn reread(&mut self, key: (PaneId, PathBuf), cx: &mut Context<Self>) {
        if self.watch.busy.contains(&key) || !self.watch.stale.contains(&key) {
            return;
        }
        let (id, dir) = key.clone();
        let renaming_here = self.renaming().and_then(Path::parent) == Some(dir.as_path());
        let next = self.with_pane(id, |this| {
            if this.pane.dir == dir {
                match this.pane.status {
                    // It would scan every folder again for a change in one.
                    _ if !this.pane.lists_one_folder() => Reread::Skip,
                    Status::Loading => Reread::Later,
                    Status::Ready if renaming_here => Reread::Later,
                    Status::Ready => Reread::Pane,
                    Status::Failed(_) => Reread::Skip,
                }
            } else if matches!(this.columns.get(&dir), Some(Column::Ready { .. })) {
                Reread::Column
            } else {
                Reread::Skip
            }
        });
        match next.unwrap_or(Reread::Skip) {
            Reread::Later => return self.reread_later(key, cx),
            Reread::Pane => self.reread_pane(key.clone(), cx),
            Reread::Column => self.reread_column(key.clone(), cx),
            Reread::Skip => {}
        }
        self.watch.stale.remove(&key);
    }

    fn reread_later(&mut self, key: (PaneId, PathBuf), cx: &mut Context<Self>) {
        self.watch.busy.insert(key.clone());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RETRY).await;
            this.update(cx, |this, cx| {
                this.watch.busy.remove(&key);
                this.reread(key, cx);
            })
            .ok();
        })
        .detach();
    }

    fn reread_pane(&mut self, key: (PaneId, PathBuf), cx: &mut Context<Self>) {
        let id = key.0;
        let Some((generation, epoch, read)) = self.with_pane(id, |this| {
            (
                this.pane.generation(),
                this.saved.tag_epoch,
                this.scoped_reader(),
            )
        }) else {
            return;
        };
        self.watch.busy.insert(key.clone());
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    read().map(|listing| {
                        let observed = tags::observe(&listing);
                        (listing, observed)
                    })
                })
                .await;
            this.update(cx, |this, cx| {
                this.watch.busy.remove(&key);
                this.with_pane(id, |this| {
                    // A navigation or reload since the read began supersedes it.
                    if this.pane.generation() != generation {
                        return;
                    }
                    match result {
                        Ok((listing, observed)) => {
                            this.observe_tags(epoch, observed);
                            let display = this.display;
                            this.pane.relist(listing, display);
                            this.count_items(cx);
                            this.facts.expire();
                            this.sync_columns(cx);
                            cx.notify();
                        }
                        // The folder itself is gone: show why.
                        Err(_) => this.reload(cx),
                    }
                });
                this.reread(key, cx);
            })
            .ok();
        })
        .detach();
    }

    fn reread_column(&mut self, key: (PaneId, PathBuf), cx: &mut Context<Self>) {
        self.watch.busy.insert(key.clone());
        let path = key.1.clone();
        let epoch = self.saved.tag_epoch;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    read_listing(&path).map(|listing| {
                        let observed = tags::observe(&listing);
                        (listing, observed)
                    })
                })
                .await;
            this.update(cx, |this, cx| {
                this.watch.busy.remove(&key);
                let (id, dir) = key.clone();
                this.with_pane(id, |this| {
                    if !matches!(this.columns.get(&dir), Some(Column::Ready { .. })) {
                        return;
                    }
                    let column = match result {
                        Ok((listing, observed)) => {
                            this.observe_tags(epoch, observed);
                            Column::Ready {
                                visible: visible_order(&listing.entries, this.display, ""),
                                listing: Arc::new(listing),
                            }
                        }
                        Err(e) => Column::Failed(e),
                    };
                    this.columns.insert(dir, column);
                    cx.notify();
                });
                this.reread(key, cx);
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::thread::sleep;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lark-watch-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Waits up to two seconds for the next batch.
    fn next(changes: &async_channel::Receiver<Vec<PathBuf>>) -> Option<Vec<PathBuf>> {
        let end = Instant::now() + Duration::from_secs(2);
        while Instant::now() < end {
            if let Ok(batch) = changes.try_recv() {
                return Some(batch);
            }
            sleep(Duration::from_millis(20));
        }
        None
    }

    #[test]
    fn reports_changes_in_watched_folders_only() {
        let (a, b) = (temp("a"), temp("b"));
        let (watch, changes) = DirWatch::start().unwrap();
        watch.set(HashSet::from([a.clone()]));
        sleep(Duration::from_millis(100));

        // A burst of changes arrives as one batch naming the folder once.
        for i in 0..5 {
            fs::write(a.join(format!("f{i}")), "x").unwrap();
        }
        fs::write(b.join("ignored"), "x").unwrap();
        assert_eq!(next(&changes), Some(vec![a.clone()]));

        watch.set(HashSet::from([b.clone()]));
        sleep(Duration::from_millis(100));
        fs::remove_file(a.join("f0")).unwrap();
        fs::rename(b.join("ignored"), b.join("renamed")).unwrap();
        assert_eq!(next(&changes), Some(vec![b.clone()]));
        sleep(QUIET * 2);
        assert!(changes.try_recv().is_err());

        drop(watch);
        fs::remove_dir_all(&a).unwrap();
        fs::remove_dir_all(&b).unwrap();
    }

    #[test]
    fn reports_a_watched_folder_that_is_deleted() {
        let dir = temp("gone");
        let (watch, changes) = DirWatch::start().unwrap();
        watch.set(HashSet::from([dir.clone()]));
        sleep(Duration::from_millis(100));
        fs::remove_dir(&dir).unwrap();
        assert_eq!(next(&changes), Some(vec![dir]));
    }

    #[test]
    fn keeps_watching_a_folder_that_was_replaced() {
        for renamed in [false, true] {
            let root = temp(&format!("replaced-{renamed}"));
            let dir = root.join("dist");
            fs::create_dir(&dir).unwrap();
            let (watch, changes) = DirWatch::start().unwrap();
            watch.set(HashSet::from([dir.clone()]));
            sleep(Duration::from_millis(100));
            if renamed {
                fs::rename(&dir, root.join("old")).unwrap();
            } else {
                fs::remove_dir(&dir).unwrap();
            }
            fs::create_dir(&dir).unwrap();
            assert_eq!(next(&changes), Some(vec![dir.clone()]));
            fs::write(dir.join("new"), "x").unwrap();
            assert_eq!(next(&changes), Some(vec![dir]), "renamed: {renamed}");
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn reports_every_path_shown_for_one_folder() {
        let root = temp("alias");
        let (dir, link) = (root.join("dir"), root.join("link"));
        fs::create_dir(&dir).unwrap();
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        let (watch, changes) = DirWatch::start().unwrap();
        watch.set(HashSet::from([dir.clone(), link.clone()]));
        sleep(Duration::from_millis(100));
        fs::write(dir.join("new"), "x").unwrap();
        let mut batch = next(&changes).unwrap();
        batch.sort();
        assert_eq!(batch, [dir.clone(), link]);

        // Dropping one path keeps the watch the other still needs.
        watch.set(HashSet::from([dir.clone()]));
        sleep(Duration::from_millis(100));
        fs::write(dir.join("newer"), "x").unwrap();
        assert_eq!(next(&changes), Some(vec![dir]));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn dropping_the_handle_stops_the_worker() {
        let (watch, changes) = DirWatch::start().unwrap();
        drop(watch);
        let end = Instant::now() + Duration::from_secs(2);
        while !changes.is_closed() && Instant::now() < end {
            sleep(Duration::from_millis(20));
        }
        assert!(changes.is_closed());
    }
}
