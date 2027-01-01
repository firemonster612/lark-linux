//! tar archives, plain or compressed. A tar is a stream, so extraction checks
//! each entry as it reaches it; `super::extract` removes the folder if a
//! later entry is refused.

use std::cell::Cell;
use std::fs::File;
use std::io::{self, BufReader, Cursor, Read, Seek, SeekFrom, Write};
use std::time::{Duration, SystemTime};

use tar::{
    Archive, Builder, Entries, EntryType, GnuExtSparseHeader, Header, HeaderMode, PaxExtensions,
};

use super::compress::{exact, Source};
use super::{
    list_item, Error, Item, Kind, Limited, Output, Progress, Tracked, MAX_BYTES, MAX_ITEMS,
    MAX_LIST_BYTES,
};

const BLOCK: usize = 512;
const MAX_EXTENSION_BYTES: usize = 1024 * 1024;

// tar 0.4.47 buffers GNU and PAX extensions internally. Check their framing
// before giving the crate the header that causes it to read the extension.
struct BoundedHeaders<R> {
    inner: R,
    ready: Cursor<Vec<u8>>,
    remaining: u64,
    pax_size: Option<u64>,
    sparse_blocks: usize,
}

impl<R: Read> BoundedHeaders<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            ready: Cursor::new(Vec::new()),
            remaining: 0,
            pax_size: None,
            sparse_blocks: 0,
        }
    }

    fn next_header(&mut self) -> io::Result<bool> {
        let block = self.ready.get_mut();
        block.resize(BLOCK, 0);
        if self.inner.read(&mut block[..1])? == 0 {
            return Ok(false);
        }
        self.inner.read_exact(&mut block[1..])?;
        self.ready.set_position(0);
        let block = self.ready.get_mut();
        if self.sparse_blocks > 0 {
            let mut sparse = GnuExtSparseHeader::new();
            sparse.as_mut_bytes().copy_from_slice(block);
            self.sparse_blocks = if sparse.is_extended() {
                self.sparse_blocks + 1
            } else {
                0
            };
            if self.sparse_blocks > MAX_EXTENSION_BYTES / BLOCK {
                return Err(extension_too_large());
            }
            return Ok(true);
        }
        if block.iter().all(|&byte| byte == 0) {
            return Ok(true);
        }
        let header = Header::from_byte_slice(block);
        let ty = header.entry_type();
        let extension = ty.is_gnu_longname()
            || ty.is_gnu_longlink()
            || ty.is_pax_local_extensions()
            || ty.is_pax_global_extensions();
        let stored_size = header.entry_size()?;
        let size = if extension {
            if stored_size > MAX_EXTENSION_BYTES as u64 {
                return Err(extension_too_large());
            }
            stored_size
        } else {
            self.pax_size.take().unwrap_or(stored_size)
        };
        if ty.is_gnu_sparse() && header.as_gnu().is_some_and(|gnu| gnu.is_extended()) {
            self.sparse_blocks = 1;
        }
        self.remaining = size
            .checked_next_multiple_of(BLOCK as u64)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "tar entry size overflow"))?;
        if ty.is_pax_local_extensions()
            && (header.as_gnu().is_some() || header.as_ustar().is_some())
        {
            block.resize(BLOCK + size as usize, 0);
            self.inner.read_exact(&mut block[BLOCK..])?;
            self.pax_size = pax_size(&block[BLOCK..]);
            self.remaining -= size;
        }
        Ok(true)
    }
}

impl<R: Read> Read for BoundedHeaders<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.ready.position() < self.ready.get_ref().len() as u64 {
            return self.ready.read(buf);
        }
        if self.remaining == 0 || self.sparse_blocks > 0 {
            return if self.next_header()? {
                self.ready.read(buf)
            } else {
                Ok(0)
            };
        }
        let limit = self.remaining.min(buf.len() as u64) as usize;
        let read = self.inner.read(&mut buf[..limit])?;
        self.remaining -= read as u64;
        Ok(read)
    }
}

impl Seek for BoundedHeaders<Limited<'_, BufReader<File>>> {
    /// Only skips ahead within an entry, as `tar` does to reach the next one.
    /// Returns the position among the bytes handed out.
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let SeekFrom::Current(ahead @ 0..) = to else {
            return Err(io::ErrorKind::Unsupported.into());
        };
        let ahead = ahead as u64;
        let unread = self.ready.get_ref().len() as u64 - self.ready.position();
        let held = ahead.min(unread);
        let skipped = ahead - held;
        self.remaining = self
            .remaining
            .checked_sub(skipped)
            .ok_or(io::ErrorKind::InvalidData)?;
        self.ready.set_position(self.ready.position() + held);
        self.inner.skip(skipped)?;
        Ok(self.inner.bytes.get() - (unread - held))
    }
}

