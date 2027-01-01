//! Lark: a file manager for Linux, written with GPUI.
//!
//! Usage: `lark [FOLDER]`. Opens the home folder when no folder is given. A
//! file argument opens its folder with the file selected.

mod assets;
mod browse;
mod docx_preview;
#[cfg(test)]
mod proptest_config;
mod ui;

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::ExitCode;

use browse::pane::Pick;

// A stable handle to this build, even after an update replaces it on disk.
const RUNNING_EXE: &str = "/proc/self/exe";

/// Returns freed memory to the system. glibc otherwise raises its mmap
/// threshold after the first decoded photo, and each worker thread then keeps
/// photo-sized blocks in a heap of its own.
fn limit_heap() {
    // SAFETY: plain calls with documented parameters, before other threads.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 1024 * 1024);
        libc::mallopt(libc::M_ARENA_MAX, 4);
    }
}

fn main() -> ExitCode {
    limit_heap();
    let mut args = std::env::args_os().skip(1);
    let arg = args.next();
    if arg.as_deref() == Some(OsStr::new(docx_preview::FLAG)) {
        return docx_preview::run(args);
    }
    // Linux names a window launched through /proc/self/exe "exe". Session
    // ownership compares process names, so every window needs the same one.
    let _ = std::fs::write("/proc/self/comm", "lark");
    let arg = arg.map(PathBuf::from);
    let named = arg.is_some();
    let (dir, pick, error) = start_location(arg);
    std::thread::spawn(lark::archive::detect_helpers);
    lark::ops::with_rewrite_backups(|| ui::run(dir, pick, named && error.is_none(), error));
    ExitCode::SUCCESS
}

fn start_location(arg: Option<PathBuf>) -> (PathBuf, Pick, Option<String>) {
    let home = browse::places::home();
    let Some(arg) = arg else {
        return (home, Pick::Nothing, None);
    };
    match std::path::absolute(&arg).and_then(|p| p.canonicalize()) {
        Ok(p) if p.is_dir() => (p, Pick::Nothing, None),
        Ok(p) => match p.parent() {
            Some(parent) => (parent.to_path_buf(), Pick::Path(p.clone()), None),
            None => (home, Pick::Nothing, None),
        },
        Err(_) => (
            home,
            Pick::Nothing,
            Some(format!("{} doesn't exist", arg.display())),
        ),
    }
}
