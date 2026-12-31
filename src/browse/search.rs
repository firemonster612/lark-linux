//! Search criteria for a pane or a saved search. Only `scan` does I/O, and it
//! runs on a worker.
use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local, NaiveDate};
use globset::{GlobBuilder, GlobMatcher};
use serde::{Deserialize, Serialize};

use super::listing::{read_entry, Entry, Listing};
use super::settings::{Settings, Tag};

/// How much of each file a content search reads.
pub const CONTENT_KIB: u64 = 256;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Folder,
    #[default]
    Subfolders,
    Home,
}

impl Scope {
    pub const ALL: [Scope; 3] = [Scope::Folder, Scope::Subfolders, Scope::Home];

    pub fn label(self) -> &'static str {
        match self {
            Self::Folder => "This folder",
            Self::Subfolders => "Subfolders too",
            Self::Home => "All of Home",
        }
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Any,
    File,
    Folder,
    Image,
    Audio,
    Video,
    Text,
    Pdf,
}

impl Kind {
    pub const ALL: [Kind; 8] = [
        Kind::Any,
        Kind::File,
        Kind::Folder,
        Kind::Image,
        Kind::Audio,
        Kind::Video,
        Kind::Text,
        Kind::Pdf,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Any => "Any",
            Self::File => "Files",
            Self::Folder => "Folders",
            Self::Image => "Images",
            Self::Audio => "Audio",
            Self::Video => "Video",
            Self::Text => "Text",
            Self::Pdf => "PDF",
        }
    }

    fn matches(self, entry: &Entry) -> bool {
        if entry.is_dir {
            return matches!(self, Self::Any | Self::Folder);
        }
        let prefix = match self {
            Self::Any | Self::File => return true,
            Self::Folder => return false,
            Self::Image => "image/",
            Self::Audio => "audio/",
            Self::Video => "video/",
            Self::Text => "text/",
            Self::Pdf => "application/pdf",
        };
        mime_guess::from_path(&entry.path)
            .first_raw()
            .is_some_and(|mime| mime.starts_with(prefix))
    }
}

/// Sizes and dates stay as the user typed them, so the dialog and saved
/// searches show them unchanged. `validate` reports what doesn't parse.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Criteria {
    /// Text the filename contains, ignoring case.
    pub name: String,
    /// A filename glob such as `*.txt`, ignoring case.
    pub glob: String,
    pub scope: Scope,
    pub kind: Kind,
    /// Matches carry every one of these tags.
    pub tags: BTreeSet<Tag>,
    pub min_size: String,
    pub max_size: String,
    /// Modified on or after this YYYY-MM-DD date.
    pub since: String,
    /// Modified on or before this YYYY-MM-DD date.
    pub through: String,
    /// Text within the first `CONTENT_KIB` of a file, ignoring case.
    pub content: String,
}

/// A named search the sidebar runs from `dir`, or from Home for `Scope::Home`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedSearch {
    pub label: String,
    pub dir: PathBuf,
    pub criteria: Criteria,
}

struct Bounds {
    glob: Option<GlobMatcher>,
    min: Option<u64>,
    max: Option<u64>,
    since: Option<NaiveDate>,
    through: Option<NaiveDate>,
}

fn size(text: &str) -> Result<Option<u64>, &'static str> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let split = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    let (n, unit) = text.split_at(split);
    let factor: u64 = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "k" | "kb" => 1_000,
        "m" | "mb" => 1_000_000,
        "g" | "gb" => 1_000_000_000,
        "t" | "tb" => 1_000_000_000_000,
        "kib" => 1 << 10,
        "mib" => 1 << 20,
        "gib" => 1 << 30,
        "tib" => 1 << 40,
        _ => return Err("Enter sizes as bytes or with a unit such as KB, MiB or GB."),
    };
    n.parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(factor))
        .map(Some)
        .ok_or("Enter sizes as whole numbers, such as 10 MB.")
}

