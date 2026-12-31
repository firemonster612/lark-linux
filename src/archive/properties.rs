//! Property test for extraction: generated ZIP, tar and tar.gz archives with
//! traversal names, links, duplicates and false or oversized declared sizes.
//!
//! `sync.json` beside this file lists the files it covers.
//!
//! Mutations checked: letting `Output::place` follow `..` (`path.pop()`
//! instead of refusing) fails it, `../../out` landing beside the archive;
//! so does `disable_cleanup(true)` on the staging folder.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use proptest::prelude::*;

use super::{extract, Progress};

/// `ABS` becomes an absolute path inside the test folder, outside the
/// archive's own folder.
const NAMES: [&str; 12] = [
    "a",
    "a",
    "d/b",
    "d//b",
    "./c",
    "d/",
    "../out",
    "../../out",
    "d/../../../out",
    "ABS/out",
    "d/../e",
    "e/",
];

#[derive(Clone, Copy, Debug)]
enum Kind {
    File,
    Folder,
    Symlink,
    Hardlink,
}

#[derive(Clone, Debug)]
struct Entry {
    name: &'static str,
    kind: Kind,
    /// A size to declare instead of the real one.
    lie: Option<u32>,
}

#[derive(Clone, Copy, Debug)]
enum Format {
    Zip,
    Tar,
    TarGz,
}

fn entry() -> impl Strategy<Value = Entry> {
    let kind = prop_oneof![
        6 => Just(Kind::File),
        2 => Just(Kind::Folder),
        1 => Just(Kind::Symlink),
        1 => Just(Kind::Hardlink),
    ];
    let lie = prop_oneof![
        8 => Just(None),
        1 => (0u32..16).prop_map(Some),
        1 => Just(Some(0xFFFF_FFF0)),
    ];
    (prop::sample::select(NAMES.to_vec()), kind, lie).prop_map(|(name, kind, lie)| Entry {
        name,
        kind,
        lie,
    })
}

fn format() -> impl Strategy<Value = Format> {
    prop_oneof![Just(Format::Zip), Just(Format::Tar), Just(Format::TarGz)]
}

/// Enough 4 GiB declarations to pass the 128 GiB budget.
fn flood() -> Vec<Entry> {
    (0..33)
        .map(|_| Entry {
            name: "f",
            kind: Kind::File,
            lie: Some(0xFFFF_FFF0),
        })
        .collect()
}

fn name(entry: &Entry, abs: &Path, n: usize) -> String {
    let name = entry.name.replace("ABS", &abs.to_string_lossy());
    // Flooded entries need distinct names to reach the size check.
    if entry.name == "f" {
        format!("f{n}")
    } else {
        name
    }
}

fn data(n: usize) -> Vec<u8> {
    format!("entry {n}").into_bytes()
}

fn zip(path: &Path, entries: &[Entry], abs: &Path) {
    let mut zip = ::zip::ZipWriter::new(File::create(path).unwrap());
    let options = ::zip::write::SimpleFileOptions::default();
    // The writer refuses a repeated name, so write a unique one of the same
    // length and put the real name back afterwards.
    let mut written = std::collections::BTreeSet::new();
    let mut names = Vec::new();
    for (n, entry) in entries.iter().enumerate() {
        let real = name(entry, abs, n);
        let mut name = real.clone();
        for mark in ('0'..='9').chain('A'..='Z') {
            if written.insert(name.clone()) {
                break;
            }
            name.pop();
            name.push(mark);
        }
        names.push(real);
        match entry.kind {
            Kind::File => {
                zip.start_file(name, options).unwrap();
                zip.write_all(&data(n)).unwrap();
            }
            Kind::Folder => zip.add_directory(name, options).unwrap(),
            Kind::Symlink | Kind::Hardlink => zip.add_symlink(name, "/etc", options).unwrap(),
        }
    }
    zip.finish().unwrap();
    // Declare false sizes in the central directory, which extraction reads.
    let mut bytes = fs::read(path).unwrap();
    let starts: Vec<usize> = bytes
        .windows(4)
        .enumerate()
        .filter(|(_, w)| w == b"PK\x01\x02")
        .map(|(at, _)| at)
        .collect();
    for ((at, entry), name) in starts.into_iter().zip(entries).zip(names) {
        if let Some(lie) = entry.lie {
            bytes[at + 24..at + 28].copy_from_slice(&lie.to_le_bytes());
        }
        let local = u32::from_le_bytes(bytes[at + 42..at + 46].try_into().unwrap()) as usize;
        for start in [at + 46, local + 30] {
            bytes[start..start + name.len()].copy_from_slice(name.as_bytes());
        }
    }
    fs::write(path, bytes).unwrap();
}

