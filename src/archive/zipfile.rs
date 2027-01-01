//! ZIP archives. Walk the central directory without keeping an index in memory.

use std::collections::HashSet;
use std::fs::{self, File, Metadata};
use std::io::{self, BufReader, Read, Seek, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{Datelike, Local, TimeZone, Timelike};
use zip::read::ZipFileEntry;
use zip::result::ZipError;
use zip::unstable::read::ZipIterable;
use zip::write::{SimpleFileOptions, ZipWriter};
use zip::{CompressionMethod, DateTime};

use super::compress::{exact, Source};
use super::{
    keep_listing_bytes, list_item, Error, Item, Kind, Output, Progress, Tracked, MAX_BYTES,
    MAX_ITEMS, MAX_LIST_BYTES,
};

fn read_error(e: ZipError) -> Error {
    match e {
        ZipError::Io(e) => Error::reading(e),
        ZipError::UnsupportedArchive(ZipError::PASSWORD_REQUIRED) | ZipError::InvalidPassword => {
            Error::password_protected()
        }
        ZipError::UnsupportedArchive(what) => Error::Refused(format!(
            "Lark can't open this archive: {}.",
            what.to_lowercase()
        )),
        ZipError::CompressionMethodNotSupported(_) => {
            Error::Refused("This archive uses a compression method Lark doesn't support.".into())
        }
        _ => Error::damaged(),
    }
}

fn open<R: Read + Seek>(reader: R) -> Result<ZipIterable<R>, Error> {
    let zip = ZipIterable::try_new(reader, Default::default()).map_err(read_error)?;
    if zip.len() > MAX_ITEMS {
        return Err(Error::too_many_entries());
    }
    Ok(zip)
}

fn kind(file: &ZipFileEntry<'_>) -> Kind {
    // Archives made off Unix often store no file type at all.
    let file_type = file.unix_mode().map_or(0, |m| m & 0o170000);
    if file.is_dir() {
        Kind::Folder
    } else if file.is_symlink() {
        Kind::Link
    } else if file_type == 0 || file_type == 0o100000 {
        Kind::File
    } else {
        Kind::Other
    }
}

pub(super) fn list<R: Read + Seek>(reader: R, progress: &Progress) -> Result<Vec<Item>, Error> {
    let mut zip = open(reader)?;
    let mut items = Vec::new();
    let mut used = 0;
    for file in zip.files().map_err(read_error)? {
        progress.advance(0).map_err(Error::reading)?;
        let file = file.map_err(read_error)?;
        let item = Item::new(&file.name().map_err(read_error)?, kind(&file), file.size());
        list_item(&mut items, &mut used, item, MAX_LIST_BYTES)?;
    }
    Ok(items)
}

pub(super) fn extract(archive: &Path, out: &Output) -> Result<(), Error> {
    let stamp = |meta: Metadata| {
        (
            meta.dev(),
            meta.ino(),
            meta.len(),
            (meta.mtime(), meta.mtime_nsec()),
            (meta.ctime(), meta.ctime_nsec()),
        )
    };
    let input = super::open(archive)?;
    let before = input.metadata().map(stamp).map_err(Error::reading)?;
    let mut zip = open(BufReader::new(&input))?;
    let mut total = 0u64;
    let mut names = HashSet::new();
    let mut used = 0;
    for file in zip.files().map_err(read_error)? {
        out.progress.advance(0).map_err(Error::reading)?;
        let file = file.map_err(read_error)?;
        if file.encrypted() {
            return Err(Error::password_protected());
        }
        let name = file.name().map_err(read_error)?;
        let normalized = out.check(&name, kind(&file))?;
        keep_listing_bytes(
            &mut used,
            size_of::<PathBuf>() + normalized.capacity(),
            MAX_LIST_BYTES,
        )?;
        if !names.insert(normalized) {
            return Err(Error::listed_twice(&name));
        }
        total = total
            .checked_add(file.size())
            .filter(|&bytes| bytes <= MAX_BYTES)
            .ok_or_else(Error::size_limit)?;
    }
    out.progress.start(total);
    #[cfg(test)]
    if let Some(rewrite) = super::tests::ZIP_AFTER_PREFLIGHT.take() {
        rewrite(archive);
    }
    let files = zip.files().map_err(read_error)?;
    while let Some(file) = files.next() {
        let file = file.map_err(read_error)?;
        let name = file.name().map_err(read_error)?.into_owned();
        let path = Path::new(&name);
        let kind = kind(&file);
        let normalized = out.check(&name, kind)?;
        if !names.remove(&normalized) {
            return Err(Error::damaged());
        }
        let size = file.size();
        total = total.checked_sub(size).ok_or_else(Error::size_limit)?;
        let (mode, modified) = (file.unix_mode(), file.last_modified().and_then(local_time));
        let file = file
            .with_reader(files.reader_mut(), Default::default())
            .map_err(read_error)?;
        let mut data = Tracked::new(file, out.progress);
        let written = if kind == Kind::Folder {
            let written = io::copy(&mut data, &mut io::sink()).map_err(Error::reading)?;
            out.folder(path, mode)?;
            written
        } else {
            out.file(path, &mut data, mode, modified)
                .map_err(|error| match error {
                    Error::Io { ref source, .. }
                        if matches!(
                            source.kind(),
                            io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
                        ) =>
                    {
                        Error::damaged()
                    }
                    error => error,
                })?
        };
        if written != size {
            return Err(Error::damaged());
        }
    }
    let opened = input.metadata().map(stamp).map_err(Error::reading)?;
    let named = fs::metadata(archive).map(stamp).ok();
    if opened != before || named != Some(before) {
        return Err(Error::Refused(
            "The archive changed while extracting".into(),
        ));
    }
    if total != 0 {
        return Err(Error::damaged());
    }
    Ok(())
}

/// ZIP stores local wall-clock time without a zone.
fn local_time(time: DateTime) -> Option<SystemTime> {
    let local = Local
        .with_ymd_and_hms(
            time.year().into(),
            time.month().into(),
            time.day().into(),
            time.hour().into(),
            time.minute().into(),
            time.second().into(),
        )
        .earliest()?;
    Some(local.into())
}

fn zip_time(time: SystemTime) -> Option<DateTime> {
    let local = chrono::DateTime::<Local>::from(time);
    DateTime::from_date_and_time(
        u16::try_from(local.year()).ok()?,
        local.month() as u8,
        local.day() as u8,
        local.hour() as u8,
        local.minute() as u8,
        local.second() as u8,
    )
    .ok()
}

pub(super) fn write<W: Write + Seek>(
    writer: W,
    sources: &[Source],
    progress: &Progress,
) -> Result<(), Error> {
    let write_error = |e: ZipError| match e {
        ZipError::Io(e) => Error::io("Couldn't write the archive")(e),
        other => Error::Refused(format!("Couldn't write the archive: {other}.")),
    };
    let mut zip = ZipWriter::new(writer);
    for source in sources {
        let name = source.name.to_str().ok_or_else(|| {
            Error::Refused(format!(
                "{} has a name ZIP can't store. Try tar instead.",
                source.path.display()
            ))
        })?;
        // ZIP wants `/` on every platform.
        let name = name.replace(std::path::MAIN_SEPARATOR, "/");
        let mut options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .large_file(source.size() >= u32::MAX as u64);
        if let Some(time) = source.meta.modified().ok().and_then(zip_time) {
            options = options.last_modified_time(time);
        }
        options = options.unix_permissions(source.meta.mode() & 0o777);
        if source.is_dir() {
            zip.add_directory(name, options).map_err(write_error)?;
            continue;
        }
        zip.start_file(name, options).map_err(write_error)?;
        let failed = || Error::io(format!("Couldn't add {}", source.path.display()));
        let file = File::open(&source.path).map_err(failed())?;
        let mut data = Tracked::new(exact(file, source.size(), &source.path), progress);
        io::copy(&mut data, &mut zip).map_err(failed())?;
    }
    zip.finish()
        .map_err(write_error)?
        .flush()
        .map_err(Error::io("Couldn't write the archive"))
}
