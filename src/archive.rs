//! Archive browsing, extraction and creation. Extraction stages its output
//! beside the archive and refuses absolute or `..` paths, links and special
//! files. Publishing never overwrites an existing file.
//! Every call blocks, so run it off the UI thread.

mod compress;
mod external;
#[cfg(test)]
mod properties;
mod tarball;
#[cfg(test)]
mod tests;
mod zipfile;

use std::cell::Cell;
use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::SystemTime;

use flate2::read::MultiGzDecoder;

use crate::ops::{create_unique, Change, Placed};

pub use compress::{compress, suggest_name};

/// Listing stops here so a hostile archive can't exhaust memory.
const MAX_ITEMS: usize = 200_000;
/// Memory a listing may hold, the same for every format.
const MAX_LIST_BYTES: usize = 256 * 1024 * 1024;
const MAX_BYTES: u64 = 128 * 1024 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Codec {
    Gzip,
    Xz,
    Zstd,
    Bzip2,
}

impl Codec {
    fn decode<'a>(self, input: impl Read + 'a) -> Result<Box<dyn Read + 'a>, Error> {
        Ok(match self {
            Self::Gzip => Box::new(MultiGzDecoder::new(input)),
            Self::Xz => Box::new(lzma_rust2::XzReader::new_mem_limit(input, true, 128 * 1024)),
            Self::Zstd => {
                let mut decoder = zstd::Decoder::new(input).map_err(Error::reading)?;
                decoder.window_log_max(27).map_err(Error::reading)?;
                Box::new(decoder)
            }
            Self::Bzip2 => Box::new(bzip2::read::MultiBzDecoder::new(input)),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Zip,
    TarGz,
    Tar,
    TarXz,
    TarZstd,
    TarBzip2,
}

impl Format {
    /// Formats offered when creating an archive.
    pub const ALL: [Format; 3] = [Format::Zip, Format::TarGz, Format::Tar];

    fn codec(self) -> Option<Codec> {
        match self {
            Self::TarGz => Some(Codec::Gzip),
            Self::TarXz => Some(Codec::Xz),
            Self::TarZstd => Some(Codec::Zstd),
            Self::TarBzip2 => Some(Codec::Bzip2),
            _ => None,
        }
    }

    /// The browsable format a file's name says it has.
    pub fn of(path: &Path) -> Option<Format> {
        match extraction(&path.file_name()?.to_string_lossy())? {
            (Extract::Archive(format), _) => Some(format),
            _ => None,
        }
    }

    /// The preferred extension without the leading dot.
    pub fn extension(self) -> &'static str {
        EXTENSIONS
            .iter()
            .find_map(|&(suffix, extract)| match extract {
                Extract::Archive(format) if format == self => Some(&suffix[1..]),
                _ => None,
            })
            .expect("each archive format has an extension")
    }

    pub fn label(self) -> &'static str {
        match self {
            Format::Zip => "ZIP",
            other => other.extension(),
        }
    }
}

fn strip<'a>(name: &'a str, suffix: &str) -> Option<&'a str> {
    let cut = name
        .len()
        .checked_sub(suffix.len())
        .filter(|&cut| cut > 0)?;
    name.get(cut..)?
        .eq_ignore_ascii_case(suffix)
        .then(|| &name[..cut])
}

#[derive(Clone, Copy)]
enum Extract {
    Archive(Format),
    File(Codec),
    Helper(external::Format),
}

// A format's first suffix is its preferred spelling. Compound extensions
// precede the corresponding single-file compression extensions.
const EXTENSIONS: &[(&str, Extract)] = &[
    (".zip", Extract::Archive(Format::Zip)),
    (".tar.gz", Extract::Archive(Format::TarGz)),
    (".tgz", Extract::Archive(Format::TarGz)),
    (".tar.xz", Extract::Archive(Format::TarXz)),
    (".txz", Extract::Archive(Format::TarXz)),
    (".tar.zst", Extract::Archive(Format::TarZstd)),
    (".tzst", Extract::Archive(Format::TarZstd)),
    (".tar.bz2", Extract::Archive(Format::TarBzip2)),
    (".tbz2", Extract::Archive(Format::TarBzip2)),
    (".tar", Extract::Archive(Format::Tar)),
    (".gz", Extract::File(Codec::Gzip)),
    (".xz", Extract::File(Codec::Xz)),
    (".zst", Extract::File(Codec::Zstd)),
    (".bz2", Extract::File(Codec::Bzip2)),
    (".7z", Extract::Helper(external::Format::SevenZip)),
    (".rar", Extract::Helper(external::Format::Rar)),
];

