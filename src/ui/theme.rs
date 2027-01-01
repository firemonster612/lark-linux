//! The Daylight and Graphite palettes and metrics from `designs/CANOPY-SPEC.md`.
//! Palettes read from KDE color schemes use the same metrics.

use gpui::{px, rgb, rgba, Hsla, Pixels, Rgba};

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
    /// Secondary text on the glass. `derived` sets it and `focus`.
    pub glass_fg2: Hsla,
    /// Every focus ring: the accent, darkened or lightened until it shows on
    /// paper and on the glass.
    pub focus: Hsla,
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

    /// Sets the colors that follow from the others, the accent among them.
    fn derived(mut self) -> Self {
        let glass = self.glass_extremes().map(Into::into);
        let pole = self.pole();
        self.glass_fg2 = kde::readable(self.fg2.into(), &glass, pole, 4.5).into();
        let [a, b, c, d] = glass;
        let grounds = [a, b, c, d, self.window_bg.into(), self.paper_low.into()];
        self.focus = kde::readable(self.accent.into(), &grounds, pole, 3.).into();
        self
    }

    /// Where a color goes to gain contrast on the glass. The ink of some
    /// schemes is too pale to reach.
    fn pole(&self) -> Rgba {
        rgb(if self.dark { 0xffffff } else { 0 })
    }

    /// The glass's two ends over a black and over a white wallpaper, under
    /// the hover fill, which brings them closest to the ink.
    fn glass_extremes(&self) -> [Hsla; 4] {
        let (black, white) = (gpui::black(), gpui::white());
        [
            black.blend(self.glass_top),
            black.blend(self.glass_bottom),
            white.blend(self.glass_top),
            white.blend(self.glass_bottom),
        ]
        .map(|glass| glass.blend(self.hover))
    }

    /// The label of a button on the glass that replaces something.
    pub fn glass_error(&self) -> Hsla {
        let glass = self.glass_extremes().map(Into::into);
        kde::readable(self.error.into(), &glass, self.pole(), 4.5).into()
    }

    /// The main action's fill and label: the accent, darkened as far as white
    /// text needs, or as it is under dark text when it is too light for that.
    pub fn action(&self) -> (Hsla, Hsla) {
        let (fill, label) = kde::filled(self.accent.into());
        (fill.into(), label.into())
    }

    /// The fill and label of a main action that can't be undone.
    pub fn danger(&self) -> (Hsla, Hsla) {
        let (fill, label) = kde::filled(rgb(0xc62f35));
        (fill.into(), label.into())
    }

    /// The fill of a control while the mouse holds it down.
    pub fn pressed(&self) -> Hsla {
        self.fg.opacity(0.18)
    }

    /// Secondary text on a selected item's ink tint.
    pub fn selected_fg2(&self) -> Hsla {
        let row = self.window_bg.blend(self.fg.opacity(SELECTED));
        kde::readable(self.fg2.into(), &[row.into()], self.fg.into(), 4.5).into()
    }
}

