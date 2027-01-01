//! KDE color schemes: installed `.colors` files and the colors KDE applies
//! now, from `kdeglobals`, mapped onto Lark's palette. `scan` reads files, so
//! call it on a worker.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use gpui::{Hsla, Rgba};

use super::Theme;
use crate::browse::places::data_dirs;

#[derive(Clone)]
pub struct KdeScheme {
    /// The file name without `.colors`, as saved in settings.
    pub id: String,
    pub name: String,
    pub theme: Theme,
}

#[derive(Clone, Default)]
pub struct Installed {
    pub plasma: bool,
    pub accent: Option<u32>,
    pub wheel_scroll_lines: Option<u16>,
    /// None when `kdeglobals` is missing or has no window colors.
    pub globals: Option<Theme>,
    /// Sorted by name.
    pub schemes: Vec<KdeScheme>,
}

impl Installed {
    pub fn scheme(&self, id: &str) -> Option<&KdeScheme> {
        self.schemes.iter().find(|s| s.id == id)
    }
}

/// Scheme files are a few KB. Larger files are not schemes.
const MAX_FILE: u64 = 256 * 1024;

/// Reads `kdeglobals` and the `color-schemes` folders, the user's first,
/// then the system's from `XDG_DATA_DIRS`. Blocking.
pub fn scan() -> Installed {
    let globals = dirs::config_dir()
        .and_then(|dir| read(&dir.join("kdeglobals")))
        .unwrap_or_default();
    let globals = parse_ini(&globals);
    let accent = parse_accent(&globals);
    crate::assets::set_folder_accent(accent);
    Installed {
        plasma: std::env::var("XDG_CURRENT_DESKTOP")
            .unwrap_or_default()
            .split(':')
            .any(|name| name.eq_ignore_ascii_case("KDE")),
        accent,
        wheel_scroll_lines: parse_wheel_scroll_lines(&globals),
        globals: parse_scheme(&globals).map(|(_, theme)| theme),
        schemes: read_schemes(data_dirs().into_iter().map(|dir| dir.join("color-schemes"))),
    }
}

/// When two folders hold the same file name, the earlier folder wins.
fn read_schemes(dirs: impl Iterator<Item = PathBuf>) -> Vec<KdeScheme> {
    let mut seen = HashSet::new();
    let mut schemes = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            let Some(id) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|_| path.extension().is_some_and(|e| e == "colors"))
            else {
                continue;
            };
            if seen.contains(id) {
                continue;
            }
            if let Some((name, theme)) =
                read(&path).and_then(|text| parse_scheme(&parse_ini(&text)))
            {
                seen.insert(id.to_owned());
                schemes.push(KdeScheme {
                    id: id.to_owned(),
                    name: name.unwrap_or_else(|| id.to_owned()),
                    theme,
                });
            }
        }
    }
    schemes.sort_by_cached_key(|s| s.name.to_lowercase());
    schemes
}

fn read(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_FILE {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

type Ini<'a> = HashMap<(&'a str, &'a str), &'a str>;

fn parse_ini(text: &str) -> Ini<'_> {
    let mut section = "";
    let mut values = HashMap::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            section = line;
        } else if let Some((key, value)) = line.split_once('=') {
            values.insert((section, key.trim()), value.trim());
        }
    }
    values
}

fn parse_accent(values: &Ini<'_>) -> Option<u32> {
    let [r, g, b] = components(values.get(&("[General]", "AccentColor"))?)?
        .try_into()
        .ok()?;
    Some(u32::from_be_bytes([0, r, g, b]))
}

fn parse_wheel_scroll_lines(values: &Ini<'_>) -> Option<u16> {
    let lines = values.get(&("[KDE]", "WheelScrollLines"))?.parse().ok()?;
    (lines > 0).then_some(lines)
}

/// The unlocalized `[General] Name` and the palette. None without window colors.
fn parse_scheme(values: &Ini<'_>) -> Option<(Option<String>, Theme)> {
    let name = values
        .get(&("[General]", "Name"))
        .filter(|n| !n.is_empty())
        .map(|n| n.to_string());
    let color = |set: &str, key: &str| {
        let section = format!("[Colors:{set}]");
        values
            .get(&(section.as_str(), key))
            .and_then(|v| parse_color(v))
    };
    Some((name, palette(color)?))
}

