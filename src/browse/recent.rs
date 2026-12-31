//! Recent files from `~/.local/share/recently-used.xbel`, the list Plasma
//! and GTK apps keep. The Recent place lists them newest first, like a tag
//! location: its location is `/` followed by a NUL byte and "Recent", so it
//! never matches a folder.
//!
//! Lark records its own opens in the same file. A write copies every event
//! it doesn't change, so other apps' entries and metadata survive as they
//! were.

use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use quick_xml::escape::{escape, unescape};
use quick_xml::events::{BytesStart, BytesText, Event};
use quick_xml::{Reader, Writer};

use super::listing::{read_entry, Listing};
use super::places::Place;

/// How many recent files the place lists.
pub const LIMIT: usize = 200;

/// The name Lark goes by in the file.
const APP: &str = "Lark";

pub fn location() -> PathBuf {
    PathBuf::from("/\0Recent")
}

pub fn root() -> Place {
    Place {
        label: "Recent".into(),
        path: location(),
        icon: "recent",
    }
}

/// `$XDG_DATA_HOME/recently-used.xbel`.
pub fn file() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join("recently-used.xbel"))
}

/// Local files in `xbel`, most recently used first, each once.
pub fn paths(xbel: &str) -> Vec<PathBuf> {
    let mut reader = Reader::from_str(xbel);
    let mut found: Vec<(i64, PathBuf)> = Vec::new();
    while let Ok(event) = reader.read_event() {
        match event {
            Event::Start(tag) | Event::Empty(tag) if tag.name().as_ref() == b"bookmark" => {
                let Some(path) = attribute(&tag, "href").and_then(|href| file_path(&href)) else {
                    continue;
                };
                let when = ["visited", "modified", "added"]
                    .iter()
                    .filter_map(|key| attribute(&tag, key))
                    .filter_map(|t| chrono::DateTime::parse_from_rfc3339(&t).ok())
                    .map(|t| t.timestamp_micros())
                    .max()
                    .unwrap_or(0);
                found.push((when, path));
            }
            Event::Eof => break,
            _ => {}
        }
    }
    found.sort_by_key(|&(when, _)| std::cmp::Reverse(when));
    let mut seen = std::collections::HashSet::new();
    found
        .into_iter()
        .map(|(_, p)| p)
        .filter(|p| seen.insert(p.clone()))
        .collect()
}

/// Blocking: the Recent listing, newest first, skipping files that are gone
/// and folders.
pub fn read_recent() -> Listing {
    let text = file()
        .and_then(|f| fs::read_to_string(f).ok())
        .unwrap_or_default();
    listing(&text)
}

fn listing(text: &str) -> Listing {
    Listing {
        entries: paths(text)
            .iter()
            .filter(|p| p.exists())
            .filter_map(|p| read_entry(p))
            .filter(|e| !e.is_dir)
            .take(LIMIT)
            .collect(),
        free_bytes: None,
    }
}

/// Blocking: records that Lark opened `path` now.
pub fn note_open(path: &Path) -> io::Result<()> {
    let Some(file) = file() else {
        return Ok(());
    };
    note_open_at(&file, path)
}

fn note_open_at(file: &Path, path: &Path) -> io::Result<()> {
    update(file, true, |old| {
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        let now = chrono::Utc::now()
            .format("%Y-%m-%dT%H:%M:%S%.6fZ")
            .to_string();
        record(Some(old), path, mime.essence_str(), &now).map(Some)
    })
}

/// Blocking: drops these local bookmarks without changing their files.
pub fn forget(paths: &[PathBuf]) -> io::Result<()> {
    if let Some(file) = file() {
        update(&file, false, |old| {
            remove(old, paths).map(|new| (new != old).then_some(new))
        })?;
    }
    Ok(())
}