fn extension_too_large() -> io::Error {
    io::Error::new(
        io::ErrorKind::FileTooLarge,
        "tar metadata size limit exceeded",
    )
}

fn pax_size(data: &[u8]) -> Option<u64> {
    for extension in PaxExtensions::new(data) {
        let extension = extension.ok()?;
        if extension.key() == Ok("size") {
            return extension.value().ok()?.parse().ok();
        }
    }
    None
}

/// `None` for metadata entries that hold no file.
fn kind(entry_type: EntryType) -> Option<Kind> {
    Some(match entry_type {
        EntryType::XGlobalHeader | EntryType::XHeader => return None,
        t if t.is_file() || t.is_contiguous() => Kind::File,
        t if t.is_dir() => Kind::Folder,
        t if t.is_symlink() || t.is_hard_link() => Kind::Link,
        _ => Kind::Other,
    })
}

/// A tar reader that bounds metadata and stops after `MAX_BYTES` of input.
fn bounded<'a, R: Read>(
    reader: R,
    bytes: &'a Cell<u64>,
    progress: &'a Progress,
) -> Archive<BoundedHeaders<Limited<'a, R>>> {
    Archive::new(BoundedHeaders::new(Limited {
        inner: reader,
        bytes,
        progress,
        limit: MAX_BYTES,
    }))
}

pub(super) fn list(reader: impl Read, progress: &Progress) -> Result<Vec<Item>, Error> {
    let bytes = Cell::new(0);
    let mut archive = bounded(reader, &bytes, progress);
    items(archive.entries().map_err(Error::reading)?)
}

/// Lists an uncompressed tar without reading the files in it.
pub(super) fn list_plain(file: BufReader<File>, progress: &Progress) -> Result<Vec<Item>, Error> {
    let bytes = Cell::new(0);
    let mut archive = bounded(file, &bytes, progress);
    items(archive.entries_with_seek().map_err(Error::reading)?)
}

fn items<R: Read>(entries: Entries<R>) -> Result<Vec<Item>, Error> {
    let mut items = Vec::new();
    let mut used = 0;
    for entry in entries {
        let entry = entry.map_err(Error::reading)?;
        let Some(kind) = kind(entry.header().entry_type()) else {
            continue;
        };
        if items.len() == MAX_ITEMS {
            return Err(Error::too_many_entries());
        }
        let name = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
        let item = Item::new(&name, kind, entry.size());
        list_item(&mut items, &mut used, item, MAX_LIST_BYTES)?;
    }
    Ok(items)
}

pub(super) fn extract(reader: impl Read, out: &Output) -> Result<(), Error> {
    let bytes = Cell::new(0);
    let mut archive = bounded(reader, &bytes, out.progress);
    for (index, entry) in archive.entries().map_err(Error::reading)?.enumerate() {
        if index == MAX_ITEMS {
            return Err(Error::too_many_entries());
        }
        let mut entry = entry.map_err(Error::reading)?;
        let header = entry.header();
        let Some(kind) = kind(header.entry_type()) else {
            continue;
        };
        let path = entry.path().map_err(Error::reading)?.into_owned();
        out.check(&path.to_string_lossy(), kind)?;
        if kind == Kind::Folder {
            out.folder(&path, header.mode().ok())?;
        } else {
            let mode = header.mode().ok();
            let modified = header
                .mtime()
                .ok()
                .and_then(|secs| SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(secs)));
            out.file(&path, &mut entry, mode, modified)?;
        }
    }
    // Read through the compression footer so a truncated or corrupt stream
    // can't publish just because the tar end marker was already decoded.
    io::copy(&mut archive.into_inner().inner, &mut io::sink()).map_err(Error::reading)?;
    Ok(())
}

/// Appends `sources` and returns the writer, which still needs finishing.
pub(super) fn write<W: Write>(
    writer: W,
    sources: &[Source],
    progress: &Progress,
) -> Result<W, Error> {
    let mut tar = Builder::new(writer);
    for source in sources {
        let failed = || Error::io(format!("Couldn't add {}", source.path.display()));
        let mut header = Header::new_gnu();
        header.set_metadata_in_mode(&source.meta, HeaderMode::Complete);
        if source.is_dir() {
            tar.append_data(&mut header, &source.name, io::empty())
                .map_err(failed())?;
        } else {
            let file = File::open(&source.path).map_err(failed())?;
            let data = Tracked::new(exact(file, source.size(), &source.path), progress);
            tar.append_data(&mut header, &source.name, data)
                .map_err(failed())?;
        }
    }
    tar.into_inner()
        .map_err(Error::io("Couldn't write the archive"))
}
