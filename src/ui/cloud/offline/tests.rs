use super::*;
use crate::ui::cloud::Account;
use std::os::unix::fs::PermissionsExt;

fn fake_pin(dir: &Path, relative: &str, folder: bool) -> Pin {
    let pin = Pin {
        account: "test".into(),
        remote: "test:".into(),
        relative: relative.into(),
        folder,
        dir: dir.into(),
    };
    fs::create_dir(dir.join("files")).unwrap();
    fs::create_dir(dir.join("state")).unwrap();
    fs::write(dir.join("pin.json"), serde_json::to_vec(&pin).unwrap()).unwrap();
    pin
}

fn fake_rclone(dir: &Path, body: &str) -> Rclone {
    let bin = dir.join("rclone");
    fs::write(
        &bin,
        format!("#!/bin/sh\nset -eu\nroot=$2\nshift 2\n{body}\n"),
    )
    .unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
    Rclone {
        bin,
        config: Some(dir.into()),
    }
}

/// For tests that must not start rclone.
fn no_rclone() -> Rclone {
    Rclone {
        bin: "does-not-run-rclone".into(),
        config: None,
    }
}

#[test]
fn edits_during_bisync_keep_both_versions() {
    let dir = tempfile::tempdir().unwrap();
    let pin = fake_pin(dir.path(), "album", true);
    fs::create_dir(pin.local()).unwrap();
    let path = pin.local().join("song.txt");
    fs::write(&path, "local edit before sync").unwrap();
    let rc = fake_rclone(
        dir.path(),
        r#"
        test "$1" = bisync
        test "$(cat "$3/song.txt")" = 'local edit before sync'
        test "$(stat -c %a "$root/.lark-stage")" = 700
        printf 'new local bytes' > "$root/files/album/song.txt"
        printf 'new remote bytes' > "$3/song.txt"
    "#,
    );

    let result = pin.sync(&rc).unwrap_err();
    assert!(result.contains("conflicted copies"), "{result}");
    assert_eq!(fs::read(&path).unwrap(), b"new local bytes");
    assert_eq!(
        fs::read(path.with_file_name("song.conflicted copy1.txt")).unwrap(),
        b"new remote bytes"
    );
}

#[test]
fn unchanged_staging_keeps_concurrent_local_edit_and_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let pin = fake_pin(dir.path(), "album", true);
    fs::create_dir(pin.local()).unwrap();
    let edited = pin.local().join("edited.txt");
    let deleted = pin.local().join("deleted.txt");
    fs::write(&edited, "old edit").unwrap();
    fs::write(&deleted, "old deletion").unwrap();
    let rc = fake_rclone(
        dir.path(),
        r#"
        if [ "$1" = bisync ]; then
            test "$(cat "$3/edited.txt")" = 'old edit'
            test "$(cat "$3/deleted.txt")" = 'old deletion'
            printf 'new local bytes' > "$root/files/album/edited.txt"
            rm "$root/files/album/deleted.txt"
        else
            test "$1" = check
        fi
    "#,
    );

    pin.sync(&rc).unwrap();
    assert_eq!(fs::read(&edited).unwrap(), b"new local bytes");
    assert!(!deleted.exists());
    assert_eq!(fs::read_dir(pin.local()).unwrap().count(), 1);
}

#[test]
fn release_keeps_files_added_or_edited_during_verification() {
    let dir = tempfile::tempdir().unwrap();
    let pin = fake_pin(dir.path(), "album", true);
    fs::create_dir(pin.local()).unwrap();
    fs::write(pin.local().join("song.txt"), "verified version").unwrap();
    let rc = fake_rclone(
        dir.path(),
        r#"
        test "$1 $2 $3" = 'check --download --one-way'
        test "$4" = "$root/files/album"
        test ! -e "$root/.lark-stage"
        test "$(cat "$4/song.txt")" = 'verified version'
        test "$5" = 'test:album'
        printf 'unverified edit' > "$root/files/album/song.txt"
        printf 'unverified arrival' > "$root/files/album/new.txt"
    "#,
    );

    let result = pin.release(&rc).unwrap_err();
    assert_eq!(result, "Local changes during verification were kept.");
    assert_eq!(
        fs::read(pin.local().join("song.txt")).unwrap(),
        b"unverified edit"
    );
    assert_eq!(
        fs::read(pin.local().join("new.txt")).unwrap(),
        b"unverified arrival"
    );
    assert!(pin.dir.join("pin.json").is_file());
}

#[test]
fn single_file_bisync_uses_exact_input_and_extension_preserving_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let pin = fake_pin(dir.path(), "album/song [1].txt", false);
    let lock = pin.lock().unwrap();
    let stage = Stage::new(dir.path()).unwrap();
    let command = pin
        .bisync_command(&no_rclone(), &lock, &stage, false)
        .unwrap();
    let args: Vec<_> = command.get_args().collect();
    assert!(args.contains(&"--suffix-keep-extension".as_ref()));
    assert!(args.windows(2).any(|pair| pair == ["--max-lock", "2m"]));
    assert!(!args.iter().any(|arg| *arg == "--max-delete"));
    assert!(args
        .windows(2)
        .any(|pair| pair == ["--conflict-suffix", "conflicted copy"]));
    assert!(args.windows(2).any(|pair| pair
        == [
            "--files-from-raw".as_ref(),
            dir.path().join("include").as_os_str()
        ]));
    assert_eq!(
        fs::read(dir.path().join("include")).unwrap(),
        b"song [1].txt\n"
    );
}

