use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions, Permissions};
use std::io;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use super::control::Gate;
use super::placed::{Fingerprint, RenameProof, TreeStamp};
use super::transfer::{open_dir, run_steps, Expected, Step};
use super::{
    fail, invalid, rename_noreplace, trash, trash_dir, Batch, Conflict, Control, Placed, Restored,
    Rewrite,
};

/// An identity-checked file operation and the information needed to reverse it.
#[derive(Debug)]
pub enum Change {
    Move(Placed),
    Trash(Placed),
    Restore(Placed),
    RestoreMerged(Placed),
    TrashMerged(Placed),
    Renames(Vec<Placed>),
    Mode { item: Placed, permissions: u32 },
    Rewrite(Box<Rewrite>),
}

impl Change {
    pub fn move_source(&self) -> Option<&Path> {
        match self {
            Self::Move(item) => Some(&item.to),
            _ => None,
        }
    }

    pub fn update(&mut self, restored: &Restored) {
        match self {
            Self::Move(item)
            | Self::Trash(item)
            | Self::Restore(item)
            | Self::RestoreMerged(item)
            | Self::TrashMerged(item)
            | Self::Mode { item, .. } => {
                restored.update(item);
            }
            Self::Renames(items) => {
                for item in items {
                    restored.update(item);
                }
            }
            Self::Rewrite(rewrite) => restored.update(&mut rewrite.item),
        }
    }

    pub fn forget_restored(&mut self, batch: &Batch) -> bool {
        match self {
            Self::Restore(item) | Self::RestoreMerged(item) => {
                batch.done.iter().any(|(from, _)| from == &item.to)
            }
            _ => false,
        }
    }
}

#[derive(Default)]
pub struct Replay {
    pub batch: Batch,
    /// Reverses just the successful changes, in reverse order.
    pub inverse: Vec<Change>,
    /// Changes that can be retried after fixing an error.
    pub pending: Vec<Change>,
    pub restored: Restored,
}

pub fn replay(changes: Vec<Change>, redo: bool) -> Replay {
    replay_at(changes, &trash_dir(), redo)
}

pub fn replay_tracked(
    changes: Vec<Change>,
    control: &Control,
    redo: bool,
    mut progress: impl FnMut(u64, u64),
) -> Replay {
    replay_with(changes, &trash_dir(), redo, control.into(), &mut progress)
}

pub(super) fn replay_at(changes: Vec<Change>, home: &Path, redo: bool) -> Replay {
    replay_with(
        changes,
        home,
        redo,
        (&AtomicBool::new(false)).into(),
        &mut |_, _| {},
    )
}