fn extraction(name: &str) -> Option<(Extract, &str)> {
    EXTENSIONS
        .iter()
        .find_map(|&(suffix, format)| strip(name, suffix).map(|base| (format, base)))
}

/// `name` without its archive or compression extension.
pub fn stem(name: &str) -> &str {
    extraction(name).map_or(name, |(_, base)| base)
}

/// Blocking. Finds the optional archive helpers.
pub fn detect_helpers() {
    external::detect();
}

/// Whether extraction is available for this name. Until the startup scan for
/// helpers is done, assumes they are there; `extract` waits for it.
pub fn extractable(path: &Path) -> bool {
    match path
        .file_name()
        .and_then(|n| extraction(&n.to_string_lossy()).map(|(f, _)| f))
    {
        Some(Extract::Helper(format)) => external::available(format),
        Some(_) => true,
        None => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Folder,
    Link,
    /// Devices, pipes and other entries Lark won't extract.
    Other,
}

/// One entry of an archive. `path` uses `/` and has no leading `./` or
/// trailing slash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub path: String,
    pub kind: Kind,
    pub size: u64,
    /// The stored path is absolute or climbs out with `..`.
    pub escapes: bool,
}

impl Item {
    fn new(raw: &str, kind: Kind, size: u64) -> Item {
        let path = raw
            .split('/')
            .filter(|part| !part.is_empty() && *part != ".")
            .collect::<Vec<_>>()
            .join("/");
        let escapes = !Path::new(raw)
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
        Item {
            path,
            kind,
            size,
            escapes,
        }
    }

    /// The last part of the path.
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

fn keep_listing_bytes(used: &mut usize, bytes: usize, limit: usize) -> Result<(), Error> {
    *used += bytes;
    if *used > limit {
        return Err(Error::Refused(
            "This archive listing is too large to open.".into(),
        ));
    }
    Ok(())
}

fn list_item(
    items: &mut Vec<Item>,
    used: &mut usize,
    item: Item,
    limit: usize,
) -> Result<(), Error> {
    keep_listing_bytes(used, size_of::<Item>() + item.path.capacity(), limit)?;
    items.push(item);
    Ok(())
}

/// The entries directly inside `folder` ("" for the top), folders first,
/// then by name. Folders that only appear as part of a longer path are
/// included, as archives often leave them out.
pub fn children(items: &[Item], folder: &str) -> Vec<Item> {
    let prefix = if folder.is_empty() {
        String::new()
    } else {
        format!("{folder}/")
    };
    let mut out: Vec<Item> = Vec::new();
    let mut folders = std::collections::HashSet::new();
    for item in items {
        let Some(rest) = item.path.strip_prefix(&prefix).filter(|r| !r.is_empty()) else {
            continue;
        };
        match rest.split_once('/') {
            Some((name, _)) => {
                if folders.insert(name.to_string()) {
                    out.push(Item {
                        path: format!("{prefix}{name}"),
                        kind: Kind::Folder,
                        size: 0,
                        escapes: item.escapes,
                    });
                }
            }
            None if item.kind == Kind::Folder => {
                if folders.insert(rest.to_string()) {
                    out.push(item.clone());
                }
            }
            None => out.push(item.clone()),
        }
    }
    out.sort_by_cached_key(|item| (item.kind != Kind::Folder, item.name().to_lowercase()));
    out
}

/// Shared between a job and the UI showing it.
#[derive(Default)]
pub struct Progress {
    done: AtomicU64,
    total: AtomicU64,
    cancel: AtomicBool,
}

impl Progress {
    /// Asks the job to stop. It removes what it wrote.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// From 0 to 1, once the job knows how much work there is.
    pub fn fraction(&self) -> Option<f32> {
        let total = self.total.load(Ordering::Relaxed);
        (total > 0)
            .then(|| (self.done.load(Ordering::Relaxed) as f64 / total as f64).min(1.) as f32)
    }

