use super::*;
use crate::ops::tests::{ok, read, tmp};
use std::os::unix::fs::{symlink, FileTypeExt};
use std::slice::from_ref;

/// Trashes into `bin` as the home trash, expecting every path to succeed.
/// Tests pass the home trash instead of setting XDG_DATA_HOME, which would race.
fn trash_ok(bin: &Path, paths: &[PathBuf]) -> Vec<PathBuf> {
    ok(trash_with_home(bin, paths))
}

#[test]
fn trash_and_restore_round_trip() {
    let s = tmp();
    let bin = s.path("data/Trash");

    let a = s.write("docs/a b%é.txt", "one");
    let trashed = trash_ok(&bin, from_ref(&a));
    assert_eq!(trashed, [bin.join("files/a b%é.txt")]);
    assert!(!a.exists());
    let info = read(&bin.join("info/a b%é.txt.trashinfo"));
    assert!(info.starts_with("[Trash Info]\nPath=/"), "{info}");
    assert!(
        info.contains("a%20b%25%C3%A9.txt\nDeletionDate=20"),
        "{info}"
    );

    // A second file with the same name gets its own trash entry.
    s.write("docs/a b%é.txt", "two");
    let again = trash_ok(&bin, from_ref(&a));
    assert_eq!(again, [bin.join("files/a b%é (1).txt")]);

    // Restoring next to a file that came back first does not overwrite it.
    assert_eq!(ok(restore(&again)), from_ref(&a));
    let restored = ok(restore(&trashed));
    assert_eq!(restored, [s.path("docs/a b%é (1).txt")]);
    assert_eq!(read(&a), "two");
    assert_eq!(read(&restored[0]), "one");
    assert_eq!(fs::read_dir(bin.join("info")).unwrap().count(), 0);

    // A folder whose parent is gone comes back with its parent recreated.
    s.write("gone/dir/f", "f");
    let t = trash_ok(&bin, &[s.path("gone/dir")]);
    fs::remove_dir(s.path("gone")).unwrap();
    assert_eq!(ok(restore(&t)), [s.path("gone/dir")]);
    assert_eq!(read(&s.path("gone/dir/f")), "f");
}

#[test]
fn mixed_batches_keep_successes_and_retry_failures() {
    let s = tmp();
    let bin = s.path("data/Trash");
    let a = s.write("a", "a");
    let b = s.write("docs/b", "b");
    let missing = s.path("missing");
    let out = trash_with_home(&bin, &[a.clone(), missing.clone(), b.clone()]);
    let items = [bin.join("files/a"), bin.join("files/b")];
    assert_eq!(
        out.done,
        [(a.clone(), items[0].clone()), (b.clone(), items[1].clone())]
    );
    assert_eq!(out.failed.len(), 1);
    assert_eq!(out.failed[0].source, missing);

    // b cannot come back while a file blocks its folder; a still does.
    fs::remove_dir(s.path("docs")).unwrap();
    s.write("docs", "blocker");
    let out = restore(&items);
    assert_eq!(out.done, [(items[0].clone(), a.clone())]);
    let retry: Vec<_> = out.failed.into_iter().map(|f| f.source).collect();
    assert_eq!(retry, [items[1].clone()]);

    fs::remove_file(s.path("docs")).unwrap();
    assert_eq!(ok(restore(&retry)), from_ref(&b));
    assert_eq!((read(&a), read(&b)), ("a".into(), "b".into()));
}

#[test]
fn long_names_are_shortened_in_the_trash_and_restored_in_full() {
    let s = tmp();
    let bin = s.path("data/Trash");
    // Two 250-byte names that share far more than the shortened prefix.
    let stem = "é".repeat(120);
    let names = [format!("{stem}123456.txt"), format!("{stem}654321.txt")];
    let paths: Vec<_> = names.iter().map(|n| s.write(n, n)).collect();
    assert_eq!(names[0].len(), 250);

    let items = trash_ok(&bin, &paths);
    assert_eq!(items[0], bin.join(format!("files/{}.txt", "é".repeat(117))));
    assert_eq!(
        items[1],
        bin.join(format!("files/{} (1).txt", "é".repeat(117)))
    );
    for item in &items {
        assert!(info_file(&bin.join("info"), item).exists());
    }

    assert_eq!(ok(restore(&items)), paths);
    for (p, n) in paths.iter().zip(&names) {
        assert_eq!(&read(p), n);
    }
}

