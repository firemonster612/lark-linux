//! Shared motion: springs, presence for elements that animate out, and
//! whether the desktop allows animation at all.
//!
//! Motion is off when `LARK_REDUCE_MOTION=1`, when Plasma's
//! `AnimationDurationFactor` is 0, or when GNOME's `enable-animations` is
//! false. The desktop settings load on a background thread after startup, so
//! the first frames may animate until they arrive.

use gpui::{App, Global};

mod presence;
mod spring;

pub use presence::Presence;
pub use spring::{Rect, Spring, SpringRect, QUICK, SNAPPY, WHEEL};

struct Motion {
    enabled: bool,
}

impl Global for Motion {}

/// Whether animations should play. Cheap; call it while rendering.
pub fn enabled(cx: &App) -> bool {
    cx.try_global::<Motion>()
        .map_or_else(|| !env_reduces(), |m| m.enabled)
}

/// Reads the environment now and the desktop settings in the background.
pub fn init(cx: &mut App) {
    cx.set_global(Motion {
        enabled: !env_reduces(),
    });
    if env_reduces() {
        return;
    }
    let read = cx.background_executor().spawn(async { desktop_reduces() });
    cx.spawn(async move |cx| {
        if read.await {
            cx.update(|cx| {
                cx.set_global(Motion { enabled: false });
                cx.refresh_windows();
            })
            .ok();
        }
    })
    .detach();
}

fn env_reduces() -> bool {
    std::env::var("LARK_REDUCE_MOTION").is_ok_and(|v| v == "1")
}

/// True when the desktop asks for no animation. Reads files and may run
/// `gsettings`, so call it off the UI thread.
fn desktop_reduces() -> bool {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".config")));
    let kde = config
        .and_then(|dir| std::fs::read_to_string(dir.join("kdeglobals")).ok())
        .and_then(|text| kde_duration_factor(&text));
    if let Some(factor) = kde {
        return factor <= 0.;
    }
    std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "enable-animations"])
        .stderr(std::process::Stdio::null())
        .output()
        .is_ok_and(|out| out.status.success() && out.stdout.trim_ascii() == b"false")
}

/// `AnimationDurationFactor` from the `[KDE]` group of `kdeglobals`.
fn kde_duration_factor(kdeglobals: &str) -> Option<f32> {
    let mut in_kde = false;
    for line in kdeglobals.lines().map(str::trim) {
        if line.starts_with('[') {
            in_kde = line == "[KDE]";
        } else if let Some((key, value)) = line.split_once('=').filter(|_| in_kde) {
            if key.trim() == "AnimationDurationFactor" {
                return value.trim().parse().ok();
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_plasma_duration_factor() {
        let text = "[General]\nAnimationDurationFactor=2\n[KDE]\nSingleClick=false\nAnimationDurationFactor = 0\n";
        assert_eq!(kde_duration_factor(text), Some(0.));
        assert_eq!(kde_duration_factor("[KDE]\nSingleClick=true\n"), None);
        assert_eq!(
            kde_duration_factor("[KDE]\nAnimationDurationFactor=0.5\n"),
            Some(0.5)
        );
    }
}