    fn start(&self, total: u64) {
        self.done.store(0, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
    }

    fn advance(&self, bytes: u64) -> io::Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(io::Error::other(Cancelled));
        }
        self.done.fetch_add(bytes, Ordering::Relaxed);
        Ok(())
    }
}

/// Carried inside an `io::Error` so a cancel can unwind through `io::copy`.
#[derive(Debug)]
struct Cancelled;

impl fmt::Display for Cancelled {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("cancelled")
    }
}

impl std::error::Error for Cancelled {}

/// A reader that reports its bytes to `progress` and stops on cancel.
struct Tracked<'a, R> {
    inner: R,
    progress: &'a Progress,
}

impl<'a, R> Tracked<'a, R> {
    fn new(inner: R, progress: &'a Progress) -> Self {
        Tracked { inner, progress }
    }
}

impl<R: Read> Read for Tracked<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.progress.advance(0)?;
        let n = self.inner.read(buf)?;
        self.progress.advance(n as u64)?;
        Ok(n)
    }
}

/// Every message is a sentence a person can act on.
#[derive(Debug)]
pub enum Error {
    Cancelled,
    Refused(String),
    Io { context: String, source: io::Error },
}

impl Error {
    fn io(context: impl Into<String>) -> impl FnOnce(io::Error) -> Error {
        let context = context.into();
        move |source| {
            if source.get_ref().is_some_and(|e| e.is::<Cancelled>()) {
                Error::Cancelled
            } else {
                Error::Io { context, source }
            }
        }
    }

    /// A failure reading archive data. Bad data from the decoders comes
    /// back as several error kinds, all meaning the same thing.
    fn reading(source: io::Error) -> Error {
        use io::ErrorKind::*;
        match Error::io("Couldn't read the archive")(source) {
            Error::Io { source, .. }
                if matches!(
                    source.kind(),
                    InvalidInput | InvalidData | UnexpectedEof | Other
                ) =>
            {
                Error::damaged()
            }
            other => other,
        }
    }

    fn escapes(name: &str) -> Error {
        Error::Refused(format!(
            "This archive contains an unsafe path, {name}, that points outside its folder."
        ))
    }

    fn link(name: &str) -> Error {
        Error::Refused(format!(
            "This archive contains a link, {name}. Lark doesn't extract links."
        ))
    }

    fn special(name: &str) -> Error {
        Error::Refused(format!(
            "This archive contains a special file, {name}. Lark doesn't extract those."
        ))
    }

    fn damaged() -> Error {
        Error::Refused("This archive is damaged or incomplete.".into())
    }

    fn too_many_entries() -> Error {
        Error::Refused("This archive has too many entries to open.".into())
    }

    fn size_limit() -> Error {
        Error::Refused("This archive exceeds the extraction size limit.".into())
    }

    fn password_protected() -> Error {
        Error::Refused("This archive is password-protected. Lark can't open those.".into())
    }

    fn listed_twice(name: &str) -> Error {
        Error::Refused(format!("This archive lists {name} more than once."))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::Cancelled => f.write_str("Cancelled."),
            Error::Refused(message) => f.write_str(message),
            Error::Io { context, source } => {
                let reason = match source.kind() {
                    io::ErrorKind::NotFound => "it no longer exists".to_string(),
                    io::ErrorKind::PermissionDenied => "permission denied".to_string(),
                    io::ErrorKind::StorageFull => "the disk is full".to_string(),
                    io::ErrorKind::ReadOnlyFilesystem => "the disk is read-only".to_string(),
                    _ => source.to_string(),
                };
                write!(f, "{context}: {reason}.")
            }
        }
    }
}

impl std::error::Error for Error {}

fn unsupported() -> Error {
    Error::Refused("Lark doesn't support this archive format.".into())
}

fn open(archive: &Path) -> Result<File, Error> {
    let failed = || Error::io("Couldn't open the archive");
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(archive)
        .map_err(failed())?;
    if !file.metadata().map_err(failed())?.is_file() {
        return Err(Error::Refused("An archive must be a regular file.".into()));
    }
    let fd = file.as_raw_fd();
    // Both calls use the live descriptor owned by `file`.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags & !libc::O_NONBLOCK) } == -1 {
        return Err(failed()(io::Error::last_os_error()));
    }
    Ok(file)
}

