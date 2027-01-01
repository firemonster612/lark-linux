use super::copy::{copy_top, remove_sources, tree_size, Progress};
use super::transfer::{Expected, Step};
use super::trash::trash_checked_with_home;
use super::*;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::slice::from_ref;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

fn transfer(
    sources: &[PathBuf],
    dest: &Path,
    cut: bool,
    control: &Control,
    progress: impl FnMut(u64, u64),
) -> Batch {
    transfer_tracked(sources, dest, cut, None, control, progress).0
}

thread_local! {
    /// Paths under this folder count as FUSE on this thread.
    pub(super) static FUSE_ROOT: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// Treats `root` as a FUSE mount on this thread until dropped.
struct FakeFuse;

fn fake_fuse(root: &Path) -> FakeFuse {
    FUSE_ROOT.set(Some(root.to_owned()));
    FakeFuse
}

impl Drop for FakeFuse {
    fn drop(&mut self) {
        FUSE_ROOT.set(None);
    }
}

/// A fresh folder under `base`, removed on drop.
pub(super) struct Scratch(PathBuf);

impl Scratch {
    fn new(base: &Path) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("lark-ops-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Scratch(fs::canonicalize(dir).unwrap())
    }
    pub(super) fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
    pub(super) fn write(&self, rel: &str, content: &str) -> PathBuf {
        let p = self.path(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, content).unwrap();
        p
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) fn tmp() -> Scratch {
    Scratch::new(&std::env::temp_dir())
}

pub(super) fn read(p: &Path) -> String {
    fs::read_to_string(p).unwrap()
}

/// Where each source went, asserting none failed.
pub(super) fn ok(batch: Batch) -> Vec<PathBuf> {
    assert_eq!(batch.failed, []);
    batch.done.into_iter().map(|(_, to)| to).collect()
}

/// The only source in `batch`, asserting it failed.
fn only_failure(batch: Batch) -> Failure {
    assert_eq!(batch.done, []);
    let [failure] = <[Failure; 1]>::try_from(batch.failed).unwrap();
    failure
}

#[test]
fn copy_into_same_folder_numbers_names() {
    let s = tmp();
    let a = s.write("a.txt", "A");
    let first = ok(transfer(
        from_ref(&a),
        &s.0,
        false,
        &Control::default(),
        |_, _| {},
    ));
    let second = ok(transfer(
        from_ref(&a),
        &s.0,
        false,
        &Control::default(),
        |_, _| {},
    ));
    assert_eq!(first, [s.path("a (1).txt")]);
    assert_eq!(second, [s.path("a (2).txt")]);
    assert_eq!(read(&a), "A");
    assert_eq!(read(&first[0]), "A");
}

#[test]
fn moving_into_the_same_folder_leaves_the_source_in_place() {
    let s = tmp();
    let a = s.write("a.txt", "A");
    let (batch, placed) = transfer_tracked(
        from_ref(&a),
        &s.0,
        true,
        None,
        &Control::default(),
        |_, _| {},
    );
    assert!(batch.done.is_empty());
    assert!(placed.is_empty());
    assert_eq!(batch.existing, from_ref(&a));
    assert_eq!(read(&a), "A");
}

#[test]
fn cancelled_size_scan_stops_before_measuring_a_tree() {
    let s = tmp();
    s.write("src/sub/file", "contents");
    let control = Control::default();
    control.cancel();
    assert_eq!(tree_size(&s.path("src"), &control), None);
}

#[test]
fn copy_folder_keeps_symlinks_and_reports_bytes() {
    let s = tmp();
    s.write("src/x.bin", "12345");
    s.write("src/sub/y.bin", "678");
    symlink("..", s.path("src/sub/up")).unwrap(); // a loop if followed
    fs::create_dir(s.path("dest")).unwrap();
    let mut last = (0, 0);
    let out = ok(transfer(
        &[s.path("src")],
        &s.path("dest"),
        false,
        &Control::default(),
        |d, t| last = (d, t),
    ));
    assert_eq!(out, [s.path("dest/src")]);
    assert_eq!(last, (8, 8));
    assert_eq!(read(&s.path("dest/src/sub/y.bin")), "678");
    assert_eq!(
        fs::read_link(s.path("dest/src/sub/up")).unwrap(),
        Path::new("..")
    );
    assert!(s.path("src/x.bin").exists());
}

#[test]
fn refuses_copy_or_move_into_itself() {
    let s = tmp();
    s.write("d/inner/f", "f");
    for (cut, says) in [
        (
            false,
            "Can't copy “d” into itself. Choose a different folder.",
        ),
        (
            true,
            "Can't move “d” into itself. Choose a different folder.",
        ),
    ] {
        let e = only_failure(transfer(
            &[s.path("d")],
            &s.path("d/inner"),
            cut,
            &Control::default(),
            |_, _| {},
        ))
        .error;
        assert_eq!(e, says);
        let e = only_failure(transfer(
            &[s.path("d")],
            &s.path("d"),
            cut,
            &Control::default(),
            |_, _| {},
        ))
        .error;
        assert_eq!(e, says);
    }
    assert_eq!(fs::read_dir(s.path("d/inner")).unwrap().count(), 1);
}

#[test]
fn mixed_move_keeps_successes_and_renames_without_counting_bytes() {
    let s = tmp();
    let a = s.write("a.txt", "12345");
    s.write("d/inner/f", "f");
    let (missing, d) = (s.path("missing"), s.path("d"));
    let mut reports = Vec::new();
    let out = transfer(
        &[a.clone(), missing.clone(), d.clone()],
        &s.path("d/inner"),
        true,
        &Control::default(),
        |done, total| reports.push((done, total)),
    );
    assert_eq!(out.done, [(a, s.path("d/inner/a.txt"))]);
    let failed: Vec<_> = out.failed.into_iter().map(|f| (f.source, f.copy)).collect();
    assert_eq!(failed, [(missing, None), (d, None)]);
    assert_eq!(reports, [(0, 0)]);
}

#[test]
fn move_never_overwrites() {
    let s = tmp();
    let src = s.write("src/a.txt", "new");
    let existing = s.write("dest/a.txt", "old");
    let out = ok(transfer(
        from_ref(&src),
        &s.path("dest"),
        true,
        &Control::default(),
        |_, _| {},
    ));
    assert_eq!(out, [s.path("dest/a (1).txt")]);
    assert_eq!(read(&existing), "old");
    assert_eq!(read(&out[0]), "new");
    assert!(!src.exists());
}

/// A scratch folder on /dev/shm if that is another filesystem than `s`.
fn other_filesystem(s: &Scratch) -> Option<Scratch> {
    let shm = Path::new("/dev/shm");
    let dev = fs::metadata(shm).ok()?.dev();
    (dev != fs::metadata(&s.0).unwrap().dev()).then(|| Scratch::new(shm))
}

#[test]
fn move_across_filesystems_copies_then_removes() {
    let s = tmp();
    let Some(other) = other_filesystem(&s) else {
        return; // no second filesystem to test with
    };
    other.write("d/f.txt", "f");
    symlink("f.txt", other.path("d/link")).unwrap();
    let mut last = (0, 0);
    let out = ok(transfer(
        &[other.path("d")],
        &s.0,
        true,
        &Control::default(),
        |d, t| last = (d, t),
    ));
    assert_eq!(last, (1, 1));
    assert_eq!(read(&out[0].join("f.txt")), "f");
    assert!(fs::symlink_metadata(out[0].join("link"))
        .unwrap()
        .is_symlink());
    assert!(!other.path("d").exists());
}

#[test]
fn move_across_filesystems_keeps_a_source_replaced_during_progress() {
    let s = tmp();
    let Some(other) = other_filesystem(&s) else {
        return;
    };
    let src = other.write("a.txt", "old");
    let f = only_failure(transfer(
        from_ref(&src),
        &s.0,
        true,
        &Control::default(),
        |done, total| {
            if done == total {
                fs::remove_file(&src).unwrap();
                fs::write(&src, "new").unwrap();
            }
        },
    ));
    assert!(
        f.error.contains("left items") && f.error.contains("a.txt"),
        "{}",
        f.error
    );
    assert_eq!(f.copy, Some(s.path("a.txt")));
    assert_eq!(read(&src), "new");
    assert_eq!(read(&s.path("a.txt")), "old");
}

#[test]
fn move_across_filesystems_never_loses_a_source_to_a_destination_made_during_progress() {
    let s = tmp();
    let Some(other) = other_filesystem(&s) else {
        return;
    };
    for existed in [false, true] {
        let dest = s.path(&format!("dest-{existed}"));
        fs::create_dir(&dest).unwrap();
        if existed {
            fs::write(dest.join("a.txt"), "before").unwrap();
        }
        let src = other.write("a.txt", "original");
        let taken = dest.join("a.txt");
        let out = ok(transfer(
            from_ref(&src),
            &dest,
            true,
            &Control::default(),
            |done, total| {
                if done == total {
                    let _ = fs::remove_file(&taken);
                    fs::write(&taken, "replacement").unwrap();
                }
            },
        ));
        assert_eq!(out, [dest.join("a (1).txt")]);
        assert_eq!(read(&out[0]), "original");
        assert_eq!(read(&taken), "replacement");
        assert!(!src.exists());
        let mut names: Vec<_> = fs::read_dir(&dest)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(names, ["a (1).txt", "a.txt"]);
    }
}

#[test]
fn move_across_filesystems_keeps_changed_and_new_files_in_a_folder() {
    let s = tmp();
    let Some(other) = other_filesystem(&s) else {
        return;
    };
    let (kept, gone) = (other.write("d/kept", "old"), other.write("d/sub/gone", "g"));
    let added = other.path("d/sub/added");
    only_failure(transfer(
        &[other.path("d")],
        &s.0,
        true,
        &Control::default(),
        |done, total| {
            if done == total {
                fs::remove_file(&kept).unwrap();
                fs::write(&kept, "new").unwrap();
                fs::write(&added, "added").unwrap();
            }
        },
    ));
    assert_eq!(read(&kept), "new");
    assert_eq!(read(&added), "added");
    assert!(!gone.exists());
    assert_eq!(read(&s.path("d/kept")), "old");
    assert_eq!(read(&s.path("d/sub/gone")), "g");
    assert!(!s.path("d/sub/added").exists());
}

#[test]
fn removing_sources_keeps_those_whose_copy_changed() {
    let s = tmp();
    s.write("src/a", "a");
    s.write("src/b", "b");
    fs::create_dir(s.path("dest")).unwrap();
    let mut report = |_, _| {};
    let mut progress = Progress {
        done: 0,
        total: 2,
        control: &Control::default(),
        report: &mut report,
    };
    let (src, dest) = (s.path("src"), s.path("dest"));
    let step = Step::new(&src, dest.clone(), OsStr::new("src"), Expected::Any);
    let (to, copied) = copy_top(&src, &step, &mut progress).unwrap();
    fs::write(to.join("a"), "edited").unwrap();
    let kept = remove_sources(&copied, &to).unwrap().unwrap();
    assert!(
        kept.ends_with(&format!(
            "{}, {}",
            s.path("src/a").display(),
            s.0.join("src").display()
        )),
        "{kept}"
    );
    assert_eq!(read(&s.path("src/a")), "a");
    assert!(!s.path("src/b").exists());
}

#[test]
fn cancel_keeps_finished_items_and_leaves_no_partial_copy() {
    let s = tmp();
    let a = s.write("src/a", "aaaa");
    let b = s.write("src/b", "bbbb");
    let c = s.write("src/c", "cccc");
    let dest = s.path("dest");
    fs::create_dir(&dest).unwrap();
    let cancel = Control::default();
    // Cancel halfway through the second file's bytes.
    let out = transfer(
        &[a.clone(), b.clone(), c.clone()],
        &dest,
        false,
        &cancel,
        |done, _| {
            if done >= 6 {
                cancel.cancel();
            }
        },
    );
    assert_eq!(out.done, [(a, dest.join("a"))]);
    assert_eq!(out.failed, []);
    assert_eq!(out.skipped, [b.clone(), c]);
    let names: Vec<_> = fs::read_dir(&dest)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["a"]);
    assert_eq!(read(&b), "bbbb");
}

#[test]
fn cancelled_tree_copy_cleans_up_read_only_folders() {
    let s = tmp();
    let src = s.path("src");
    let dest = s.path("dest");
    let existing = s.write("dest/.lark-partial/keep", "existing");
    let outside = s.path("dest/.lark-partial");
    let read_only = fs::Permissions::from_mode(0o555);
    fs::set_permissions(&outside, read_only.clone()).unwrap();
    for name in ["a", "b"] {
        s.write(&format!("src/{name}/file"), "data");
        let folder = src.join(name);
        symlink(&outside, folder.join("link")).unwrap();
        fs::set_permissions(folder, read_only.clone()).unwrap();
    }

    let cancel = Control::default();
    let out = transfer(from_ref(&src), &dest, false, &cancel, |done, _| {
        if done > 4 {
            cancel.cancel();
        }
    });

    let outside_mode = fs::metadata(&outside).unwrap().permissions().mode() & 0o777;
    for folder in [src.join("a"), src.join("b"), outside] {
        fs::set_permissions(folder, fs::Permissions::from_mode(0o700)).unwrap();
    }
    assert_eq!(out.done, []);
    assert_eq!(out.failed, []);
    assert_eq!(out.skipped, [src]);
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 1);
    assert_eq!(read(&existing), "existing");
    assert_eq!(outside_mode, 0o555);
}

