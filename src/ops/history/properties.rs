//! Property test for undo history: new folders, moves, Trash and renames on
//! a temp tree,
//! undone and redone through `replay_at` with the app's stack rules, while
//! another app creates, edits and deletes files.
//!
//! `sync.json` beside this file lists the files it covers.
//!
//! Mutation checked: making `replay_with` treat every item as unchanged
//! (`_ => item.unchanged()` replaced by `_ => true`) fails it, undoing a
//! new folder by trashing a file another app saved inside it. Moves and
//! redo check identity again in `run_steps` and `preflight`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use proptest::prelude::*;

use super::{replay_at, Change};
use crate::ops::trash::trash_checked_with_home;
use crate::ops::{new_folder, rename, transfer_tracked, Control, MoveSources, Placed};

const NAMES: [&str; 5] = ["a", "b", "c", "d/a", "New Folder/a"];

#[derive(Clone, Debug)]
enum Step {
    NewFolder,
    /// Lark moves a file between the root and `d`.
    Move(usize),
    Trash(usize),
    /// Lark renames a file to `x` or `y` in its folder.
    Rename(usize, bool),
    Undo,
    Redo,
    /// Another app writes a new file, or new bytes into an existing one.
    Write(usize),
    Delete(usize),
}

fn step() -> impl Strategy<Value = Step> {
    let at = 0..NAMES.len() + 2;
    prop_oneof![
        1 => Just(Step::NewFolder),
        2 => at.clone().prop_map(Step::Move),
        2 => at.clone().prop_map(Step::Trash),
        2 => (at.clone(), any::<bool>()).prop_map(|(i, x)| Step::Rename(i, x)),
        3 => Just(Step::Undo),
        3 => Just(Step::Redo),
        1 => at.clone().prop_map(Step::Write),
        1 => at.prop_map(Step::Delete),
    ]
}

/// Every path a step can name: the starting files and the rename targets.
fn path(root: &Path, at: usize) -> PathBuf {
    root.join(NAMES.get(at).copied().unwrap_or(["x", "y"][at % 2]))
}

/// Relative path to contents, or `None` for a folder.
fn tree(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = path.strip_prefix(root).unwrap().to_owned();
            if path.is_dir() {
                out.insert(rel, None);
                stack.push(path);
            } else {
                out.insert(rel, Some(fs::read(&path).unwrap()));
            }
        }
    }
    out
}

fn run(steps: Vec<Step>) -> Result<(), TestCaseError> {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("root");
    let home = temp.path().join("Trash");
    fs::create_dir_all(root.join("d")).unwrap();
    for name in &NAMES[..3] {
        fs::write(root.join(name), format!("lark {name}")).unwrap();
    }
    let mut undo: Vec<Vec<Change>> = Vec::new();
    let mut redo: Vec<Vec<Change>> = Vec::new();
    // Files another app wrote, which Lark's history must leave in place.
    let mut theirs: BTreeMap<PathBuf, Vec<u8>> = BTreeMap::new();
    // The tree before an undo whose inverse is on top of the redo stack,
    // while nothing else has touched the tree.
    let mut before_undo = None;
    let mut writes = 0;

    for step in steps {
        let undone = before_undo.take();
        let changes = match &step {
            Step::NewFolder => {
                let path = new_folder(&root, "New Folder").unwrap();
                vec![Change::Trash(Placed::new(path.clone(), path))]
            }
            Step::Move(at) => {
                let from = path(&root, *at);
                let dest = if from.parent() == Some(&root) {
                    root.join("d")
                } else {
                    root.clone()
                };
                if !from.is_file() || dest.join(from.file_name().unwrap()).exists() {
                    continue;
                }
                let sources = vec![from];
                let expected = MoveSources::capture(&sources);
                let (_, placed) = transfer_tracked(
                    &sources,
                    &dest,
                    true,
                    Some(&expected),
                    &Control::new(None),
                    |_, _| {},
                );
                placed.into_iter().rev().map(Change::Move).collect()
            }
            Step::Trash(at) => {
                let from = path(&root, *at);
                let prior = Placed::new(from.clone(), from.clone());
                let sources = MoveSources::capture(std::slice::from_ref(&from));
                let batch = trash_checked_with_home(&home, &[from], &sources);
                batch
                    .done
                    .into_iter()
                    .map(|(_, to)| Change::Trash(prior.moved_to(to)))
                    .collect()
            }
            Step::Rename(at, x) => {
                let from = path(&root, *at);
                let prior = Placed::new(from.clone(), from.clone());
                match rename(&from, if *x { "x" } else { "y" }) {
                    Ok(to) => vec![Change::Move(prior.moved_to(to))],
                    Err(_) => continue,
                }
            }
            Step::Undo | Step::Redo => {
                let redoing = matches!(step, Step::Redo);
                let Some(entry) = (if redoing { redo.pop() } else { undo.pop() }) else {
                    continue;
                };
                let tree_before = tree(&root);
                let replay = replay_at(entry, &home, redoing);
                for change in undo.iter_mut().chain(&mut redo).flatten() {
                    change.update(&replay.restored);
                }
                if !replay.inverse.is_empty() {
                    if redoing {
                        undo.push(replay.inverse);
                    } else {
                        redo.push(replay.inverse);
                        before_undo = Some(tree_before);
                    }
                }
                for (path, bytes) in &theirs {
                    prop_assert_eq!(
                        fs::read(path).ok(),
                        Some(bytes.clone()),
                        "{:?} moved, replaced or deleted {} from another app",
                        step,
                        path.display()
                    );
                }
                if let (true, Some(expected)) = (redoing, undone) {
                    prop_assert_eq!(tree(&root), expected, "undo then redo changed the tree");
                }
                continue;
            }
            Step::Write(at) => {
                let path = path(&root, *at);
                if !path.parent().unwrap().is_dir() {
                    continue;
                }
                writes += 1;
                let bytes = format!("theirs {writes}").into_bytes();
                fs::write(&path, &bytes).unwrap();
                theirs.insert(path, bytes);
                continue;
            }
            Step::Delete(at) => {
                let path = path(&root, *at);
                if path.is_file() {
                    fs::remove_file(&path).unwrap();
                }
                theirs.remove(&path);
                continue;
            }
        };
        if !changes.is_empty() {
            undo.push(changes);
            redo.clear();
        }
        // Lark moved these on the user's request, so they are no longer
        // another app's file at that path.
        theirs.retain(|path, _| path.exists());
    }
    Ok(())
}

#[test]
fn undo_keeps_other_apps_files_and_redo_restores_the_tree() {
    proptest!(crate::proptest_config::config(1024), |(steps in prop::collection::vec(step(), 1..20))| {
        run(steps)?;
    });
}
