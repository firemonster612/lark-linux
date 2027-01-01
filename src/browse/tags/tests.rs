use super::*;
use crate::browse::settings::{Settings, Synced};
use std::os::unix::fs::PermissionsExt;

fn scratch() -> Option<(tempfile::TempDir, PathBuf)> {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("tagged");
    fs::write(&file, b"test file").unwrap();
    match xattr::set_deref(&file, TAG_ATTRIBUTE, "Été,folder/path,a\\b".as_bytes()) {
        Ok(()) => Some((dir, file)),
        Err(error) if can_fallback(&error) => {
            eprintln!("Skipping tag fixture. User xattrs are unavailable: {error}");
            None
        }
        Err(error) => panic!("Couldn't set the tag fixture: {error}"),
    }
}

fn legacy_settings(prefs: &Path, file: &Path, tag: &str) -> Settings {
    fs::write(
        prefs,
        serde_json::json!({ "tags": [[file, [tag]]] }).to_string(),
    )
    .unwrap();
    Settings::load(prefs).unwrap().unwrap()
}

fn retry_tags(settings: Settings, prefs: &Path, file: &Path, expected: &[u8]) {
    settings.save(prefs, &mut Synced::default()).unwrap();
    let mut settings = Settings::load(prefs).unwrap().unwrap();
    assert!(settings.migrate_tags().unwrap().error.is_none());
    assert_eq!(raw(file).unwrap(), expected);
    assert!(settings.stored_tags(file).fallback.is_empty());
    assert!(settings.migrate_tags().is_none());
}

#[test]
fn migration_replays_an_observed_removal() {
    let Some((dir, file)) = scratch() else { return };
    xattr::set(&file, TAG_ATTRIBUTE, b"Work,Travel").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).unwrap();
    if OpenOptions::new().write(true).open(&file).is_ok() {
        return;
    }
    let prefs = dir.path().join("settings.json");
    let mut settings = legacy_settings(&prefs, &file, "ideas");
    assert!(settings.migrate_tags().unwrap().fallback);
    let (mut changes, failure) = toggle(settings.tag_selection([file.clone()]), Tag::Work);
    assert!(failure.is_none());
    let change = changes.pop().unwrap();
    assert!(!change.tags.contains(&Tag::Work));
    settings.store_tags(change.path, change.tags, change.fallback);

    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    retry_tags(settings, &prefs, &file, b"Travel,Ideas");
}

#[test]
fn migration_keeps_tags_when_a_parent_cannot_be_searched() {
    let Some((dir, parent)) = scratch() else {
        return;
    };
    fs::remove_file(&parent).unwrap();
    fs::create_dir(&parent).unwrap();
    let file = parent.join("file");
    fs::write(&file, b"tagged file").unwrap();
    let prefs = dir.path().join("settings.json");
    let mut settings = legacy_settings(&prefs, &file, "work");

    fs::set_permissions(&parent, fs::Permissions::from_mode(0o600)).unwrap();
    let inaccessible =
        fs::metadata(&file).is_err_and(|error| error.kind() == io::ErrorKind::PermissionDenied);
    let migration = inaccessible.then(|| settings.migrate_tags().unwrap());
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
    let Some(migration) = migration else { return };
    assert!(migration.fallback);
    retry_tags(settings, &prefs, &file, b"Work");
}

#[test]
fn migration_retries_old_pending_tags_without_an_xattr() {
    let Some((dir, file)) = scratch() else { return };
    xattr::remove(&file, TAG_ATTRIBUTE).unwrap();
    let prefs = dir.path().join("settings.json");
    let saved = serde_json::json!({
        "tags": [[file, ["work"]]],
        "tag_fallback": [[file, { "work": true }]],
        "pending_tags": [file],
    });
    fs::write(&prefs, saved.to_string()).unwrap();
    let mut settings = Settings::load(&prefs).unwrap().unwrap();
    assert!(settings.migrate_tags().unwrap().error.is_none());
    assert_eq!(raw(&file).unwrap(), b"Work");
    assert!(settings.stored_tags(&file).fallback.is_empty());
}

#[test]
fn migration_keeps_pending_tags_after_rotate() {
    let Some((dir, _)) = scratch() else { return };
    let file = dir.path().join("photo.png");
    image::RgbImage::new(4, 3).save(&file).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).unwrap();
    if OpenOptions::new().write(true).open(&file).is_ok() {
        return;
    }
    let prefs = dir.path().join("settings.json");
    let mut settings = legacy_settings(&prefs, &file, "work");
    assert!(settings.migrate_tags().unwrap().fallback);

    let inode = fs::metadata(&file).unwrap().ino();
    lark::ops::rotate_image(&file, true).unwrap();
    assert_ne!(fs::metadata(&file).unwrap().ino(), inode);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    retry_tags(settings, &prefs, &file, b"Work");
}

