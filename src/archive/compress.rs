//! Creating archives: collect the selected items, then write them to a
//! private staging file and publish it without replacing anything.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, BufWriter, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use flate2::{write::GzEncoder, Compression};

use super::{tarball, unsupported, zipfile, Error, Format, Progress, Staging};

fn numbered(name: &str, n: u32) -> String {
    if n == 0 {
        name.to_string()
    } else {
        format!("{name} ({n})")
    }
}

/// A free name, without extension, for a new `format` archive of
/// `sources` saved beside the first: the item's own name for one item, else
/// the name of the folder holding them, numbered when taken. It may be taken
/// by the time it's used; `compress` never overwrites.
pub fn suggest_name(sources: &[PathBuf], format: Format) -> String {
    let name_of = |path: &Path| path.file_name().map(|n| n.to_string_lossy().into_owned());
    let stem = match sources {
        [one] if one.is_dir() => name_of(one),
        [one] => one.file_stem().map(|n| n.to_string_lossy().into_owned()),
        many => many.first().and_then(|p| p.parent()).and_then(name_of),
    };
    let stem = stem
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "Archive".into());
    let Some(dir) = sources.first().and_then(|p| p.parent()) else {
        return stem;
    };
    (0..10_000)
        .map(|n| numbered(&stem, n))
        .find(|name| {
            fs::symlink_metadata(dir.join(format!("{name}.{}", format.extension()))).is_err()
        })
        .unwrap_or(stem)
}

/// A file or folder to put in a new archive.
pub(super) struct Source {
    /// Path inside the archive, from the selected item's name down.
    pub(super) name: PathBuf,
    pub(super) path: PathBuf,
    pub(super) meta: Metadata,
}

impl Source {
    pub(super) fn is_dir(&self) -> bool {
        self.meta.is_dir()
    }

    pub(super) fn size(&self) -> u64 {
        if self.is_dir() {
            0
        } else {
            self.meta.len()
        }
    }
}

/// Writes `sources` and everything inside them to a new archive at `dest`,
/// in `format`. Refuses links. The archive is written in a private folder
/// and moved to `dest` only when complete, never replacing an existing file.
pub fn compress(
    sources: &[PathBuf],
    dest: &Path,
    format: Format,
    progress: &Progress,
) -> Result<(), Error> {
    if !Format::ALL.contains(&format) {
        return Err(Error::Refused(
            "Choose ZIP, tar or tar.gz to compress files.".into(),
        ));
    }
    let exists = || {
        let name = dest.file_name().unwrap_or_default().to_string_lossy();
        Error::Refused(format!("{name} already exists."))
    };
    // Checked again on publishing; this saves compressing for nothing.
    if fs::symlink_metadata(dest).is_ok() {
        return Err(exists());
    }
    let items = collect(sources)?;
    progress.start(items.iter().map(Source::size).sum());
    let parent = dest.parent().ok_or_else(unsupported)?;
    let staging = Staging::new(parent)?;
    let failed = Error::io("Couldn't write the archive");
    // Owner-only, whatever the sources allow; a stricter umask still applies.
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(staging.item())
        .map_err(Error::io("Couldn't create the archive"))?;
    match format {
        Format::Zip => zipfile::write(BufWriter::new(file), &items, progress)?,
        Format::Tar => tarball::write(BufWriter::new(file), &items, progress)?
            .into_inner()
            .map(drop)
            .map_err(|e| Error::io("Couldn't write the archive")(e.into_error()))?,
        Format::TarGz => {
            let gz = GzEncoder::new(BufWriter::new(file), Compression::default());
            tarball::write(gz, &items, progress)?
                .finish()
                .and_then(|mut w| w.flush())
                .map_err(Error::io("Couldn't write the archive"))?
        }
        _ => unreachable!("checked compression format"),
    }
    match staging.publish(dest) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(exists()),
        done => done.map_err(failed),
    }
}

/// A source file's bytes, failing unless there are exactly `len` of them.
/// Archive headers record the size up front, so a file that changed since
/// would corrupt the archive.
pub(super) fn exact(file: File, len: u64, path: &Path) -> impl Read {
    struct Exact {
        inner: io::Take<File>,
        left: u64,
        changed: String,
    }
    impl Read for Exact {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.inner.read(buf)?;
            self.left -= n as u64;
            if n == 0 && !buf.is_empty() && self.left > 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    self.changed.clone(),
                ));
            }
            Ok(n)
        }
    }
    Exact {
        inner: file.take(len),
        left: len,
        changed: format!(
            "{} got shorter while it was being compressed",
            path.display()
        ),
    }
}

/// The sources and everything under them, parents before children.
pub(super) fn collect(sources: &[PathBuf]) -> Result<Vec<Source>, Error> {
    let mut out = Vec::new();
    let mut names = std::collections::HashSet::new();
    for path in sources {
        let name = PathBuf::from(
            path.file_name()
                .ok_or_else(|| Error::Refused(format!("Can't compress {}.", path.display())))?,
        );
        if !names.insert(name.clone()) {
            return Err(Error::Refused(format!(
                "Two selected items are named {}. Rename one first.",
                name.display()
            )));
        }
        let mut stack = vec![(name, path.clone())];
        while let Some((name, path)) = stack.pop() {
            let failed = || Error::io(format!("Couldn't read {}", path.display()));
            let meta = fs::symlink_metadata(&path).map_err(failed())?;
            if meta.is_symlink() {
                return Err(Error::Refused(format!(
                    "{} is a link. Lark doesn't put links in archives.",
                    path.display()
                )));
            }
            if !meta.is_dir() && !meta.is_file() {
                return Err(Error::Refused(format!(
                    "{} is a special file and can't go in an archive.",
                    path.display()
                )));
            }
            if meta.is_dir() {
                let mut children = fs::read_dir(&path)
                    .map_err(failed())?
                    .map(|e| e.map(|e| e.file_name()))
                    .collect::<io::Result<Vec<_>>>()
                    .map_err(failed())?;
                // Popped in reverse, so the archive lists names in order.
                children.sort_by(|a, b| b.cmp(a));
                stack.extend(children.into_iter().map(|c| (name.join(&c), path.join(&c))));
            }
            out.push(Source { name, path, meta });
        }
    }
    Ok(out)
}
