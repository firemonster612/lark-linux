//! XDG association files are read in priority order, before intersecting
//! the installed handlers. Never truncate a type's list before that step.
use super::*;
use freedesktop_desktop_entry::{self as xdg, DesktopEntry, GenericEntry};
use std::collections::HashSet;

#[derive(Clone, Debug)]
pub(in crate::ui::menu) struct Application {
    pub name: String,
    pub icon: String,
    pub default: bool,
    entry: PathBuf,
    words: Vec<String>,
    terminal: bool,
}

#[derive(Default)]
struct Associations {
    preferred: Vec<String>,
    added: Vec<String>,
    removed: HashSet<String>,
}

impl Associations {
    fn read(files: &[GenericEntry], mime: &str) -> Self {
        let mut result = Self::default();
        for file in files {
            let ids = |section| {
                file.group(section)
                    .and_then(|g| g.entry(mime))
                    .unwrap_or_default()
                    .split(';')
                    .filter_map(|s| s.trim().strip_suffix(".desktop"))
            };
            for id in ids("Default Applications") {
                if !result.removed.contains(id) {
                    result.preferred.push(id.to_owned());
                }
            }
            for id in ids("Added Associations") {
                if !result.removed.contains(id) {
                    result.added.push(id.to_owned());
                }
            }
            result
                .removed
                .extend(ids("Removed Associations").map(str::to_owned));
        }
        result
    }

    fn rank(&self, id: &str, declared: bool) -> Option<(u8, usize)> {
        if let Some(i) = self.preferred.iter().position(|v| v == id) {
            return Some((0, i));
        }
        if let Some(i) = self.added.iter().position(|v| v == id) {
            return Some((1, i));
        }
        (declared && !self.removed.contains(id)).then_some((2, 0))
    }
}

fn association_files(env: &Terminals) -> Vec<GenericEntry> {
    let desktops = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let mut names: Vec<_> = desktops
        .split(':')
        .filter(|s| !s.is_empty() && !s.contains('/'))
        .map(|s| format!("{}-mimeapps.list", s.to_lowercase()))
        .collect();
    names.push("mimeapps.list".into());
    env.config_dirs
        .iter()
        .cloned()
        .chain(env.data_dirs.iter().map(|d| d.join("applications")))
        .flat_map(|d| {
            names
                .iter()
                .filter_map(move |n| GenericEntry::from_path(d.join(n)).ok())
        })
        .collect()
}

/// Blocking: the applications that open every type in `types`.
pub(super) fn discover(types: &[&str]) -> Vec<Application> {
    let Some(first) = types.first() else {
        return Vec::new();
    };
    let env = Terminals::from_env();
    let files = association_files(&env);
    let mut associations: Vec<_> = types
        .iter()
        .map(|m| Associations::read(&files, m))
        .collect();
    let locales = xdg::get_languages_from_env();
    let entries = xdg::desktop_entries(&locales);
    let apps = matching(&entries, &locales, types, &associations, &env);
    if apps.first().is_some_and(|app| app.default) {
        return apps;
    }
    // Plasma may choose an implicit default even without a mimeapps.list.
    let implicit = Command::new("xdg-mime")
        .args(["query", "default", first])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned());
    match implicit
        .as_deref()
        .and_then(|id| id.strip_suffix(".desktop"))
    {
        Some(id) if !associations[0].removed.contains(id) => {
            associations[0].preferred.insert(0, id.into());
            matching(&entries, &locales, types, &associations, &env)
        }
        _ => apps,
    }
}