#[test]
fn migration_keeps_pending_tags_after_a_copy_and_delete_move() {
    let Some((dir, file)) = scratch() else { return };
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    if File::open(&file).is_ok() {
        return;
    }
    let prefs = dir.path().join("settings.json");
    let mut settings = legacy_settings(&prefs, &file, "work");
    assert!(settings.migrate_tags().unwrap().fallback);

    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let moved = dir.path().join("moved");
    fs::copy(&file, &moved).unwrap();
    assert_ne!(
        fs::metadata(&file).unwrap().ino(),
        fs::metadata(&moved).unwrap().ino()
    );
    fs::remove_file(&file).unwrap();
    settings.moved(&[(file, moved.clone())]);
    retry_tags(settings, &prefs, &moved, b"Work");
}

// A removal made on a read-only file must not erase the tag from a
// different file that later replaced it at the same path.
#[test]
fn pending_removal_skips_a_replacement_file() {
    let Some((dir, file)) = scratch() else { return };
    xattr::set(&file, TAG_ATTRIBUTE, b"Work").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).unwrap();
    if OpenOptions::new().write(true).open(&file).is_ok() {
        return;
    }
    let prefs = dir.path().join("settings.json");
    let mut settings = legacy_settings(&prefs, &file, "ideas");
    assert!(settings.migrate_tags().unwrap().fallback);
    let (mut changes, failure) = toggle(settings.tag_selection([file.clone()]), Tag::Work);
    assert!(failure.is_none());
    let change = changes.pop().unwrap();
    settings.store_tags(change.path, change.tags, change.fallback);
    settings.save(&prefs, &mut Synced::default()).unwrap();

    let original = dir.path().join("original");
    fs::rename(&file, &original).unwrap();
    fs::write(&file, b"replacement").unwrap();
    assert_ne!(
        fs::metadata(&file).unwrap().ino(),
        fs::metadata(&original).unwrap().ino()
    );
    xattr::set(&file, TAG_ATTRIBUTE, b"Work,Travel").unwrap();

    let mut settings = Settings::load(&prefs).unwrap().unwrap();
    assert!(settings.migrate_tags().unwrap().error.is_none());
    assert!(read(&file).unwrap().contains(&Tag::Work));
}

#[test]
fn kde_value_uses_utf8_commas_and_literal_backslashes() {
    let parsed = parse("Été,,folder/path,a\\,b,  two words  ,".as_bytes());
    assert_eq!(
        parsed,
        ["Été", "folder/path", "a\\", "b", "  two words  "].map(str::as_bytes)
    );
    assert_eq!(
        format(&parsed),
        "Été,folder/path,a\\,b,  two words  ".as_bytes()
    );
}

#[test]
fn toggle_keeps_tags_from_other_apps() {
    let Some((_dir, file)) = scratch() else {
        return;
    };
    let selection = || [(file.clone(), Stored::default())].into();
    let (changes, failure) = toggle(selection(), Tag::Work);
    assert!(failure.is_none());
    assert_eq!(changes[0].tags, [Tag::Work].into());
    assert_eq!(raw(&file).unwrap(), "Été,folder/path,a\\b,Work".as_bytes());
    let (changes, failure) = toggle(selection(), Tag::Work);
    assert!(failure.is_none());
    assert!(changes[0].tags.is_empty());
    assert_eq!(raw(&file).unwrap(), "Été,folder/path,a\\b".as_bytes());
}

#[test]
fn toggling_a_mixed_selection_tags_every_file_before_it_untags_any() {
    let Some((dir, tagged)) = scratch() else {
        return;
    };
    let plain = dir.path().join("plain");
    fs::write(&plain, b"").unwrap();
    xattr::set(&tagged, TAG_ATTRIBUTE, b"Work").unwrap();
    for expected in [BTreeSet::from([Tag::Work]), BTreeSet::new()] {
        let paths = [&tagged, &plain].map(|path| (path.clone(), Stored::default()));
        let (changes, failure) = toggle(paths.into(), Tag::Work);
        assert!(failure.is_none());
        assert_eq!(changes.len(), 2);
        for path in [&tagged, &plain] {
            assert_eq!(read(path).unwrap(), expected);
        }
    }
}

#[test]
fn pending_override_keeps_tags_changed_by_another_app() {
    let Some((_dir, file)) = scratch() else {
        return;
    };
    let base = Some(b"Work".to_vec());
    xattr::set(&file, TAG_ATTRIBUTE, b"Work,Travel").unwrap();
    let fallback = Overrides {
        edits: [(
            Tag::Work,
            Override::observed(false, &base, identity(fs::metadata(&file).unwrap())),
        )]
        .into(),
    };
    let selection = [(
        file.clone(),
        Stored {
            fallback,
            ..Stored::default()
        },
    )]
    .into();
    let (changes, failure) = toggle(selection, Tag::Ideas);
    assert!(failure.is_none());
    assert!(changes[0].fallback.is_empty());
    assert_eq!(raw(&file).unwrap(), b"Travel,Ideas");
}

