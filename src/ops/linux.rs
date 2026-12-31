//! Linux file calls the standard library lacks: flagged renames and reflinks.
use std::ffi::CString;
use std::fs::File;
use std::io::{self, Read, Seek};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::io::AsRawFd;
use std::path::Path;

use super::invalid;

/// `renameat2(2)` with `flags` on two paths, relative ones from the working directory.
pub fn renameat2(from: &Path, to: &Path, flags: libc::c_uint) -> io::Result<()> {
    let (f, t) = (cstring(from)?, cstring(to)?);
    // SAFETY: both pointers are valid NUL-terminated strings for the call's duration.
    let r = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            f.as_ptr(),
            libc::AT_FDCWD,
            t.as_ptr(),
            flags,
        )
    };
    if r == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Atomic rename that fails with AlreadyExists instead of replacing `to`.
pub(crate) fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    renameat2(from, to, libc::RENAME_NOREPLACE).map_err(|e| {
        if e.raw_os_error() != Some(libc::EINVAL) {
            return e;
        }
        // No RENAME_NOREPLACE here; a check-then-rename could replace an item.
        io::Error::new(
            io::ErrorKind::Unsupported,
            "this filesystem cannot rename without risking an overwrite",
        )
    })
}

/// Fills the new, empty `dest` with `source` from its start: a copy-on-write
/// clone where the filesystem allows one, otherwise a copy of at most `len` bytes.
pub fn clone_or_copy(mut source: &File, mut dest: &File, len: u64) -> io::Result<()> {
    // SAFETY: both descriptors stay open for the call.
    if unsafe { libc::ioctl(dest.as_raw_fd(), libc::FICLONE, source.as_raw_fd()) } == 0 {
        return Ok(());
    }
    source.rewind()?;
    io::copy(&mut source.take(len), &mut dest).map(drop)
}

fn cstring(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| invalid("path contains NUL"))
}