fn date(text: &str) -> Result<Option<NaiveDate>, &'static str> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .map(Some)
        .map_err(|_| "Enter dates as YYYY-MM-DD.")
}

impl Criteria {
    /// Filename-only search under Home.
    pub fn named(name: &str) -> Self {
        Criteria {
            name: name.to_owned(),
            ..Self::default()
        }
    }

    /// The folder a search started from `dir` reads.
    pub fn root(&self, dir: &Path, home: &Path) -> PathBuf {
        match self.scope {
            Scope::Home => home.to_owned(),
            Scope::Folder | Scope::Subfolders => dir.to_owned(),
        }
    }

    /// One line such as `“tax” · PDF · 1 MB or more`, without the scope.
    pub fn summary(&self) -> String {
        let range = |lo: &str, hi: &str, at_least: &str, up_to: &str| match (lo.trim(), hi.trim()) {
            ("", "") => None,
            (lo, "") => Some(format!("{at_least} {lo}")),
            ("", hi) => Some(format!("{up_to} {hi}")),
            (lo, hi) => Some(format!("{lo} to {hi}")),
        };
        let mut parts = Vec::new();
        if !self.name.trim().is_empty() {
            parts.push(format!("“{}”", self.name.trim()));
        }
        if !self.glob.trim().is_empty() {
            parts.push(self.glob.trim().to_owned());
        }
        if self.kind != Kind::Any {
            parts.push(self.kind.label().to_owned());
        }
        parts.extend(self.tags.iter().map(|tag| tag.name().to_owned()));
        parts.extend(range(&self.min_size, &self.max_size, "at least", "up to"));
        parts.extend(
            range(&self.since, &self.through, "since", "through").map(|d| format!("modified {d}")),
        );
        if !self.content.is_empty() {
            parts.push(format!("containing “{}”", self.content));
        }
        parts.join(" · ")
    }

    /// Checks the typed sizes, dates and glob, and that something narrows
    /// the search.
    pub fn validate(&self) -> Result<(), &'static str> {
        self.bounds()?;
        let any_text = [
            &self.name,
            &self.glob,
            &self.min_size,
            &self.max_size,
            &self.since,
            &self.through,
            &self.content,
        ]
        .iter()
        .any(|s| !s.trim().is_empty());
        if !any_text && self.kind == Kind::Any && self.tags.is_empty() {
            return Err("Enter a name or choose at least one filter.");
        }
        Ok(())
    }

    fn bounds(&self) -> Result<Bounds, &'static str> {
        let min = size(&self.min_size)?;
        let max = size(&self.max_size)?;
        let since = date(&self.since)?;
        let through = date(&self.through)?;
        if min.zip(max).is_some_and(|(lo, hi)| lo > hi) {
            return Err("The minimum size is larger than the maximum.");
        }
        if since.zip(through).is_some_and(|(lo, hi)| lo > hi) {
            return Err("The start date is after the end date.");
        }
        let file_only = min.is_some() || max.is_some() || !self.content.is_empty();
        if self.kind == Kind::Folder && file_only {
            return Err("Size and contents apply only to files.");
        }
        if self.glob.len() > 1024 {
            return Err("Use a shorter filename pattern.");
        }
        let glob = match self.glob.trim() {
            "" => None,
            glob => Some(
                GlobBuilder::new(glob)
                    .case_insensitive(true)
                    .literal_separator(true)
                    .build()
                    .map_err(|_| "Check the pattern. Try *.txt or photo-??.jpg.")?
                    .compile_matcher(),
            ),
        };
        Ok(Bounds {
            glob,
            min,
            max,
            since,
            through,
        })
    }

    fn matches_tags(&self, path: &Path, settings: Option<&Settings>) -> bool {
        if self.tags.is_empty() {
            return true;
        }
        let present = settings
            .map(|s| s.stored_tags(path))
            .unwrap_or_default()
            .read(path);
        self.tags.is_subset(&present)
    }

    /// Lists matches under `root`. Blocking, so call it on a worker. Stops
    /// with an error as soon as `cancelled` returns true. Never follows
    /// symlinked folders, and skips hidden entries and their subtrees
    /// unless `hidden` is set.
    pub fn scan(
        &self,
        root: &Path,
        hidden: bool,
        settings: Option<&Settings>,
        cancelled: impl Fn() -> bool,
    ) -> Result<Listing, String> {
        let bounds = self.bounds()?;
        let name = self.name.to_lowercase();
        let needle = self.content.to_lowercase();
        let mut buf = Vec::new();
        let mut pending = vec![root.to_owned()];
        let mut entries = Vec::new();
        while let Some(dir) = pending.pop() {
            let children = match fs::read_dir(&dir) {
                Ok(it) => it,
                Err(e) if dir == root => return Err(e.to_string()),
                Err(_) => continue,
            };
            for item in children.flatten() {
                if cancelled() {
                    return Err("Search cancelled".into());
                }
                let filename = item.file_name();
                let label = filename.to_string_lossy();
                if !hidden && label.starts_with('.') {
                    continue;
                }
                let Ok(ty) = item.file_type() else { continue };
                let path = item.path();
                if self.scope != Scope::Folder && ty.is_dir() {
                    pending.push(path.clone());
                }
                if !label.to_lowercase().contains(&name)
                    || bounds.glob.as_ref().is_some_and(|g| !g.is_match(&filename))
                    || !self.matches_tags(&path, settings)
                {
                    continue;
                }
                let Some(entry) = read_entry(&path) else {
                    continue;
                };
                if !self.kind.matches(&entry) || !bounds.matches(&entry) {
                    continue;
                }
                if needle.is_empty() || (ty.is_file() && contains(&path, &needle, &mut buf)) {
                    entries.push(entry);
                }
            }
        }
        Ok(Listing {
            entries,
            free_bytes: None,
        })
    }
}

