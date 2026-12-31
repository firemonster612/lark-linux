//! KDE KFileMetaData's UserMetaData joins UTF-8 tag names with commas and
//! skips empty fields on read. There is no escaping: a backslash is literal,
//! and a comma can't be part of a name. The tags:/ KIO worker queries Baloo's
//! index by tag, so its listings can lag behind user.xdg.tags on disk.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

use lark::TAG_ATTRIBUTE;
use serde::{Deserialize, Serialize};
use xattr::FileExt;

/// The six tags, in sidebar order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tag {
    Urgent,
    Print,
    Ideas,
    Portfolio,
    Work,
    Personal,
}

impl Tag {
    pub const ALL: [Tag; 6] = [
        Tag::Urgent,
        Tag::Print,
        Tag::Ideas,
        Tag::Portfolio,
        Tag::Work,
        Tag::Personal,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Tag::Urgent => "Urgent",
            Tag::Print => "Print",
            Tag::Ideas => "Ideas",
            Tag::Portfolio => "Portfolio",
            Tag::Work => "Work",
            Tag::Personal => "Personal",
        }
    }

    /// 0xRRGGBB, for `gpui::rgb`.
    pub fn color(self) -> u32 {
        match self {
            Tag::Urgent => 0xe5484d,
            Tag::Print => 0xf59e0b,
            Tag::Ideas => 0xe2c03a,
            Tag::Portfolio => 0x30a46c,
            Tag::Work => 0x2f7fd8,
            Tag::Personal => 0x8e4ec6,
        }
    }
}

#[derive(Default)]
pub struct Migration {
    pub fallback: bool,
    pub error: Option<String>,
}

fn parse(value: &[u8]) -> Vec<&[u8]> {
    value
        .split(|&byte| byte == b',')
        .filter(|tag| !tag.is_empty())
        .collect()
}

fn format(tags: &[&[u8]]) -> Vec<u8> {
    tags.join(&b',')
}

fn colors(tags: &[&[u8]]) -> BTreeSet<Tag> {
    Tag::ALL
        .into_iter()
        .filter(|tag| tags.contains(&tag.name().as_bytes()))
        .collect()
}

fn raw(path: &Path) -> io::Result<Vec<u8>> {
    xattr::get_deref(path, TAG_ATTRIBUTE).map(Option::unwrap_or_default)
}

pub fn read(path: &Path) -> io::Result<BTreeSet<Tag>> {
    raw(path).map(|value| colors(&parse(&value)))
}

pub fn can_fallback(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(libc::EOPNOTSUPP | libc::ENOSYS | libc::EPERM | libc::EACCES | libc::EROFS)
    )
}

pub type Identity = (u64, u64);
type Value = Option<Vec<u8>>;

fn identity(metadata: Metadata) -> Identity {
    (metadata.dev(), metadata.ino())
}

fn open(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
}

struct TagFile {
    file: File,
    identity: Identity,
    value: Value,
}

impl TagFile {
    fn open(path: &Path, expected: Option<Identity>) -> io::Result<Self> {
        let file = open(path)?;
        let identity = identity(file.metadata()?);
        if expected.is_some_and(|expected| identity != expected) {
            return Err(io::Error::other("The file changed since it was shown"));
        }
        let value = file.get_xattr(TAG_ATTRIBUTE)?;
        Ok(Self {
            file,
            identity,
            value,
        })
    }

    fn colors(&self) -> BTreeSet<Tag> {
        colors(&parse(self.value.as_deref().unwrap_or_default()))
    }

    fn update(&self, changes: impl IntoIterator<Item = (Tag, bool)>) -> io::Result<BTreeSet<Tag>> {
        let mut names = parse(self.value.as_deref().unwrap_or_default());
        let before = colors(&names);
        for (tag, add) in changes {
            let name = tag.name().as_bytes();
            if add {
                if !names.contains(&name) {
                    names.push(name);
                }
            } else {
                names.retain(|&other| other != name);
            }
        }
        let after = colors(&names);
        if before == after {
            return Ok(after);
        }
        if names.is_empty() {
            match self.file.remove_xattr(TAG_ATTRIBUTE) {
                Err(error) if error.raw_os_error() == Some(libc::ENODATA) => {}
                result => result?,
            }
        } else {
            self.file.set_xattr(TAG_ATTRIBUTE, &format(&names))?;
        }
        Ok(after)
    }
}

