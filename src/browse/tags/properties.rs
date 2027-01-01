//! Property test for pending tag edits, driven through `Settings` and
//! `toggle` the way the app drives them, on a real file.
//!
//! `sync.json` beside this file lists the files it covers.
//!
//! Mutation checked: deleting the file identity check from both
//! `Override::applies` and the `retain` in `Overrides::replay` fails it, a
//! pending removal erasing the tag from a replacement file. Either check
//! alone still passes, since each covers the other.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use proptest::prelude::*;

use super::{read, toggle, Tag, TAG_ATTRIBUTE};
use crate::browse::listing::read_listing;
use crate::browse::settings::{Settings, Synced};

/// Lark's toggles use two tags; other apps also write a name Lark ignores.
const NAMES: [&str; 3] = ["Work", "Ideas", "Travel"];

#[derive(Clone, Debug)]
enum Step {
    Toggle(Tag),
    /// Lark lists the folder, as after a watcher event.
    Observe,
    Writable(bool),
    /// Another app adds or removes a name while it may write the file.
    External(&'static str, bool),
    /// Another app saves a new file at the same path, carrying these names.
    Replace(Vec<&'static str>),
    Restart,
}

fn step() -> impl Strategy<Value = Step> {
    let tag = prop::sample::select(vec![Tag::Work, Tag::Ideas]);
    let name = prop::sample::select(NAMES.to_vec());
    prop_oneof![
        3 => tag.prop_map(Step::Toggle),
        2 => Just(Step::Observe),
        2 => any::<bool>().prop_map(Step::Writable),
        2 => (name.clone(), any::<bool>()).prop_map(|(n, add)| Step::External(n, add)),
        2 => prop::collection::vec(name, 0..3).prop_map(Step::Replace),
        1 => Just(Step::Restart),
    ]
}

fn names(path: &Path) -> Vec<String> {
    let value = xattr::get(path, TAG_ATTRIBUTE).unwrap().unwrap_or_default();
    String::from_utf8(value)
        .unwrap()
        .split(',')
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .collect()
}

fn set_names(path: &Path, list: &[String]) {
    xattr::set(path, TAG_ATTRIBUTE, list.join(",").as_bytes()).unwrap();
}

fn set_writable(path: &Path, writable: bool) {
    let mode = if writable { 0o644 } else { 0o444 };
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// User xattrs work here and a read-only mode stops this user writing them.
fn supported() -> bool {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("probe");
    fs::write(&file, b"").unwrap();
    if xattr::set(&file, TAG_ATTRIBUTE, b"Work").is_err() {
        return false;
    }
    set_writable(&file, false);
    OpenOptions::new().write(true).open(&file).is_err()
}

fn run(steps: Vec<Step>) -> Result<(), TestCaseError> {
    let dir = tempfile::tempdir().unwrap();
    // `Settings::save` syncs to disk twice; on tmpfs a restart stays cheap.
    let prefs_dir = tempfile::tempdir_in("/dev/shm")
        .or_else(|_| tempfile::tempdir())
        .unwrap();
    let prefs = prefs_dir.path().join("settings.json");
    let file = dir.path().join("tagged");
    fs::write(&file, b"").unwrap();
    let mut settings = Settings::default();
    let mut synced = Synced::default();
    let mut writable = true;
    // Names another app added to each file, which Lark must keep until the
    // user toggles that tag again.
    let mut theirs: BTreeMap<PathBuf, BTreeSet<String>> = BTreeMap::new();
    // Tags the user added that are not on the file at `file` yet.
    let mut wanted = BTreeSet::new();
    let mut replaced = 0;

    for step in steps {
        match &step {
            Step::Toggle(tag) => {
                let (changes, _) = toggle(settings.tag_selection([file.clone()]), *tag);
                let Some(change) = changes.into_iter().next() else {
                    continue;
                };
                if change.tags.contains(tag) {
                    wanted.insert(*tag);
                } else {
                    wanted.remove(tag);
                }
                if let Some(names) = theirs.get_mut(&file) {
                    names.remove(tag.name());
                }
                settings.store_tags(change.path, change.tags, change.fallback);
                if writable {
                    let on_disk = read(&file).unwrap();
                    prop_assert!(
                        wanted.is_subset(&on_disk),
                        "a writable toggle left additions {wanted:?} unwritten, disk has {on_disk:?}"
                    );
                }
            }
            Step::Observe => {
                for (path, seen) in super::observe(&read_listing(dir.path()).unwrap()) {
                    settings.observe_tags(path, seen);
                }
            }
            Step::Writable(on) => {
                writable = *on;
                set_writable(&file, writable);
            }
            Step::External(name, add) if writable => {
                let mut list = names(&file);
                let had = list.iter().any(|n| n == name);
                if *add && !had {
                    list.push(name.to_string());
                    theirs
                        .entry(file.clone())
                        .or_default()
                        .insert(name.to_string());
                } else if !add && had {
                    list.retain(|n| n != name);
                    theirs.entry(file.clone()).or_default().remove(*name);
                }
                set_names(&file, &list);
            }
            Step::External(..) => {}
            Step::Replace(list) => {
                replaced += 1;
                let old = dir.path().join(format!("old-{replaced}"));
                fs::rename(&file, &old).unwrap();
                if let Some(names) = theirs.remove(&file) {
                    theirs.insert(old, names);
                }
                fs::write(&file, b"replacement").unwrap();
                let list: Vec<String> = list.iter().map(|n| n.to_string()).collect();
                set_names(&file, &list);
                theirs.insert(file.clone(), list.into_iter().collect());
                writable = true;
            }
            Step::Restart => {
                settings.save(&prefs, &mut synced).unwrap();
                settings = Settings::load(&prefs).unwrap().unwrap();
                synced = Synced::of(&settings);
                settings.migrate_tags();
            }
        }

        for (path, names) in &theirs {
            let on_disk = self::names(path);
            for name in names {
                prop_assert!(
                    on_disk.contains(name),
                    "after {step:?}, {} lost {name}, another app's tag; it has {on_disk:?}",
                    path.display()
                );
            }
        }
        let shown = settings.stored_tags(&file).read(&file);
        prop_assert!(
            wanted.is_subset(&shown),
            "after {step:?}, pending additions {wanted:?} were lost; Lark shows {shown:?}"
        );
        let on_disk = read(&file).unwrap();
        wanted.retain(|tag| !on_disk.contains(tag));
    }
    Ok(())
}

#[test]
fn pending_tag_edits_keep_other_apps_tags_and_the_users_additions() {
    if !supported() {
        return eprintln!("skipping: user xattrs or read-only modes don't apply here");
    }
    proptest!(crate::proptest_config::config(2048), |(steps in prop::collection::vec(step(), 1..16))| {
        run(steps)?;
    });
}