impl Bounds {
    fn matches(&self, entry: &Entry) -> bool {
        let sized = self.min.is_some() || self.max.is_some();
        if sized
            && (entry.is_dir
                || self.min.is_some_and(|n| entry.size < n)
                || self.max.is_some_and(|n| entry.size > n))
        {
            return false;
        }
        if self.since.is_none() && self.through.is_none() {
            return true;
        }
        entry.modified.is_some_and(|time| {
            let day = DateTime::<Local>::from(time).date_naive();
            self.since.is_none_or(|d| d <= day) && self.through.is_none_or(|d| day <= d)
        })
    }
}

/// Whether the first `CONTENT_KIB` of a text file contain `needle`, which is
/// lowercase. Files with a NUL byte count as binary and never match.
fn contains(path: &Path, needle: &str, buf: &mut Vec<u8>) -> bool {
    // The entry can become a link or FIFO between listing and opening.
    let Ok(file) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
    else {
        return false;
    };
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return false;
    }
    buf.clear();
    file.take(CONTENT_KIB * 1024).read_to_end(buf).is_ok()
        && !buf.contains(&0)
        && String::from_utf8_lossy(buf).to_lowercase().contains(needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("lark-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("sub/.hidden")).unwrap();
            fs::write(dir.join("Notes.txt"), "Groceries and errands").unwrap();
            fs::write(dir.join("big.bin"), vec![0u8; 4096]).unwrap();
            fs::write(dir.join("sub/report.md"), "quarterly REPORT").unwrap();
            fs::write(dir.join("sub/photo.png"), "not really").unwrap();
            fs::write(dir.join("sub/.hidden/note.txt"), "secret").unwrap();
            symlink(&dir, dir.join("sub/loop")).unwrap();
            Scratch(dir)
        }

        fn names(&self, criteria: &Criteria) -> Vec<String> {
            let listing = criteria.scan(&self.0, false, None, || false).unwrap();
            let mut names: Vec<_> = listing.entries.into_iter().map(|e| e.name).collect();
            names.sort();
            names
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn filters_combine_without_following_links_or_hidden_folders() {
        let s = Scratch::new("search-filters");
        assert_eq!(s.names(&Criteria::named("note")), ["Notes.txt"]);
        let glob = Criteria {
            glob: "*.MD".into(),
            ..Default::default()
        };
        assert_eq!(s.names(&glob), ["report.md"]);
        let folder_only = Criteria {
            scope: Scope::Folder,
            ..glob
        };
        assert!(s.names(&folder_only).is_empty());
        let images = Criteria {
            kind: Kind::Image,
            ..Default::default()
        };
        assert_eq!(s.names(&images), ["photo.png"]);
        let folders = Criteria {
            kind: Kind::Folder,
            ..Default::default()
        };
        // The link is listed as a folder but never entered.
        assert_eq!(s.names(&folders), ["loop", "sub"]);
        let large = Criteria {
            min_size: "1 KiB".into(),
            ..Default::default()
        };
        assert_eq!(s.names(&large), ["big.bin"]);
        let with_hidden = Criteria::named("note")
            .scan(&s.0, true, None, || false)
            .unwrap();
        assert_eq!(with_hidden.entries.len(), 2);
    }

    #[test]
    fn content_matches_text_and_skips_binary() {
        let s = Scratch::new("search-content");
        let report = Criteria {
            content: "report".into(),
            ..Default::default()
        };
        assert_eq!(s.names(&report), ["report.md"]);
        let zeros = Criteria {
            content: "\0".into(),
            ..Default::default()
        };
        assert!(s.names(&zeros).is_empty());
    }

    #[test]
    fn dates_tags_and_cancel() {
        let s = Scratch::new("search-dates");
        let today = Local::now().date_naive().format("%Y-%m-%d").to_string();
        let recent = Criteria {
            since: today.clone(),
            glob: "*.txt".into(),
            ..Default::default()
        };
        assert_eq!(s.names(&recent), ["Notes.txt"]);
        let old = Criteria {
            through: "2000-01-01".into(),
            ..Default::default()
        };
        assert!(s.names(&old).is_empty());

        let path = s.0.join("sub/photo.png");
        let mut settings = Settings::default();
        settings.store_tags(
            path,
            BTreeSet::from([Tag::Work]),
            [(Tag::Work, true)].into(),
        );
        let any = Criteria {
            tags: BTreeSet::from([Tag::Work]),
            ..Default::default()
        };
        let found = any.scan(&s.0, false, Some(&settings), || false).unwrap();
        assert_eq!(found.entries.len(), 1);

        assert!(any.scan(&s.0, false, None, || true).is_err());
    }

    #[test]
    fn validate_explains_bad_input() {
        assert!(Criteria::default().validate().is_err());
        assert!(Criteria::named("x").validate().is_ok());
        let bad = |c: Criteria| c.validate().unwrap_err();
        bad(Criteria {
            min_size: "ten".into(),
            ..Default::default()
        });
        bad(Criteria {
            since: "12/01/2026".into(),
            ..Default::default()
        });
        bad(Criteria {
            min_size: "2 MB".into(),
            max_size: "1 MB".into(),
            ..Default::default()
        });
        bad(Criteria {
            glob: "[".into(),
            ..Default::default()
        });
        bad(Criteria {
            kind: Kind::Folder,
            content: "x".into(),
            ..Default::default()
        });
        let summary = Criteria {
            name: "tax".into(),
            kind: Kind::Pdf,
            min_size: "1 MB".into(),
            ..Default::default()
        }
        .summary();
        assert_eq!(summary, "“tax” · PDF · at least 1 MB");
        assert_eq!(size("10 mb"), Ok(Some(10_000_000)));
        assert_eq!(size("2KiB"), Ok(Some(2048)));
    }
}
