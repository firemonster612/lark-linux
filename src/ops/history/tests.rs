use super::*;
use std::fs;

#[test]
fn move_to_new_folder_uses_a_free_name_and_undo_removes_it() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let first = dir.join("alpha");
    let second = dir.join("beta");
    fs::write(&first, "one").unwrap();
    fs::write(&second, "two").unwrap();
    fs::create_dir(dir.join("New Folder")).unwrap();
    let dest = super::super::new_folder(dir, "New Folder").unwrap();
    assert_eq!(dest, dir.join("New Folder (1)"));
    let sources = vec![first.clone(), second.clone()];
    let expected = super::super::MoveSources::capture(&sources);
    let (batch, placed) = super::super::transfer_tracked(
        &sources,
        &dest,
        true,
        Some(&expected),
        &Control::new(None),
        |_, _| {},
    );
    assert!(batch.failed.is_empty());
    assert_eq!(fs::read_to_string(dest.join("alpha")).unwrap(), "one");
    assert_eq!(fs::read_to_string(dest.join("beta")).unwrap(), "two");
    assert!(!first.exists() && !second.exists());

    let changes = placed
        .into_iter()
        .rev()
        .map(Change::Move)
        .chain(std::iter::once(Change::TrashMerged(Placed::new(
            dest.clone(),
            dest.clone(),
        ))))
        .collect();
    let trash = dir.join("Trash");
    let undo = replay_at(changes, &trash, false);
    assert!(undo.batch.failed.is_empty(), "{:?}", undo.batch.failed);
    assert_eq!(fs::read_to_string(&first).unwrap(), "one");
    assert_eq!(fs::read_to_string(&second).unwrap(), "two");
    assert!(!dest.exists());
    let redo = replay_at(undo.inverse, &trash, true);
    assert!(redo.batch.failed.is_empty(), "{:?}", redo.batch.failed);
    assert_eq!(fs::read_to_string(dest.join("alpha")).unwrap(), "one");
    assert_eq!(fs::read_to_string(dest.join("beta")).unwrap(), "two");
}

#[test]
fn undo_retry_removes_the_created_folder_after_its_last_child_moves_back() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let folder = super::super::new_folder(dir, "New Folder").unwrap();
    let alias = dir.join("view");
    std::os::unix::fs::symlink(dir, &alias).unwrap();
    let displayed_folder = alias.join(folder.file_name().unwrap());
    let first = dir.join("first");
    let second = dir.join("second");
    let moved_first = folder.join("first");
    let moved_second = folder.join("second");
    fs::write(&moved_first, b"one").unwrap();
    fs::write(&moved_second, b"two").unwrap();
    fs::write(&second, b"collision").unwrap();
    let changes = vec![
        Change::Move(Placed::new(first.clone(), moved_first)),
        Change::Move(Placed::new(second.clone(), moved_second.clone())),
        Change::TrashMerged(Placed::new(displayed_folder.clone(), displayed_folder)),
    ];
    let trash = dir.join("Trash");
    let undo = replay_at(changes, &trash, false);
    assert_eq!(undo.batch.done.len(), 1);
    assert_eq!(fs::read(first).unwrap(), b"one");
    assert_eq!(fs::read(&second).unwrap(), b"collision");
    assert_eq!(fs::read(moved_second).unwrap(), b"two");
    assert_eq!(undo.pending.len(), 2);

    fs::remove_file(&second).unwrap();
    let retry = replay_at(undo.pending, &trash, false);
    assert_eq!(retry.batch.done.len(), 2);
    assert!(retry.batch.failed.is_empty());
    assert_eq!(fs::read(second).unwrap(), b"two");
    assert!(!folder.exists());
}

#[test]
fn redo_keeps_every_destination_when_one_source_has_changed() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("Trash");
    let source = tmp.path().join("source");
    let destination = tmp.path().join("destination");
    fs::write(&source, "copied file").unwrap();
    fs::write(&destination, "displaced file").unwrap();
    let changes = vec![
        Change::Trash(Placed::new(destination.clone(), destination.clone())),
        Change::Move(Placed::new(destination.clone(), source.clone())),
    ];
    fs::write(&source, "new source contents").unwrap();
    let redo = replay_at(changes, &home, true);
    assert!(redo.batch.done.is_empty());
    assert_eq!(fs::read_to_string(destination).unwrap(), "displaced file");
    assert_eq!(redo.pending.len(), 2);
}

#[test]
fn redo_preflights_later_destinations_before_displacing_anything() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("Trash");
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    let c = tmp.path().join("c");
    fs::write(&a, "to replace").unwrap();
    fs::write(&b, "source").unwrap();
    fs::write(&c, "keep me").unwrap();
    let changes = vec![
        Change::Trash(Placed::new(a.clone(), a.clone())),
        Change::Move(Placed::new(c.clone(), b.clone())),
    ];
    let redo = replay_at(changes, &home, true);
    assert!(redo.batch.done.is_empty());
    assert_eq!(redo.pending.len(), 2);
    assert_eq!(fs::read_to_string(a).unwrap(), "to replace");
    assert_eq!(fs::read_to_string(b).unwrap(), "source");
    assert_eq!(fs::read_to_string(c).unwrap(), "keep me");
}