fn matching(
    entries: &[DesktopEntry],
    locales: &[String],
    types: &[&str],
    associations: &[Associations],
    env: &Terminals,
) -> Vec<Application> {
    // Okular and similar apps install a separate NoDisplay entry for
    // each format. Merge identical launchers before testing all types.
    let mut seen = HashSet::new();
    let mut handlers = std::collections::HashMap::new();
    for entry in entries {
        let id = entry.id();
        if !seen.insert(id) || entry.hidden() || entry.type_() != Some("Application") {
            continue;
        }
        let declared = entry.mime_type().unwrap_or_default();
        let ranks = types
            .iter()
            .zip(associations)
            .map(|(mime, prefs)| prefs.rank(id, declared.contains(mime)))
            .collect::<Vec<_>>();
        if ranks.iter().all(Option::is_none) {
            continue;
        }
        let (Some(name), Some(exec)) = (entry.name(locales), entry.exec()) else {
            continue;
        };
        let Some(words) = shlex::split(exec) else {
            continue;
        };
        if words.is_empty()
            || words[0].starts_with('%')
            || !env.programs_exist(&words)
            || entry.try_exec().is_some_and(|p| !env.executable(p))
        {
            continue;
        }
        let (app, best) = handlers
            .entry((name.clone(), exec, entry.terminal()))
            .or_insert_with(|| {
                (
                    Application {
                        name: name.into_owned(),
                        icon: entry.icon().unwrap_or_default().to_owned(),
                        default: false,
                        entry: entry.path.clone(),
                        words,
                        terminal: entry.terminal(),
                    },
                    vec![None; types.len()],
                )
            });
        for (i, rank) in ranks.into_iter().enumerate() {
            if let Some(rank) = rank.filter(|r| best[i].is_none_or(|old| *r < old)) {
                best[i] = Some(rank);
                if i == 0 {
                    app.default = rank.0 == 0;
                    app.entry = entry.path.clone();
                    app.icon = entry.icon().unwrap_or_default().to_owned();
                }
            }
        }
    }
    let mut matches: Vec<_> = handlers
        .into_values()
        .filter(|(_, ranks)| ranks.iter().all(Option::is_some))
        .collect();
    matches
        .sort_by_cached_key(|(app, ranks)| (ranks[0], app.name.to_lowercase(), app.entry.clone()));
    matches.into_iter().take(8).map(|(app, _)| app).collect()
}

impl Application {
    /// Lowercase codes run one process for each selected file.
    pub(in crate::ui::menu) fn takes_one_file(&self) -> bool {
        self.words.iter().any(|word| {
            word.split("%%")
                .any(|part| part.contains("%f") || part.contains("%u"))
        })
    }

    // Split Exec before expanding fields, so no filename is ever reparsed.
    fn commands(&self, paths: &[PathBuf]) -> io::Result<Vec<Vec<OsString>>> {
        let size = if self.takes_one_file() {
            1
        } else {
            paths.len().max(1)
        };
        paths
            .chunks(size)
            .map(|files| {
                let mut args = Vec::<OsString>::new();
                let mut supplied = false;
                for word in &self.words {
                    match word.as_str() {
                        "%f" | "%F" => {
                            supplied = true;
                            args.extend(files.iter().map(|p| p.as_os_str().to_owned()));
                        }
                        "%u" | "%U" => {
                            supplied = true;
                            for path in files {
                                let url = url::Url::from_file_path(path)
                                    .map_err(|_| io::Error::other("Expected an absolute path"))?;
                                args.push(url.as_str().into());
                            }
                        }
                        "%i" => {
                            if !self.icon.is_empty() {
                                args.extend(["--icon".into(), self.icon.clone().into()]);
                            }
                        }
                        _ => {
                            let mut arg = OsString::new();
                            let mut rest = word.as_str();
                            while let Some((literal, code)) = rest.split_once('%') {
                                arg.push(literal);
                                let mut chars = code.chars();
                                match chars.next() {
                                    Some('%') => arg.push("%"),
                                    Some('f') => {
                                        supplied = true;
                                        arg.push(&files[0]);
                                    }
                                    Some('u') => {
                                        supplied = true;
                                        let url =
                                            url::Url::from_file_path(&files[0]).map_err(|_| {
                                                io::Error::other("Expected an absolute path")
                                            })?;
                                        arg.push(url.as_str());
                                    }
                                    Some('c') => arg.push(&self.name),
                                    Some('k') => arg.push(&self.entry),
                                    None => arg.push("%"),
                                    _ => (),
                                }
                                rest = chars.as_str();
                            }
                            arg.push(rest);
                            if !arg.is_empty() || word.is_empty() {
                                args.push(arg);
                            }
                        }
                    }
                }
                if !supplied {
                    args.extend(files.iter().map(|p| p.as_os_str().to_owned()));
                }
                Ok(args)
            })
            .collect()
    }

