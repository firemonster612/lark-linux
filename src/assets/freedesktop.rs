//! Icon lookup in the user's freedesktop icon theme: the KDE or GTK theme
//! setting, its inherited themes, then hicolor, with directories matched by
//! size as the Icon Theme Specification describes. A theme's directories are
//! listed once, when a lookup first reaches it, so look up icons off the GPUI
//! thread until `list_all` has run.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

use crate::browse::places::data_dirs;

type Ini = HashMap<String, HashMap<String, String>>;

/// The themes to search, most specific first.
pub struct IconThemes(Vec<Theme>);

/// Themes hold tens of thousands of files, so the index keeps each name once
/// and builds paths when asked.
struct Theme {
    /// The theme's folder in each base directory.
    roots: Vec<PathBuf>,
    dirs: Vec<Dir>,
    /// Icon name to its files, in the order of `dirs`, listed on first use.
    files: OnceLock<HashMap<Box<str>, Vec<IconFile>>>,
}

/// One size directory of a theme, merged across the base directories.
struct Dir {
    name: String,
    scale: u32,
    min: u32,
    max: u32,
}

#[derive(Clone, Copy)]
struct IconFile {
    /// Indices in the theme's `dirs` and `roots`.
    dir: u16,
    root: u8,
    svg: bool,
}

impl Theme {
    /// Blocking on first use: lists every directory of the theme.
    fn files(&self) -> &HashMap<Box<str>, Vec<IconFile>> {
        self.files.get_or_init(|| self.list())
    }

    fn list(&self) -> HashMap<Box<str>, Vec<IconFile>> {
        let mut files: HashMap<Box<str>, Vec<IconFile>> = HashMap::new();
        for (dir, sub) in (0..).zip(&self.dirs) {
            for (root, path) in (0..).zip(&self.roots) {
                let Ok(entries) = std::fs::read_dir(path.join(&sub.name)) else {
                    continue;
                };
                for file in entries.flatten().map(|e| e.file_name()) {
                    let Some((stem, ext)) = file.to_str().and_then(|f| f.rsplit_once('.')) else {
                        continue;
                    };
                    if stem.is_empty() || !matches!(ext, "png" | "svg") {
                        continue;
                    }
                    let icon = IconFile {
                        dir,
                        root,
                        svg: ext == "svg",
                    };
                    match files.get_mut(stem) {
                        // The first file of a name in a directory wins.
                        Some(icons) if icons.last().is_some_and(|i| i.dir == dir) => {}
                        Some(icons) => icons.push(icon),
                        None => {
                            files.insert(stem.into(), vec![icon]);
                        }
                    }
                }
            }
        }
        files
    }

    fn find(&self, name: &str, size: u32, svg_only: bool) -> Option<PathBuf> {
        let file = self
            .files()
            .get(name)?
            .iter()
            .filter(|f| f.svg || !svg_only)
            .min_by_key(|f| self.dirs[usize::from(f.dir)].distance(size))?;
        let ext = if file.svg { "svg" } else { "png" };
        Some(
            self.roots[usize::from(file.root)]
                .join(&self.dirs[usize::from(file.dir)].name)
                .join(format!("{name}.{ext}")),
        )
    }
}

impl IconThemes {
    /// The current desktop's theme as installed on this machine.
    pub fn system() -> Self {
        Self::load(&current_theme(), &base_dirs())
    }

    pub fn load(theme: &str, bases: &[PathBuf]) -> Self {
        let mut themes = Vec::new();
        let mut seen = HashSet::from(["hicolor".to_string()]);
        collect(theme, bases, &mut seen, &mut themes);
        if let Some((hicolor, _)) = load_theme("hicolor", bases) {
            themes.push(hicolor);
        }
        // Some third-party themes lack symbolic SVGs for window controls.
        // Fall back to the desktop's installed defaults after hicolor.
        if theme != "breeze" && theme != "Adwaita" {
            for fallback in ["Adwaita", "breeze"] {
                collect(fallback, bases, &mut seen, &mut themes);
            }
        }
        IconThemes(themes)
    }

    /// Lists the themes no lookup has needed yet, so later ones don't wait.
    pub fn list_all(&self) {
        for theme in &self.0 {
            theme.files();
        }
    }

    /// The best file for the first of `names` that a theme has, searching each
    /// theme for every name before falling back to the themes it inherits.
    pub fn find(&self, names: &[&str], size: u32, svg_only: bool) -> Option<PathBuf> {
        self.0.iter().find_map(|theme| {
            names
                .iter()
                .find_map(|name| theme.find(name, size, svg_only))
        })
    }
}

impl Dir {
    /// How far this directory's icons are from `size` pixels, 0 for a match,
    /// with scale-1 directories first among equals.
    fn distance(&self, size: u32) -> (u32, bool) {
        let (min, max) = (self.min * self.scale, self.max * self.scale);
        (
            min.saturating_sub(size) + size.saturating_sub(max),
            self.scale != 1,
        )
    }
}