#[test]
fn redo_keeps_sources_in_place_if_a_later_trash_is_unsafe() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("Trash");
    trash::prepare_trash(&home).unwrap();
    fs::set_permissions(home.join("files"), Permissions::from_mode(0o772)).unwrap();
    let source = tmp.path().join("source");
    let target = tmp.path().join("target");
    let displaced = tmp.path().join("displaced");
    fs::write(&source, "source").unwrap();
    fs::write(&displaced, "displaced").unwrap();
    let changes = vec![
        Change::Move(Placed::new(target.clone(), source.clone())),
        Change::Trash(Placed::new(displaced.clone(), displaced.clone())),
    ];
    let redo = replay_at(changes, &home, true);
    assert!(redo.batch.done.is_empty());
    assert_eq!(redo.pending.len(), 2);
    assert!(source.exists());
    assert!(!target.exists());
    assert!(displaced.exists());
}

#[test]
fn undo_keeps_an_entry_when_its_drive_is_disconnected() {
    let tmp = tempfile::tempdir().unwrap();
    let volume = tmp.path().join("volume");
    let item = volume.join(format!(".Trash-{}/files/item", trash::uid()));
    let trash_root = item.parent().unwrap().parent().unwrap();
    trash::prepare_trash(trash_root).unwrap();
    fs::write(&item, "trash item").unwrap();
    fs::write(
        trash_root.join("info/item.trashinfo"),
        "[Trash Info]\nPath=item\n",
    )
    .unwrap();
    let entry = Change::Restore(Placed::new(volume.join("item"), item.clone()));
    fs::rename(&volume, tmp.path().join("disconnected")).unwrap();
    let result = replay_at(vec![entry], &tmp.path().join("Trash"), false);
    assert_eq!(result.pending.len(), 1);
    assert!(result.batch.failed[0]
        .error
        .contains("drive is not connected"));
    fs::rename(tmp.path().join("disconnected"), &volume).unwrap();
    let retry = replay_at(result.pending, &tmp.path().join("Trash"), false);
    assert_eq!(retry.batch.done.len(), 1);
    assert_eq!(
        fs::read_to_string(volume.join("item")).unwrap(),
        "trash item"
    );
}

#[test]
fn redo_after_undo_uses_the_same_contents() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("Trash");
    let file = tmp.path().join("new.txt");
    fs::write(&file, b"preserve me").unwrap();
    let undo = replay_at(
        vec![Change::Trash(Placed::new(file.clone(), file.clone()))],
        &home,
        false,
    );
    assert!(undo.batch.failed.is_empty(), "{:?}", undo.batch.failed);
    assert!(!file.exists());
    let redo = replay_at(undo.inverse, &home, true);
    assert!(redo.batch.failed.is_empty(), "{:?}", redo.batch.failed);
    assert_eq!(fs::read(file).unwrap(), b"preserve me");
}

#[test]
fn permission_history_checks_identity_and_reverses_the_mode() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("permissions");
    fs::write(&file, b"unchanged").unwrap();
    fs::set_permissions(&file, Permissions::from_mode(0o600)).unwrap();
    let meta = fs::symlink_metadata(&file).unwrap();
    let (_, change) = change_mode(&file, meta.dev(), meta.ino(), |_| 0o640).unwrap();
    let undo = replay_at(vec![change.unwrap()], &tmp.path().join("Trash"), false);
    assert!(undo.batch.failed.is_empty(), "{:?}", undo.batch.failed);
    assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
    let redo = replay_at(undo.inverse, &tmp.path().join("Trash"), true);
    assert!(redo.batch.failed.is_empty(), "{:?}", redo.batch.failed);
    assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o640);
}

#[test]
fn batch_rename_undo_and_redo_can_swap_names() {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    let temp = tmp.path().join("temp");
    fs::write(&a, b"A").unwrap();
    fs::write(&b, b"B").unwrap();
    let pa = Placed::new(a.clone(), a.clone());
    let pb = Placed::new(b.clone(), b.clone());
    rename_noreplace(&a, &temp).unwrap();
    rename_noreplace(&b, &a).unwrap();
    rename_noreplace(&temp, &b).unwrap();
    let swaps = vec![pa.moved_to(b.clone()), pb.moved_to(a.clone())];
    let undo = replay_at(
        vec![Change::Renames(swaps)],
        &tmp.path().join("Trash"),
        false,
    );
    assert!(undo.batch.failed.is_empty(), "{:?}", undo.batch.failed);
    assert_eq!(fs::read(&a).unwrap(), b"A");
    assert_eq!(fs::read(&b).unwrap(), b"B");
    let redo = replay_at(undo.inverse, &tmp.path().join("Trash"), true);
    assert!(redo.batch.failed.is_empty(), "{:?}", redo.batch.failed);
    assert_eq!(fs::read(&a).unwrap(), b"B");
    assert_eq!(fs::read(&b).unwrap(), b"A");
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
}

#[test]
fn undo_and_redo_skip_changed_items() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("Trash");
    let file = tmp.path().join("new.txt");
    fs::write(&file, b"original").unwrap();
    let placed = Placed::new(file.clone(), file.clone());
    fs::write(&file, b"edited").unwrap();
    let undo = replay_at(vec![Change::Trash(placed)], &home, false);
    assert!(undo.batch.failed[0].changed);
    assert_eq!(fs::read(&file).unwrap(), b"edited");

    let undo = replay_at(
        vec![Change::Trash(Placed::new(file.clone(), file.clone()))],
        &home,
        false,
    );
    let trashed = &undo.batch.done[0].1;
    fs::write(trashed, b"newer trash version").unwrap();
    let redo = replay_at(undo.inverse, &home, true);
    assert!(redo.batch.failed[0].error.contains("changed or is gone"));
    assert!(!file.exists());
    assert_eq!(fs::read(trashed).unwrap(), b"newer trash version");
}
