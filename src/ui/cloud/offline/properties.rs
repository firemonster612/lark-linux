//! Property test for offline publish: local edits and deletions interleaved
//! with rclone's changes to the staged copy, then `Stage::publish`.
//!
//! `sync.json` beside this file lists the files it covers.
//!
//! Mutation checked: making `Tree::matches` accept any file (dropping its
//! `.unchanged()` check) fails it, publish skipping rclone's edit of a name
//! that was also edited locally.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use proptest::prelude::*;

use super::staging::{leftovers, Snapshot, Stage, Tree};

const NAMES: [&str; 4] = ["a", "b", "sub/c", "sub/d"];

#[derive(Clone, Copy, Debug)]
enum Side {
    Local,
    /// rclone, in the staged copy.
    Remote,
}

#[derive(Clone, Debug)]
enum Step {
    /// Writes in place, or saves a new file over the name when `replace`.
    Write {
        side: Side,
        at: usize,
        replace: bool,
    },
    Delete(Side, usize),
}

fn step() -> impl Strategy<Value = Step> {
    let side = prop_oneof![Just(Side::Local), Just(Side::Remote)];
    let at = 0..NAMES.len();
    prop_oneof![
        3 => (side.clone(), at.clone(), any::<bool>())
            .prop_map(|(side, at, replace)| Step::Write { side, at, replace }),
        1 => (side, at).prop_map(|(side, at)| Step::Delete(side, at)),
    ]
}

/// Every file's contents under `dir`.
fn contents(dir: &Path, out: &mut BTreeSet<Vec<u8>>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries {
        let path = entry.unwrap().path();
        if path.is_dir() {
            contents(&path, out);
        } else {
            out.insert(fs::read(&path).unwrap());
        }
    }
}

fn run(steps: Vec<Step>) -> Result<(), TestCaseError> {
    let pin = tempfile::tempdir().unwrap();
    let pin = pin.path();
    let local = pin.join("files/album");
    fs::create_dir_all(local.join("sub")).unwrap();
    for name in &NAMES[..3] {
        fs::write(local.join(name), format!("synced {name}")).unwrap();
    }
    let stage = Stage::new(pin).unwrap();
    let staged = stage.files.join("album");
    let snapshot = Snapshot::read(&local, Some(&staged)).unwrap();
    let before = Tree::read(&stage.files, None).unwrap();

    // The latest bytes each side wrote during the run, by name.
    let mut written: BTreeMap<(usize, bool), Vec<u8>> = BTreeMap::new();
    for (n, step) in steps.iter().enumerate() {
        match *step {
            Step::Write { side, at, replace } => {
                let remote = matches!(side, Side::Remote);
                let path = if remote { &staged } else { &local }.join(NAMES[at]);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                let bytes = format!("{side:?} write {n}").into_bytes();
                if replace {
                    let saved = path.with_extension("saving");
                    fs::write(&saved, &bytes).unwrap();
                    fs::rename(saved, &path).unwrap();
                } else {
                    fs::write(&path, &bytes).unwrap();
                }
                written.insert((at, remote), bytes);
            }
            Step::Delete(side, at) => {
                let remote = matches!(side, Side::Remote);
                let _ = fs::remove_file(if remote { &staged } else { &local }.join(NAMES[at]));
                written.remove(&(at, remote));
            }
        }
    }

    let result = stage.publish(snapshot, &before, pin);
    let mut kept = BTreeSet::new();
    contents(&local, &mut kept);
    for hold in leftovers(pin).unwrap() {
        contents(&hold, &mut kept);
    }
    for ((at, remote), bytes) in &written {
        let both = written.contains_key(&(*at, !remote));
        // Local bytes always survive; remote bytes too when both sides
        // edited the name.
        if !remote || both {
            prop_assert!(
                kept.contains(bytes),
                "publish ({result:?}) lost {} of {}",
                String::from_utf8_lossy(bytes),
                NAMES[*at]
            );
        }
    }
    Ok(())
}

#[test]
fn publish_keeps_local_bytes_and_both_sides_of_a_conflict() {
    proptest!(crate::proptest_config::config(256), |(steps in prop::collection::vec(step(), 0..12))| {
        run(steps)?;
    });
}