#[test]
fn tag_edits_use_the_open_file_and_reject_a_replacement() {
    let Some((dir, path)) = scratch() else { return };
    let observed = identity(fs::metadata(&path).unwrap());
    let target = TagFile::open(&path, Some(observed)).unwrap();
    let original = dir.path().join("original");
    fs::rename(&path, &original).unwrap();
    fs::write(&path, b"replacement").unwrap();

    target.update([(Tag::Work, true)]).unwrap();
    assert!(read(&original).unwrap().contains(&Tag::Work));
    assert!(raw(&path).unwrap().is_empty());

    let selection = [(
        path.clone(),
        Stored {
            identity: Some(observed),
            ..Stored::default()
        },
    )]
    .into();
    let (changes, failure) = toggle(selection, Tag::Ideas);
    assert!(changes.is_empty());
    assert!(failure.unwrap().contains("changed since it was shown"));
    assert!(raw(&path).unwrap().is_empty());
}

#[test]
fn migration_retries_only_the_path_that_hit_enospc() {
    let Some((dir, first)) = scratch() else {
        return;
    };
    let second = dir.path().join("second");
    fs::write(&second, b"other file").unwrap();
    let mut index = [
        (first.clone(), [Tag::Work].into()),
        (second.clone(), [Tag::Ideas].into()),
        (dir.path().join("missing"), [Tag::Ideas].into()),
    ]
    .into();
    let mut pending = None;
    let mut fallback = TagFallback::new();
    let migration = migrate_with(&mut pending, &mut index, &mut fallback, |file, edits| {
        if file.value.is_none() {
            return Err(io::Error::from_raw_os_error(libc::ENOSPC));
        }
        file.update(edits)
    })
    .unwrap();
    assert!(migration.error.unwrap().contains("No space"));
    assert_eq!(pending, Some([second.clone()].into()));
    assert!(fallback.contains_key(&second));
    xattr::remove(&first, TAG_ATTRIBUTE).unwrap();

    let migration = migrate_legacy(&mut pending, &mut index, &mut fallback).unwrap();
    assert!(migration.error.is_none());
    assert_eq!(raw(&second).unwrap(), b"Ideas");
    assert!(raw(&first).unwrap().is_empty());
    assert!(fallback.is_empty());
    assert!(migrate_legacy(&mut pending, &mut index, &mut fallback).is_none());
}

#[test]
fn migration_keeps_unreadable_legacy_tags_until_they_can_be_merged() {
    let Some((dir, file)) = scratch() else { return };
    let path = dir.path().join("settings.json");
    let mut settings = legacy_settings(&path, &file, "work");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    if File::open(&file).is_ok() {
        return; // A privileged runner can read a mode-000 file.
    }

    for _ in 0..2 {
        assert!(settings.migrate_tags().unwrap().fallback);
        assert!(settings.has_tag(&file, Tag::Work));
        settings.save(&path, &mut Synced::default()).unwrap();
        settings = Settings::load(&path).unwrap().unwrap();
    }
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    xattr::set(&file, TAG_ATTRIBUTE, b"Travel").unwrap();
    assert!(!settings.observe_tags(
        file.clone(),
        Seen {
            identity: Some(identity(fs::metadata(&file).unwrap())),
            colors: Some(BTreeSet::new()),
        },
    ));
    assert!(settings.has_tag(&file, Tag::Work));
    assert!(settings.migrate_tags().unwrap().error.is_none());
    assert_eq!(raw(&file).unwrap(), b"Travel,Work");
    assert!(settings.migrate_tags().is_none());
}

#[test]
fn migration_retry_keeps_a_tag_added_after_an_unobserved_removal() {
    let Some((dir, file)) = scratch() else { return };
    let path = dir.path().join("settings.json");
    let mut settings = legacy_settings(&path, &file, "work");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    if File::open(&file).is_ok() {
        return;
    }
    assert!(settings.migrate_tags().unwrap().fallback);
    let (mut changes, failure) = toggle(settings.tag_selection([file.clone()]), Tag::Work);
    assert!(failure.is_none());
    let change = changes.pop().unwrap();
    assert!(change.tags.is_empty());
    settings.store_tags(change.path, change.tags, change.fallback);
    settings.save(&path, &mut Synced::default()).unwrap();

    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    xattr::set(&file, TAG_ATTRIBUTE, b"Work,Travel").unwrap();
    let mut settings = Settings::load(&path).unwrap().unwrap();
    assert!(settings.migrate_tags().unwrap().error.is_none());
    assert_eq!(raw(&file).unwrap(), b"Work,Travel");
    assert!(settings.has_tag(&file, Tag::Work));
    assert!(settings.migrate_tags().is_none());
    assert!(settings
        .stored_tags(&file)
        .fallback
        .get(&Tag::Work)
        .is_some());
}