fn tar_reader<'a>(format: Format, input: impl Read + 'a) -> Result<Box<dyn Read + 'a>, Error> {
    match format.codec() {
        Some(codec) => codec.decode(input),
        None => Ok(Box::new(input)),
    }
}

/// Every entry of `archive`, in archive order. Cancelling `progress` stops the read.
pub fn list(archive: &Path, progress: &Progress) -> Result<Vec<Item>, Error> {
    let format = Format::of(archive).ok_or_else(unsupported)?;
    let file = BufReader::new(open(archive)?);
    match format {
        Format::Zip => zipfile::list(file, progress),
        Format::Tar => tarball::list_plain(file, progress),
        _ => tarball::list(tar_reader(format, file)?, progress),
    }
}

/// Extracts beside the archive and returns the new file or folder's fingerprint.
/// The result only appears at its final name when complete.
pub fn extract(archive: &Path, progress: &Progress) -> Result<Placed, Error> {
    progress.advance(0).map_err(Error::reading)?;
    let parent = archive
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let filename = archive.file_name().ok_or_else(unsupported)?;
    let name = filename.to_string_lossy();
    let (format, base) = extraction(&name).ok_or_else(unsupported)?;
    let suffix = name.len() - base.len();
    let base = OsStr::from_bytes(&filename.as_bytes()[..filename.len() - suffix]);
    if !Path::new(base)
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(Error::escapes(&name));
    }
    let staging = Staging::new(parent)?;
    let root = staging.item();
    let out = Output {
        root: &root,
        progress,
        bytes: Cell::new(0),
    };
    let folder = !matches!(format, Extract::File(_));
    if folder {
        fs::create_dir(&root).map_err(Error::io("Couldn't create a folder for the files"))?;
    }
    match format {
        Extract::Archive(Format::Zip) => zipfile::extract(archive, &out)?,
        Extract::Archive(format) => {
            let file = open(archive)?;
            progress.start(file.metadata().map_or(0, |m| m.len()));
            let input = Tracked::new(BufReader::new(file), progress);
            tarball::extract(tar_reader(format, input)?, &out)?;
        }
        Extract::File(codec) => {
            let file = open(archive)?;
            progress.start(file.metadata().map_or(0, |m| m.len()));
            let input = Tracked::new(BufReader::new(file), progress);
            out.write_file(&root, &mut codec.decode(input)?, None, None)?;
        }
        Extract::Helper(format) => external::extract(format, archive, &out)?,
    }
    let placed = Placed::new(root.clone(), root.clone());
    progress.advance(0).map_err(Error::reading)?;
    let (to, ()) = create_unique(parent, base, true, |to| staging.publish(to))
        .map_err(Error::io("Couldn't place the extracted items"))?;
    let mut placed = placed.moved_to(to.clone());
    placed.from = to;
    Ok(placed)
}

/// Checks the published item on the worker before offering Undo.
pub fn extraction_undo(placed: Placed) -> Option<Change> {
    placed.unchanged().then_some(Change::Trash(placed))
}

/// Bounds bytes even when no trustworthy uncompressed size is available.
struct Limited<'a, R> {
    inner: R,
    bytes: &'a Cell<u64>,
    progress: &'a Progress,
    limit: u64,
}

impl<R: Read> Read for Limited<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.progress.advance(0)?;
        let remaining = self.limit - self.bytes.get();
        let capped = buf
            .len()
            .min(usize::try_from(remaining + 1).unwrap_or(usize::MAX));
        let n = self.inner.read(&mut buf[..capped])?;
        if n as u64 > remaining {
            return Err(over_limit());
        }
        self.bytes.set(self.bytes.get() + n as u64);
        Ok(n)
    }
}

impl Limited<'_, BufReader<File>> {
    /// Passes over `n` bytes, reading only the last, which shows that the file
    /// holds them all.
    fn skip(&mut self, n: u64) -> io::Result<()> {
        self.progress.advance(0)?;
        if n > self.limit - self.bytes.get() {
            return Err(over_limit());
        }
        if n > 0 {
            self.inner.seek_relative(n as i64 - 1)?;
            self.inner.read_exact(&mut [0])?;
        }
        self.bytes.set(self.bytes.get() + n);
        Ok(())
    }
}

fn over_limit() -> io::Error {
    io::Error::new(
        io::ErrorKind::FileTooLarge,
        "the archive exceeds the extraction size limit",
    )
}