#[test]
fn cancelled_move_across_filesystems_keeps_the_source_whole() {
    let s = tmp();
    let Some(other) = other_filesystem(&s) else {
        return;
    };
    other.write("d/a", "aaaa");
    other.write("d/b", "bbbb");
    let cancel = Control::default();
    let out = transfer(&[other.path("d")], &s.0, true, &cancel, |done, _| {
        if done >= 2 {
            cancel.cancel();
        }
    });
    assert_eq!((out.done, out.failed), (vec![], vec![]));
    assert_eq!(out.skipped, [other.path("d")]);
    assert_eq!(fs::read_dir(&s.0).unwrap().count(), 0, "no partial copy");
    assert_eq!(read(&other.path("d/a")), "aaaa");
    assert_eq!(read(&other.path("d/b")), "bbbb");
}

#[test]
fn cut_and_trash_retries_keep_a_replacement_at_the_original_path() {
    let s = tmp();
    let original = s.write("src/a", "original");
    let other = s.write("src/b", "other");
    let paths = [original.clone(), other.clone()];
    let expected = MoveSources::capture(&paths);
    let dest = s.path("dest");
    let bin = s.path("Trash");
    for dir in [&dest, &bin] {
        fs::write(dir, "blocks the folder").unwrap();
    }
    let cut = |paths: &[PathBuf]| {
        transfer_tracked(
            paths,
            &dest,
            true,
            Some(&expected),
            &Control::default(),
            |_, _| {},
        )
        .0
    };
    assert_eq!(cut(&paths).failed.len(), 2);
    assert_eq!(
        trash_checked_with_home(&bin, &paths, &expected)
            .failed
            .len(),
        2
    );

    fs::rename(&original, s.path("src/saved")).unwrap();
    fs::write(&original, "replacement").unwrap();
    for dir in [&dest, &bin] {
        fs::remove_file(dir).unwrap();
        fs::create_dir(dir).unwrap();
    }
    let batch = cut(&paths);
    assert_eq!(batch.done, [(other, dest.join("b"))]);
    assert!(batch.failed[0].changed);
    let rejected = only_failure(trash_checked_with_home(
        &bin,
        from_ref(&original),
        &expected,
    ));
    assert!(rejected.changed);
    assert_eq!(read(&original), "replacement");
    assert_eq!(read(&s.path("src/saved")), "original");
    assert!(!dest.join("a").exists());
    assert!(!bin.join("files/a").exists());
}

