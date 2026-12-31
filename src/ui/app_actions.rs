//! Extensions: compatible KDE service menus and Lark actions. Only a click
//! starts a command, and each file placeholder becomes its own argument, never
//! a shell expression. Settings can hide each action by id.
//!
//! A Lark action is one file in `$XDG_DATA_HOME/lark/actions/` (or
//! `lark/actions/` under a dir of `$XDG_DATA_DIRS`) named `*.action`:
//!
//! ```text
//! [Lark Action]
//! Name=Optimize PNG
//! Exec=oxipng -o 4 %F
//! MimeType=image/png;
//! ```
//!
//! `Exec` splits like a shell word list but runs no shell. It takes exactly
//! one of `%f` (one file), `%F` (files), `%u` (one URL) or `%U` (URLs) as a
//! whole word. `MimeType` is optional and accepts `image/*` and `all/all`.
//! `Icon` is optional and names a theme icon, shown when the theme has a
//! one-color version of it. A file someone else could change is skipped.

use super::browser::Browser;
use gpui::{Context, SharedString, Window};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    rc::Rc,
};

#[derive(Default)]
pub(super) struct State {
    request: Rc<()>,
    actions: Vec<(Option<SharedString>, String, Action)>,
}

type Action = Rc<dyn Fn(&mut Browser, &mut Window, &mut Context<Browser>)>;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Source {
    Kde,
    Lark,
}

/// An installed action, as Settings lists it.
#[derive(Clone, Debug)]
pub(super) struct Extension {
    /// The settings key, such as "kde:filelight.desktop#view".
    pub id: String,
    pub label: String,
    pub source: Source,
    pub file: String,
}

impl Browser {
    pub(super) fn load_app_actions(&mut self, cx: &mut Context<Self>) {
        if !self.saved.settings.show_app_actions || self.in_trash() {
            return;
        }
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let current = Rc::downgrade(&self.app_actions_state.request);
        self.run(
            move || discover(&paths),
            move |this, actions, cx| {
                if current.upgrade().is_none() {
                    return;
                }
                for found in actions {
                    if !this.saved.settings.shows(&found.id, true) {
                        continue;
                    }
                    let run = launcher(found.args);
                    this.app_actions_state
                        .actions
                        .push((found.icon, found.label, run));
                }
                cx.notify();
            },
            cx,
        );
    }

    /// The loaded actions as (icon path, label, command).
    pub(super) fn app_actions(&self) -> Vec<(Option<SharedString>, String, Action)> {
        self.app_actions_state.actions.clone()
    }
}

fn launcher(args: Vec<OsString>) -> Action {
    Rc::new(move |b, _, cx| {
        let mut command = Command::new(&args[0]);
        command.args(&args[1..]);
        b.run(
            move || super::menu::spawn_reaped(command),
            |b, result, cx| {
                if let Err(e) = result {
                    b.show_notice(format!("Couldn’t start application. {e}"), true, cx);
                }
            },
            cx,
        );
    })
}

/// One action an extension file declares, before any selection.
#[derive(Debug)]
struct Spec {
    id: String,
    label: String,
    exec: String,
    /// The `Icon=` name, or empty.
    icon: String,
    /// `;` or `,` separated. Empty accepts every type.
    types: String,
    min: usize,
    max: usize,
}

impl Spec {
    fn accepts(&self, paths: &[PathBuf], mime: &HashSet<&str>) -> bool {
        (self.min..=self.max).contains(&paths.len())
            && (self.types.is_empty()
                || mime.iter().all(|ty| {
                    self.types.split([';', ',']).any(|m| {
                        m == *ty
                            || m == "all/all"
                            || (m == "all/allfiles" && *ty != "inode/directory")
                            || m.strip_suffix("/*")
                                .is_some_and(|p| ty.split('/').next() == Some(p))
                    })
                }))
    }
}

/// Every installed action Lark can run, in label order.
pub(super) fn installed() -> Vec<Extension> {
    let mut list: Vec<Extension> = catalog()
        .into_iter()
        .map(|(source, file, spec)| Extension {
            id: spec.id,
            label: spec.label,
            source,
            file,
        })
        .collect();
    list.sort_by(|a, b| a.label.cmp(&b.label));
    list
}

/// An action that matches the selection.
struct Found {
    id: String,
    label: String,
    icon: Option<SharedString>,
    args: Vec<OsString>,
}

/// Blocking: actions matching `paths`, with their icons read.
fn discover(paths: &[PathBuf]) -> Vec<Found> {
    let mime: HashSet<_> = paths
        .iter()
        .map(|p| {
            if p.is_dir() {
                "inode/directory"
            } else {
                mime_guess::from_path(p)
                    .first_raw()
                    .unwrap_or("application/octet-stream")
            }
        })
        .collect();
    let mut found: Vec<_> = catalog()
        .into_iter()
        .filter(|(_, _, spec)| spec.accepts(paths, &mime))
        .filter_map(|(_, _, spec)| {
            Some(Found {
                args: expand(&spec.exec, paths)?,
                icon: crate::assets::named_icon(&spec.icon),
                id: spec.id,
                label: spec.label,
            })
        })
        .collect();
    found.sort_by(|a, b| a.label.cmp(&b.label));
    found
}

