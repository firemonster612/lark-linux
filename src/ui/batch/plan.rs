//! Batch rename without the window: the new name a rule gives each item,
//! what blocks a name, and running the renames in an order that never
//! replaces a file.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use lark::ops;

use crate::ui::editing::{name_problem, stem_len};

/// How new names are made.
pub(super) enum Rule<'a> {
    /// Replaces every occurrence of `find` in the whole name.
    Replace { find: &'a str, with: &'a str },
    /// `template` with its first run of `#` replaced by the item's number,
    /// zero-padded to the run's length, or the number appended after a space
    /// when it has none. Files keep their extension.
    Number { template: &'a str, start: u64 },
}

pub(super) struct Item {
    pub path: PathBuf,
    pub is_dir: bool,
    /// Position in the original selection, so numbers stay put when only
    /// some items are retried.
    pub index: usize,
    /// What was at `path` when the dialog first read it. `None` until then,
    /// and after that if nothing was there.
    pub identity: Option<Identity>,
}

/// Device and inode, which a rename keeps, so a rename can tell its item
/// from something that took its place.
pub(super) type Identity = (u64, u64);

/// Blocking: the identity of whatever is at `path` now.
pub(super) fn identify(path: &Path) -> Option<Identity> {
    let meta = path.symlink_metadata().ok()?;
    Some((meta.dev(), meta.ino()))
}