fn update(
    file: &Path,
    create: bool,
    edit: impl FnOnce(&str) -> io::Result<Option<String>>,
) -> io::Result<()> {
    let dir = file.parent().unwrap_or(Path::new("."));
    if create {
        fs::create_dir_all(dir)?;
    }
    let mut locked = loop {
        let open = match fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(create)
            .truncate(false)
            .mode(0o600)
            .open(file)
        {
            Ok(open) => open,
            Err(e) if !create && e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        lock_exclusive(&open)?;
        let held = open.metadata()?;
        match fs::metadata(file) {
            Ok(current) if (held.dev(), held.ino()) == (current.dev(), current.ino()) => {
                break open
            }
            Ok(_) => continue,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        }
    };
    let mut old = String::new();
    locked.read_to_string(&mut old)?;
    let Some(new) = edit(&old)? else {
        return Ok(());
    };
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.as_file()
        .set_permissions(locked.metadata()?.permissions())?;
    lock_exclusive(tmp.as_file())?;
    tmp.write_all(new.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(file)?;
    Ok(())
}

fn xml_error(e: quick_xml::Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}

fn remove(xbel: &str, paths: &[PathBuf]) -> io::Result<String> {
    let mut reader = Reader::from_str(xbel);
    let mut out = Writer::new(Vec::new());
    let selected = |tag: &BytesStart| {
        is(tag, "bookmark")
            && attribute(tag, "href")
                .and_then(|href| file_path(&href))
                .is_some_and(|path| paths.contains(&path))
    };
    loop {
        match reader.read_event().map_err(xml_error)? {
            Event::Start(tag) if selected(&tag) => {
                reader.read_to_end(tag.name()).map_err(xml_error)?;
            }
            Event::Empty(tag) if selected(&tag) => {}
            Event::Eof => break,
            event => out.write_event(event)?,
        }
    }
    String::from_utf8(out.into_inner()).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn lock_exclusive(file: &fs::File) -> io::Result<()> {
    loop {
        // SAFETY: the descriptor stays open for this call and while we hold the lock.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// `xbel` with `path` marked as used by Lark at `now`, or a new file holding
/// only that when `xbel` is `None`. An existing bookmark keeps everything
/// but its times and Lark's application entry.
pub fn record(xbel: Option<&str>, path: &Path, mime: &str, now: &str) -> io::Result<String> {
    let href = url::Url::from_file_path(path)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "not an absolute path"))?
        .to_string();
    let Some(xbel) = xbel.filter(|x| x.contains("<xbel")) else {
        return Ok(format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xbel version=\"1.0\"\n      \
             xmlns:bookmark=\"http://www.freedesktop.org/standards/desktop-bookmarks\"\n      \
             xmlns:mime=\"http://www.freedesktop.org/standards/shared-mime-info\"\n>\n{}</xbel>\n",
            bookmark(&href, mime, now)
        ));
    };
    let bad = |e: quick_xml::Error| io::Error::new(io::ErrorKind::InvalidData, e.to_string());
    let mut reader = Reader::from_str(xbel);
    let mut out = Writer::new(Vec::new());
    // Inside our bookmark: whether its Lark application entry was updated.
    let mut ours: Option<bool> = None;
    let mut found = false;
    loop {
        let event = reader.read_event().map_err(bad)?;
        match event {
            Event::Start(tag)
                if is(&tag, "bookmark") && attribute(&tag, "href") == Some(href.clone()) =>
            {
                found = true;
                ours = Some(false);
                out.write_event(Event::Start(retimed(&tag, now)))?;
            }
            Event::Empty(tag) if is(&tag, "bookmark:application") && ours.is_some() => {
                if attribute(&tag, "name").as_deref() == Some(APP) {
                    ours = Some(true);
                    out.write_event(Event::Empty(counted(&tag, now)))?;
                } else {
                    out.write_event(Event::Empty(tag))?;
                }
            }
            Event::End(tag)
                if tag.name().as_ref() == b"bookmark:applications" && ours == Some(false) =>
            {
                ours = Some(true);
                out.write_event(Event::Text(BytesText::from_escaped("  ")))?;
                out.write_event(Event::Empty(application(now, 1)))?;
                out.write_event(Event::Text(BytesText::from_escaped("\n        ")))?;
                out.write_event(Event::End(tag))?;
            }
            Event::End(tag) if tag.name().as_ref() == b"bookmark" => {
                ours = None;
                out.write_event(Event::End(tag))?;
            }
            Event::End(tag) if tag.name().as_ref() == b"xbel" && !found => {
                out.write_event(Event::Text(BytesText::from_escaped(bookmark(
                    &href, mime, now,
                ))))?;
                out.write_event(Event::End(tag))?;
            }
            Event::Eof => break,
            event => out.write_event(event)?,
        }
    }
    String::from_utf8(out.into_inner()).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn is(tag: &BytesStart, name: &str) -> bool {
    tag.name().as_ref() == name.as_bytes()
}

/// The unescaped value of attribute `key`.
fn attribute(tag: &BytesStart, key: &str) -> Option<String> {
    let attr = tag.try_get_attribute(key).ok()??;
    let raw = std::str::from_utf8(&attr.value).ok()?;
    unescape(raw).ok().map(|v| v.into_owned())
}

fn file_path(href: &str) -> Option<PathBuf> {
    url::Url::parse(href).ok()?.to_file_path().ok()
}

/// `tag` with its modified and visited times set to `now`.
fn retimed(tag: &BytesStart, now: &str) -> BytesStart<'static> {
    with_attributes(tag, &[("modified", now.into()), ("visited", now.into())])
}

/// Lark's application entry with its count raised by one.
fn counted(tag: &BytesStart, now: &str) -> BytesStart<'static> {
    let count = attribute(tag, "count")
        .and_then(|c| c.parse::<u64>().ok())
        .unwrap_or(0);
    with_attributes(
        tag,
        &[("modified", now.into()), ("count", (count + 1).to_string())],
    )
}

/// `tag` with `changes` replacing or adding attributes, the rest kept raw.
fn with_attributes(tag: &BytesStart, changes: &[(&str, String)]) -> BytesStart<'static> {
    let name = String::from_utf8_lossy(tag.name().as_ref()).into_owned();
    let mut new = BytesStart::new(name);
    for attr in tag.attributes().with_checks(false).flatten() {
        let key = attr.key.as_ref();
        if !changes.iter().any(|(k, _)| k.as_bytes() == key) {
            new.push_attribute((key, attr.value.as_ref()));
        }
    }
    for (key, value) in changes {
        new.push_attribute((*key, value.as_str()));
    }
    new
}