/// Writes tar blocks by hand so names and sizes reach the reader as given.
fn tar(entries: &[Entry], abs: &Path) -> Vec<u8> {
    let mut out = Vec::new();
    for (n, entry) in entries.iter().enumerate() {
        let name = name(entry, abs, n);
        let mut header = tar::Header::new_old();
        let field = &mut header.as_old_mut().name;
        let len = name.len().min(field.len());
        field[..len].copy_from_slice(&name.as_bytes()[..len]);
        header.set_mode(0o644);
        let body = match entry.kind {
            Kind::File => data(n),
            _ => Vec::new(),
        };
        header.set_entry_type(match entry.kind {
            Kind::File => tar::EntryType::Regular,
            Kind::Folder => tar::EntryType::Directory,
            Kind::Symlink => tar::EntryType::Symlink,
            Kind::Hardlink => tar::EntryType::Link,
        });
        if matches!(entry.kind, Kind::Symlink | Kind::Hardlink) {
            header.set_link_name("a").unwrap();
        }
        header.set_size(entry.lie.map_or(body.len() as u64, u64::from));
        header.set_cksum();
        out.extend_from_slice(header.as_bytes());
        out.extend_from_slice(&body);
        out.resize(out.len().next_multiple_of(512), 0);
    }
    out.resize(out.len() + 1024, 0);
    out
}

/// Relative path to contents, or `None` for a folder, hidden names included.
fn tree(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = path.strip_prefix(root).unwrap().to_owned();
            let meta = path.symlink_metadata().unwrap();
            if meta.is_dir() {
                out.insert(rel, None);
                stack.push(path);
            } else {
                out.insert(rel, Some(fs::read(&path).unwrap_or_default()));
            }
        }
    }
    out
}

fn run(format: Format, mut entries: Vec<Entry>, flooded: bool) -> Result<(), TestCaseError> {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let folder = root.join("one/two/three");
    fs::create_dir_all(&folder).unwrap();
    if flooded {
        entries.extend(flood());
    }
    let archive = match format {
        Format::Zip => {
            let path = folder.join("evil.zip");
            zip(&path, &entries, &root);
            path
        }
        Format::Tar => {
            let path = folder.join("evil.tar");
            fs::write(&path, tar(&entries, &root)).unwrap();
            path
        }
        Format::TarGz => {
            let path = folder.join("evil.tar.gz");
            let mut gz = flate2::write::GzEncoder::new(
                File::create(&path).unwrap(),
                flate2::Compression::fast(),
            );
            gz.write_all(&tar(&entries, &root)).unwrap();
            gz.finish().unwrap();
            path
        }
    };
    let before = tree(&root);
    let result = extract(&archive, &Progress::default());
    let mut after = tree(&root);
    if let Ok(placed) = &result {
        let published = placed.to.strip_prefix(&root).unwrap().to_owned();
        after.retain(|path, _| !path.starts_with(&published));
    }
    prop_assert_eq!(
        after,
        before,
        "extraction ({:?}) wrote outside its result or left staging behind",
        result.map(|placed| placed.to)
    );
    Ok(())
}

#[test]
fn extraction_stays_inside_its_folder_and_cleans_up_refusals() {
    proptest!(crate::proptest_config::config(256), |(
        format in format(),
        entries in prop::collection::vec(entry(), 0..8),
        flooded in prop::bool::weighted(0.1),
    )| {
        run(format, entries, flooded)?;
    });
}