// Serialize Lark's read-modify-write cycles, including startup migration.
static EDIT: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Override {
    Observed {
        add: bool,
        value: Value,
        /// The file a removal was made on. Additions follow the path; a
        /// removal never applies to a file that replaced it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<Identity>,
    },
    Unobserved(bool),
}

impl Override {
    fn observed(add: bool, value: &Value, file: Identity) -> Self {
        Self::Observed {
            add,
            value: value.clone(),
            file: (!add).then_some(file),
        }
    }

    /// The tag is still as it was when this edit was made.
    fn current(&self, tag: Tag, present: bool) -> bool {
        self.add()
            || matches!(self, Self::Observed { value, .. }
                if parse(value.as_deref().unwrap_or_default()).contains(&tag.name().as_bytes()) == present)
    }

    fn applies(&self, tag: Tag, present: bool, identity: Identity) -> bool {
        self.current(tag, present)
            && (self.add()
                || matches!(self, Self::Observed { file: Some(file), .. } if *file == identity))
    }

    pub fn add(&self) -> bool {
        match self {
            Self::Observed { add, .. } | Self::Unobserved(add) => *add,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Overrides {
    edits: BTreeMap<Tag, Override>,
}

impl Overrides {
    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }

    pub fn get(&self, tag: &Tag) -> Option<&Override> {
        self.edits.get(tag)
    }

    /// The edits to write to the open file. A removal made on a file that
    /// has since been replaced can never apply, so it is dropped and the
    /// tag stays; other edits that don't apply yet stay pending.
    fn replay(&mut self, present: &BTreeSet<Tag>, identity: Identity) -> Vec<(Tag, bool)> {
        self.edits.retain(|_, edit| {
            !matches!(edit, Override::Observed { file: Some(file), .. } if *file != identity)
        });
        self.edits
            .iter()
            .filter(|&(&tag, edit)| edit.applies(tag, present.contains(&tag), identity))
            .map(|(&tag, edit)| (tag, edit.add()))
            .collect()
    }

    fn confirm(&mut self, present: &BTreeSet<Tag>) -> bool {
        let before = self.edits.len();
        self.edits
            .retain(|tag, edit| edit.add() != present.contains(tag));
        self.edits.len() != before
    }
}

/// Builds pending edits for tests, such as `[(Tag::Work, true)].into()`.
#[cfg(test)]
impl<const N: usize> From<[(Tag, bool); N]> for Overrides {
    fn from(tags: [(Tag, bool); N]) -> Self {
        let edit = |add| Override::Observed {
            add,
            value: None,
            file: None,
        };
        Self {
            edits: tags.map(|(tag, add)| (tag, edit(add))).into(),
        }
    }
}

pub type TagIndex = BTreeMap<PathBuf, BTreeSet<Tag>>;
pub type TagFallback = BTreeMap<PathBuf, Overrides>;

pub fn migrate_legacy(
    pending: &mut Option<BTreeSet<PathBuf>>,
    index: &mut TagIndex,
    fallback: &mut TagFallback,
) -> Option<Migration> {
    migrate_with(pending, index, fallback, TagFile::update)
}

fn migrate_with(
    pending: &mut Option<BTreeSet<PathBuf>>,
    index: &mut TagIndex,
    fallback: &mut TagFallback,
    write: impl Fn(&TagFile, Vec<(Tag, bool)>) -> io::Result<BTreeSet<Tag>>,
) -> Option<Migration> {
    let first = pending.is_none();
    let paths = pending.get_or_insert_with(|| index.keys().cloned().collect());
    if paths.is_empty() {
        return first.then(Migration::default);
    }
    let _edit = EDIT.lock().unwrap_or_else(|e| e.into_inner());
    let mut migration = Migration::default();
    paths.retain(|path| {
        let tags = index.entry(path.clone()).or_default();
        let mut changes = fallback.remove(path).unwrap_or_default();
        if changes.is_empty() {
            changes
                .edits
                .extend(tags.iter().map(|&tag| (tag, Override::Unobserved(true))));
        }
        let result = TagFile::open(path, None)
            .and_then(|file| write(&file, changes.replay(&file.colors(), file.identity)));
        let retry = match result {
            Ok(current) => {
                changes.confirm(&current);
                *tags = current;
                false
            }
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    && fs::symlink_metadata(path)
                        .is_err_and(|error| error.kind() == io::ErrorKind::NotFound) =>
            {
                tags.clear();
                return false;
            }
            Err(error) => {
                if can_fallback(&error) {
                    migration.fallback = true;
                } else {
                    migration.error.get_or_insert_with(|| {
                        format!("Couldn't migrate tags on {}. {error}", path.display())
                    });
                }
                // Linux uses the same errno for EOPNOTSUPP and ENOTSUP.
                error.raw_os_error() != Some(libc::EOPNOTSUPP)
            }
        };
        if !changes.is_empty() {
            fallback.insert(path.clone(), changes);
        }
        retry
    });
    index.retain(|_, tags| !tags.is_empty());
    Some(migration)
}

#[derive(Default)]
pub struct Stored {
    pub cached: BTreeSet<Tag>,
    pub fallback: Overrides,
    pub identity: Option<Identity>,
}

pub fn displayed_tag(
    tag: Tag,
    observed: Option<&BTreeSet<Tag>>,
    cached: Option<&BTreeSet<Tag>>,
    fallback: Option<&Overrides>,
) -> bool {
    let edit = fallback.and_then(|edits| edits.get(&tag));
    if let Some(tags) = observed {
        let present = tags.contains(&tag);
        return edit
            .filter(|edit| edit.current(tag, present))
            .map_or(present, Override::add);
    }
    edit.is_some_and(Override::add) || cached.is_some_and(|tags| tags.contains(&tag))
}

impl Stored {
    fn current(&self, observed: Option<&BTreeSet<Tag>>) -> BTreeSet<Tag> {
        Tag::ALL
            .into_iter()
            .filter(|&tag| displayed_tag(tag, observed, Some(&self.cached), Some(&self.fallback)))
            .collect()
    }

    pub fn read(&self, path: &Path) -> BTreeSet<Tag> {
        self.current(read(path).ok().as_ref())
    }
}

pub struct Change {
    pub path: PathBuf,
    pub tags: BTreeSet<Tag>,
    pub fallback: Overrides,
}

pub type Selection = BTreeMap<PathBuf, Stored>;

pub fn toggle(paths: Selection, tag: Tag) -> (Vec<Change>, Option<String>) {
    let _edit = EDIT.lock().unwrap_or_else(|e| e.into_inner());
    let selection: Vec<_> = paths
        .into_iter()
        .map(|(path, mut stored)| {
            let present = TagFile::open(&path, stored.identity).map(|file| {
                stored.identity = Some(file.identity);
                file.colors()
            });
            (path, stored, present)
        })
        .collect();
    let add = !selection
        .iter()
        .all(|(_, stored, present)| stored.current(present.as_ref().ok()).contains(&tag));
    let mut changed = Vec::new();
    let mut failure = None;
    for (path, mut stored, observed) in selection {
        let file = observed.and_then(|_| TagFile::open(&path, stored.identity));
        let (result, present) = match file {
            Ok(file) => {
                stored
                    .fallback
                    .edits
                    .insert(tag, Override::observed(add, &file.value, file.identity));
                let present = file.colors();
                let result = file.update(stored.fallback.replay(&present, file.identity));
                (result, Some(present))
            }
            Err(error) => {
                stored.fallback.edits.insert(tag, Override::Unobserved(add));
                if !add {
                    stored.cached.remove(&tag);
                }
                (Err(error), None)
            }
        };
        match result {
            Ok(tags) => {
                stored.fallback.confirm(&tags);
                changed.push(Change {
                    path,
                    tags,
                    fallback: stored.fallback,
                });
            }
            Err(error)
                if can_fallback(&error)
                    && fs::metadata(&path).is_ok_and(|meta| {
                        stored
                            .identity
                            .is_none_or(|expected| identity(meta) == expected)
                    }) =>
            {
                let tags = stored.current(present.as_ref());
                changed.push(Change {
                    path,
                    tags,
                    fallback: stored.fallback,
                });
            }
            Err(error) => {
                failure.get_or_insert_with(|| {
                    format!("Couldn't change tags on {}. {error}", path.display())
                });
            }
        }
    }
    (changed, failure)
}

/// Baloo returns line-separated paths. Treat them only as candidates, since
/// the index can be stale and a path containing a newline can span lines.
fn indexed(tag: Tag) -> impl Iterator<Item = PathBuf> {
    let data = Command::new("baloosearch6")
        .args(["--limit", "200000", "--sort", "none"])
        .arg(format!("tag=\"{}\"", tag.name()))
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|result| result.status.success())
        .map_or_else(Vec::new, |result| result.stdout);
    data.split(|&byte| byte == b'\n')
        .filter_map(|line| {
            let path = Path::new(std::ffi::OsStr::from_bytes(line));
            path.is_absolute().then(|| path.to_owned())
        })
        .collect::<Vec<_>>()
        .into_iter()
}

/// Merge the index with paths Lark has tagged and recheck the attribute.
pub fn find(tag: Tag, cached: Selection) -> impl Iterator<Item = PathBuf> {
    let candidates: BTreeSet<_> = cached.keys().cloned().chain(indexed(tag)).collect();
    candidates.into_iter().filter(move |path| {
        cached.get(path).map_or_else(
            || read(path).is_ok_and(|tags| tags.contains(&tag)),
            |stored| stored.read(path).contains(&tag),
        )
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub identity: Option<Identity>,
    pub colors: Option<BTreeSet<Tag>>,
}

pub fn confirm_observed(
    path: &Path,
    present: &BTreeSet<Tag>,
    index: &mut TagIndex,
    fallback: &mut TagFallback,
) -> bool {
    let Some(changes) = fallback.get_mut(path) else {
        return false;
    };
    if !changes.confirm(present) {
        return false;
    }
    let visible: BTreeSet<_> = Tag::ALL
        .into_iter()
        .filter(|&tag| displayed_tag(tag, Some(present), None, Some(changes)))
        .collect();
    if visible.is_empty() {
        index.remove(path);
    } else {
        index.insert(path.to_owned(), visible);
    }
    if changes.is_empty() {
        fallback.remove(path);
    }
    true
}

pub type Observations = Vec<(PathBuf, Seen)>;

/// Files one thread reads tags from before another is worth starting.
const OBSERVE_CHUNK: usize = 512;

/// Blocking: three system calls per file, spread over a few threads in large
/// folders, since the listing waits for them.
pub fn observe(listing: &super::listing::Listing) -> Observations {
    let entries = &listing.entries;
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let chunk = entries.len().div_ceil(threads).max(OBSERVE_CHUNK);
    if entries.len() <= chunk {
        return observe_entries(entries);
    }
    std::thread::scope(|scope| {
        let workers: Vec<_> = entries
            .chunks(chunk)
            .map(|part| scope.spawn(|| observe_entries(part)))
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().expect("reading tags doesn't panic"))
            .collect()
    })
}

fn observe_entries(entries: &[super::listing::Entry]) -> Observations {
    entries
        .iter()
        .map(|entry| {
            let identity_at = || fs::metadata(&entry.path).ok().map(identity);
            let observed = identity_at();
            let colors = read(&entry.path).ok().filter(|_| observed == identity_at());
            (
                entry.path.clone(),
                Seen {
                    identity: observed,
                    colors,
                },
            )
        })
        .collect()
}

#[cfg(test)]
mod properties;
#[cfg(test)]
mod tests;
