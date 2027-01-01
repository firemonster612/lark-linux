//! What the one field offers for its text, in groups: files in the folder,
//! folders to go to, a search of all of Home and commands. Pure, so it tests
//! without a window.

use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::browse::format;

/// Rows each group shows at most.
const FILES: usize = 4;
const FOLDERS: usize = 5;
const PATHS: usize = 8;
/// Commands shown when none match the text.
const COMMANDS: usize = 4;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Pick {
    /// Select this file in the tile.
    File(PathBuf),
    /// Open this folder in the tile.
    Folder(PathBuf),
    /// Search all of Home for this text.
    Everywhere(String),
    /// Run `COMMANDS[i]`.
    Command(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Row {
    pub title: String,
    /// The part of the title that matches the text.
    pub hit: Option<Range<usize>>,
    pub hint: String,
    pub pick: Pick,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Group {
    /// Empty over the search of Home, which says what it is.
    pub label: String,
    pub rows: Vec<Row>,
}

/// What the field draws from, gathered by the window.
pub(super) struct Sources<'a> {
    pub text: &'a str,
    /// The tile's folder as its title reads.
    pub here: String,
    pub current: &'a Path,
    /// Files the tile shows, already filtered by the text: name, path, size.
    pub files: Vec<(&'a str, &'a Path, String)>,
    /// Folders to go to, in order: favorites, drives and places, recent
    /// folders, then the tile's subfolders.
    pub folders: Vec<PathBuf>,
    /// Commands that apply now: index, name and shortcut.
    pub commands: Vec<(usize, &'static str, String)>,
    /// A folder's name as the window shows it.
    pub label: &'a dyn Fn(&Path) -> String,
}

/// Case-insensitive substring match. An empty query matches everything.
pub(super) fn matches(name: &str, query: &str) -> bool {
    name.to_lowercase().contains(&query.to_lowercase())
}

/// Where `name` matches a query that isn't empty.
fn hit(name: &str, query: &str) -> Option<Range<usize>> {
    let query = query.to_lowercase();
    let mut lower = String::new();
    // The character of `name` behind each byte of `lower`. Lowercase can be
    // longer or shorter.
    let mut behind = Vec::new();
    for (at, c) in name.char_indices() {
        lower.extend(c.to_lowercase());
        behind.resize(lower.len(), at..at + c.len_utf8());
    }
    let at = lower.find(&query).filter(|_| !query.is_empty())?;
    Some(behind[at].start..behind[at + query.len() - 1].end)
}

/// The groups for text that is not a path. Groups without rows are left out.
pub(super) fn groups(s: &Sources) -> Vec<Group> {
    let text = s.text.trim();
    let mut out = Vec::new();
    if !text.is_empty() {
        let rows = s.files.iter().take(FILES).map(|(name, path, size)| Row {
            title: name.to_string(),
            hit: hit(name, text),
            hint: size.clone(),
            pick: Pick::File(path.to_path_buf()),
        });
        push(&mut out, format!("In {}", s.here), rows.collect());
    }

    let mut seen: Vec<&Path> = vec![s.current];
    let mut folders = Vec::new();
    for path in &s.folders {
        if folders.len() == FOLDERS || seen.contains(&path.as_path()) {
            continue;
        }
        seen.push(path);
        let title = (s.label)(path);
        if matches(&title, text) {
            folders.push(folder_row(path, title, text, s.label));
        }
    }
    push(&mut out, "Go to".into(), folders);

    if !text.is_empty() {
        let row = Row {
            title: format!("Search all of Home for \"{text}\""),
            hit: None,
            hint: String::new(),
            pick: Pick::Everywhere(text.to_string()),
        };
        push(&mut out, String::new(), vec![row]);
    }

    // With no command named like the text, the first few still show what
    // the field can do.
    let mut commands: Vec<_> = s
        .commands
        .iter()
        .filter(|&(_, name, _)| matches(name, text))
        .collect();
    if commands.is_empty() {
        commands = s.commands.iter().take(COMMANDS).collect();
    }
    let rows = commands.into_iter().map(|(i, name, keys)| Row {
        title: (*name).into(),
        hit: hit(name, text),
        hint: keys.clone(),
        pick: Pick::Command(*i),
    });
    push(&mut out, "Commands".into(), rows.collect());
    out
}

/// A typed path split into the folder to list and the start of a child's
/// name, or `None` when the text is not a path. `~` is Home.
pub(super) fn path_query(text: &str, home: &Path) -> Option<(PathBuf, String)> {
    let full = if text.starts_with('/') {
        PathBuf::from(text)
    } else if text == "~" {
        home.to_path_buf()
    } else {
        home.join(text.strip_prefix("~/")?)
    };
    if text.ends_with('/') {
        return Some((full, String::new()));
    }
    let name = full.file_name()?.to_string_lossy().into_owned();
    Some((full.parent()?.to_path_buf(), name))
}

/// Folders inside `dir` whose names hold `partial`, those that start with
/// it first. Hidden folders show once `partial` starts with a dot. With no
/// partial name, `dir` itself comes first.
pub(super) fn path_groups(
    dir: &Path,
    partial: &str,
    children: &[PathBuf],
    label: &dyn Fn(&Path) -> String,
) -> Vec<Group> {
    let lower = partial.to_lowercase();
    let mut found: Vec<(bool, &PathBuf)> = children
        .iter()
        .filter_map(|path| {
            let name = path.file_name()?.to_string_lossy().to_lowercase();
            let shown = !name.starts_with('.') || lower.starts_with('.');
            (shown && name.contains(&lower)).then_some((!name.starts_with(&lower), path))
        })
        .collect();
    found.sort_by_key(|&(later, path)| (later, path.file_name().map(|n| n.to_ascii_lowercase())));
    let mut rows: Vec<Row> = Vec::new();
    if partial.is_empty() {
        rows.push(folder_row(dir, label(dir), "", label));
    }
    rows.extend(
        found
            .into_iter()
            .take(PATHS)
            .map(|(_, path)| folder_row(path, format::file_name(path), partial, label)),
    );
    let mut out = Vec::new();
    push(&mut out, "Go to".into(), rows);
    out
}

fn folder_row(path: &Path, title: String, query: &str, label: &dyn Fn(&Path) -> String) -> Row {
    let hint = match path.parent() {
        Some(parent) if Some(path) != dirs::home_dir().as_deref() => {
            format!("in {}", label(parent))
        }
        _ => String::new(),
    };
    Row {
        hit: hit(&title, query),
        title,
        hint,
        pick: Pick::Folder(path.to_path_buf()),
    }
}

fn push(out: &mut Vec<Group>, label: String, rows: Vec<Row>) {
    if !rows.is_empty() {
        out.push(Group { label, rows });
    }
}

/// The row at flat position `ix`, counting down through the groups.
pub(super) fn row(groups: &[Group], ix: usize) -> Option<&Row> {
    groups.iter().flat_map(|g| &g.rows).nth(ix)
}

pub(super) fn count(groups: &[Group]) -> usize {
    groups.iter().map(|g| g.rows.len()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn label(path: &Path) -> String {
        format::file_name(path)
    }

    fn sources<'a>(text: &'a str, files: Vec<(&'a str, &'a Path, String)>) -> Sources<'a> {
        Sources {
            text,
            here: "Atelier".into(),
            current: Path::new("/h/Pictures/Atelier"),
            files,
            folders: [
                "/h",
                "/h/Documents",
                "/h/Pictures/Atelier",
                "/h/Documents",
                "/h/Harbor",
                "/h/Pictures/Atelier/Charts",
            ]
            .map(PathBuf::from)
            .into(),
            commands: vec![
                (0, "New folder", "Ctrl+Shift+N".into()),
                (1, "Show hidden files", "Ctrl+H".into()),
            ],
            label: &label,
        }
    }

    fn titles(groups: &[Group]) -> Vec<(String, Vec<String>)> {
        groups
            .iter()
            .map(|g| {
                (
                    g.label.clone(),
                    g.rows.iter().map(|r| r.title.clone()).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn matching_ignores_case() {
        assert!(matches("Harbor-Study.PNG", "har"));
        assert!(matches("harbor", "HARB"));
        assert!(matches("anything", ""));
        assert!(!matches("Documents", "har"));
    }

    #[test]
    fn a_hit_is_the_matching_part_of_the_name_as_written() {
        let part = |name: &'static str, query| hit(name, query).map(|at| &name[at]);
        assert_eq!(part("Harbor-Study.PNG", "study.p"), Some("Study.P"));
        assert_eq!(part("Año Nuevo", "ño n"), Some("ño N"));
        // Lowercase İ is two characters, three bytes long.
        assert_eq!(part("İstanbul", "stan"), Some("stan"));
        assert_eq!(part("notes", ""), None);
        assert_eq!(part("notes", "x"), None);
    }

    #[test]
    fn groups_come_in_order_and_skip_empty_ones() {
        let (a, b) = (Path::new("/x/harbor-1.png"), Path::new("/x/harbor-2.png"));
        let files = vec![
            ("harbor-1.png", a, "2 MB".into()),
            ("harbor-2.png", b, "3 MB".into()),
        ];
        let groups = groups(&sources("har", files));
        assert_eq!(
            titles(&groups),
            [
                (
                    "In Atelier".into(),
                    vec!["harbor-1.png".into(), "harbor-2.png".into()]
                ),
                ("Go to".into(), vec!["Harbor".into(), "Charts".into()]),
                (String::new(), vec!["Search all of Home for \"har\"".into()]),
                (
                    "Commands".into(),
                    vec!["New folder".into(), "Show hidden files".into()]
                ),
            ]
        );
        assert_eq!(groups[0].rows[1].hint, "3 MB");
        assert_eq!(groups[1].rows[0].hint, "in h");
        assert_eq!(groups[2].rows[0].pick, Pick::Everywhere("har".into()));
        assert_eq!(count(&groups), 7);
        assert_eq!(
            row(&groups, 2).map(|r| &r.pick),
            Some(&Pick::Folder("/h/Harbor".into()))
        );
        assert_eq!(row(&groups, 7), None);
    }

    #[test]
    fn folders_skip_the_current_one_and_repeats() {
        let groups = groups(&sources("", vec![]));
        let folders = &groups[0];
        assert_eq!(folders.label, "Go to");
        let names: Vec<&str> = folders.rows.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(names, ["h", "Documents", "Harbor", "Charts"]);
    }

    #[test]
    fn empty_text_offers_folders_and_every_command_but_no_search() {
        let groups = groups(&sources("  ", vec![]));
        let labels: Vec<&str> = groups.iter().map(|g| g.label.as_str()).collect();
        assert_eq!(labels, ["Go to", "Commands"]);
        assert_eq!(groups[1].rows.len(), 2);
    }

    #[test]
    fn commands_match_by_name_with_their_shortcut() {
        let groups = groups(&sources("HIDDEN", vec![]));
        let commands = groups.last().unwrap();
        assert_eq!(commands.label, "Commands");
        assert_eq!(commands.rows.len(), 1);
        assert_eq!(commands.rows[0].hint, "Ctrl+H");
        assert_eq!(commands.rows[0].pick, Pick::Command(1));
    }

    #[test]
    fn paths_start_with_a_slash_or_a_tilde() {
        let home = Path::new("/home/u");
        let q = |text| path_query(text, home);
        assert_eq!(q("~/Doc"), Some(("/home/u".into(), "Doc".into())));
        assert_eq!(
            q("~/Documents/"),
            Some(("/home/u/Documents".into(), String::new()))
        );
        assert_eq!(q("/usr/sh"), Some(("/usr".into(), "sh".into())));
        assert_eq!(q("/"), Some(("/".into(), String::new())));
        assert_eq!(q("~"), Some(("/home".into(), "u".into())));
        assert_eq!(q("~bob"), None);
        assert_eq!(q("Doc"), None);
        assert_eq!(q("a/b"), None);
    }

    #[test]
    fn path_rows_put_prefix_matches_first_and_hide_dot_folders() {
        let children = [
            "/h/Desktop",
            "/h/.docker",
            "/h/Documents",
            "/h/Old docs",
            "/h/Music",
        ]
        .map(PathBuf::from);
        let names = |groups: Vec<Group>| -> Vec<String> {
            groups
                .into_iter()
                .flat_map(|g| g.rows)
                .map(|r| r.title)
                .collect()
        };
        let found = names(path_groups(Path::new("/h"), "doc", &children, &label));
        assert_eq!(found, ["Documents", "Old docs"]);
        let dotted = names(path_groups(Path::new("/h"), ".do", &children, &label));
        assert_eq!(dotted, [".docker"]);
        let listing = names(path_groups(Path::new("/h"), "", &children, &label));
        assert_eq!(listing, ["h", "Desktop", "Documents", "Music", "Old docs"]);
        assert!(path_groups(Path::new("/h"), "zzz", &children, &label).is_empty());
    }
}