/// How much ink tints a selected item, and one selected in an idle pane.
pub const SELECTED: f32 = 0.14;
pub const SELECTED_IDLE: f32 = 0.08;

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
        error: rgb(0xc62f35).into(),
        glass_fg2: Hsla::default(),
        focus: Hsla::default(),
    }
    .derived()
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
        error: rgb(0xff7b7e).into(),
        glass_fg2: Hsla::default(),
        focus: Hsla::default(),
    }
    .derived()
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
pub fn resolve(scheme: &Scheme, installed: &kde::Installed, system_dark: bool) -> Theme {
    let kde = match scheme {
        // A fresh Plasma profile often has no kdeglobals file yet.
        Scheme::System if installed.plasma => installed.globals.clone().or_else(|| {
            installed
                .scheme(if system_dark {
                    "BreezeDark"
                } else {
                    "BreezeLight"
                })
                .map(|s| s.theme.clone())
        }),
        Scheme::System => None,
        Scheme::Daylight => Some(daylight()),
        Scheme::Graphite => Some(graphite()),
        Scheme::KdeGlobals => installed.globals.clone(),
        Scheme::Kde(id) => installed.scheme(id).map(|s| s.theme.clone()),
    };
    let mut theme = kde.unwrap_or_else(|| for_dark(system_dark));
    if let Some(accent) = installed.accent {
        theme.accent = rgb(accent).into();
        theme = theme.derived();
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
        assert!(resolve(&Scheme::System, &installed, false).dark);
        installed.globals = None;
        assert_eq!(
            resolve(&Scheme::System, &installed, false).window_bg,
            rgb(0xfafafa).into()
        );
        installed.plasma = false;
        assert_eq!(
            resolve(&Scheme::System, &installed, false).window_bg,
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
        let none = kde::Installed::default();
        let bg = |scheme: Scheme, installed, dark| resolve(&scheme, installed, dark).window_bg;
        let night = Scheme::Kde("Night".into());
        assert_eq!(bg(night.clone(), &installed, false), rgb(0x010203).into());
        assert_eq!(
            bg(night, &none, true),
            graphite().window_bg,
            "not installed"
        );
        let gone = Scheme::Kde("Gone".into());
        assert_eq!(bg(gone, &installed, false), daylight().window_bg);
        assert_eq!(
            bg(Scheme::KdeGlobals, &installed, true),
            graphite().window_bg
        );
        assert_eq!(bg(Scheme::Daylight, &none, true), daylight().window_bg);
    }

    #[test]
    fn labels_stay_readable_on_every_palette_and_accent() {
        let ratio = |a: Hsla, b: Hsla| kde::contrast(a.into(), b.into());
        for mut theme in [daylight(), graphite()] {
            assert!(ratio(theme.error, theme.window_bg) >= 4.5);
            assert!(ratio(theme.error, theme.paper_low) >= 4.5);
            let row = theme.window_bg.blend(theme.fg.opacity(SELECTED));
            assert!(ratio(theme.selected_fg2(), row) >= 4.5);
            let (fill, label) = theme.danger();
            assert!(ratio(fill, label) >= 4.5);
            // Breeze blue, yellow, near black, white, purple and both defaults.
            for accent in [
                0x3daee9, 0xf6d32d, 0x101010, 0xffffff, 0x9b6bd6, 0x2f7fd8, 0x4c8dff,
            ] {
                theme.accent = rgb(accent).into();
                let (fill, label) = theme.action();
                assert!(ratio(fill, label) >= 4.5, "{accent:06x}");
            }
        }
    }

    #[test]
    fn text_and_rings_show_on_the_glass_over_any_wallpaper() {
        let ratio = |a: Hsla, b: Hsla| kde::contrast(a.into(), b.into());
        for palette in [daylight(), graphite()].into_iter().chain(kde::samples()) {
            let wallpapers = [gpui::black(), gpui::white()];
            let glass: Vec<Hsla> = wallpapers
                .iter()
                .flat_map(|w| [w.blend(palette.glass_top), w.blend(palette.glass_bottom)])
                .flat_map(|glass| [glass, glass.blend(palette.hover)])
                .collect();
            for &glass in &glass {
                assert!(ratio(palette.glass_fg2, glass) >= 4.5);
                assert!(ratio(palette.glass_error(), glass) >= 4.5);
            }
            for accent in [
                0x3daee9, 0xf6d32d, 0x101010, 0xffffff, 0x9b6bd6, 0x2f7fd8, 0x4c8dff, 0x808080,
            ] {
                let installed = kde::Installed {
                    accent: Some(accent),
                    globals: Some(palette.clone()),
                    ..kde::Installed::default()
                };
                let theme = resolve(&Scheme::KdeGlobals, &installed, false);
                assert_eq!(theme.accent, rgb(accent).into());
                for &ground in glass.iter().chain([&theme.window_bg, &theme.paper_low]) {
                    assert!(ratio(theme.focus, ground) >= 3., "{accent:06x}");
                }
            }
        }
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
            let theme = resolve(&scheme, &installed, false);
            assert_eq!(theme.accent, rgb(0x9b6bd6).into());
        }
    }
}
