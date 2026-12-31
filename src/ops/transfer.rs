//! Copy and move: plans one step per source, renames what it can and copies
//! the rest, gating taken names through `collisions`.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::collisions;
use super::control::Gate;
use super::copy::{copy_top, remove_sources, stamp, tree_size, Progress};
use super::placed::{fingerprint, TreeStamp};
use super::{
    create_named, fail, on_fuse, parent_real, rename_noreplace, Batch, Conflict, Control, Failure,
    MoveSources, Placed, SourceIdentity,
};

/// Copies or moves `sources` into the folder `dest`. Never overwrites: a taken
/// name becomes "name (1).ext". Progress reports (bytes copied, bytes to copy);
/// moves that rename count no bytes.
/// A move across filesystems copies, then removes only source items that are
/// unchanged since they were copied, and reports any it left in place.
/// Setting `cancel` stops between items and abandons a copy in progress, which
/// leaves nothing behind; the rest land in `skipped`.
#[cfg(test)]
pub(super) fn transfer(
    sources: &[PathBuf],
    dest: &Path,
    cut: bool,
    cancel: &std::sync::atomic::AtomicBool,
    progress: impl FnMut(u64, u64),
) -> Batch {
    transfer_steps(sources, dest, cut, None, cancel.into(), progress, None)
}

/// Transfers items and captures each undo entry as soon as its item is placed.
/// A checked move uses the identities saved on its first attempt. `control`
/// can pause or cancel it, and decides what happens to taken names, waiting
/// for a choice before anything changes if it has none.
pub fn transfer_tracked(
    sources: &[PathBuf],
    dest: &Path,
    cut: bool,
    expected: Option<&MoveSources>,
    control: &Control,
    progress: impl FnMut(u64, u64),
) -> (Batch, Vec<Placed>) {
    let mut placed = Vec::new();
    let batch = transfer_steps(
        sources,
        dest,
        cut,
        expected,
        control.into(),
        progress,
        Some(&mut placed),
    );
    (batch, placed)
}

fn transfer_steps(
    sources: &[PathBuf],
    dest: &Path,
    cut: bool,
    expected: Option<&MoveSources>,
    gate: Gate,
    mut progress: impl FnMut(u64, u64),
    record: Option<&mut Vec<Placed>>,
) -> Batch {
    let mut out = Batch::default();
    let dest_real = match open_dir(dest) {
        Ok(real) => real,
        Err(error) => {
            for src in sources {
                out.fail(src, error.clone());
            }
            return out;
        }
    };
    let mut steps = Vec::new();
    for src in sources {
        match src.file_name() {
            Some(name) => steps.push(Step::new(
                src,
                dest_real.clone(),
                name,
                expected.map_or(Expected::Any, Expected::Source),
            )),
            None => out.fail(src, format!("Cannot transfer {}", src.display())),
        }
    }
    let mut merged = Vec::new();
    if let Some(control) = gate.control {
        (steps, merged) = collisions::resolve(steps, cut, control, &mut out);
    }
    run_steps(steps, cut, gate, &mut progress, &mut out, record);
    collisions::finish_merges(merged, gate, &mut out);
    out
}

/// One source to put into `dest` under `name`, or a numbered name.
pub(super) struct Step<'a> {
    pub(super) src: PathBuf,
    pub(super) dest: PathBuf,
    pub(super) name: OsString,
    pub(super) expected: Expected<'a>,
    /// `src` is already in `dest`, so its own name is always taken.
    pub(super) same_dir: bool,
    /// `dest` is on FUSE, which may not rename without replacing, so a copy is
    /// made straight under its final name.
    pub(super) direct: bool,
    pub(super) conflict: Conflict,
    pub(super) replace: Option<Placed>,
    pub(super) merge_parent: Option<(u64, u64)>,
}