/// "r,g,b" or "r,g,b,a", in 0 to 255.
fn parse_color(value: &str) -> Option<Rgba> {
    let parts = components(value)?;
    let (r, g, b, a) = match parts[..] {
        [r, g, b] => (r, g, b, 255),
        [r, g, b, a] => (r, g, b, a),
        _ => return None,
    };
    let channel = |n| f32::from(n) / 255.;
    Some(Rgba {
        r: channel(r),
        g: channel(g),
        b: channel(b),
        a: channel(a),
    })
}

fn components(value: &str) -> Option<Vec<u8>> {
    value
        .split(',')
        .map(|p| p.trim().parse::<u8>())
        .collect::<Result<_, _>>()
        .ok()
}

/// Maps KDE's color sets onto Lark's roles: View for the files, Window for
/// the sidebar and footer, Selection for the accent. Dark schemes often make
/// the View darker than the Window, which would sink the paper below the
/// glass, so there the darker of the two becomes glass and the paper is lifted
/// toward the text color.
fn palette(color: impl Fn(&str, &str) -> Option<Rgba>) -> Option<Theme> {
    let window_bg = color("Window", "BackgroundNormal")?;
    let window_fg = color("Window", "ForegroundNormal")?;
    let bg = color("View", "BackgroundNormal").unwrap_or(window_bg);
    let fg = color("View", "ForegroundNormal").unwrap_or(window_fg);
    let accent = color("Selection", "BackgroundNormal")
        .or(color("View", "DecorationFocus"))
        .unwrap_or(gpui::rgb(0x2f7fd8));
    let dark = luminance(bg) < 0.5;
    let base = if luminance(window_bg) < luminance(bg) {
        window_bg
    } else {
        bg
    };
    let paper = if dark { mix(base, fg, 0.12) } else { bg };
    let fg2 = color("View", "ForegroundInactive").unwrap_or(mix(bg, fg, 0.6));
    let fg2 = readable(fg2, &[paper], fg, if dark { 6. } else { 4.5 });
    let mut theme = Theme {
        dark,
        window_bg: paper.into(),
        glass_top: alpha(window_bg, 0.80),
        glass_bottom: alpha(window_bg, 0.77),
        paper_low: mix(bg, window_bg, 0.5).into(),
        fg: fg.into(),
        fg2: fg2.into(),
        line: mix(bg, fg, 0.12).into(),
        hover: alpha(fg, 0.06),
        accent: accent.into(),
        selection: accent.into(),
        selection_fg: selection_text(accent, color("Selection", "ForegroundNormal")).into(),
        accent_text: color("View", "ForegroundLink").unwrap_or(accent).into(),
        ring: alpha(accent, 0.3),
        segment_bg: mix(window_bg, window_fg, 0.07).into(),
        segment_on: color("Button", "BackgroundNormal").unwrap_or(bg).into(),
        toast_bg: paper.into(),
        preview_bg: paper.into(),
        preview_body: window_bg.into(),
        popup_border: alpha(fg, 0.14),
        edge: gpui::transparent_black(),
        error: readable(
            color("View", "ForegroundNegative").unwrap_or(gpui::rgb(0xe5484d)),
            &[paper],
            fg,
            4.5,
        )
        .into(),
        glass_fg2: Hsla::default(),
        focus: Hsla::default(),
    };
    if dark {
        // The same steps as Graphite: glass, then low and full paper.
        theme.glass_top = alpha(base, 0.92);
        theme.glass_bottom = alpha(mix(base, gpui::rgb(0), 0.2), 0.9);
        theme.paper_low = mix(base, fg, 0.08).into();
        theme.line = alpha(fg, 0.14);
        theme.hover = alpha(fg, 0.1);
        theme.edge = alpha(fg, 0.18);
        theme.segment_bg = base.into();
        theme.segment_on = mix(base, fg, 0.2).into();
        theme.preview_body = base.into();
    }
    Some(theme.derived())
}