/// A private, hidden folder beside a job's destination. The job builds its
/// output at `item()`, then `publish` renames it into place without
/// replacing anything. Dropping it removes whatever is still inside, which
/// only this job could have written.
struct Staging(tempfile::TempDir);

impl Staging {
    fn new(parent: &Path) -> Result<Staging, Error> {
        tempfile::Builder::new()
            .prefix(".lark-archive-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(parent)
            .map(Staging)
            .map_err(Error::io("Couldn't write in this folder"))
    }

    /// Where the output goes. Created by the job with normal permissions,
    /// unlike the staging folder itself.
    fn item(&self) -> PathBuf {
        self.0.path().join("item")
    }

    /// Fails with `AlreadyExists` when `to` is taken.
    fn publish(&self, to: &Path) -> io::Result<()> {
        crate::ops::rename_noreplace(&self.item(), to)
    }
}

/// Why extracting these items would be refused, checked before trying.
pub fn problem(items: &[Item]) -> Option<String> {
    items.iter().find_map(|item| {
        let refusal = match item.kind {
            _ if item.escapes => Error::escapes(&item.path),
            Kind::Link => Error::link(&item.path),
            Kind::Other => Error::special(&item.path),
            Kind::File | Kind::Folder => return None,
        };
        Some(refusal.to_string())
    })
}

/// Where extracted entries go. Checks every path before writing.
struct Output<'a> {
    root: &'a Path,
    progress: &'a Progress,
    bytes: Cell<u64>,
}

impl Output<'_> {
    /// Refuses an entry Lark won't extract, before anything is written.
    fn check(&self, name: &str, kind: Kind) -> Result<PathBuf, Error> {
        self.progress.advance(0).map_err(Error::reading)?;
        match kind {
            Kind::File | Kind::Folder => self.place(Path::new(name)),
            Kind::Link => Err(Error::link(name)),
            Kind::Other => Err(Error::special(name)),
        }
    }

    /// The path for `name` under the root. Refuses anything that could
    /// leave it, by this platform's path rules.
    fn place(&self, name: &Path) -> Result<PathBuf, Error> {
        let mut path = self.root.to_path_buf();
        for part in name.components() {
            match part {
                Component::Normal(part) => path.push(part),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(Error::escapes(&name.to_string_lossy()))
                }
            }
        }
        Ok(path)
    }

    /// Creates a listed folder with its stored permissions, kept writable
    /// for its owner so its files can be extracted.
    fn folder(&self, name: &Path, mode: Option<u32>) -> Result<(), Error> {
        let path = self.place(name)?;
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        if let Some(mode) = mode {
            builder.mode(mode & 0o777 | 0o700);
        }
        builder
            .create(&path)
            .map_err(Error::io(format!("Couldn't create {}", name.display())))
    }

    /// Writes a new file from `data`. Refuses a name already written.
    fn file(
        &self,
        name: &Path,
        data: &mut impl Read,
        mode: Option<u32>,
        modified: Option<SystemTime>,
    ) -> Result<u64, Error> {
        let path = self.place(name)?;
        if path == self.root {
            return Err(Error::damaged());
        }
        self.write_file(&path, data, mode, modified)
    }

    fn write_file(
        &self,
        path: &Path,
        data: &mut impl Read,
        mode: Option<u32>,
        modified: Option<SystemTime>,
    ) -> Result<u64, Error> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let failed = || Error::io(format!("Couldn't extract {}", name));
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(failed())?;
        }
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        // The stored permissions, never special bits, narrowed by the umask.
        if let Some(mode) = mode {
            options.mode(mode & 0o777);
        }
        let file = match options.open(path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                return Err(Error::listed_twice(&name))
            }
            opened => opened.map_err(failed())?,
        };
        let mut writer = BufWriter::new(file);
        let mut bounded = Limited {
            inner: data,
            bytes: &self.bytes,
            progress: self.progress,
            limit: MAX_BYTES,
        };
        let written = io::copy(&mut bounded, &mut writer).map_err(failed())?;
        let file = writer.into_inner().map_err(|e| failed()(e.into_error()))?;
        if let Some(time) = modified {
            let _ = file.set_modified(time);
        }
        Ok(written)
    }
}