#[test]
fn undo_copy_keeps_an_item_edited_while_the_next_item_copies() {
    let s = tmp();
    let a = s.write("src/a", "a");
    let b = s.write("src/b", "b");
    let dest = s.path("dest");
    fs::create_dir(&dest).unwrap();
    let copy_a = dest.join("a");
    let (batch, placed) = transfer_tracked(
        &[a, b],
        &dest,
        false,
        None,
        &Control::default(),
        |done, _| {
            if done == 2 {
                fs::write(&copy_a, "edited").unwrap();
            }
        },
    );
    assert_eq!(ok(batch).len(), 2);
    let bin = s.path("Trash");
    let undone =
        history::replay_at(placed.into_iter().map(Change::Trash).collect(), &bin, false).batch;
    assert_eq!(undone.done, [(dest.join("b"), bin.join("files/b"))]);
    assert_eq!(undone.failed[0].source, copy_a);
    assert!(undone.failed[0].changed);
    assert_eq!(read(&copy_a), "edited");
}

#[test]
fn undo_move_refreshes_an_older_copy_only_if_it_matches_before_the_move() {
    for edited in [false, true] {
        let s = tmp();
        let source = s.write("src/folder/a", "original");
        let source = source.parent().unwrap().to_owned();
        let dest = s.path("dest");
        let next = s.path("next");
        fs::create_dir(&dest).unwrap();
        fs::create_dir(&next).unwrap();
        let (batch, mut copied) = transfer_tracked(
            &[source],
            &dest,
            false,
            None,
            &Control::default(),
            |_, _| {},
        );
        let copy = ok(batch).pop().unwrap();
        if edited {
            fs::write(copy.join("a"), "changed before move").unwrap();
        }
        let (batch, moved) = transfer_tracked(
            from_ref(&copy),
            &next,
            true,
            None,
            &Control::default(),
            |_, _| {},
        );
        assert_eq!(ok(batch), [next.join("folder")]);
        let bin = s.path("Trash");
        let replayed =
            history::replay_at(moved.into_iter().map(Change::Move).collect(), &bin, false);
        assert_eq!(ok(replayed.batch), from_ref(&copy));
        assert!(!replayed.restored.is_empty());
        replayed.restored.update(&mut copied[0]);
        let undone =
            history::replay_at(copied.into_iter().map(Change::Trash).collect(), &bin, false).batch;
        if edited {
            assert!(only_failure(undone).changed);
            assert_eq!(read(&copy.join("a")), "changed before move");
        } else {
            assert_eq!(ok(undone), [bin.join("files/folder")]);
            assert!(!copy.exists());
            assert_eq!(read(&bin.join("files/folder/a")), "original");
        }
    }
}