fn replay_with(
    changes: Vec<Change>,
    home: &Path,
    redo: bool,
    gate: Gate,
    progress: &mut dyn FnMut(u64, u64),
) -> Replay {
    let mut out = Replay::default();
    if redo {
        if let Err((path, error)) = preflight(&changes, home) {
            out.batch.fail(&path, error);
            out.pending = changes;
            return out;
        }
    }
    for change in changes {
        if gate.stopped() {
            if let Some(path) = change.move_source() {
                out.batch.skipped.push(path.to_owned());
            }
            out.pending.push(change);
            continue;
        }
        if let Change::Renames(items) = change {
            replay_renames(items, &mut out);
            continue;
        }
        if let Change::Rewrite(rewrite) = change {
            replay_rewrite(rewrite, &mut out);
            continue;
        }
        let item = match &change {
            Change::Move(item)
            | Change::Trash(item)
            | Change::Restore(item)
            | Change::RestoreMerged(item)
            | Change::TrashMerged(item)
            | Change::Mode { item, .. } => item,
            Change::Renames(_) | Change::Rewrite(_) => unreachable!(),
        };
        let unchanged = match &change {
            Change::TrashMerged(_) => {
                let resolved = item.to.canonicalize().ok();
                if out.pending.iter().any(|change| {
                    change.move_source().is_some_and(|source| {
                        source.starts_with(&item.to)
                            || resolved.as_ref().is_some_and(|dir| source.starts_with(dir))
                    })
                }) {
                    out.pending.push(change);
                    continue;
                }
                fs::symlink_metadata(&item.to).is_ok_and(|meta| {
                    meta.is_dir()
                        && item.print.is_some_and(|print| {
                            (print.root.dev, print.root.ino) == (meta.dev(), meta.ino())
                        })
                        && fs::read_dir(&item.to)
                            .is_ok_and(|mut children| children.next().is_none())
                })
            }
            Change::Mode { .. } => fs::symlink_metadata(&item.to).is_ok_and(|m| item.matches(&m)),
            _ => item.unchanged(),
        };
        if !unchanged {
            if matches!(change, Change::Restore(_) | Change::RestoreMerged(_))
                && trash::drive_disconnected(&item.to)
            {
                out.batch
                    .fail(&item.to, "The drive is not connected.".into());
                out.pending.push(change);
            } else {
                out.batch.reject(&item.to);
            }
            continue;
        }
        let result = match &change {
            Change::Move(_) => move_back(item, gate, progress),
            Change::Trash(_) | Change::TrashMerged(_) => {
                let emptied;
                let before_trash = if matches!(change, Change::TrashMerged(_)) {
                    // The preceding moves changed the directory's fingerprint.
                    emptied = Placed::new(item.from.clone(), item.to.clone());
                    &emptied
                } else {
                    item
                };
                trash::trash_one(home, &item.to)
                    .map(|to| Placed {
                        from: item.to.clone(),
                        ..before_trash.moved_to(to)
                    })
                    .map_err(|e| fail("Cannot trash", &item.to, e))
            }
            Change::Restore(_) | Change::RestoreMerged(_) => trash::restore_item(&item.to, false)
                .map(|to| Placed::new(item.to.clone(), to))
                .map_err(|e| fail("Cannot restore", &item.to, e)),
            Change::Mode { permissions, .. } => {
                let root = item.print.expect("checked permissions").root;
                change_mode_checked(&item.to, root.dev, root.ino, Some(root), |_| *permissions)
                    .and_then(|(_, inverse)| {
                        inverse.ok_or_else(|| invalid("The permissions stayed the same"))
                    })
                    .and_then(|change| match change {
                        Change::Mode { item, .. } => Ok(item),
                        _ => Err(invalid("Cannot undo permission change")),
                    })
                    .map_err(|e| fail("Cannot change permissions", &item.to, e))
            }
            Change::Renames(_) | Change::Rewrite(_) => unreachable!(),
        };
        match result {
            Ok(mut placed) => {
                let pair = (item.to.clone(), placed.to.clone());
                let inverse = match &change {
                    Change::Move(_) => {
                        record_proof(item, &placed, &mut out.restored);
                        Change::Move(placed)
                    }
                    Change::Trash(_) => Change::Restore(placed),
                    Change::Restore(_) => {
                        record_proof(item, &placed, &mut out.restored);
                        Change::Trash(placed)
                    }
                    Change::TrashMerged(_) => Change::RestoreMerged(placed),
                    Change::RestoreMerged(_) => Change::TrashMerged(placed),
                    Change::Mode { .. } => {
                        let root = item.print.expect("checked permissions").root;
                        placed.before_rename = Some(root);
                        record_proof(item, &placed, &mut out.restored);
                        Change::Mode {
                            item: placed,
                            permissions: root.mode & 0o7777,
                        }
                    }
                    Change::Renames(_) | Change::Rewrite(_) => unreachable!(),
                };
                out.batch.done.push(pair);
                out.inverse.push(inverse);
            }
            Err(_) if gate.cancelled() => {
                out.batch.skipped.push(item.to.clone());
                out.pending.push(change);
            }
            Err(error) => {
                out.batch.fail(&item.to, error);
                out.pending.push(change);
            }
        }
    }
    for change in &mut out.inverse {
        if let Change::TrashMerged(folder) = change {
            // Moving descendants back was part of this operation. Record the
            // restored folder after those moves instead of while it was empty.
            let now = Placed::new(folder.from.clone(), folder.to.clone());
            if now
                .print
                .zip(folder.print)
                .is_some_and(|(a, b)| (a.root.dev, a.root.ino) == (b.root.dev, b.root.ino))
            {
                *folder = now;
            }
        }
    }
    out.inverse.reverse();
    out
}

fn replay_rewrite(mut rewrite: Box<Rewrite>, out: &mut Replay) {
    match rewrite.replay(&mut out.restored) {
        Ok(true) => {
            let path = rewrite.item.to.clone();
            out.batch.done.push((path.clone(), path));
            out.inverse.push(Change::Rewrite(rewrite));
        }
        Ok(false) => {
            out.batch.reject(&rewrite.item.to);
            out.pending.push(Change::Rewrite(rewrite));
        }
        Err(e) => {
            let path = &rewrite.item.to;
            out.batch.fail(path, fail("Cannot restore", path, e));
            out.pending.push(Change::Rewrite(rewrite));
        }
    }
}