/// Reads every extension file once per name, user files first.
fn catalog() -> Vec<(Source, String, Spec)> {
    let data = std::env::var_os("XDG_DATA_DIRS")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let dirs: Vec<PathBuf> = dirs::data_dir()
        .into_iter()
        .chain(std::env::split_paths(&data))
        .collect();
    let mut specs = Vec::new();
    for (source, sub, ext) in [
        (Source::Kde, "kio/servicemenus", "desktop"),
        (Source::Lark, "lark/actions", "action"),
    ] {
        let mut seen = HashSet::new();
        for dir in &dirs {
            let system = matches!(dir.to_str(), Some("/usr/share" | "/usr/local/share"));
            let Ok(entries) = fs::read_dir(dir.join(sub)) else {
                continue;
            };
            for file in entries.flatten() {
                let path = file.path();
                let name = file.file_name().to_string_lossy().into_owned();
                if path.extension().is_none_or(|x| x != ext)
                    || !seen.insert(name.clone())
                    || !trusted(&path, source, system)
                {
                    continue;
                }
                let Ok(text) = fs::read_to_string(&path) else {
                    continue;
                };
                let found = match source {
                    Source::Kde => service(&text, &name),
                    Source::Lark => lark_action(&text, &name).into_iter().collect(),
                };
                specs.extend(found.into_iter().map(|s| (source, name.clone(), s)));
            }
        }
    }
    specs
}

/// A small regular file that only its owner, the user or root, can change.
/// User KDE service menus also need the executable bit, as KDE asks.
fn trusted(path: &Path, source: Source, system: bool) -> bool {
    let Ok(meta) = path.symlink_metadata() else {
        return false;
    };
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    let mode = meta.permissions().mode();
    meta.is_file()
        && meta.len() <= 256 * 1024
        && mode & 0o022 == 0
        && (meta.uid() == uid || meta.uid() == 0)
        && (system || source == Source::Lark || mode & 0o100 != 0)
}

/// `[group] key=value` lines, as desktop entries use.
fn groups(text: &str) -> HashMap<&str, HashMap<&str, &str>> {
    let mut groups = HashMap::<&str, HashMap<&str, &str>>::new();
    let mut group = "";
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            group = name;
        } else if let Some((k, v)) = line.split_once('=') {
            groups.entry(group).or_default().insert(k.trim(), v.trim());
        }
    }
    groups
}

/// A command `expand` accepts for some selection.
fn valid_exec(exec: &str) -> bool {
    let probe = PathBuf::from("/");
    expand(exec, std::slice::from_ref(&probe)).is_some()
}

fn service(text: &str, file: &str) -> Vec<Spec> {
    let groups = groups(text);
    let Some(head) = groups.get("Desktop Entry") else {
        return vec![];
    };
    let get = |key| head.get(key).copied().unwrap_or("");
    let count = |key| get(key).parse::<usize>().ok();
    // Skip services needing KDE-specific authorization or unsupported conditions.
    if get("Type") != "Service"
        || get("Hidden") == "true"
        || get("NoDisplay") == "true"
        || head.keys().any(|k| {
            k.starts_with("X-KDE-")
                && !matches!(
                    *k,
                    "X-KDE-MaxNumberOfUrls"
                        | "X-KDE-MinNumberOfUrls"
                        | "X-KDE-NumberOfUrls"
                        | "X-KDE-ServiceTypes"
                        | "X-KDE-Submenu"
                        | "X-KDE-Priority"
                )
        })
    {
        return vec![];
    }
    let exact = count("X-KDE-NumberOfUrls");
    let min = exact.or(count("X-KDE-MinNumberOfUrls")).unwrap_or(1).max(1);
    let max = exact
        .or(count("X-KDE-MaxNumberOfUrls"))
        .unwrap_or(usize::MAX);
    let types = if get("MimeType").is_empty() {
        get("X-KDE-ServiceTypes")
    } else {
        get("MimeType")
    };
    if types.is_empty() {
        return vec![];
    }
    get("Actions")
        .split(';')
        .filter_map(|id| {
            let action = groups.get(format!("Desktop Action {id}").as_str())?;
            let label = action.get("Name")?.trim();
            let exec = action.get("Exec")?;
            if label.is_empty() || action.contains_key("X-KDE-AuthorizeAction") || !valid_exec(exec)
            {
                return None;
            }
            Some(Spec {
                id: format!("kde:{file}#{id}"),
                label: label.to_owned(),
                exec: (*exec).to_owned(),
                icon: action
                    .get("Icon")
                    .or(head.get("Icon"))
                    .unwrap_or(&"")
                    .trim()
                    .to_owned(),
                types: types.to_owned(),
                min,
                max,
            })
        })
        .collect()
}