#[test]
fn copy_and_move_broken_symlinks_as_links() {
    let s = tmp();
    let link = s.path("link");
    symlink("missing", &link).unwrap();
    fs::create_dir(s.path("dest")).unwrap();
    let copied = ok(transfer(
        from_ref(&link),
        &s.path("dest"),
        false,
        &Control::default(),
        |_, _| {},
    ));
    assert_eq!(copied, [s.path("dest/link")]);
    let moved = ok(transfer(
        from_ref(&link),
        &s.path("dest"),
        true,
        &Control::default(),
        |_, _| {},
    ));
    assert_eq!(moved, [s.path("dest/link (1)")]);
    assert!(fs::symlink_metadata(&link).is_err());
    for out in [&copied[0], &moved[0]] {
        assert_eq!(fs::read_link(out).unwrap(), Path::new("missing"));
    }
}

#[test]
fn rename_refuses_a_hardlink_of_itself() {
    let s = tmp();
    let a = s.write("a", "A");
    fs::hard_link(&a, s.path("b")).unwrap();
    assert!(rename(&a, "b").unwrap_err().contains("already exists"));
    assert_eq!(read(&a), "A");
    assert_eq!(read(&s.path("b")), "A");
}

#[test]
fn rename_refuses_taken_and_invalid_names() {
    let s = tmp();
    let a = s.write("a", "A");
    s.write("b", "B");
    assert!(rename(&a, "b").unwrap_err().contains("already exists"));
    for bad in ["", ".", "..", "x/y"] {
        assert!(rename(&a, bad).is_err());
    }
    assert_eq!(rename(&a, "c").unwrap(), s.path("c"));
    assert_eq!(read(&s.path("b")), "B");
    assert_eq!(read(&s.path("c")), "A");
}