/// Check the full redo before an earlier change can displace an item. Entries
/// record which names the preceding steps will vacate or fill.
fn preflight(changes: &[Change], home: &Path) -> Result<(), (PathBuf, String)> {
    let mut occupied = HashMap::new();
    let mut folders = HashSet::new();
    let check = |item: &Placed| {
        if item.unchanged() {
            Ok(())
        } else {
            let error = if trash::drive_disconnected(&item.to) {
                "The drive is not connected.".into()
            } else {
                format!("{} changed or is gone.", item.to.display())
            };
            Err((item.to.clone(), error))
        }
    };
    let free = |path: &Path, occupied: &HashMap<PathBuf, bool>| {
        let taken = match occupied.get(path) {
            Some(&taken) => taken,
            None => match fs::symlink_metadata(path) {
                Ok(_) => true,
                Err(e) if e.kind() == io::ErrorKind::NotFound => false,
                Err(e) => return Err((path.to_owned(), fail("Cannot check", path, e))),
            },
        };
        if taken {
            Err((
                path.to_owned(),
                format!("{} is already in use.", path.display()),
            ))
        } else {
            Ok(())
        }
    };
    for change in changes {
        let item = match change {
            Change::Rewrite(rewrite) => {
                check(&rewrite.item)?;
                check_parent(&rewrite.item.to)?;
                continue;
            }
            Change::Renames(items) => {
                for item in items {
                    check(item)?;
                    check_parent(&item.to)?;
                    occupied.insert(item.to.clone(), false);
                }
                for item in items {
                    let target = trash::absolute(&item.from)
                        .map_err(|e| (item.from.clone(), fail("Cannot check", &item.from, e)))?;
                    check_parent(&target)?;
                    free(&target, &occupied)?;
                    occupied.insert(target, true);
                }
                continue;
            }
            Change::Move(item)
            | Change::Trash(item)
            | Change::TrashMerged(item)
            | Change::Restore(item)
            | Change::RestoreMerged(item)
            | Change::Mode { item, .. } => item,
        };
        if matches!(change, Change::Mode { .. }) {
            if !fs::symlink_metadata(&item.to).is_ok_and(|m| item.matches(&m)) {
                return Err((
                    item.to.clone(),
                    format!("{} changed or is gone.", item.to.display()),
                ));
            }
            continue;
        }
        check(item)?;
        let target = match change {
            Change::Move(_) => {
                check_parent(&item.to)?;
                let parent = item.from.parent().ok_or_else(|| {
                    (
                        item.from.clone(),
                        "The destination has no parent folder.".into(),
                    )
                })?;
                let target = if folders.contains(parent) {
                    item.from.clone()
                } else {
                    check_parent(&item.from)?;
                    open_dir(parent)
                        .map_err(|e| (item.from.clone(), e))?
                        .join(item.from.file_name().unwrap_or_default())
                };
                Some(target)
            }
            Change::Restore(_) | Change::RestoreMerged(_) => {
                let (target, _) = trash::restore_target(&item.to)
                    .map_err(|e| (item.to.clone(), fail("Cannot restore", &item.to, e)))?;
                let original = trash::absolute(&item.from).unwrap_or_else(|_| item.from.clone());
                let target = trash::absolute(&target).unwrap_or(target);
                if target != original {
                    return Err((
                        item.to.clone(),
                        "The original location in Trash changed.".into(),
                    ));
                }
                check_parent(&item.to)?;
                check_parent(&target)?;
                if matches!(change, Change::RestoreMerged(_)) {
                    folders.insert(target.clone());
                }
                Some(target)
            }
            Change::Trash(_) | Change::TrashMerged(_) => {
                trash::check_trash(home, &item.to)
                    .map_err(|e| (item.to.clone(), fail("Cannot trash", &item.to, e)))?;
                None
            }
            _ => None,
        };
        occupied.insert(item.to.clone(), false);
        if let Some(target) = target {
            free(&target, &occupied)?;
            occupied.insert(target, true);
        }
    }
    Ok(())
}

fn check_parent(path: &Path) -> Result<(), (PathBuf, String)> {
    trash::writable_folder(path.parent().unwrap_or(Path::new("/")))
        .map_err(|e| (path.to_owned(), fail("Cannot write", path, e)))
}

