//! The Daylight and Graphite palettes and metrics from `designs/CANOPY-SPEC.md`.
//! Palettes read from KDE color schemes use the same metrics.

use gpui::{px, rgb, rgba, Hsla, Pixels};

use crate::browse::settings::Scheme;

pub mod kde;

#[derive(Clone, PartialEq)]
pub struct Theme {
    pub dark: bool,
    pub window_bg: Hsla,
    glass_top: Hsla,
    glass_bottom: Hsla,
    pub paper_low: Hsla,
    pub fg: Hsla,
    pub fg2: Hsla,
    pub line: Hsla,
    pub hover: Hsla,
    pub accent: Hsla,
    pub selection: Hsla,
    pub selection_fg: Hsla,
    pub accent_text: Hsla,
    pub ring: Hsla,
    pub segment_bg: Hsla,
    pub segment_on: Hsla,
    pub toast_bg: Hsla,
    pub preview_bg: Hsla,
    pub preview_body: Hsla,
    pub popup_border: Hsla,
    /// The hairline around raised paper. Dark palettes separate surfaces with
    /// it, because shadows vanish on dark glass. Transparent in light ones.
    pub edge: Hsla,
    pub error: Hsla,
}

impl Theme {
    pub fn glass(&self, blurred: bool) -> (Hsla, Hsla) {
        let opaque = |color: Hsla| Hsla { a: 1., ..color };
        if blurred {
            (self.glass_top, self.glass_bottom)
        } else {
            (opaque(self.glass_top), opaque(self.glass_bottom))
        }
    }
}

pub fn daylight() -> Theme {
    Theme {
        dark: false,
        window_bg: rgb(0xfdfdfc).into(),
        glass_top: rgba(0xfbfbfacc).into(),
        glass_bottom: rgba(0xf3f3f2c4).into(),
        paper_low: rgb(0xf5f5f4).into(),
        fg: rgb(0x1c1d1f).into(),
        fg2: rgb(0x5d6066).into(),
        line: rgba(0x1c1d1f1f).into(),
        hover: rgba(0x1c1d1f12).into(),
        accent: rgb(0x2f7fd8).into(),
        selection_fg: gpui::white(),
        selection: rgb(0x226bc2).into(),
        accent_text: rgb(0x195cae).into(),
        ring: rgba(0x2f7fd840).into(),
        segment_bg: rgba(0x1e283c12).into(),
        segment_on: rgb(0xffffff).into(),
        toast_bg: rgba(0xfffffff7).into(),
        preview_bg: rgb(0xffffff).into(),
        preview_body: rgb(0xf3f5f8).into(),
        popup_border: rgba(0x00000017).into(),
        edge: gpui::transparent_black(),
        error: rgb(0xe5484d).into(),
    }
}

/// Graphite, the built-in dark palette.
pub fn graphite() -> Theme {
    Theme {
        dark: true,
        // Paper sits clearly lighter than the glass under it.
        window_bg: rgb(0x2f2f33).into(),
        glass_top: rgba(0x161618eb).into(),
        glass_bottom: rgba(0x111113e6).into(),
        paper_low: rgb(0x252528).into(),
        fg: rgb(0xecebe8).into(),
        fg2: rgb(0xb4b5b8).into(),
        line: rgba(0xecebe824).into(),
        hover: rgba(0xecebe81a).into(),
        accent: rgb(0x4c8dff).into(),
        selection_fg: gpui::white(),
        selection: rgb(0x296fd1).into(),
        accent_text: rgb(0x83b4ff).into(),
        ring: rgba(0x4c8dff4d).into(),
        segment_bg: rgb(0x15171c).into(),
        segment_on: rgb(0x2c323d).into(),
        toast_bg: rgb(0x252930).into(),
        preview_bg: rgb(0x20242b).into(),
        preview_body: rgb(0x17191e).into(),
        popup_border: rgb(0x363c47).into(),
        edge: rgba(0xecebe82e).into(),
        error: rgb(0xe5484d).into(),
    }
}

fn for_dark(dark: bool) -> Theme {
    if dark {
        graphite()
    } else {
        daylight()
    }
}

