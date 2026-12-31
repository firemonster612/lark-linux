//! Set as wallpaper, done the way Plasma's own file action does it: a
//! desktop script through plasmashell, and the lock screen's image in
//! kscreenlockerrc. Both calls block, so callers run them off the UI thread.
use anyhow::{bail, Context, Result};
use std::path::Path;
use std::process::Command;

/// Formats Plasma's image wallpaper reads.
const EXTENSIONS: [&str; 10] = [
    "png", "jpg", "jpeg", "gif", "webp", "avif", "heic", "heif", "bmp", "svg",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Desktop,
    LockScreen,
    Both,
}

/// Plasma is running and the file is an image it can show.
pub(super) fn offered(path: &Path) -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.contains("KDE")) && is_image(path)
}

fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

pub(super) fn set(path: &Path, target: Target) -> Result<()> {
    let path = path.to_str().context("Plasma needs a UTF-8 file path")?;
    if target != Target::LockScreen {
        desktop(path)?;
    }
    if target != Target::Desktop {
        lock_screen(path)?;
    }
    Ok(())
}

fn desktop(path: &str) -> Result<()> {
    let bus = zbus::blocking::Connection::session()?;
    bus.call_method(
        Some("org.kde.plasmashell"),
        "/PlasmaShell",
        Some("org.kde.PlasmaShell"),
        "evaluateScript",
        &(script(path),),
    )
    .context("Plasma didn't accept the wallpaper")?;
    Ok(())
}

/// The desktop script, with the path as a JSON string so quotes and
/// backslashes in a name can't end the literal.
fn script(path: &str) -> String {
    let path = serde_json::to_string(path).expect("a string serializes");
    format!(
        "for (const d of desktopsForActivity(currentActivity())) {{\
         d.wallpaperPlugin = 'org.kde.image';\
         d.currentConfigGroup = ['Wallpaper', 'org.kde.image', 'General'];\
         d.writeConfig('Image', {path}); }}"
    )
}

fn lock_screen(path: &str) -> Result<()> {
    let general = [
        "--group",
        "Wallpaper",
        "--group",
        "org.kde.image",
        "--group",
        "General",
    ];
    write_lock_config(&[], "WallpaperPlugin", "org.kde.image")?;
    write_lock_config(&general, "Image", path)?;
    write_lock_config(&general, "PreviewImage", path)
}

/// kwriteconfig6 keeps KConfig's escaping; every value is its own argument.
fn write_lock_config(groups: &[&str], key: &str, value: &str) -> Result<()> {
    let status = Command::new("kwriteconfig6")
        .args(["--file", "kscreenlockerrc", "--group", "Greeter"])
        .args(groups)
        .args(["--key", key, value])
        .status()
        .context("Install kwriteconfig6 to set the lock screen")?;
    if !status.success() {
        bail!("Couldn't save the lock screen wallpaper");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_quotes_awkward_names() {
        let s = script(r#"/home/a/"b"\c'.png"#);
        assert!(s.contains(r#"d.writeConfig('Image', "/home/a/\"b\"\\c'.png");"#));
    }

    #[test]
    fn only_images_are_offered() {
        assert!(is_image(Path::new("/x/Sunset.JPG")));
        assert!(!is_image(Path::new("/x/notes.txt")));
        assert!(!is_image(Path::new("/x/noext")));
    }
}