fn move_back(
    item: &Placed,
    gate: Gate,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<Placed, String> {
    let (parent, name) = item
        .from
        .parent()
        .zip(item.from.file_name())
        .ok_or_else(|| format!("Cannot move {} back", item.to.display()))?;
    let mut step = Step::new(&item.to, open_dir(parent)?, name, Expected::Undo(item));
    // Keep an occupied original path intact and keep the undo action for retry.
    step.conflict = Conflict::Replace;
    let mut batch = Batch::default();
    let mut placed = Vec::new();
    run_steps(
        vec![step],
        true,
        gate,
        progress,
        &mut batch,
        Some(&mut placed),
    );
    placed.pop().ok_or_else(|| {
        batch.failed.into_iter().next().map_or_else(
            || format!("Cannot move {} back", item.to.display()),
            |failure| failure.error,
        )
    })
}

/// A renamed item's previous history can remain valid after its ctime changes.
fn record_proof(item: &Placed, placed: &Placed, restored: &mut Restored) {
    if placed.to != item.from {
        return;
    }
    let (Some(prior), Some(current), Some(root)) = (item.print, placed.print, item.before_rename)
    else {
        return;
    };
    if (prior.root.dev, prior.root.ino) == (current.root.dev, current.root.ino) {
        restored.0.insert(
            placed.to.clone(),
            RenameProof {
                original: Fingerprint { root, ..prior },
                root: current.root,
            },
        );
    }
}

/// Records a batch rename as one item. The old names can form a cycle.
fn replay_renames(items: Vec<Placed>, out: &mut Replay) {
    let mut remaining = Vec::new();
    let mut reversed = Vec::new();
    let mut staged = Vec::new();
    let mut staging_dirs = Vec::new();
    for item in items {
        if item.unchanged() {
            remaining.push(item);
        } else {
            out.batch.reject(&item.to);
        }
    }
    while !remaining.is_empty() {
        let ready = remaining
            .iter()
            .position(|item| !remaining.iter().any(|other| other.to == item.from));
        if let Some(i) = ready {
            let item = remaining.remove(i);
            match move_back(&item, (&AtomicBool::new(false)).into(), &mut |_, _| {}) {
                Ok(placed) => {
                    let source = staged
                        .iter()
                        .find(|(path, _)| path == &item.to)
                        .map_or_else(
                            || item.to.clone(),
                            |(_, original): &(_, Placed)| original.to.clone(),
                        );
                    let mut placed = placed;
                    placed.from = source.clone();
                    record_proof(&item, &placed, &mut out.restored);
                    out.batch.done.push((source, placed.to.clone()));
                    reversed.push(placed);
                }
                Err(error) => {
                    let mut item = item;
                    if let Some((_, original)) = staged.iter().find(|(path, _)| path == &item.to) {
                        if item.unchanged() && rename_noreplace(&item.to, &original.to).is_ok() {
                            item = Placed::new(item.from, original.to.clone());
                        }
                    }
                    out.batch.fail(&item.to, error);
                    out.pending.push(Change::Move(item));
                }
            }
        } else {
            let item = remaining.remove(0);
            let actual = item.to.clone();
            let result = (|| {
                if !item.unchanged() {
                    return Err(invalid("It changed since the rename"));
                }
                let parent = actual.parent().ok_or_else(|| invalid("Missing folder"))?;
                let temp = tempfile::Builder::new()
                    .prefix(".lark-undo-")
                    .tempdir_in(parent)?;
                let dest = temp.path().join("item");
                rename_noreplace(&actual, &dest)?;
                // Retain the staging folder until this worker can move the item,
                // or expose its path in a failure if another process blocks it.
                Ok((dest, temp))
            })();
            match result {
                Ok((dest, temp)) => {
                    let mut moved = Placed::new(item.from.clone(), dest.clone());
                    moved.before_rename = item.before_rename;
                    staged.push((dest, item));
                    remaining.push(moved);
                    let result = temp.keep();
                    // Removed after all the reserved names have been resolved.
                    staging_dirs.push(result);
                }
                Err(error) => {
                    out.batch
                        .fail(&actual, fail("Cannot undo rename", &actual, error));
                    out.pending.push(Change::Move(item));
                }
            }
        }
    }
    for directory in staging_dirs {
        let _ = fs::remove_dir(directory);
    }
    if !reversed.is_empty() {
        out.inverse.push(Change::Renames(reversed));
    }
}

pub fn change_mode(
    path: &Path,
    dev: u64,
    ino: u64,
    change: impl FnOnce(u32) -> u32,
) -> io::Result<(u32, Option<Change>)> {
    change_mode_checked(path, dev, ino, None, change)
}

fn change_mode_checked(
    path: &Path,
    dev: u64,
    ino: u64,
    expected: Option<TreeStamp>,
    change: impl FnOnce(u32) -> u32,
) -> io::Result<(u32, Option<Change>)> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
        .open(path)?;
    let meta = file.metadata()?;
    let before = TreeStamp::of(&meta);
    if meta.is_symlink()
        || (dev, ino) != (before.dev, before.ino)
        || expected.is_some_and(|expected| expected != before)
    {
        return Err(invalid("The item is a link or has changed"));
    }
    let old = before.mode & 0o7777;
    let new = change(old);
    if new == old {
        return Ok((old, None));
    }
    let fd = format!("/proc/self/fd/{}", file.as_raw_fd());
    fs::set_permissions(fd, Permissions::from_mode(new))?;
    let root = TreeStamp::of(&file.metadata()?);
    let inverse = (old != root.mode & 0o7777).then(|| Change::Mode {
        item: Placed {
            from: path.to_owned(),
            to: path.to_owned(),
            print: Some(Fingerprint { root, children: 0 }),
            before_rename: Some(before),
        },
        permissions: old,
    });
    Ok((root.mode & 0o7777, inverse))
}

#[cfg(test)]
mod properties;
#[cfg(test)]
mod tests;