/// `color` moved toward `toward` until it reaches `min` contrast on each of
/// `grounds`.
pub(in crate::ui) fn readable(color: Rgba, grounds: &[Rgba], toward: Rgba, min: f32) -> Rgba {
    (0..=20)
        .map(|step| mix(color, toward, step as f32 / 20.))
        .find(|c| grounds.iter().all(|bg| contrast(*c, *bg) >= min))
        .unwrap_or(toward)
}

// Some Breeze variants pair white text with sky blue. Keep the requested
// color when it meets the WCAG normal-text contrast threshold.
fn selection_text(bg: Rgba, preferred: Option<Rgba>) -> Rgba {
    preferred
        .filter(|c| contrast(*c, bg) >= 4.5)
        .unwrap_or_else(|| {
            if contrast(gpui::rgb(0), bg) >= 4.5 {
                gpui::rgb(0)
            } else {
                gpui::rgb(0xffffff)
            }
        })
}

/// A button's fill and label for `color`: white text when a slightly darker
/// fill can carry it, otherwise near-black text on the color itself.
pub(super) fn filled(color: Rgba) -> (Rgba, Rgba) {
    let (white, black) = (gpui::rgb(0xffffff), gpui::rgb(0));
    if contrast(white, color) >= 3. {
        (readable(color, &[white], black, 4.5), white)
    } else {
        (color, gpui::rgb(0x17181a))
    }
}

/// The WCAG contrast ratio of two opaque colors.
pub(in crate::ui) fn contrast(a: Rgba, b: Rgba) -> f32 {
    let relative = |c: Rgba| {
        let linear = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b) + 0.05
    };
    let (a, b) = (relative(a), relative(b));
    a.max(b) / a.min(b)
}

fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let m = |x: f32, y: f32| x + (y - x) * t;
    Rgba {
        r: m(a.r, b.r),
        g: m(a.g, b.g),
        b: m(a.b, b.b),
        a: 1.,
    }
}

fn alpha(c: Rgba, a: f32) -> Hsla {
    Rgba { a, ..c }.into()
}

fn luminance(c: Rgba) -> f32 {
    0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b
}

