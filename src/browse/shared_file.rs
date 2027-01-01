//! Files that several Lark processes, or other apps, write: waiting for a
//! turn under a lock, and replacing JSON in one rename.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::Serialize;

/// Blocking. Waits for the exclusive lock on `file`, held until it is closed.
/// The lock belongs to the open file, so it also keeps out other windows in
/// this process.
pub fn lock_exclusive(file: &File) -> io::Result<()> {
    loop {
        match file.lock() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            result => return result,
        }
    }
}

/// Blocking. Locks the lock file `path`, creating it and its folder when
/// missing, until the returned file is dropped.
pub fn lock_at(path: &Path) -> io::Result<File> {
    fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    lock_exclusive(&lock)?;
    Ok(lock)
}

/// Blocking. Replaces `file` in one rename, so a crash leaves the old or the
/// new contents. Creates its folder when missing.
pub fn replace_json(file: &Path, value: &impl Serialize) -> io::Result<()> {
    let dir = file.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let mut tmp = file.as_os_str().to_owned();
    tmp.push(format!(".tmp-{}", std::process::id()));
    let tmp = PathBuf::from(tmp);
    let write = || {
        let mut out = File::create(&tmp)?;
        out.write_all(&serde_json::to_vec_pretty(value)?)?;
        out.sync_all()?;
        fs::rename(&tmp, file)?;
        File::open(dir)?.sync_all()
    };
    write().inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}