#[test]
fn unsupported_xattrs_finish_migration_with_a_local_fallback() {
    let Some((_dir, path)) = scratch() else {
        return;
    };
    let mut index = [(path.clone(), [Tag::Work].into())].into();
    let mut pending = None;
    let mut fallback = TagFallback::new();
    let migration = migrate_with(&mut pending, &mut index, &mut fallback, |_, _| {
        Err(io::Error::from_raw_os_error(libc::EOPNOTSUPP))
    })
    .unwrap();

    assert!(migration.error.is_none());
    assert!(migration.fallback);
    assert_eq!(pending, Some(BTreeSet::new()));
    assert!(fallback[&path].get(&Tag::Work).unwrap().add());
    assert_eq!(index[&path], [Tag::Work].into());
    assert!(migrate_legacy(&mut pending, &mut index, &mut fallback).is_none());
}

#[test]
fn toggle_tags_every_selected_file_under_a_low_descriptor_limit() {
    const CHILD: &str = "LARK_TAG_FD_LIMIT_TEST";
    if std::env::var_os(CHILD).is_none() {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "browse::tags::tests::toggle_tags_every_selected_file_under_a_low_descriptor_limit",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    assert_eq!(
        unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) },
        0
    );
    limit.rlim_cur = limit.rlim_cur.min(32);
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) }, 0);
    let Some((dir, _)) = scratch() else { return };
    let paths: Vec<_> = (0..48).map(|i| dir.path().join(i.to_string())).collect();
    for path in &paths {
        fs::write(path, b"file").unwrap();
    }
    let selection = paths
        .iter()
        .cloned()
        .map(|path| (path, Stored::default()))
        .collect();
    let (changes, failure) = toggle(selection, Tag::Work);

    assert!(failure.is_none(), "{failure:?}");
    assert_eq!(changes.len(), paths.len());
    for path in paths {
        assert_eq!(raw(&path).unwrap(), b"Work");
    }
}

#[test]
fn a_failed_migration_path_survives_saving_settings() {
    let Some((dir, file)) = scratch() else { return };
    let looped = dir.path().join("loop");
    std::os::unix::fs::symlink(&looped, &looped).unwrap();
    let path = dir.path().join("settings.json");
    let legacy = serde_json::json!({ "tags": [[file, ["work"]], [looped, ["ideas"]]] });
    fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
    let mut settings = Settings::load(&path).unwrap().unwrap();
    assert!(settings.migrate_tags().unwrap().error.is_some());
    settings.save(&path, &mut Synced::default()).unwrap();
    xattr::remove(&file, TAG_ATTRIBUTE).unwrap();

    let mut settings = Settings::load(&path).unwrap().unwrap();
    assert!(settings.migrate_tags().unwrap().error.is_some());
    assert!(raw(&file).unwrap().is_empty());
    fs::remove_file(&looped).unwrap();
    assert!(settings.migrate_tags().unwrap().error.is_none());
    assert!(settings.migrate_tags().is_none());
}

#[test]
fn migration_keeps_cache_and_never_reapplies_after_restart() {
    let Some((dir, file)) = scratch() else { return };
    let settings_path = dir.path().join("settings.json");
    let missing = dir.path().join("gone");
    let legacy = serde_json::json!({ "tags": [[file, ["ideas"]], [missing, ["ideas"]]] });
    fs::write(&settings_path, serde_json::to_vec(&legacy).unwrap()).unwrap();
    let mut settings = Settings::load(&settings_path).unwrap().unwrap();
    let migration = settings.migrate_tags().unwrap();
    assert!(migration.error.is_none());
    assert!(!migration.fallback);
    assert_eq!(raw(&file).unwrap(), "Été,folder/path,a\\b,Ideas".as_bytes());
    assert_eq!(settings.tagged(Tag::Ideas).count(), 1);

    settings
        .save(&settings_path, &mut Synced::default())
        .unwrap();
    let mut settings = Settings::load(&settings_path).unwrap().unwrap();
    let selection = settings.tag_candidates(Tag::Ideas);
    toggle(
        selection
            .into_iter()
            .filter(|(path, _)| path == &file)
            .collect(),
        Tag::Ideas,
    );
    assert!(settings.migrate_tags().is_none());
    assert!(!read(&file).unwrap().contains(&Tag::Ideas));
    assert!(!find(Tag::Ideas, settings.tag_candidates(Tag::Ideas)).any(|path| path == file));
}
