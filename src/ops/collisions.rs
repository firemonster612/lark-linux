use std::collections::VecDeque;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

use super::transfer::{check_source, Expected, Step};
use super::{
    fail, invalid, trash, trash_dir, Batch, Conflict, ConflictOptions, Control, Placed,
    SourceIdentity,
};

/// An original folder that can go to Trash once the move has emptied it.
pub(super) struct Merged {
    src: PathBuf,
    dev: u64,
    ino: u64,
}

pub(super) fn resolve<'a>(
    steps: Vec<Step<'a>>,
    cut: bool,
    control: &Control,
    out: &mut Batch,
) -> (Vec<Step<'a>>, Vec<Merged>) {
    let mut pending = VecDeque::from(steps);
    let mut ready = Vec::new();
    let mut merged = Vec::new();
    while let Some(mut step) = pending.pop_front() {
        if control.is_cancelled() {
            out.skipped.push(step.src);
            continue;
        }
        let target = step.dest.join(&step.name);
        let Ok(dest_meta) = fs::symlink_metadata(&target) else {
            ready.push(step);
            continue;
        };
        if step.same_dir {
            ready.push(step);
            continue;
        }
        let Some(src_meta) = step.metadata(out) else {
            continue;
        };
        if let Err(failure) = check_source(&step.src, src_meta.is_dir(), &step.dest, cut) {
            out.failed.push(failure);
            continue;
        }
        let overlaps = src_meta.dev() == dest_meta.dev() && src_meta.ino() == dest_meta.ino()
            || dest_meta.is_dir()
                && step.src.canonicalize().is_ok_and(|src| {
                    target
                        .canonicalize()
                        .is_ok_and(|target| src.starts_with(target))
                });
        let options = ConflictOptions {
            replace: !overlaps && src_meta.is_dir() == dest_meta.is_dir(),
            merge: !overlaps && src_meta.is_dir() && dest_meta.is_dir(),
        };
        // Capture the destination before waiting, so a newer item cannot be
        // displaced using a choice made for the old one.
        let prior = control
            .may_replace(options)
            .then(|| Placed::new(target.clone(), target.clone()));
        match control.decide(target.clone(), options) {
            None => out.skipped.push(step.src),
            Some(Conflict::Merge) => {
                let Some(meta) = step.metadata(out) else {
                    continue;
                };
                if !meta.is_dir()
                    || meta.dev() != src_meta.dev()
                    || meta.ino() != src_meta.ino()
                    || !fs::symlink_metadata(&target).is_ok_and(|meta| {
                        meta.is_dir()
                            && meta.dev() == dest_meta.dev()
                            && meta.ino() == dest_meta.ino()
                    })
                {
                    out.reject(&step.src);
                    continue;
                }
                let children = fs::read_dir(&step.src).and_then(|entries| {
                    entries
                        .map(|e| e.map(|e| e.path()))
                        .collect::<io::Result<Vec<_>>>()
                });
                match children {
                    Ok(mut children) => {
                        children.sort();
                        if cut {
                            merged.push(Merged {
                                src: step.src,
                                dev: src_meta.dev(),
                                ino: src_meta.ino(),
                            });
                        }
                        for child in children.into_iter().rev() {
                            let name = child.file_name().expect("directory entry has a name");
                            // Root identity was checked above. Descendants get their
                            // own check before execution by the worker.
                            let mut child_step = Step::new(
                                &child,
                                target.clone(),
                                name,
                                Expected::Merge(
                                    fs::symlink_metadata(&child)
                                        .ok()
                                        .map(|m| SourceIdentity::of(&m, true)),
                                ),
                            );
                            child_step.merge_parent = Some((dest_meta.dev(), dest_meta.ino()));
                            pending.push_front(child_step);
                        }
                    }
                    Err(e) => out.fail(&step.src, fail("Cannot merge", &step.src, e)),
                }
            }
            Some(choice) => {
                step.conflict = choice;
                if choice == Conflict::Replace {
                    step.replace = prior;
                }
                ready.push(step);
            }
        }
    }
    (ready, merged)
}

pub(super) fn placing<T>(
    step: &mut Step,
    out: &mut Batch,
    place: impl FnOnce(&Step) -> io::Result<T>,
) -> io::Result<T> {
    placing_at(step, out, &trash_dir(), place)
}