#[test]
fn release_unpins_missing_single_file_and_reports_leftovers() {
    let base = tempfile::tempdir().unwrap();
    let dir = base.path().join("pin");
    fs::create_dir(&dir).unwrap();
    let pin = fake_pin(&dir, "song.txt", false);
    let hold = dir.join(format!("{HOLD}leftover"));
    fs::create_dir(&hold).unwrap();
    fs::write(pin.local(), "kept bytes").unwrap();
    let displaced = hold.join("displaced");
    fs::rename(pin.local(), &displaced).unwrap();
    let copies = [
        pin.local().with_file_name("song.conflicted copy1.txt"),
        pin.local().with_file_name("song.txt.conflicted copy2"),
    ];
    for path in &copies {
        fs::write(path, path.file_name().unwrap().as_encoded_bytes()).unwrap();
    }

    let notice = pin.release(&no_rclone()).unwrap();
    assert!(load_from(base.path()).is_empty());
    assert!(notice.contains(hold.to_str().unwrap()), "{notice}");
    assert_eq!(fs::read(displaced).unwrap(), b"kept bytes");
    for path in &copies {
        assert!(notice.contains(path.to_str().unwrap()), "{notice}");
        assert_eq!(
            fs::read(path).unwrap(),
            path.file_name().unwrap().as_encoded_bytes()
        );
    }
}

#[test]
fn release_of_missing_copy_without_leftovers_removes_the_pin_folder() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("mirror");
    fs::create_dir(&root).unwrap();
    let pin = fake_pin(&root, "song.txt", false);

    assert_eq!(pin.release(&no_rclone()).unwrap(), "Online-only");
    assert!(!root.exists());
}

#[test]
fn release_unpins_missing_folder_and_reports_renamed_folder() {
    let dir = tempfile::tempdir().unwrap();
    let pin = fake_pin(dir.path(), "album", true);
    fs::create_dir(pin.local()).unwrap();
    fs::write(pin.local().join("song.txt"), "kept bytes").unwrap();
    let renamed = pin.local().with_file_name("album2");
    fs::rename(pin.local(), &renamed).unwrap();

    let notice = pin.release(&no_rclone()).unwrap();
    assert!(notice.contains(renamed.to_str().unwrap()), "{notice}");
    assert!(!dir.path().join("pin.json").exists());
    assert_eq!(fs::read(renamed.join("song.txt")).unwrap(), b"kept bytes");
}

#[test]
#[ignore = "requires LARK_TEST_RCLONE pointing at a recent rclone"]
fn real_rclone_offline() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let rc = Rclone {
        bin: std::env::var_os("LARK_TEST_RCLONE").unwrap().into(),
        config: Some(root.join("config")),
    };
    let remote = root.join("remote");
    fs::create_dir_all(remote.join("album")).unwrap();
    fs::write(
        root.join("config"),
        format!("[test]\ntype = alias\nremote = {}\n", remote.display()),
    )
    .unwrap();
    let account = Account {
        name: "test".into(),
        kind: "dropbox".into(),
        mount: Some(remote.clone()),
        owned: true,
        view: None,
    };
    let path = remote.join("album/item [1].txt");
    fs::write(&path, "first").unwrap();
    fs::write(remote.join("album/other"), "leave alone").unwrap();
    fs::write(remote.join("album/remove"), "sync this deletion").unwrap();
    let file = account.target(&path, false).unwrap();
    let pin = Pin::create(&rc, &file, &root.join("pins")).unwrap();
    assert_eq!(fs::read_to_string(pin.local()).unwrap(), "first");
    assert_eq!(load_from(&root.join("pins")), vec![pin.clone()]);
    assert!(Pin::create(&rc, &file, &root.join("pins")).is_err());
    let overlap = account.target(&remote.join("album"), true).unwrap();
    assert!(Pin::create(&rc, &overlap, &root.join("pins")).is_err());
    assert!(!pin.local().with_file_name("other").exists());
    fs::write(pin.local(), "local").unwrap();
    assert!(pin.release(&rc).is_err());
    assert_eq!(fs::read_to_string(pin.local()).unwrap(), "local");
    assert_eq!(fs::read_to_string(&path).unwrap(), "first");
    // Simulate the listing names written by pre-staging Lark.
    for entry in fs::read_dir(pin.dir.join("state")).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        assert!(name.contains("_.lark-stage_files"));
        fs::rename(
            entry.path(),
            entry
                .path()
                .with_file_name(name.replace("_.lark-stage_files", "_files")),
        )
        .unwrap();
    }
    pin.sync(&rc).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "local");
    pin.release(&rc).unwrap();
    assert!(!pin.local().exists());
    assert_eq!(fs::read_to_string(&path).unwrap(), "local");
    let folder = account.target(&remote.join("album"), true).unwrap();
    let pin = Pin::create(&rc, &folder, &root.join("pins")).unwrap();
    let link = pin.local().join("link");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    assert!(pin.release(&rc).is_err());
    fs::remove_file(link).unwrap();
    fs::remove_file(pin.local().join("remove")).unwrap();
    pin.sync(&rc).unwrap();
    assert!(!remote.join("album/remove").exists());
    fs::write(pin.local().join("item [1].txt"), "left edit").unwrap();
    fs::write(&path, "right edit").unwrap();
    pin.sync(&rc).unwrap();
    for place in [pin.local(), remote.join("album")] {
        let mut copies: Vec<_> = fs::read_dir(&place)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains("conflicted copy"))
            .map(|e| fs::read_to_string(e.path()).unwrap())
            .collect();
        copies.sort();
        assert_eq!(copies, ["left edit", "right edit"]);
        assert!(place.join("item [1].conflicted copy1.txt").is_file());
    }
    fs::remove_file(pin.local().join("other")).unwrap();
    pin.release(&rc).unwrap();
    assert!(!pin.local().exists());
    assert_eq!(
        fs::read_to_string(remote.join("album/other")).unwrap(),
        "leave alone"
    );
}