#[derive(Clone, Copy)]
pub(super) enum Expected<'a> {
    Any,
    Source(&'a MoveSources),
    Merge(Option<SourceIdentity>),
    Undo(&'a Placed),
}

impl<'a> Step<'a> {
    pub(super) fn new(src: &Path, dest: PathBuf, name: &OsStr, expected: Expected<'a>) -> Self {
        Self {
            same_dir: parent_real(src).as_deref() == Some(dest.as_path()),
            direct: on_fuse(&dest),
            src: src.to_owned(),
            dest,
            name: name.to_owned(),
            expected,
            conflict: Conflict::KeepBoth,
            replace: None,
            merge_parent: None,
        }
    }

    /// True if another item already has this step's name in `dest`.
    pub(super) fn taken(&self) -> bool {
        !self.same_dir && fs::symlink_metadata(self.dest.join(&self.name)).is_ok()
    }

    /// Whether `e` from placing the item means it was skipped for a taken name.
    pub(super) fn skips(&self, e: &io::Error) -> bool {
        self.conflict == Conflict::Skip && e.kind() == io::ErrorKind::AlreadyExists
    }

    fn check_destination(&self, out: &mut Batch) -> bool {
        if self.merge_parent.is_some_and(|id| {
            !fs::symlink_metadata(&self.dest).is_ok_and(|m| m.is_dir() && (m.dev(), m.ino()) == id)
        }) {
            out.fail(
                &self.src,
                format!("{} changed during the merge", self.dest.display()),
            );
            return false;
        }
        true
    }

    pub(super) fn metadata(&self, out: &mut Batch) -> Option<fs::Metadata> {
        let meta = match fs::symlink_metadata(&self.src) {
            Ok(meta) => meta,
            Err(e) => {
                if matches!(self.expected, Expected::Undo(_)) {
                    out.reject(&self.src);
                } else {
                    out.fail(&self.src, fail("Cannot read", &self.src, e));
                }
                return None;
            }
        };
        let valid = match self.expected {
            Expected::Any => true,
            Expected::Source(sources) => sources.matches(&self.src, &meta),
            Expected::Merge(identity) => identity == Some(SourceIdentity::of(&meta, true)),
            Expected::Undo(item) => item.matches(&meta),
        };
        if valid {
            Some(meta)
        } else {
            out.reject(&self.src);
            None
        }
    }

    fn check_undo(&self, meta: &fs::Metadata, out: &mut Batch) -> bool {
        if let Expected::Undo(item) = self.expected {
            if fingerprint(&self.src, meta) != item.print {
                out.reject(&self.src);
                return false;
            }
        }
        true
    }
}

/// The resolved folder at `dest`, or why it cannot take items.
pub(super) fn open_dir(dest: &Path) -> Result<PathBuf, String> {
    match fs::canonicalize(dest) {
        Ok(real) if real.is_dir() => Ok(real),
        Ok(_) => Err(format!("{} is not a folder", dest.display())),
        Err(e) => Err(fail("Cannot open", dest, e)),
    }
}

pub(super) fn run_steps(
    steps: Vec<Step>,
    cut: bool,
    gate: Gate,
    progress: &mut dyn FnMut(u64, u64),
    out: &mut Batch,
    mut record: Option<&mut Vec<Placed>>,
) {
    // Rename first, so only what must be copied is sized.
    let mut copies = Vec::new();
    for step in steps {
        let src = step.src.as_path();
        if gate.stopped() {
            out.skipped.push(src.to_owned());
            continue;
        }
        if !step.check_destination(out) {
            continue;
        }
        let Some(meta) = step.metadata(out) else {
            continue;
        };
        let is_dir = meta.is_dir();
        if let Err(e) = check_source(src, is_dir, &step.dest, cut) {
            out.fail(src, e);
            continue;
        }
        if step.conflict == Conflict::Skip && step.taken() {
            out.existing.push(src.to_owned());
            continue;
        }
        let in_place = step.same_dir && src.file_name() == Some(step.name.as_os_str());
        if !cut
            || ((step.replace.is_some() || matches!(step.expected, Expected::Undo(_)))
                && fs::metadata(&step.dest).is_ok_and(|dest| dest.dev() != meta.dev()))
        {
            copies.push(step);
        } else if !step.check_undo(&meta, out) {
            continue;
        } else if in_place {
            out.existing.push(src.to_owned());
        } else {
            let mut step = step;
            let src = step.src.clone();
            let result = collisions::placing(&mut step, out, |step| {
                create_named(step.conflict, &step.dest, &step.name, is_dir, |to| {
                    rename_noreplace(&src, to)
                })
            });
            match result {
                Ok((to, ())) => {
                    if let Some(items) = record.as_deref_mut() {
                        items.push(record_renamed(&step, &to, &meta));
                    }
                    out.done.push((src.clone(), to));
                }
                Err(e) if e.raw_os_error() == Some(libc::EXDEV) => copies.push(step),
                Err(e) if step.skips(&e) => out.existing.push(src.clone()),
                Err(e) => out.fail(&src, fail("Cannot move", &src, e)),
            }
        }
    }

    // Moving onto or off FUSE would copy, then remove originals whose stamps
    // a network drive may not keep. Refuse rather than risk them.
    copies.retain(|step| {
        let remote = cut && (step.direct || on_fuse(&step.src));
        if remote {
            out.fail(
                &step.src,
                format!(
                    "Cannot move {}: moving to or from cloud and network drives is not supported. Copy it instead.",
                    step.src.display()
                ),
            );
        }
        !remote
    });

    let mut progress = Progress {
        done: 0,
        total: copies
            .iter()
            .try_fold(0, |sum, step| Some(sum + tree_size(&step.src, gate)?))
            .unwrap_or(0),
        gate,
        report: progress,
    };
    progress.report();
    for mut step in copies {
        let source = step.src.clone();
        let src = source.as_path();
        if gate.stopped() {
            out.skipped.push(src.to_owned());
            continue;
        }
        if !step.check_destination(out) {
            continue;
        }
        if !matches!(step.expected, Expected::Any) {
            let Some(meta) = step.metadata(out) else {
                continue;
            };
            if !step.check_undo(&meta, out) {
                continue;
            }
        }
        let copy = collisions::placing(&mut step, out, |step| copy_top(src, step, &mut progress));
        let (to, copied) = match copy {
            Ok(copy) => copy,
            Err(_) if gate.cancelled() => {
                out.skipped.push(src.to_owned());
                continue;
            }
            Err(e) if step.skips(&e) => {
                out.existing.push(src.to_owned());
                continue;
            }
            Err(e) => {
                out.fail(src, fail("Cannot copy", src, e));
                continue;
            }
        };
        let placed = record.is_some().then(|| {
            let print = fs::symlink_metadata(&to).ok().and_then(|meta| {
                let top = copied.last()?;
                (stamp(&meta) == top.to_stamp)
                    .then(|| fingerprint(&to, &meta))
                    .flatten()
            });
            Placed {
                from: src.to_owned(),
                to: to.clone(),
                print,
                before_rename: None,
            }
        });
        let error = match cut.then(|| remove_sources(&copied, &to)) {
            None | Some(Ok(None)) => {
                if let (Some(items), Some(placed)) = (record.as_deref_mut(), placed) {
                    items.push(placed);
                }
                out.done.push((src.to_owned(), to));
                continue;
            }
            Some(Ok(Some(kept))) => kept,
            Some(Err(e)) => e,
        };
        out.failed.push(Failure {
            source: src.to_owned(),
            error,
            copy: Some(to),
            changed: false,
        });
    }
}

/// Rejects putting a folder into itself.
pub(super) fn check_source(
    src: &Path,
    is_dir: bool,
    dest_real: &Path,
    cut: bool,
) -> Result<(), String> {
    if is_dir {
        let real = fs::canonicalize(src).map_err(|e| fail("Cannot read", src, e))?;
        if dest_real.starts_with(&real) {
            let verb = if cut { "move" } else { "copy" };
            return Err(format!("Cannot {verb} {} into itself", src.display()));
        }
    }
    Ok(())
}

fn record_renamed(step: &Step<'_>, to: &Path, meta: &fs::Metadata) -> Placed {
    let before = TreeStamp::of(meta);
    let after = fs::symlink_metadata(to).ok().filter(|meta| {
        let after = TreeStamp::of(meta);
        before
            == TreeStamp {
                ctime: before.ctime,
                ..after
            }
    });
    Placed {
        from: step.src.to_owned(),
        to: to.to_owned(),
        print: after.and_then(|meta| fingerprint(to, &meta)),
        before_rename: Some(before),
    }
}