fn placing_at<T>(
    step: &mut Step,
    out: &mut Batch,
    home: &std::path::Path,
    place: impl FnOnce(&Step) -> io::Result<T>,
) -> io::Result<T> {
    let Some(prior) = &mut step.replace else {
        return place(step);
    };
    if !prior.unchanged() {
        return Err(invalid(
            "The destination changed before it could be replaced",
        ));
    }
    let from = prior.to.clone();
    let trashed = trash::trash_one(home, &from, &trash::mount_points()?)?;
    let backup = prior.moved_to(trashed.clone());
    match place(step) {
        Ok(value) => {
            out.displaced.push(backup);
            Ok(value)
        }
        Err(e) => {
            if !backup.unchanged() || trash::restore_item(&trashed, false).is_err() {
                out.displaced.push(backup);
                return Err(io::Error::other(format!(
                    "{e}. The previous item is in Trash"
                )));
            }
            if e.raw_os_error() == Some(libc::EXDEV) {
                step.replace = Some(Placed::new(from.clone(), from));
            }
            Err(e)
        }
    }
}

pub(super) fn finish_merges(merged: Vec<Merged>, control: &Control, out: &mut Batch) {
    if merged.is_empty() {
        return;
    }
    let mounts = trash::mount_points().unwrap_or_default();
    for Merged { src, dev, ino } in merged.into_iter().rev() {
        if control.stopped() {
            break;
        }
        if !fs::symlink_metadata(&src).is_ok_and(|m| m.is_dir() && m.dev() == dev && m.ino() == ino)
        {
            out.reject(&src);
            continue;
        }
        match fs::read_dir(&src).map(|mut entries| entries.next().is_none()) {
            Ok(false) => {}
            Ok(true) => match trash::trash_one(&trash_dir(), &src, &mounts) {
                Ok(to) => out.merged.push(Placed::new(src, to)),
                Err(e) => out.fail(&src, fail("Cannot clear merged folder", &src, e)),
            },
            Err(e) => out.fail(&src, fail("Cannot read merged folder", &src, e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::{history, rename_noreplace, transfer_tracked, Change};
    use std::path::Path;
    use std::thread;
    use std::time::{Duration, Instant};

    fn write(path: &Path, contents: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn wait_for(control: &Control, path: &Path) {
        let start = Instant::now();
        while control.taken().is_none_or(|taken| taken != path) {
            if start.elapsed() >= Duration::from_secs(5) {
                control.cancel();
                panic!("no prompt for {}", path.display());
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn replace_trashes_the_previous_item_and_undo_restores_it() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("source/note.txt");
        let target = tmp.path().join("dest/note.txt");
        let dest = target.parent().unwrap();
        let home_trash = tmp.path().join("Trash");
        write(&source, "new");
        write(&target, "old");
        let mut step = Step::new(
            &source,
            dest.to_owned(),
            source.file_name().unwrap(),
            Expected::Any,
        );
        step.conflict = Conflict::Replace;
        step.replace = Some(Placed::new(target.clone(), target.clone()));
        let mut batch = Batch::default();
        placing_at(&mut step, &mut batch, &home_trash, |_| {
            rename_noreplace(&source, &target)
        })
        .unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "new");
        let old = batch.displaced.pop().unwrap();
        assert_eq!(fs::read_to_string(&old.to).unwrap(), "old");
        let undo = history::replay_at(
            vec![
                Change::Move(Placed::new(source.clone(), target.clone())),
                Change::Restore(old),
            ],
            &home_trash,
            false,
        );
        assert!(undo.batch.failed.is_empty(), "{:?}", undo.batch.failed);
        assert_eq!(fs::read_to_string(&target).unwrap(), "old");
        assert_eq!(fs::read_to_string(&source).unwrap(), "new");
        let redo = history::replay_at(undo.inverse, &home_trash, true);
        assert!(redo.batch.failed.is_empty(), "{:?}", redo.batch.failed);
        assert_eq!(fs::read_to_string(&target).unwrap(), "new");
        assert!(!source.exists());
    }

    #[test]
    fn replace_uses_the_folder_resolved_before_the_prompt() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src/item");
        let original = tmp.path().join("original");
        let other = tmp.path().join("other");
        let alias = tmp.path().join("alias");
        write(&src, "new");
        write(&original.join("item"), "old");
        fs::create_dir(&other).unwrap();
        std::os::unix::fs::symlink(&original, &alias).unwrap();
        let control = Control::new(None);
        let batch = thread::scope(|scope| {
            let worker = scope.spawn(|| {
                transfer_with_home_for_test(&src, &alias, &control, &tmp.path().join("Trash"))
            });
            wait_for(&control, &original.join("item"));
            fs::remove_file(&alias).unwrap();
            std::os::unix::fs::symlink(&other, &alias).unwrap();
            control.choose_for(Conflict::Replace, false);
            worker.join().unwrap()
        });
        assert!(batch.failed.is_empty(), "{:?}", batch.failed);
        assert_eq!(fs::read_to_string(original.join("item")).unwrap(), "new");
        assert!(!other.join("item").exists());
    }

    fn transfer_with_home_for_test(
        src: &Path,
        dest: &Path,
        control: &Control,
        home: &Path,
    ) -> Batch {
        let mut batch = Batch::default();
        let step = Step::new(
            src,
            dest.canonicalize().unwrap(),
            src.file_name().unwrap(),
            Expected::Any,
        );
        let (steps, _) = resolve(vec![step], true, control, &mut batch);
        for mut step in steps {
            placing_at(&mut step, &mut batch, home, |s| {
                rename_noreplace(src, &s.dest.join(&s.name))
            })
            .unwrap();
        }
        batch
    }

    #[test]
    fn merge_prompts_for_children_at_both_depths() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("source/tree");
        let dest = tmp.path().join("dest");
        for (root, content) in [(&src, "new"), (&dest.join("tree"), "old")] {
            write(&root.join("first"), content);
            write(&root.join("sub/nested"), content);
        }
        let control = Control::new(None);
        let batch = thread::scope(|scope| {
            let worker = scope.spawn(|| {
                transfer_tracked(
                    std::slice::from_ref(&src),
                    &dest,
                    false,
                    None,
                    &control,
                    |_, _| {},
                )
                .0
            });
            wait_for(&control, &dest.join("tree"));
            assert!(control.conflict_options().merge);
            control.choose_for(Conflict::Merge, false);
            wait_for(&control, &dest.join("tree/first"));
            control.choose_for(Conflict::Skip, false);
            wait_for(&control, &dest.join("tree/sub"));
            control.choose_for(Conflict::Merge, false);
            wait_for(&control, &dest.join("tree/sub/nested"));
            control.choose_for(Conflict::KeepBoth, false);
            worker.join().unwrap()
        });
        assert!(batch.failed.is_empty(), "{:?}", batch.failed);
        assert_eq!(batch.existing, [src.join("first")]);
        assert_eq!(fs::read_to_string(dest.join("tree/first")).unwrap(), "old");
        assert_eq!(
            fs::read_to_string(dest.join("tree/sub/nested")).unwrap(),
            "old"
        );
        assert_eq!(
            fs::read_to_string(dest.join("tree/sub/nested (1)")).unwrap(),
            "new"
        );
    }

    #[test]
    fn keep_both_applies_to_the_remaining_clashes() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("dest");
        let sources = ["a", "b"].map(|name| tmp.path().join("src").join(name));
        for path in &sources {
            write(path, "new");
            write(&dest.join(path.file_name().unwrap()), "old");
        }
        let control = Control::new(None);
        let batch = thread::scope(|scope| {
            let worker = scope
                .spawn(|| transfer_tracked(&sources, &dest, false, None, &control, |_, _| {}).0);
            wait_for(&control, &dest.join("a"));
            control.choose_for(Conflict::KeepBoth, true);
            let start = Instant::now();
            while !worker.is_finished() && start.elapsed() < Duration::from_secs(5) {
                thread::sleep(Duration::from_millis(5));
            }
            if !worker.is_finished() {
                control.cancel();
            }
            worker.join().unwrap()
        });
        assert!(batch.failed.is_empty(), "{:?}", batch.failed);
        for name in ["a (1)", "b (1)"] {
            assert_eq!(fs::read_to_string(dest.join(name)).unwrap(), "new");
        }
    }
}