    pub(in crate::ui::menu) fn launch(&self, paths: &[PathBuf]) -> io::Result<()> {
        for args in self.commands(paths)? {
            let program = args
                .first()
                .ok_or_else(|| io::Error::other("Empty Exec command"))?;
            let command = if self.terminal {
                let dir = paths
                    .first()
                    .and_then(|path| path.parent())
                    .unwrap_or(Path::new("/"));
                Terminals::from_env().launch_command(dir, Some(&args))?
            } else {
                let mut command = Command::new(program);
                command.args(&args[1..]);
                command
            };
            spawn_reaped(command)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn app(exec: &str) -> Application {
        Application {
            name: "Viewer App".into(),
            icon: "photo".into(),
            default: false,
            entry: "/apps/view.desktop".into(),
            words: shlex::split(exec).unwrap(),
            terminal: false,
        }
    }

    #[test]
    fn exec_single_and_list_fields_quote_paths_and_escape_urls() {
        let paths = [PathBuf::from("/a b#1"), PathBuf::from("/$(echo) 'c'")];
        for field in ["%f", "%F", "%u", "%U"] {
            let app = app(&format!(r#""/a viewer" "--mode=two words" {field}"#));
            let commands = app.commands(&paths).unwrap();
            let single = matches!(field, "%f" | "%u");
            assert_eq!(commands.len(), if single { 2 } else { 1 });
            assert_eq!(app.takes_one_file(), single);
            assert_eq!(commands[0][0], "/a viewer");
            assert_eq!(commands[0][1], "--mode=two words");
            let args: Vec<_> = commands.iter().flat_map(|c| &c[2..]).collect();
            assert_eq!(args.len(), 2);
            if field.eq_ignore_ascii_case("%u") {
                assert_eq!(args[0], "file:///a%20b%231");
                assert_eq!(args[1], "file:///$(echo)%20'c'");
            } else {
                assert_eq!(args[0], paths[0].as_os_str());
                assert_eq!(args[1], paths[1].as_os_str());
            }
        }
    }

    #[test]
    fn exec_embedded_file_and_url_keep_each_expansion_in_one_argument() {
        let paths = [PathBuf::from("/a b"), PathBuf::from("/c")];
        let commands = app("view VPN=%f url=%u literal=%%f")
            .commands(&paths)
            .unwrap();
        assert_eq!(
            commands,
            [
                ["view", "VPN=/a b", "url=file:///a%20b", "literal=%f"].map(OsString::from),
                ["view", "VPN=/c", "url=file:///c", "literal=%f"].map(OsString::from)
            ]
        );
    }

    #[test]
    fn exec_only_escaped_percent_keeps_the_file_argument() {
        let commands = app("view literal=%%f").commands(&["/a".into()]).unwrap();
        assert_eq!(
            commands[0],
            ["view", "literal=%f", "/a"].map(OsString::from)
        );
    }

    #[test]
    fn exec_metadata_literal_percent_and_deprecated_codes() {
        let commands = app("view %d %D %m %n %N %v %i %c %k 90%% %F")
            .commands(&["/a".into()])
            .unwrap();
        assert_eq!(
            commands[0],
            [
                "view",
                "--icon",
                "photo",
                "Viewer App",
                "/apps/view.desktop",
                "90%",
                "/a"
            ]
            .map(OsString::from)
        );
    }

    fn handler(id: &str, name: &str, types: &str) -> DesktopEntry {
        let text = format!(
            "[Desktop Entry]\nType=Application\nName={name}\nNoDisplay=true\n\
             Exec=/bin/true %U\nMimeType={types};"
        );
        DesktopEntry::from_str(format!("{id}.desktop"), &text, None::<&[String]>).unwrap()
    }

    #[test]
    fn one_application_with_a_desktop_file_per_format() {
        let types = ["image/png", "text/plain"];
        let entries = types.map(|mime| handler(&mime.replace('/', "-"), "Viewer", mime));
        let prefs = types.map(|_| Associations::default());
        let apps = matching(&entries, &[], &types, &prefs, &Terminals::from_env());
        assert_eq!(apps.len(), 1);
    }

    #[test]
    fn associations_precede_declarations_and_intersect_before_the_limit() {
        let prefs = GenericEntry::from_str(
            "mimeapps.list",
            "[Default Applications]\nimage/png=b.desktop;\n\
             [Added Associations]\nimage/png=c.desktop;a.desktop;\n\
             [Removed Associations]\nimage/png=z.desktop;",
        )
        .unwrap();
        let types = ["image/png", "text/plain"];
        let prefs = types.map(|m| Associations::read(std::slice::from_ref(&prefs), m));
        let entries: Vec<_> = ('a'..='z')
            .map(|c| {
                let mime = if matches!(c, 'a' | 'b' | 'c' | 'y' | 'z') {
                    "image/png;text/plain"
                } else {
                    "image/png"
                };
                let name = c.to_string();
                handler(&name, &name, mime)
            })
            .collect();
        let env = Terminals::from_env();
        let apps = matching(&entries, &[], &types[..1], &prefs[..1], &env);
        assert_eq!(apps.len(), 8);
        let apps = matching(&entries, &[], &types, &prefs, &env);
        assert_eq!(
            apps.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(),
            ["b", "c", "a", "y"]
        );
        assert!(apps[0].default);
    }
}