fn application(now: &str, count: u64) -> BytesStart<'static> {
    let mut tag = BytesStart::new("bookmark:application");
    tag.push_attribute(("name", APP));
    tag.push_attribute(("exec", "'lark %u'"));
    tag.push_attribute(("modified", now));
    tag.push_attribute(("count", count.to_string().as_str()));
    tag
}

/// A new bookmark element, already escaped, with its leading indent.
fn bookmark(href: &str, mime: &str, now: &str) -> String {
    let (href, mime) = (escape(href), escape(mime));
    format!(
        "  <bookmark href=\"{href}\" added=\"{now}\" modified=\"{now}\" visited=\"{now}\">\n    \
         <info>\n      <metadata owner=\"http://freedesktop.org\">\n        \
         <mime:mime-type type=\"{mime}\"/>\n        <bookmark:applications>\n          \
         <bookmark:application name=\"{APP}\" exec=\"&apos;lark %u&apos;\" modified=\"{now}\" count=\"1\"/>\n        \
         </bookmark:applications>\n      </metadata>\n    </info>\n  </bookmark>\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two entries as Kate and a GTK app write them, with metadata Lark
    /// doesn't know about.
    const OTHERS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<xbel version="1.0" xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks" xmlns:mime="http://www.freedesktop.org/standards/shared-mime-info" xmlns:kde="http://www.kde.org">
  <bookmark href="file:///home/u/notes%20%26%20todo.txt" added="2026-12-01T10:00:00Z" modified="2026-12-01T10:00:00Z" visited="2026-12-03T09:00:00Z">
    <info>
      <metadata owner="http://freedesktop.org">
        <mime:mime-type type="text/plain"/>
        <bookmark:applications>
          <bookmark:application name="Kate" exec="&apos;kate %u&apos;" modified="2026-12-03T09:00:00Z" count="4"/>
        </bookmark:applications>
      </metadata>
      <metadata owner="http://www.kde.org"><kde:private/></metadata>
    </info>
  </bookmark>
  <bookmark href="file:///home/u/report.pdf" added="2026-12-02T10:00:00.123456Z" modified="2026-12-02T10:00:00.123456Z" visited="2026-12-02T10:00:00.123456Z">
    <info>
      <metadata owner="http://freedesktop.org">
        <mime:mime-type type="application/pdf"/>
        <bookmark:applications>
          <bookmark:application name="Okular" exec="&apos;okular %u&apos;" modified="2026-12-02T10:00:00Z" count="1"/>
        </bookmark:applications>
      </metadata>
    </info>
  </bookmark>
  <bookmark href="https://example.com/" added="2026-12-05T10:00:00Z"/>
</xbel>
"#;

    #[test]
    fn forgetting_removes_matching_bookmarks_and_keeps_other_metadata() {
        let removed = PathBuf::from("/home/u/report.pdf");
        let text = remove(OTHERS, &[removed]).unwrap();
        assert_eq!(paths(&text), [PathBuf::from("/home/u/notes & todo.txt")]);
        assert!(!text.contains("Okular"));
        assert!(text.contains("<kde:private/>"));
        assert!(text.contains("href=\"https://example.com/\""));
    }

    #[test]
    fn listing_skips_broken_symbolic_links() {
        let temp = tempfile::tempdir().unwrap();
        let link = temp.path().join("link");
        std::os::unix::fs::symlink(temp.path().join("missing"), &link).unwrap();
        let xbel = record(None, &link, "text/plain", "2026-12-15T12:00:00Z").unwrap();
        assert!(listing(&xbel).entries.is_empty());
    }

    #[test]
    fn waits_for_another_writer_and_merges_its_changes() {
        use std::{os::fd::AsRawFd, sync::mpsc, time::Duration};
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("recently-used.xbel");
        let lock = fs::File::create(&file).unwrap();
        assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) }, 0);
        let (done, completion) = mpsc::channel();
        std::thread::scope(|scope| {
            let file = &file;
            scope.spawn(move || {
                done.send(note_open_at(file, Path::new("/ours"))).unwrap();
            });
            let while_locked = completion.recv_timeout(Duration::from_millis(150));
            let old = record(
                None,
                Path::new("/other"),
                "text/plain",
                "2026-12-15T12:00:00Z",
            )
            .unwrap();
            (&lock).write_all(old.as_bytes()).unwrap();
            drop(lock);
            assert!(
                while_locked.is_err(),
                "wrote while another writer held the lock"
            );
            completion
                .recv_timeout(Duration::from_secs(3))
                .unwrap()
                .unwrap();
        });
        let saved = paths(&fs::read_to_string(file).unwrap());
        assert!(saved.contains(&PathBuf::from("/other")));
        assert!(saved.contains(&PathBuf::from("/ours")));
    }

    #[test]
    fn reads_local_files_newest_first() {
        assert_eq!(
            paths(OTHERS),
            [
                PathBuf::from("/home/u/notes & todo.txt"),
                PathBuf::from("/home/u/report.pdf")
            ]
        );
        assert!(paths("not xml at all <").is_empty());
    }

    #[test]
    fn recording_keeps_other_apps_entries() {
        let now = "2026-12-15T12:00:00.000000Z";
        let new = record(Some(OTHERS), Path::new("/home/u/a b.png"), "image/png", now).unwrap();
        assert_eq!(
            paths(&new),
            [
                PathBuf::from("/home/u/a b.png"),
                PathBuf::from("/home/u/notes & todo.txt"),
                PathBuf::from("/home/u/report.pdf")
            ]
        );
        for kept in [
            r#"<bookmark:application name="Kate" exec="&apos;kate %u&apos;" modified="2026-12-03T09:00:00Z" count="4"/>"#,
            r#"<metadata owner="http://www.kde.org"><kde:private/></metadata>"#,
            r#"<bookmark href="https://example.com/" added="2026-12-05T10:00:00Z"/>"#,
        ] {
            assert!(new.contains(kept), "kept {kept}");
        }
        assert!(new.contains("href=\"file:///home/u/a%20b.png\""));
        assert!(new.contains("<mime:mime-type type=\"image/png\"/>"));
        // Still a well-formed document.
        let mut reader = Reader::from_str(&new);
        while !matches!(reader.read_event().unwrap(), Event::Eof) {}
    }

    #[test]
    fn reopening_updates_the_entry_in_place() {
        let (a, b) = ("2026-12-15T12:00:00Z", "2026-12-15T13:00:00Z");
        let report = Path::new("/home/u/report.pdf");
        let once = record(Some(OTHERS), report, "application/pdf", a).unwrap();
        let twice = record(Some(&once), report, "application/pdf", b).unwrap();
        assert_eq!(
            twice
                .matches("<bookmark href=\"file:///home/u/report.pdf\"")
                .count(),
            1
        );
        assert!(twice.contains(r#"name="Okular""#), "other app kept");
        assert!(twice.contains(&format!(
            r#"<bookmark:application name="Lark" exec="&apos;lark %u&apos;" modified="{b}" count="2"/>"#
        )));
        assert!(twice.contains(&format!(r#"modified="{b}" visited="{b}""#)));
        assert!(twice.contains(r#"added="2026-12-02T10:00:00.123456Z""#));
        assert_eq!(paths(&twice)[0], report);
    }

    #[test]
    fn starts_a_file_when_there_is_none() {
        let now = "2026-12-15T12:00:00Z";
        let new = record(None, Path::new("/tmp/x.txt"), "text/plain", now).unwrap();
        assert_eq!(paths(&new), [PathBuf::from("/tmp/x.txt")]);
        assert!(record(None, Path::new("relative"), "text/plain", now).is_err());
    }
}