fn lark_action(text: &str, file: &str) -> Option<Spec> {
    let groups = groups(text);
    let head = groups.get("Lark Action")?;
    let label = head.get("Name")?.trim();
    let exec = head.get("Exec")?;
    if label.is_empty() || !valid_exec(exec) {
        return None;
    }
    Some(Spec {
        id: format!("lark:{file}"),
        label: label.to_owned(),
        exec: (*exec).to_owned(),
        icon: head.get("Icon").copied().unwrap_or("").trim().to_owned(),
        types: head.get("MimeType").copied().unwrap_or("").to_owned(),
        min: 1,
        max: usize::MAX,
    })
}

fn expand(exec: &str, paths: &[PathBuf]) -> Option<Vec<OsString>> {
    let mut words = shlex::split(exec)?.into_iter();
    let program = words.next()?;
    if program.is_empty() || program.contains('%') {
        return None;
    }
    let mut args = vec![program.into()];
    let mut supplied = false;
    for word in words {
        match word.as_str() {
            "%f" | "%F" | "%u" | "%U" => {
                if supplied || (matches!(word.as_str(), "%f" | "%u") && paths.len() != 1) {
                    return None;
                }
                supplied = true;
                for path in paths {
                    if !path.is_absolute() {
                        return None;
                    }
                    args.push(if word.eq_ignore_ascii_case("%u") {
                        url::Url::from_file_path(path).ok()?.to_string().into()
                    } else {
                        path.as_os_str().to_owned()
                    });
                }
            }
            _ if word.contains('%') => return None,
            _ => args.push(word.into()),
        }
    }
    supplied.then_some(args)
}

#[cfg(test)]
mod tests {
    use super::*;
    const MENU: &str = "[Desktop Entry]\nType=Service\nMimeType=inode/directory;\nActions=view;\nX-KDE-MaxNumberOfUrls=1\n[Desktop Action view]\nName=Disk Usage\nExec=filelight %u";

    #[test]
    fn service_requires_matching_mime_and_count() {
        let dirs = HashSet::from(["inode/directory"]);
        let paths = [PathBuf::from("/a b#c")];
        let spec = &service(MENU, "filelight.desktop")[0];
        assert_eq!(spec.id, "kde:filelight.desktop#view");
        assert_eq!(spec.icon, "", "MENU names no icon");
        assert!(spec.accepts(&paths, &dirs));
        assert_eq!(expand(&spec.exec, &paths).unwrap()[1], "file:///a%20b%23c");
        assert!(!spec.accepts(&paths, &HashSet::from(["text/plain"])));
        assert!(!spec.accepts(&[paths[0].clone(), paths[0].clone()], &dirs));
    }

    #[test]
    fn reads_legacy_kde_font_service() {
        let font = MENU.replace(
            "MimeType=inode/directory;",
            "X-KDE-ServiceTypes=KonqPopupMenu/Plugin,application/x-font-ttf,font/ttf",
        );
        let specs = service(&font, "font.desktop");
        assert!(specs[0].accepts(&[PathBuf::from("/a.ttf")], &HashSet::from(["font/ttf"])));
    }

    #[test]
    fn skips_kde_services_lark_cannot_honor() {
        let auth = MENU.replace("Exec=", "X-KDE-AuthorizeAction=shell_access\nExec=");
        assert!(service(&auth, "a.desktop").is_empty());
        let shell = MENU.replace("filelight %u", "sh -c 'echo %u'");
        assert!(service(&shell, "a.desktop").is_empty());
    }

    #[test]
    fn lark_actions_take_files_without_a_shell() {
        let text = "[Lark Action]\nName=Optimize\nExec=oxipng -o 4 %F\nMimeType=image/*;\nIcon=image-x-generic";
        let spec = lark_action(text, "optimize.action").unwrap();
        assert_eq!(spec.id, "lark:optimize.action");
        assert_eq!(spec.icon, "image-x-generic");
        let pngs = [PathBuf::from("/a.png"), PathBuf::from("/b $(x).png")];
        assert!(spec.accepts(&pngs, &HashSet::from(["image/png"])));
        assert!(!spec.accepts(&pngs, &HashSet::from(["text/plain"])));
        assert_eq!(expand(&spec.exec, &pngs).unwrap()[4], "/b $(x).png");
        assert!(lark_action("[Lark Action]\nName=X\nExec=rm", "x.action").is_none());
        assert!(lark_action("[Desktop Entry]\nName=X\nExec=a %F", "x.action").is_none());
    }

    #[test]
    fn filenames_stay_separate_arguments() {
        let paths = [PathBuf::from("/a b; c"), PathBuf::from("/d")];
        assert_eq!(expand("app -- %F", &paths).unwrap()[2], "/a b; c");
        assert!(expand("app %f", &paths).is_none());
        assert!(expand("app prefix%F", &paths).is_none());
    }

    #[test]
    fn untrusted_files_are_skipped() {
        let dir = std::env::temp_dir().join(format!("lark-actions-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.action");
        fs::write(&file, "x").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(trusted(&file, Source::Lark, false));
        assert!(!trusted(&file, Source::Kde, false), "KDE wants +x");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o666)).unwrap();
        assert!(!trusted(&file, Source::Lark, false));
        fs::remove_file(&file).unwrap();
        fs::remove_dir(&dir).unwrap();
    }
}