fn collect(name: &str, bases: &[PathBuf], seen: &mut HashSet<String>, out: &mut Vec<Theme>) {
    if !seen.insert(name.to_string()) {
        return;
    }
    let Some((theme, parents)) = load_theme(name, bases) else {
        return;
    };
    out.push(theme);
    for parent in parents {
        collect(&parent, bases, seen, out);
    }
}

/// A theme's index and the themes it inherits.
fn load_theme(name: &str, bases: &[PathBuf]) -> Option<(Theme, Vec<String>)> {
    let index = bases
        .iter()
        .find_map(|b| std::fs::read_to_string(b.join(name).join("index.theme")).ok())?;
    let ini = parse_ini(&index);
    let head = ini.get("Icon Theme")?;
    let list = |key: &str| -> Vec<String> {
        head.get(key)
            .map(|v| {
                v.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut subdirs = list("Directories");
    subdirs.extend(list("ScaledDirectories"));
    subdirs.sort();
    subdirs.dedup();
    let dirs: Vec<Dir> = subdirs
        .into_iter()
        .filter_map(|sub| {
            let props = ini.get(&sub)?;
            let num = |key: &str| props.get(key).and_then(|v| v.parse::<u32>().ok());
            let size = num("Size")?;
            let (min, max) = match props.get("Type").map(String::as_str) {
                Some("Fixed") => (size, size),
                Some("Scalable") => (
                    num("MinSize").unwrap_or(size),
                    num("MaxSize").unwrap_or(size),
                ),
                _ => {
                    let t = num("Threshold").unwrap_or(2);
                    (size.saturating_sub(t), size + t)
                }
            };
            Some(Dir {
                scale: num("Scale").unwrap_or(1),
                min,
                max,
                name: sub,
            })
        })
        .collect();
    let theme = Theme {
        roots: bases.iter().map(|base| base.join(name)).collect(),
        dirs,
        files: OnceLock::new(),
    };
    Some((theme, list("Inherits")))
}

/// `$HOME/.icons`, then `icons` under the XDG data directories.
fn base_dirs() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = dirs::home_dir()
        .map(|h| h.join(".icons"))
        .into_iter()
        .collect();
    out.extend(data_dirs().into_iter().map(|d| d.join("icons")));
    out
}

/// The icon theme KDE or GTK is set to, else that desktop's default.
fn current_theme() -> String {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let config = dirs::config_dir().unwrap_or_default();
    let setting = |file: &str, section: &str, key: &str| {
        let text = std::fs::read_to_string(config.join(file)).ok()?;
        parse_ini(&text)
            .get(section)?
            .get(key)
            .filter(|v| !v.is_empty())
            .cloned()
    };
    if desktop.to_ascii_uppercase().contains("KDE") {
        return setting("kdeglobals", "Icons", "Theme").unwrap_or_else(|| "breeze".into());
    }
    gsettings_theme()
        .or_else(|| setting("gtk-4.0/settings.ini", "Settings", "gtk-icon-theme-name"))
        .or_else(|| setting("gtk-3.0/settings.ini", "Settings", "gtk-icon-theme-name"))
        .unwrap_or_else(|| "Adwaita".into())
}

fn gsettings_theme() -> Option<String> {
    let out = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "icon-theme"])
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let name = String::from_utf8(out.stdout).ok()?;
    let name = name.trim().trim_matches('\'');
    (!name.is_empty()).then(|| name.to_string())
}

fn parse_ini(text: &str) -> Ini {
    let mut ini = Ini::new();
    let mut section = String::new();
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.to_string();
        } else if let Some((key, value)) = line.split_once('=') {
            ini.entry(section.clone())
                .or_default()
                .insert(key.trim().to_string(), value.trim().to_string());
        }
    }
    ini
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_by_size_through_inheritance() {
        let base = std::env::temp_dir().join(format!("lark-icons-{}", std::process::id()));
        let write = |rel: &str, text: &str| {
            let path = base.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "child/index.theme",
            "[Icon Theme]\nInherits=parent\nDirectories=16,48\n[16]\nSize=16\nType=Fixed\n[48]\nSize=48\nType=Fixed\n",
        );
        write("child/16/folder.png", "");
        write("child/48/folder.png", "");
        write(
            "parent/index.theme",
            "[Icon Theme]\nDirectories=scalable\n[scalable]\nSize=16\nType=Scalable\nMinSize=8\nMaxSize=512\n",
        );
        write("parent/scalable/folder.svg", "");
        write("parent/scalable/edit-copy-symbolic.svg", "");
        write("hicolor/index.theme", "[Icon Theme]\nDirectories=\n");

        let themes = IconThemes::load("child", std::slice::from_ref(&base));
        let found = |names: &[&str], size, svg| {
            themes
                .find(names, size, svg)
                .map(|p| p.strip_prefix(&base).unwrap().to_path_buf())
        };
        assert_eq!(
            found(&["folder"], 40, false),
            Some("child/48/folder.png".into())
        );
        assert_eq!(
            found(&["folder"], 16, true),
            Some("parent/scalable/folder.svg".into())
        );
        assert_eq!(
            found(&["edit-copy-symbolic", "edit-copy"], 16, true),
            Some("parent/scalable/edit-copy-symbolic.svg".into())
        );
        assert_eq!(found(&["missing"], 16, false), None);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