/// Breeze Dark and Light, and a light scheme with pale ink.
#[cfg(test)]
pub(super) fn samples() -> [Theme; 3] {
    [
        ("20,22,24", "32,35,38", "252,252,252", "161,169,177"),
        ("255,255,255", "239,240,241", "35,38,41", "112,125,138"),
        ("239,241,245", "230,233,239", "76,79,105", "108,111,133"),
    ]
    .map(|(view, window, ink, pencil)| {
        let text = format!(
            "[Colors:View]\nBackgroundNormal={view}\nForegroundNormal={ink}\n\
             ForegroundInactive={pencil}\nForegroundNegative=218,68,83\n\
             [Colors:Window]\nBackgroundNormal={window}\nForegroundNormal={ink}"
        );
        parse_scheme(&parse_ini(&text)).unwrap().1
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const DARK: &str = "\
[Colors:Selection]
BackgroundNormal=61, 174, 233

[Colors:View]
BackgroundNormal=20,22,24
ForegroundNormal=252,252,252

[Colors:Window]
BackgroundNormal=32,35,38
ForegroundNormal=252,252,252

[General]
Name=Night
Name[de]=Nacht
";

    fn parse(text: &str) -> Option<(Option<String>, Theme)> {
        parse_scheme(&parse_ini(text))
    }

    #[test]
    fn wheel_scroll_lines_follow_kde_unless_overridden() {
        use crate::browse::settings::Scrolling;

        let defaults = Scrolling::default();
        let kde = |text| parse_wheel_scroll_lines(&parse_ini(text));
        let configured = kde("[General]\nWheelScrollLines=8\n[KDE]\nWheelScrollLines = 5");
        assert_eq!(defaults.lines_per_notch(configured), 5);
        assert_eq!(
            Scrolling {
                wheel_lines: Some(2),
                ..defaults
            }
            .lines_per_notch(configured),
            2
        );
        for text in [
            "[General]\nWheelScrollLines=8",
            "[KDE]\nWheelScrollLines=0",
            "[KDE]\nWheelScrollLines=bad",
        ] {
            assert_eq!(defaults.lines_per_notch(kde(text)), 3);
        }
    }

    #[test]
    fn parses_only_valid_general_accent_colors() {
        let accent = |text: &str| parse_accent(&parse_ini(text));
        assert_eq!(
            accent("[General]\nAccentColor=155, 107, 214"),
            Some(0x9b6bd6)
        );
        assert_eq!(accent(DARK), None);
        assert_eq!(accent("[Colors:Window]\nAccentColor=155,107,214"), None);
        for malformed in ["155,107", "155,107,214,255", "155,107,256", "#9b6bd6"] {
            assert_eq!(accent(&format!("[General]\nAccentColor={malformed}")), None);
        }
    }

    #[test]
    fn breeze_selection_preserves_readable_colors() {
        let blue = gpui::rgb(0x3daee9);
        let ink = gpui::rgb(0x232629);
        let white = gpui::rgb(0xffffff);
        assert_eq!(selection_text(blue, Some(white)), gpui::rgb(0));
        assert_eq!(selection_text(blue, Some(ink)), ink);
        assert_eq!(selection_text(ink, Some(white)), white);
    }

    #[test]
    fn parses_name_and_colors() {
        let (name, theme) = parse(DARK).unwrap();
        assert_eq!(name.as_deref(), Some("Night"), "unlocalized name");
        assert!(theme.dark);
        assert_eq!(theme.glass(false).0, Hsla::from(gpui::rgb(0x141618)));
        assert_eq!(theme.accent, Hsla::from(gpui::rgb(0x3daee9)));
    }

    #[test]
    fn dark_paper_sits_above_the_glass_with_readable_text() {
        let (_, theme) = parse(&DARK.replace(
            "ForegroundNormal=252,252,252\n\n[Colors:Window]",
            "ForegroundNormal=252,252,252\nForegroundInactive=110,110,110\n\n[Colors:Window]",
        ))
        .unwrap();
        let rgba = |c: Hsla| c.to_rgb();
        let (glass, paper) = (rgba(theme.glass(false).0), rgba(theme.window_bg));
        assert!(contrast(paper, glass) > 1.3, "paper lifts off the glass");
        assert!(contrast(rgba(theme.fg2), paper) >= 6.);
        assert!(theme.edge.a > 0.);
    }

    #[test]
    fn light_secondary_text_reaches_aa() {
        let paper = gpui::rgb(0xffffff);
        let breeze = gpui::rgb(0x707d8a);
        let fg = gpui::rgb(0x232629);
        assert!(contrast(breeze, paper) < 4.5);
        assert!(contrast(readable(breeze, &[paper], fg, 4.5), paper) >= 4.5);
    }

    #[test]
    fn view_falls_back_to_window_and_window_is_required() {
        let (name, theme) =
            parse("[Colors:Window]\nBackgroundNormal=239,240,241\nForegroundNormal=35,38,41")
                .unwrap();
        assert_eq!(name, None);
        assert!(!theme.dark);
        assert_eq!(theme.window_bg, Hsla::from(gpui::rgb(0xeff0f1)));
        assert!(parse("[Colors:View]\nBackgroundNormal=1,2,3").is_none());
        assert!(parse_color("1,2").is_none() && parse_color("300,0,0").is_none());
    }

    #[test]
    fn user_schemes_shadow_system_ones_and_sort_by_name() {
        let root = std::env::temp_dir().join(format!("lark-kde-{}", std::process::id()));
        let (user, system) = (root.join("user"), root.join("system"));
        fs::create_dir_all(&user).unwrap();
        fs::create_dir_all(&system).unwrap();
        fs::write(
            user.join("Night.colors"),
            DARK.replace("Name=Night", "Name=Mine"),
        )
        .unwrap();
        fs::write(system.join("Night.colors"), DARK).unwrap();
        fs::write(
            system.join("Aurora.colors"),
            DARK.replace("Name=Night", "Name=Zed"),
        )
        .unwrap();
        fs::write(system.join("Broken.colors"), "[General]\nName=Broken").unwrap();
        fs::write(system.join("notes.txt"), DARK).unwrap();

        let schemes = read_schemes([user, system, root.join("missing")].into_iter());
        let found: Vec<_> = schemes
            .iter()
            .map(|s| (s.id.as_str(), s.name.as_str()))
            .collect();
        assert_eq!(found, [("Night", "Mine"), ("Aurora", "Zed")]);
        fs::remove_dir_all(&root).unwrap();
    }
}