impl Item {
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

/// One item's preview line.
#[derive(Debug, PartialEq)]
pub(super) struct Row {
    pub to: String,
    /// Why `to` can't be used. Blocks the whole batch.
    pub problem: Option<String>,
}

impl Row {
    pub fn changes(&self, item: &Item) -> bool {
        self.to != item.name()
    }
}

pub(super) fn new_name(rule: &Rule, item: &Item) -> String {
    let name = item.name();
    match *rule {
        Rule::Replace { find: "", .. } => name,
        Rule::Replace { find, with } => name.replace(find, with),
        Rule::Number { template, start } => {
            let n = start + item.index as u64;
            let base = match template.find('#') {
                Some(at) => {
                    let width = template[at..].chars().take_while(|&c| c == '#').count();
                    let rest = &template[at + width..];
                    format!("{}{n:0width$}{rest}", &template[..at])
                }
                None => format!("{template} {n}"),
            };
            let extension = &name[stem_len(&name, item.is_dir)..];
            format!("{}{extension}", base.trim())
        }
    }
}

/// The new name for every item and what, if anything, blocks it. `taken`
/// holds the names on disk in each item's folder. A name may reuse another
/// item's current name when that item moves away.
pub(super) fn preview(
    items: &[Item],
    rule: &Rule,
    taken: &HashMap<PathBuf, HashSet<OsString>>,
) -> Vec<Row> {
    let names: Vec<String> = items.iter().map(|i| new_name(rule, i)).collect();
    let key =
        |item: &Item, name: &str| (item.path.parent().map(Path::to_path_buf), name.to_owned());
    let mut finals: HashMap<_, usize> = HashMap::new();
    for (item, name) in items.iter().zip(&names) {
        *finals.entry(key(item, name)).or_default() += 1;
    }
    let leaving: HashSet<_> = items.iter().map(|i| i.path.clone()).collect();
    items
        .iter()
        .zip(names)
        .map(|(item, to)| {
            let problem = if to == item.name() {
                None
            } else if let Some(problem) = name_problem(&to) {
                Some(problem)
            } else if finals[&key(item, &to)] > 1 {
                Some("Another item gets this name".into())
            } else if is_taken(item, &to, taken)
                && !leaving.contains(&item.path.with_file_name(&to))
            {
                Some(format!("{to} already exists here"))
            } else {
                None
            };
            Row { to, problem }
        })
        .collect()
}

fn is_taken(item: &Item, name: &str, taken: &HashMap<PathBuf, HashSet<OsString>>) -> bool {
    item.path
        .parent()
        .and_then(|dir| taken.get(dir))
        .is_some_and(|names| names.contains(&OsString::from(name)))
}

/// Blocking: the names in each folder, for `preview`.
pub(super) fn read_taken(dirs: HashSet<PathBuf>) -> HashMap<PathBuf, HashSet<OsString>> {
    dirs.into_iter()
        .map(|dir| {
            let names = std::fs::read_dir(&dir)
                .map(|it| it.flatten().map(|e| e.file_name()).collect())
                .unwrap_or_default();
            (dir, names)
        })
        .collect()
}

/// One rename to run: the item at `path`, if it is still `identity`, gets
/// `name`.
pub(super) struct Move {
    pub path: PathBuf,
    pub identity: Option<Identity>,
    pub name: String,
}

#[derive(Debug, Default)]
pub(super) struct Outcome {
    /// (old path, new path) for every finished rename.
    pub done: Vec<(PathBuf, PathBuf)>,
    pub failed: Vec<Failed>,
}

#[derive(Debug)]
pub(super) struct Failed {
    pub origin: PathBuf,
    /// Where it is now: `origin`, unless stepping back from a swap failed.
    pub at: PathBuf,
    pub error: String,
}

/// Blocking: renames each path to its name with `ops::rename`, which never
/// replaces anything. A rename waits until no other pending item holds its
/// target. Items that only hold each other's targets (a swap) step aside
/// to a free hidden name first, and go back to their old name if their
/// final rename fails. An item that vanished or was replaced since the
/// dialog read it fails instead, and whatever is there stays untouched.
/// Of the items that can go, the earliest in `moves` goes first.
pub(super) fn apply(moves: Vec<Move>) -> Outcome {
    let held: HashSet<PathBuf> = moves.iter().map(|m| m.path.clone()).collect();
    let mut ready = BTreeSet::new();
    let mut waiting: HashMap<PathBuf, Vec<usize>> = HashMap::new();
    let mut pending = BTreeMap::new();
    for (i, m) in moves.into_iter().enumerate() {
        let target = m.path.with_file_name(&m.name);
        if target != m.path && held.contains(&target) {
            waiting.entry(target).or_default().push(i);
        } else {
            ready.insert(i);
        }
        pending.insert(
            i,
            Pending {
                at: m.path.clone(),
                origin: m.path,
                identity: m.identity,
                name: m.name,
            },
        );
    }
    let mut out = Outcome::default();
    let mut aside = 0;
    loop {
        let left = if let Some(i) = ready.pop_first() {
            // One that failed to step aside is gone, though others woke it.
            let Some(p) = pending.remove(&i) else {
                continue;
            };
            let left = p.at.clone();
            finish(p, &mut out);
            left
        } else if let Some(mut entry) = pending.first_entry() {
            // Every remaining item waits on another one: break the cycle.
            let p = entry.get_mut();
            let free = loop {
                aside += 1;
                let name = format!(".lark-rename-{}-{aside}", std::process::id());
                if p.at.with_file_name(&name).symlink_metadata().is_err() {
                    break name;
                }
            };
            match p.unchanged().and_then(|()| ops::rename(&p.at, &free)) {
                Ok(to) => std::mem::replace(&mut p.at, to),
                Err(error) => {
                    let p = entry.remove();
                    let left = p.at.clone();
                    out.failed.push(Failed {
                        origin: p.origin,
                        at: p.at,
                        error,
                    });
                    left
                }
            }
        } else {
            return out;
        };
        ready.extend(waiting.remove(&left).into_iter().flatten());
    }
}

/// An item `apply` has yet to rename.
struct Pending {
    origin: PathBuf,
    at: PathBuf,
    identity: Option<Identity>,
    name: String,
}

impl Pending {
    /// Fails unless `at` still holds the item the dialog read.
    fn unchanged(&self) -> Result<(), String> {
        let name = self.origin.file_name().unwrap_or_default();
        let name = name.to_string_lossy();
        match identify(&self.at) {
            None => Err(format!("{name} no longer exists")),
            Some(now) if Some(now) != self.identity => Err(format!("{name} was replaced")),
            Some(_) => Ok(()),
        }
    }
}

/// Gives `p` its final name. One that stepped aside goes back if that fails.
fn finish(p: Pending, out: &mut Outcome) {
    match p.unchanged().and_then(|()| ops::rename(&p.at, &p.name)) {
        Ok(to) => out.done.push((p.origin, to)),
        Err(error) => {
            let mut at = p.at.clone();
            if at != p.origin && p.unchanged().is_ok() {
                let old = p.origin.file_name().unwrap_or_default().to_string_lossy();
                at = ops::rename(&at, &old).unwrap_or(at);
            }
            out.failed.push(Failed {
                origin: p.origin,
                at,
                error,
            });
        }
    }
}

#[cfg(test)]
mod properties;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Scratch(PathBuf);
    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("lark-batch-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir(&dir).unwrap();
            Scratch(dir)
        }
        fn file(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, name).unwrap();
            path
        }
        /// File names and contents on disk, sorted.
        fn files(&self) -> Vec<(String, String)> {
            let mut all: Vec<_> = fs::read_dir(&self.0)
                .unwrap()
                .flatten()
                .map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    (name, fs::read_to_string(e.path()).unwrap_or_default())
                })
                .collect();
            all.sort();
            all
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn items(paths: &[PathBuf]) -> Vec<Item> {
        paths
            .iter()
            .enumerate()
            .map(|(index, p)| Item {
                path: p.clone(),
                is_dir: p.is_dir(),
                index,
                identity: identify(p),
            })
            .collect()
    }

    fn at(dir: &str, names: &[&str]) -> Vec<Item> {
        let paths: Vec<_> = names.iter().map(|n| Path::new(dir).join(n)).collect();
        items(&paths)
    }

    /// Moves for `apply`, with each path's identity as it is now.
    fn moves(s: &[(&PathBuf, &str)]) -> Vec<Move> {
        s.iter()
            .map(|(path, name)| Move {
                path: path.to_path_buf(),
                identity: identify(path),
                name: name.to_string(),
            })
            .collect()
    }

    fn pairs(s: &[(&str, &str)]) -> Vec<(String, String)> {
        s.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    #[test]
    fn numbers_pad_to_the_hash_run_and_keep_extensions() {
        let list = at("/d", &["a.jpg", "b.tar.gz", ".rc", "Folder"]);
        let rule = Rule::Number {
            template: "Trip ###",
            start: 9,
        };
        let names: Vec<_> = list.iter().map(|i| new_name(&rule, i)).collect();
        assert_eq!(
            names,
            ["Trip 009.jpg", "Trip 010.gz", "Trip 011", "Trip 012"]
        );
        let plain = Rule::Number {
            template: "Photo",
            start: 1,
        };
        assert_eq!(new_name(&plain, &list[0]), "Photo 1.jpg");
        let mid = Rule::Number {
            template: "x-#-y",
            start: 1,
        };
        assert_eq!(new_name(&mid, &list[0]), "x-1-y.jpg");
    }

    #[test]
    fn replace_covers_every_occurrence_and_empty_find_keeps_names() {
        let list = at("/d", &["IMG_IMG.png"]);
        let rule = Rule::Replace {
            find: "IMG",
            with: "Trip",
        };
        assert_eq!(new_name(&rule, &list[0]), "Trip_Trip.png");
        let none = Rule::Replace {
            find: "",
            with: "x",
        };
        assert_eq!(new_name(&none, &list[0]), "IMG_IMG.png");
    }

    #[test]
    fn preview_flags_duplicates_existing_names_and_bad_names() {
        let list = at("/d", &["a 1.txt", "b 1.txt", "c.txt", "d.txt"]);
        let taken = HashMap::from([(
            PathBuf::from("/d"),
            ["a 1.txt", "b 1.txt", "c.txt", "d.txt", "keep.txt"]
                .map(OsString::from)
                .into(),
        )]);
        let problems = |rule: Rule| -> Vec<bool> {
            preview(&list, &rule, &taken)
                .iter()
                .map(|r| r.problem.is_some())
                .collect()
        };
        // "a 1.txt" and "b 1.txt" both become "1.txt".
        let strip = Rule::Replace {
            find: "a ",
            with: "",
        };
        assert_eq!(problems(strip), [false, false, false, false]);
        let both = Rule::Replace {
            find: " ",
            with: "/",
        };
        assert_eq!(problems(both), [true, true, false, false]);
        // "c.txt" -> "keep.txt" exists outside the batch.
        let onto = Rule::Replace {
            find: "c",
            with: "keep",
        };
        assert_eq!(problems(onto), [false, false, true, false]);
        // "d.txt" -> "c.txt" is fine only because c moves too; here c stays.
        let shift = Rule::Replace {
            find: "d",
            with: "c",
        };
        assert_eq!(problems(shift), [false, false, false, true]);
    }

    #[test]
    fn shifting_numbers_into_each_others_names_is_allowed() {
        let list = at("/d", &["1.txt", "2.txt", "3.txt"]);
        let taken = HashMap::from([(
            PathBuf::from("/d"),
            ["1.txt", "2.txt", "3.txt"].map(OsString::from).into(),
        )]);
        let rule = Rule::Number {
            template: "#",
            start: 2,
        };
        let rows = preview(&list, &rule, &taken);
        assert!(rows.iter().all(|r| r.problem.is_none()), "{rows:?}");
    }

    #[test]
    fn apply_orders_chains_and_swaps_without_overwriting() {
        let s = Scratch::new("swap");
        let (a, b, c) = (s.file("a"), s.file("b"), s.file("c"));
        // A chain (c->d, b->c) and a swap (a<->b would collide) in one batch.
        let out = apply(moves(&[(&a, "b"), (&b, "a"), (&c, "d")]));
        assert!(out.failed.is_empty(), "{:?}", out.failed);
        assert_eq!(out.done.len(), 3);
        assert_eq!(s.files(), pairs(&[("a", "b"), ("b", "a"), ("d", "c")]));
        let chain = apply(moves(&[(&s.0.join("a"), "e"), (&s.0.join("d"), "a")]));
        assert!(chain.failed.is_empty());
        assert_eq!(s.files(), pairs(&[("a", "c"), ("b", "a"), ("e", "b")]));
    }

    #[test]
    fn apply_finishes_long_shifts_and_long_cycles() {
        const N: usize = 3_000;
        let s = Scratch::new("long");
        let name = |i: usize| format!("{i:04}");
        let paths: Vec<_> = (0..N).map(|i| s.file(&name(i))).collect();
        let to = |by: usize| -> Vec<Move> {
            (0..N)
                .map(|i| Move {
                    path: paths[i].clone(),
                    identity: identify(&paths[i]),
                    name: name((i + by) % (N + 1)),
                })
                .collect()
        };
        // Every item but the last waits for the next one.
        let out = apply(to(1));
        assert!(out.failed.is_empty(), "{:?}", out.failed);
        assert_eq!(out.done.len(), N);
        assert_eq!(out.done[0].0, paths[N - 1]);
        assert!(s
            .files()
            .iter()
            .enumerate()
            .all(|(i, (at, was))| { (at, was) == (&name(i + 1), &name(i)) }));

        // A ring: each takes the next one's name and the last the first's.
        let ring: Vec<_> = (1..=N)
            .map(|i| Move {
                path: s.0.join(name(i)),
                identity: identify(&s.0.join(name(i))),
                name: name(i % N + 1),
            })
            .collect();
        let out = apply(ring);
        assert!(out.failed.is_empty(), "{:?}", out.failed);
        let files = s.files();
        assert_eq!(files.len(), N);
        assert_eq!(files[0], (name(1), name(N - 1)));
        assert_eq!(files[1], (name(2), name(0)));
    }

    #[test]
    fn apply_never_replaces_a_file_that_appeared() {
        let s = Scratch::new("race");
        let (a, b) = (s.file("a"), s.file("b"));
        s.file("new");
        let out = apply(moves(&[(&a, "new"), (&b, "c")]));
        assert_eq!(out.done, [(b, s.0.join("c"))]);
        assert_eq!(out.failed.len(), 1);
        assert_eq!(out.failed[0].at, a);
        assert_eq!(s.files(), pairs(&[("a", "a"), ("c", "b"), ("new", "new")]));
    }

    #[test]
    fn apply_leaves_replaced_and_vanished_items_alone_on_every_try() {
        let s = Scratch::new("replaced");
        let (a, b) = (s.file("a"), s.file("b"));
        let first = moves(&[(&a, "x"), (&b, "y")]);
        let original = first[0].identity;
        // Something else takes a's place, and b disappears.
        fs::write(s.0.join("other"), "other").unwrap();
        fs::rename(s.0.join("other"), &a).unwrap();
        fs::remove_file(&b).unwrap();

        let out = apply(first);
        assert!(out.done.is_empty(), "{:?}", out.done);
        let errors: Vec<_> = out.failed.iter().map(|f| f.error.as_str()).collect();
        assert_eq!(errors, ["a was replaced", "b no longer exists"]);
        assert_eq!(s.files(), pairs(&[("a", "other")]));

        // A retry carries the identity read first, not the replacement's.
        let retry = apply(vec![Move {
            path: out.failed[0].at.clone(),
            identity: original,
            name: "x".into(),
        }]);
        assert_eq!(retry.failed.len(), 1);
        assert_eq!(s.files(), pairs(&[("a", "other")]));
    }
}
