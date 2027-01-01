//! Property test for the order of batch renames: shifts, chains, cycles and
//! taken names in two folders, where some items vanished or were replaced
//! since the dialog read them. `apply` must do exactly what a plain scan for
//! the first item that can go does, and lose no file.
//!
//! `sync.json` beside this file lists the files it covers.
//!
//! Mutation checked: letting every item go at once (`ready.insert(i)` for
//! the ones that wait too) fails it, a chain's first rename finding its name
//! still taken.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use proptest::prelude::*;

use super::{apply, identify, ops, Failed, Move, Outcome, Pending};

/// What another app did to an item after the dialog read it.
#[derive(Clone, Copy, Debug)]
enum Since {
    Nothing,
    Vanished,
    Replaced,
}

#[derive(Clone, Debug)]
struct Item {
    beside: bool,
    /// The new name, as an index into the names of `name`.
    to: usize,
    since: Since,
}

fn name(i: usize) -> String {
    format!("{i}.txt")
}

/// Items named by position, with different targets. Names past the last
/// item are free, except the first of them, which another file holds.
fn batch() -> impl Strategy<Value = Vec<Item>> {
    (1..14_usize).prop_flat_map(|n| {
        let since = prop_oneof![
            8 => Just(Since::Nothing),
            1 => Just(Since::Vanished),
            1 => Just(Since::Replaced),
        ];
        let targets = Just((0..n + 3).collect::<Vec<_>>()).prop_shuffle();
        let rest = prop::collection::vec((prop::bool::weighted(0.15), since), n);
        (targets, rest).prop_map(|(targets, rest)| {
            rest.into_iter()
                .zip(targets)
                .map(|((beside, since), to)| Item { beside, to, since })
                .collect()
        })
    })
}

/// Writes the batch's files under `root` and returns the renames.
fn lay_out(root: &Path, batch: &[Item]) -> Vec<Move> {
    let folder = |beside| root.join(if beside { "b" } else { "a" });
    for beside in [false, true] {
        fs::create_dir(folder(beside)).unwrap();
        fs::write(folder(beside).join(name(batch.len())), "taken").unwrap();
    }
    let moves: Vec<_> = batch
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let path = folder(item.beside).join(name(i));
            fs::write(&path, format!("item {i}")).unwrap();
            Move {
                identity: identify(&path),
                path,
                name: name(item.to),
            }
        })
        .collect();
    for (i, item) in batch.iter().enumerate() {
        match item.since {
            Since::Nothing => {}
            Since::Vanished => fs::remove_file(&moves[i].path).unwrap(),
            Since::Replaced => {
                let new = root.join("new");
                fs::write(&new, format!("replacement {i}")).unwrap();
                fs::rename(&new, &moves[i].path).unwrap();
            }
        }
    }
    moves
}

/// Relative path to contents of every file under `root`.
fn tree(root: &Path) -> BTreeMap<PathBuf, String> {
    ["a", "b"]
        .iter()
        .flat_map(|dir| fs::read_dir(root.join(dir)).unwrap().flatten())
        .map(|e| {
            let path = e.path();
            let text = fs::read_to_string(&path).unwrap();
            (path.strip_prefix(root).unwrap().to_path_buf(), text)
        })
        .collect()
}

/// The outcome as text, with paths relative to `root`, in order.
fn relative(root: &Path, out: Outcome) -> Vec<String> {
    let cut = |path: &Path| path.strip_prefix(root).unwrap().display().to_string();
    let done = out
        .done
        .iter()
        .map(|(from, to)| format!("{} to {}", cut(from), cut(to)));
    let failed = out
        .failed
        .iter()
        .map(|f| format!("{} at {}: {}", cut(&f.origin), cut(&f.at), f.error));
    done.chain(failed).collect()
}

/// The plain version of `apply`: looks at every pending item each time.
fn scan(moves: Vec<Move>) -> Outcome {
    let mut pending: Vec<Pending> = moves
        .into_iter()
        .map(|m| Pending {
            origin: m.path.clone(),
            at: m.path,
            identity: m.identity,
            name: m.name,
        })
        .collect();
    let mut out = Outcome::default();
    let mut aside = 0;
    while !pending.is_empty() {
        let blocked = |p: &Pending| {
            let target = p.at.with_file_name(&p.name);
            pending.iter().any(|o| o.at == target && o.at != p.at)
        };
        if let Some(i) = pending.iter().position(|p| !blocked(p)) {
            super::finish(pending.remove(i), &mut out);
            continue;
        }
        aside += 1;
        let free = format!(".lark-rename-{}-{aside}", std::process::id());
        let p = &mut pending[0];
        match p.unchanged().and_then(|()| ops::rename(&p.at, &free)) {
            Ok(to) => p.at = to,
            Err(error) => {
                let p = pending.remove(0);
                out.failed.push(Failed {
                    origin: p.origin,
                    at: p.at,
                    error,
                });
            }
        }
    }
    out
}

proptest! {
    #[test]
    fn renames_match_a_plain_scan_and_lose_nothing(batch in batch()) {
        let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (one, two) = (one.path(), two.path());
        let moves = lay_out(one, &batch);
        let before: Vec<String> = {
            let mut all: Vec<_> = tree(one).into_values().collect();
            all.sort();
            all
        };
        let out = relative(one, apply(moves));
        let expected = relative(two, scan(lay_out(two, &batch)));
        prop_assert_eq!(out, expected);
        prop_assert_eq!(tree(one), tree(two));

        let mut after: Vec<_> = tree(one).into_values().collect();
        after.sort();
        prop_assert_eq!(after, before);
    }
}