/// The palette for `scheme`. A KDE scheme that is missing, or not scanned
/// yet, falls back to the system's light or dark choice.
pub fn resolve(scheme: &Scheme, installed: Option<&kde::Installed>, system_dark: bool) -> Theme {
    let kde = match scheme {
        Scheme::System => installed.filter(|i| i.plasma).and_then(|i| {
            // A fresh Plasma profile often has no kdeglobals file yet.
            i.globals.clone().or_else(|| {
                i.scheme(if system_dark {
                    "BreezeDark"
                } else {
                    "BreezeLight"
                })
                .map(|s| s.theme.clone())
            })
        }),
        Scheme::Daylight => Some(daylight()),
        Scheme::Graphite => Some(graphite()),
        Scheme::KdeGlobals => installed.and_then(|i| i.globals.clone()),
        Scheme::Kde(id) => installed
            .and_then(|i| i.scheme(id))
            .map(|s| s.theme.clone()),
    };
    let mut theme = kde.unwrap_or_else(|| for_dark(system_dark));
    if let Some(accent) = installed.and_then(|i| i.accent) {
        theme.accent = rgb(accent).into();
    }
    theme
}

pub const FONT: &str = "Noto Sans";
pub const TEXT: Pixels = px(13.);
/// Height of the single-pane location field.
pub const FIELD_H: Pixels = px(32.);
/// The path field in a split pane's header, as trail or as text.
pub const PANE_FIELD_H: Pixels = px(30.);
pub const FIELD_R: Pixels = px(8.);
/// The glass above the desks and the first place.
pub const STRIP_TOP: Pixels = px(8.);
/// Between two places in the sidebar, and between the desks and the board: the
/// same as between tiles, and between the places and the board.
pub const ROW_GAP: Pixels = px(super::panes::TILE_GAP);
/// The top strip: `STRIP_TOP`, the 36 px desks, then `ROW_GAP`.
pub const TAB_BAR_H: Pixels = px(52.);
/// Breadcrumbs above each pane of a split.
pub const PANE_HEAD_H: Pixels = px(36.);
/// List rows: a 38 px fill and a 2 px gap.
pub const ROW_H: Pixels = px(40.);

/// Nominal SVG size for artwork shown at `logical` px. GPUI rasterizes SVG
/// images at twice this, which stays sharp on 2x screens.
pub fn art_px(logical: f32) -> u32 {
    if logical <= 24. {
        24
    } else {
        96
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plasma_uses_current_colors_then_breeze_on_a_fresh_profile() {
        let mut installed = kde::Installed {
            plasma: true,
            accent: None,
            wheel_scroll_lines: None,
            globals: Some(graphite()),
            schemes: vec![kde::KdeScheme {
                id: "BreezeLight".into(),
                name: "Breeze Light".into(),
                theme: Theme {
                    window_bg: rgb(0xfafafa).into(),
                    ..daylight()
                },
            }],
        };
        assert!(resolve(&Scheme::System, Some(&installed), false).dark);
        installed.globals = None;
        assert_eq!(
            resolve(&Scheme::System, Some(&installed), false).window_bg,
            rgb(0xfafafa).into()
        );
        installed.plasma = false;
        assert_eq!(
            resolve(&Scheme::System, Some(&installed), false).window_bg,
            daylight().window_bg
        );
    }

    #[test]
    fn resolve_falls_back_to_the_system_choice() {
        let installed = kde::Installed {
            plasma: false,
            accent: None,
            wheel_scroll_lines: None,
            globals: None,
            schemes: vec![kde::KdeScheme {
                id: "Night".into(),
                name: "Night".into(),
                theme: Theme {
                    window_bg: rgb(0x010203).into(),
                    ..graphite()
                },
            }],
        };
        let bg = |scheme: Scheme, installed, dark| resolve(&scheme, installed, dark).window_bg;
        let night = Scheme::Kde("Night".into());
        assert_eq!(
            bg(night.clone(), Some(&installed), false),
            rgb(0x010203).into()
        );
        assert_eq!(
            bg(night, None, true),
            graphite().window_bg,
            "not scanned yet"
        );
        let gone = Scheme::Kde("Gone".into());
        assert_eq!(bg(gone, Some(&installed), false), daylight().window_bg);
        assert_eq!(
            bg(Scheme::KdeGlobals, Some(&installed), true),
            graphite().window_bg
        );
        assert_eq!(bg(Scheme::Daylight, None, true), daylight().window_bg);
    }

    #[test]
    fn plasma_accent_overrides_every_palette() {
        let installed = kde::Installed {
            plasma: true,
            accent: Some(0x9b6bd6),
            wheel_scroll_lines: None,
            globals: Some(daylight()),
            schemes: vec![kde::KdeScheme {
                id: "Night".into(),
                name: "Night".into(),
                theme: graphite(),
            }],
        };
        for scheme in [
            Scheme::System,
            Scheme::Daylight,
            Scheme::Graphite,
            Scheme::KdeGlobals,
            Scheme::Kde("Night".into()),
            Scheme::Kde("Missing".into()),
        ] {
            let theme = resolve(&scheme, Some(&installed), false);
            assert_eq!(theme.accent, rgb(0x9b6bd6).into());
        }
    }
}