#[test]
fn restore_resolves_relative_paths_in_drive_trashes() {
    let s = tmp();
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir(s.path(".Trash")).unwrap();
    fs::set_permissions(s.path(".Trash"), fs::Permissions::from_mode(0o1777)).unwrap();
    for root in [format!(".Trash-{}", uid()), format!(".Trash/{}", uid())] {
        let root = s.path(&root);
        prepare_trash(&root).unwrap();
        fs::write(root.join("files/f"), "f").unwrap();
        fs::write(
            root.join("info/f.trashinfo"),
            "[Trash Info]\nPath=music/f\nDeletionDate=2026-01-01T00:00:00\n",
        )
        .unwrap();
        assert_eq!(ok(restore(&[root.join("files/f")])), [s.path("music/f")]);
        fs::remove_file(s.path("music/f")).unwrap();
    }
}

#[test]
fn trash_routes_by_the_folder_device_and_keeps_symlinks() {
    let s = tmp();
    let bin = s.path("data/Trash");
    // The link's target is on another device (devtmpfs); its folder is not.
    assert_ne!(
        fs::metadata("/dev/null").unwrap().dev(),
        fs::metadata(s.path("")).unwrap().dev()
    );
    fs::create_dir_all(s.path("real")).unwrap();
    symlink(s.path("real"), s.path("via")).unwrap();
    let link = s.path("via/null");
    symlink("/dev/null", &link).unwrap();

    let items = trash_ok(&bin, from_ref(&link));
    assert_eq!(items, [bin.join("files/null")]);
    assert_eq!(fs::read_link(&items[0]).unwrap(), Path::new("/dev/null"));
    assert!(fs::symlink_metadata("/dev/null")
        .unwrap()
        .file_type()
        .is_char_device());

    // The original path is recorded through the resolved folder, and restore
    // does not clobber a file that took the name meanwhile.
    s.write("real/null", "new");
    assert_eq!(ok(restore(&items)), [s.path("real/null (1)")]);
    assert_eq!(read(&s.path("real/null")), "new");
    assert_eq!(
        fs::read_link(s.path("real/null (1)")).unwrap(),
        Path::new("/dev/null")
    );
}

#[test]
fn lists_home_and_mounted_drive_trash_items() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("Trash");
    let volume = dir.path().join("volume");
    let volume_trash = volume.join(format!(".Trash-{}", uid()));
    for trash in [&home, &volume_trash] {
        mkdir_private(&trash.join("files")).unwrap();
    }
    let home_file = home.join("files/home-item");
    let drive_file = volume_trash.join("files/drive-item");
    fs::write(&home_file, b"home").unwrap();
    fs::write(&drive_file, b"drive").unwrap();
    let second_mount = dir.path().join("second mount");
    std::os::unix::fs::symlink(&volume, &second_mount).unwrap();
    assert_eq!(
        items_at(&home, &[volume, second_mount]),
        [home_file, drive_file]
    );
}

#[test]
fn permanent_delete_keeps_a_file_added_in_a_subfolder() {
    let s = tmp();
    let old = s.write("tree/sub/old", "old");
    let root = s.path("tree");
    let paths = [root];
    let expected = DeleteSnapshot::capture(&paths);
    let new = s.write("tree/sub/new", "new");
    delete_permanently(expected);
    assert!(new.exists());
    assert!(!old.exists());
}

#[test]
fn trash_refuses_writable_storage() {
    use std::os::unix::fs::PermissionsExt;
    let s = tmp();
    let bin = s.path("Trash");
    let source = s.write("source", "original");
    fs::create_dir_all(bin.join("files")).unwrap();
    fs::set_permissions(bin.join("files"), fs::Permissions::from_mode(0o772)).unwrap();
    let batch = trash_with_home(&bin, from_ref(&source));
    assert!(batch.done.is_empty());
    assert!(source.exists());
}

#[test]
fn shared_trash_without_sticky_bit_cannot_be_restored() {
    let s = tmp();
    let root = format!(".Trash/{}", uid());
    let item = s.write(&format!("{root}/files/item"), "only copy");
    s.write(
        &format!("{root}/info/item.trashinfo"),
        "[Trash Info]\nPath=restored\n",
    );
    assert!(items_at(&s.path("home"), &[s.path("")]).is_empty());
    assert!(restore(from_ref(&item)).done.is_empty());
    assert!(item.exists());
}

#[test]
fn permanent_delete_removes_selected_items_and_keeps_replacements() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("delete");
    let other = dir.path().join("other");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("file"), b"remove").unwrap();
    fs::write(&other, b"old").unwrap();
    std::os::unix::fs::symlink(&other, folder.join("link")).unwrap();
    let paths = [folder.clone(), other.clone()];
    let expected = DeleteSnapshot::capture(&paths);
    fs::write(&other, b"new content").unwrap();
    let batch = delete_permanently(expected);
    assert_eq!(batch.done.len(), 3);
    assert_eq!(batch.done.last(), Some(&(folder.clone(), folder.clone())));
    assert!(batch.failed[0].changed);
    assert!(!folder.exists());
    assert_eq!(fs::read(other).unwrap(), b"new content");
}
