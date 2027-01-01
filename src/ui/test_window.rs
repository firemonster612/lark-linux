//! A real `Browser` window on GPUI's test platform, for tests of what a key or
//! a click does.

use std::path::PathBuf;
use std::process::Command;

use gpui::{Entity, TestAppContext, VisualTestContext};

use super::browser::Browser;
use super::keymap;
use super::settings::Loaded;
use crate::browse::pane::Pick;
use crate::browse::places;

/// Runs the test named `name` again in a process of its own, where Lark finds
/// an empty home, no desktop session and no helpers. True in that process.
pub(super) fn alone(name: &str) -> bool {
    const CHILD: &str = "LARK_WINDOW_TEST";
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    let home = tempfile::tempdir().unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name])
        .env_clear()
        .env(CHILD, "1")
        .env("HOME", home.path())
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
        .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nonexistent")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("1 passed"), "{text}");
    false
}

/// A folder in that home holding a text file for each of `names`.
pub(super) fn folder(names: &[&str]) -> PathBuf {
    let dir = places::home().join("letters");
    std::fs::create_dir(&dir).unwrap();
    for name in names {
        std::fs::write(dir.join(name), "text").unwrap();
    }
    dir
}

/// Opens `dir` in a window with the default keys. Only in a test that is
/// `alone`: the browser reads and writes settings, desks and the Trash.
pub(super) fn open(
    app: &mut TestAppContext,
    dir: PathBuf,
) -> (Entity<Browser>, &mut VisualTestContext) {
    app.update(|cx| keymap::apply(&Default::default(), cx));
    let (browser, window) = app.add_window_view(|window, cx| {
        let mut browser = Browser::new(dir, Pick::Nothing, None, Loaded::read(), window, cx);
        browser.begin_session(1, None, None, window, cx);
        browser
    });
    window.update(|window, _| window.activate_window());
    window.run_until_parked();
    (browser, window)
}