#[test]
fn new_folder_numbers_taken_names() {
    let s = tmp();
    assert_eq!(
        new_folder(&s.0, "New Folder").unwrap(),
        s.path("New Folder")
    );
    assert_eq!(
        new_folder(&s.0, "New Folder").unwrap(),
        s.path("New Folder (1)")
    );
}

#[test]
fn numbering_keeps_extensions_for_files_only() {
    let n = |name: &str, dir| numbered(OsStr::new(name), 3, dir).into_string().unwrap();
    assert_eq!(n("a.tar.gz", false), "a.tar (3).gz");
    assert_eq!(n(".bashrc", false), ".bashrc (3)");
    assert_eq!(n("v1.2", true), "v1.2 (3)");
}

/// Polls `ready` for up to five seconds, cancelling `control` on timeout
/// so a stuck worker cannot hang the test.
fn wait_for(control: &Control, ready: impl Fn() -> bool) {
    for _ in 0..500 {
        if ready() {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    control.cancel();
    panic!("timed out");
}

#[test]
fn pause_holds_a_copy_mid_file_until_resumed_or_cancelled() {
    for resume in [true, false] {
        let s = tmp();
        let src = s.write("big", &"x".repeat(3 << 20));
        let dest = s.path("dest");
        fs::create_dir(&dest).unwrap();
        let control = Control::default();
        let (tx, rx) = mpsc::channel();
        let (batch, placed) = thread::scope(|scope| {
            let worker = scope.spawn(|| {
                let mut first = true;
                transfer_tracked(from_ref(&src), &dest, false, None, &control, |done, _| {
                    if first && done >= 1 << 20 {
                        first = false;
                        control.set_paused(true);
                    }
                    tx.send(done).unwrap();
                })
            });
            while rx.recv().unwrap() < 1 << 20 {}
            thread::sleep(Duration::from_millis(300));
            assert!(rx.try_recv().is_err(), "no bytes copied while paused");
            assert!(!dest.join("big").exists());
            if resume {
                control.set_paused(false);
            } else {
                control.cancel();
            }
            worker.join().unwrap()
        });
        if resume {
            assert_eq!(ok(batch), [dest.join("big")]);
            assert_eq!(placed.len(), 1);
            assert_eq!(fs::metadata(dest.join("big")).unwrap().len(), 3 << 20);
        } else {
            assert_eq!(batch.skipped, from_ref(&src));
            assert_eq!(fs::read_dir(&dest).unwrap().count(), 0, "no partial copy");
        }
        assert_eq!(fs::metadata(&src).unwrap().len(), 3 << 20);
    }
}

#[test]
fn taken_names_wait_for_a_choice_to_skip_or_keep_both() {
    for (choice, cut) in [
        (Conflict::Skip, false),
        (Conflict::Skip, true),
        (Conflict::KeepBoth, false),
        (Conflict::KeepBoth, true),
    ] {
        let s = tmp();
        let a = s.write("src/a", "new a");
        let b = s.write("src/b", "b");
        let old = s.write("dest/a", "old a");
        let dest = s.path("dest");
        let control = Control::new(None);
        let sources = [a.clone(), b.clone()];
        let (batch, _) = thread::scope(|scope| {
            let worker =
                scope.spawn(|| transfer_tracked(&sources, &dest, cut, None, &control, |_, _| {}));
            wait_for(&control, || control.taken().is_some());
            assert_eq!(control.taken().as_ref(), Some(&old));
            assert!(a.exists() && b.exists() && !dest.join("b").exists());
            control.choose_for(choice, true);
            worker.join().unwrap()
        });
        assert_eq!(read(&old), "old a");
        assert_eq!(read(&dest.join("b")), "b");
        if choice == Conflict::Skip {
            assert_eq!(batch.done, [(b, dest.join("b"))]);
            assert_eq!(batch.existing, from_ref(&a));
            assert_eq!(read(&a), "new a");
            assert_eq!(fs::read_dir(&dest).unwrap().count(), 2);
        } else {
            assert_eq!(ok(batch), [dest.join("a (1)"), dest.join("b")]);
            assert_eq!(read(&dest.join("a (1)")), "new a");
            assert_eq!(a.exists(), !cut);
        }
    }
}

#[test]
fn cancelling_while_asking_changes_nothing_and_own_folder_never_asks() {
    let s = tmp();
    let a = s.write("src/a", "a");
    s.write("dest/a", "old");
    let dest = s.path("dest");
    let control = Control::new(None);
    let batch = thread::scope(|scope| {
        let worker = scope
            .spawn(|| transfer_tracked(from_ref(&a), &dest, true, None, &control, |_, _| {}).0);
        wait_for(&control, || control.taken().is_some());
        control.cancel();
        worker.join().unwrap()
    });
    assert_eq!(batch.skipped, from_ref(&a));
    assert_eq!(
        (read(&a), read(&dest.join("a"))),
        ("a".into(), "old".into())
    );

    let control = Control::new(None);
    let (batch, _) = thread::scope(|scope| {
        let worker = scope.spawn(|| {
            transfer_tracked(
                from_ref(&a),
                &s.path("src"),
                false,
                None,
                &control,
                |_, _| {},
            )
        });
        wait_for(&control, || worker.is_finished());
        worker.join().unwrap()
    });
    assert_eq!(ok(batch), [s.path("src/a (1)")]);
}

#[test]
fn copy_onto_fuse_fills_the_final_name_without_staging() {
    let s = tmp();
    let big = s.write("src/big", &"x".repeat(3 << 20));
    s.write("src/dir/sub/f", "f");
    symlink("sub/f", s.path("src/dir/link")).unwrap();
    fs::set_permissions(s.path("src/dir/sub"), fs::Permissions::from_mode(0o555)).unwrap();
    let dest = s.path("dest");
    fs::create_dir(&dest).unwrap();
    let _fuse = fake_fuse(&dest);
    let mut seen_mid_copy = false;
    let out = ok(transfer(
        &[big.clone(), s.path("src/dir")],
        &dest,
        false,
        &Control::default(),
        |done, _| {
            assert!(!dest.join(".lark-partial").exists());
            if done == 1 << 20 {
                seen_mid_copy = fs::metadata(dest.join("big")).is_ok_and(|m| m.len() == 1 << 20);
            }
        },
    ));
    fs::set_permissions(s.path("src/dir/sub"), fs::Permissions::from_mode(0o700)).unwrap();
    assert!(seen_mid_copy, "the copy fills its final name");
    assert_eq!(out, [dest.join("big"), dest.join("dir")]);
    assert_eq!(fs::metadata(&out[0]).unwrap().len(), 3 << 20);
    assert_eq!(read(&dest.join("dir/sub/f")), "f");
    assert_eq!(
        fs::read_link(dest.join("dir/link")).unwrap(),
        Path::new("sub/f")
    );
    let mode = fs::metadata(dest.join("dir/sub"))
        .unwrap()
        .permissions()
        .mode();
    fs::set_permissions(dest.join("dir/sub"), fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(mode & 0o777, 0o555);
    assert_eq!(read(&big).len(), 3 << 20);
}

#[test]
fn copy_onto_fuse_numbers_or_skips_taken_names() {
    for conflict in [Conflict::KeepBoth, Conflict::Skip] {
        let s = tmp();
        let a = s.write("src/a.txt", "new");
        let d = s.write("src/d/f", "new f");
        let old = s.write("dest/a.txt", "old");
        let old_f = s.write("dest/d/f", "old f");
        let dest = s.path("dest");
        let _fuse = fake_fuse(&dest);
        let control = Control::new(Some(conflict));
        let sources = [a.clone(), s.path("src/d")];
        let (batch, _) = transfer_tracked(&sources, &dest, false, None, &control, |_, _| {});
        assert_eq!((read(&old), read(&old_f)), ("old".into(), "old f".into()));
        assert_eq!((read(&a), read(&d)), ("new".into(), "new f".into()));
        if conflict == Conflict::Skip {
            assert_eq!(batch.done, []);
            assert_eq!(batch.existing, sources);
            assert_eq!(fs::read_dir(&dest).unwrap().count(), 2);
        } else {
            assert_eq!(ok(batch), [dest.join("a (1).txt"), dest.join("d (1)")]);
            assert_eq!(read(&dest.join("a (1).txt")), "new");
            assert_eq!(read(&dest.join("d (1)/f")), "new f");
        }
    }
    // Own folder: always a new name.
    let s = tmp();
    let a = s.write("a.txt", "A");
    let _fuse = fake_fuse(&s.0);
    assert_eq!(
        ok(transfer(
            from_ref(&a),
            &s.0,
            false,
            &Control::default(),
            |_, _| {}
        )),
        [s.path("a (1).txt")]
    );
}

#[test]
fn cancelled_copy_onto_fuse_removes_only_what_it_made() {
    let s = tmp();
    let read_only = fs::Permissions::from_mode(0o555);
    for name in ["a", "b"] {
        s.write(&format!("src/{name}/file"), "data");
        fs::set_permissions(s.path(&format!("src/{name}")), read_only.clone()).unwrap();
    }
    let big = s.write("big", &"x".repeat(3 << 20));
    let existing = s.write("dest/keep", "existing");
    let dest = s.path("dest");
    let _fuse = fake_fuse(&dest);
    for (src, at) in [(s.path("src"), 5), (big.clone(), 1 << 20)] {
        let cancel = Control::default();
        let out = transfer(from_ref(&src), &dest, false, &cancel, |done, _| {
            if done >= at {
                cancel.cancel();
            }
        });
        assert_eq!(
            (out.done, out.failed, out.skipped),
            (vec![], vec![], vec![src])
        );
        let names: Vec<_> = fs::read_dir(&dest)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["keep"]);
    }
    for name in ["a", "b"] {
        fs::set_permissions(
            s.path(&format!("src/{name}")),
            fs::Permissions::from_mode(0o700),
        )
        .unwrap();
    }
    assert_eq!(read(&existing), "existing");
    assert_eq!(read(&s.path("src/b/file")), "data");
    assert_eq!(read(&big).len(), 3 << 20);
}

#[test]
fn moves_onto_or_off_fuse_keep_the_original_and_say_why() {
    let s = tmp();
    let Some(other) = other_filesystem(&s) else {
        return;
    };
    let local = s.write("local/f", "f");
    let remote = other.write("remote/g", "g");
    let _fuse = fake_fuse(&other.0);
    for (src, dest) in [(&local, other.path("remote")), (&remote, s.path("local"))] {
        let failure = only_failure(transfer(
            from_ref(src),
            &dest,
            true,
            &Control::default(),
            |_, _| {},
        ));
        assert!(failure.error.contains("not supported"), "{}", failure.error);
        assert_eq!(failure.copy, None);
    }
    assert_eq!((read(&local), read(&remote)), ("f".into(), "g".into()));
    assert!(!other.path("remote/f").exists() && !s.path("local/g").exists());
}
