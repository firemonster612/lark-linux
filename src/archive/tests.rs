//! Every test works inside its own folder under the system temp directory.

use super::*;
use flate2::{write::GzEncoder, Compression};
use std::io::Write;
use std::sync::atomic::AtomicU32;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("lark-archive-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Scratch(fs::canonicalize(dir).unwrap())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Lists everything under `root` as (relative path, contents or None for a folder).
fn tree(root: &Path) -> Vec<(String, Option<Vec<u8>>)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if path.is_dir() {
                out.push((rel, None));
                stack.push(path);
            } else {
                out.push((rel, Some(fs::read(&path).unwrap())));
            }
        }
    }
    out.sort();
    out
}

/// A folder with binary, empty, nested, unicode and executable files.
fn sample(dir: &Path) -> PathBuf {
    let root = dir.join("photos");
    fs::create_dir_all(root.join("trip/empty")).unwrap();
    fs::write(
        root.join("bytes.bin"),
        (0..=255u8).cycle().take(70_000).collect::<Vec<_>>(),
    )
    .unwrap();
    fs::write(root.join("empty.txt"), b"").unwrap();
    fs::write(root.join("trip/naïve café.txt"), "héllo\n").unwrap();
    fs::write(root.join("run.sh"), "#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    }
    root
}

#[test]
fn round_trips_every_format() {
    for format in Format::ALL {
        let s = Scratch::new();
        let source = sample(&s.0);
        let dest = s.0.join(format!("out.{}", format.extension()));
        compress(
            std::slice::from_ref(&source),
            &dest,
            format,
            &Progress::default(),
        )
        .unwrap();

        let items = list(&dest, &Progress::default()).unwrap();
        assert!(items
            .iter()
            .any(|i| i.path == "photos/trip/naïve café.txt" && i.size == 7));
        assert!(items
            .iter()
            .any(|i| i.path == "photos/trip/empty" && i.kind == Kind::Folder));

        let progress = Progress::default();
        let out = extract(&dest, &progress).unwrap().to;
        assert_eq!(out, s.0.join("out"), "{format:?}");
        assert!(progress.fraction().unwrap() > 0.9, "{format:?}");
        assert_eq!(tree(&out.join("photos")), tree(&source), "{format:?}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(out.join("photos/run.sh"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o111, 0o111, "{format:?}");
        }
    }
}

#[test]
fn never_overwrites() {
    let s = Scratch::new();
    let source = sample(&s.0);
    let dest = s.0.join("photos.zip");
    fs::write(&dest, "keep").unwrap();
    let err = compress(
        std::slice::from_ref(&source),
        &dest,
        Format::Zip,
        &Progress::default(),
    )
    .unwrap_err();
    assert!(matches!(err, Error::Refused(_)), "{err}");
    assert_eq!(fs::read(&dest).unwrap(), b"keep");

    assert_eq!(
        suggest_name(std::slice::from_ref(&source), Format::Zip),
        "photos (1)"
    );
    assert_eq!(
        suggest_name(std::slice::from_ref(&source), Format::Tar),
        "photos"
    );

    // The source folder already takes the name "photos".
    let tar = s.0.join("photos.tar");
    compress(
        std::slice::from_ref(&source),
        &tar,
        Format::Tar,
        &Progress::default(),
    )
    .unwrap();
    let before = tree(&source);
    let out = extract(&tar, &Progress::default()).unwrap().to;
    assert_eq!(out, s.0.join("photos (1)"));
    assert_eq!(tree(&source), before);
}

fn zip_with(dir: &Path, build: impl FnOnce(&mut ZipWriter)) -> PathBuf {
    let path = dir.join("evil.zip");
    let mut zip = ::zip::ZipWriter::new(File::create(&path).unwrap());
    build(&mut zip);
    zip.finish().unwrap();
    path
}

type ZipWriter = ::zip::ZipWriter<File>;

thread_local! {
    pub(super) static ZIP_AFTER_PREFLIGHT: Cell<Option<fn(&Path)>> = const { Cell::new(None) };
}

fn zip_file(zip: &mut ZipWriter, name: &str) {
    zip.start_file(name, ::zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"pwned").unwrap();
}

#[test]
fn refuses_zip_rewritten_after_preflight() {
    fn write_sample(dir: &Path, data: &[u8]) -> PathBuf {
        zip_with(dir, |zip| {
            let options = ::zip::write::SimpleFileOptions::default()
                .compression_method(::zip::CompressionMethod::Stored);
            zip.start_file("file.txt", options).unwrap();
            zip.write_all(data).unwrap();
        })
    }

    let scratch = Scratch::new();
    let archive = write_sample(&scratch.0, b"first");
    File::open(&archive)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH)
        .unwrap();
    ZIP_AFTER_PREFLIGHT.set(Some(|path| {
        write_sample(path.parent().unwrap(), b"later");
    }));

    let error = extract(&archive, &Progress::default()).unwrap_err();
    assert_eq!(error.to_string(), "The archive changed while extracting");
    assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
}

#[test]
fn refuses_oversized_zip_count_before_reading_members() {
    use std::io::{Seek, SeekFrom};

    let scratch = Scratch::new();
    let path = scratch.0.join("oversized.zip");
    let mut file = File::create(&path).unwrap();
    let count = 200_001u64;
    let directory = 128u64;
    let bytes = count * 46;
    let end = directory + bytes;
    file.seek(SeekFrom::Start(directory)).unwrap();
    file.write_all(b"PK\x01\x02").unwrap();
    file.seek(SeekFrom::Start(end)).unwrap();

    let mut footer = [0; 98];
    footer[..4].copy_from_slice(b"PK\x06\x06");
    footer[4..12].copy_from_slice(&44u64.to_le_bytes());
    footer[12..16].copy_from_slice(&[45, 0, 45, 0]);
    footer[24..32].copy_from_slice(&count.to_le_bytes());
    footer[32..40].copy_from_slice(&count.to_le_bytes());
    footer[40..48].copy_from_slice(&bytes.to_le_bytes());
    footer[48..56].copy_from_slice(&directory.to_le_bytes());
    footer[56..60].copy_from_slice(b"PK\x06\x07");
    footer[64..72].copy_from_slice(&end.to_le_bytes());
    footer[72] = 1;
    footer[76..80].copy_from_slice(b"PK\x05\x06");
    footer[84..88].fill(0xff);
    footer[88..92].copy_from_slice(&(bytes as u32).to_le_bytes());
    footer[92..96].copy_from_slice(&(directory as u32).to_le_bytes());
    file.write_all(&footer).unwrap();

    let error = list(&path, &Progress::default()).unwrap_err();
    assert!(error.to_string().contains("too many entries"), "{error}");
}

#[test]
fn listing_budget_fits_190_000_long_paths_in_every_format() {
    // Tar and ZIP listings keep `Item`s; ZIP extraction keeps `PathBuf`s.
    for entry_size in [size_of::<Item>(), size_of::<PathBuf>()] {
        let mut used = 0;
        keep_listing_bytes(&mut used, 190_000 * (entry_size + 354), MAX_LIST_BYTES).unwrap();
    }
    let mut used = 256 * 1024 * 1024;
    assert!(keep_listing_bytes(&mut used, 1, MAX_LIST_BYTES).is_err());
}

#[test]
fn refuses_oversized_tar_pax_before_reading_its_payload() {
    let mut header = tar::Header::new_ustar();
    header.set_path("PaxHeader").unwrap();
    header.set_entry_type(tar::EntryType::XHeader);
    header.set_size((1 << 20) + 1);
    header.set_cksum();
    let reader = header.as_bytes().as_slice().chain(io::repeat(b'x'));
    let error = tarball::list(reader.take(1024), &Progress::default()).unwrap_err();
    assert!(error.to_string().contains("metadata size limit"), "{error}");
}

#[test]
fn refuses_zip_member_shorter_than_declared() {
    let scratch = Scratch::new();
    let archive = zip_with(&scratch.0, |z| zip_file(z, "short.txt"));
    let mut bytes = fs::read(&archive).unwrap();
    let central = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    bytes[central + 24..central + 28].copy_from_slice(&7u32.to_le_bytes());
    fs::write(&archive, bytes).unwrap();
    let error = extract(&archive, &Progress::default()).unwrap_err();
    assert_eq!(error.to_string(), Error::damaged().to_string());
    assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
}

#[test]
fn refuses_zip_duplicate_directory_names_after_normalization() {
    let scratch = Scratch::new();
    let archive = zip_with(&scratch.0, |z| {
        let options = ::zip::write::SimpleFileOptions::default();
        z.add_directory("a/b/", options).unwrap();
        z.add_directory("a//b/", options).unwrap();
    });
    let error = extract(&archive, &Progress::default()).unwrap_err();
    assert!(error.to_string().contains("more than once"), "{error}");
    assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
}

#[test]
fn refuses_identical_zip_names_in_the_central_directory() {
    let scratch = Scratch::new();
    let archive = zip_with(&scratch.0, |z| {
        zip_file(z, "a.txt");
        zip_file(z, "b.txt");
    });
    let mut bytes = fs::read(&archive).unwrap();
    let name = bytes.windows(5).rposition(|w| w == b"b.txt").unwrap();
    bytes[name] = b'a';
    fs::write(&archive, bytes).unwrap();
    let error = extract(&archive, &Progress::default()).unwrap_err();
    assert!(error.to_string().contains("more than once"), "{error}");
    assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
}

#[test]
fn bounded_tar_headers_keep_pax_path_and_size() {
    let scratch = Scratch::new();
    let path = scratch.0.join("pax.tar");
    let mut archive = tar::Builder::new(File::create(&path).unwrap());
    let first_attr = vec![b'a'; 48 * 1024];
    let second_attr = vec![b'b'; 25 * 1024];
    archive
        .append_pax_extensions([
            ("path", b"pax.txt".as_slice()),
            ("size", b"513"),
            ("SCHILY.xattr.user.first", &first_attr),
            ("SCHILY.xattr.user.second", &second_attr),
        ])
        .unwrap();
    let mut header = tar::Header::new_ustar();
    header.set_mode(0o644);
    header.set_size(0);
    archive
        .append_data(&mut header, "header.txt", &[7; 513][..])
        .unwrap();
    header.set_size(4);
    archive
        .append_data(&mut header, "next.txt", &b"next"[..])
        .unwrap();
    archive.finish().unwrap();

    let items = list(&path, &Progress::default()).unwrap();
    assert_eq!(
        items
            .iter()
            .map(|item| item.path.as_str())
            .collect::<Vec<_>>(),
        ["pax.txt", "next.txt"]
    );
    let out = extract(&path, &Progress::default()).unwrap().to;
    assert_eq!(fs::read(out.join("pax.txt")).unwrap(), [7; 513]);
    assert_eq!(fs::read(out.join("next.txt")).unwrap(), b"next");
}

#[test]
fn lists_tar_with_more_than_64_mib_of_pax_metadata() {
    let scratch = Scratch::new();
    let path = scratch.0.join("xattrs.tar");
    let mut archive = tar::Builder::new(File::create(&path).unwrap());
    let value = vec![b'x'; 62 * 1024];
    for index in 0..360 {
        archive
            .append_pax_extensions([
                ("SCHILY.xattr.user.first", value.as_slice()),
                ("SCHILY.xattr.user.second", value.as_slice()),
                ("SCHILY.xattr.user.third", value.as_slice()),
            ])
            .unwrap();
        let mut header = tar::Header::new_ustar();
        header.set_mode(0o644);
        header.set_size(1);
        archive
            .append_data(&mut header, format!("{index}.txt"), &b"x"[..])
            .unwrap();
    }
    archive.finish().unwrap();

    let items = list(&path, &Progress::default()).unwrap();
    assert_eq!(items.len(), 360);
    assert_eq!(items.last().unwrap().path, "359.txt");
}

/// Builds a tar whose header names are written raw, bypassing the tar
/// crate's own checks.
fn tar_with(dir: &Path, entries: &[(&str, EntryKind)]) -> PathBuf {
    let path = dir.join("evil.tar");
    let mut tar = tar::Builder::new(File::create(&path).unwrap());
    for (name, kind) in entries {
        let mut header = tar::Header::new_old();
        header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
        header.set_mode(0o644);
        let data: &[u8] = match kind {
            EntryKind::File => {
                header.set_entry_type(tar::EntryType::Regular);
                b"pwned"
            }
            EntryKind::Symlink => {
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_link_name("/etc").unwrap();
                b""
            }
        };
        header.set_size(data.len() as u64);
        header.set_cksum();
        tar.append(&header, data).unwrap();
    }
    tar.finish().unwrap();
    path
}

enum EntryKind {
    File,
    Symlink,
}

/// Extraction fails with a refusal and leaves nothing behind.
fn assert_refused(dir: &Path, archive: &Path) {
    let before = tree(dir);
    let err = extract(archive, &Progress::default()).unwrap_err();
    assert!(matches!(err, Error::Refused(_)), "{err}");
    assert_eq!(tree(dir), before);
    assert!(!dir.parent().unwrap().join("pwned.txt").exists());
}

#[test]
fn refuses_traversal_and_links() {
    let zips: [fn(&mut ZipWriter); 4] = [
        |z| zip_file(z, "../pwned.txt"),
        |z| zip_file(z, "/tmp/pwned.txt"),
        |z| zip_file(z, "ok/../../pwned.txt"),
        |z| {
            let options = ::zip::write::SimpleFileOptions::default();
            z.add_symlink("link", "/etc", options).unwrap();
            zip_file(z, "link/passwd");
        },
    ];
    for build in zips {
        let s = Scratch::new();
        let archive = zip_with(&s.0, build);
        assert!(problem(&list(&archive, &Progress::default()).unwrap()).is_some());
        assert_refused(&s.0, &archive);
    }

    let tars: [&[(&str, EntryKind)]; 3] = [
        &[("../pwned.txt", EntryKind::File)],
        // A later bad entry still removes the files already written.
        &[
            ("fine.txt", EntryKind::File),
            ("/tmp/pwned.txt", EntryKind::File),
        ],
        &[
            ("link", EntryKind::Symlink),
            ("link/passwd", EntryKind::File),
        ],
    ];
    for entries in tars {
        let s = Scratch::new();
        let archive = tar_with(&s.0, entries);
        assert!(problem(&list(&archive, &Progress::default()).unwrap()).is_some());
        assert_refused(&s.0, &archive);
    }
}

#[test]
fn refuses_duplicate_entries() {
    let s = Scratch::new();
    let archive = tar_with(
        &s.0,
        &[("a.txt", EntryKind::File), ("a.txt", EntryKind::File)],
    );
    assert_refused(&s.0, &archive);
}

#[cfg(unix)]
#[test]
fn compress_refuses_links() {
    let s = Scratch::new();
    let source = sample(&s.0);
    std::os::unix::fs::symlink("/etc", source.join("trip/etc")).unwrap();
    let dest = s.0.join("out.tar");
    let err = compress(&[source], &dest, Format::Tar, &Progress::default()).unwrap_err();
    assert!(matches!(err, Error::Refused(_)), "{err}");
    assert!(!dest.exists());
}

#[test]
fn cancel_removes_partial_output() {
    let s = Scratch::new();
    let source = sample(&s.0);
    let progress = Progress::default();
    progress.cancel();
    let dest = s.0.join("out.tar.gz");
    let err = compress(
        std::slice::from_ref(&source),
        &dest,
        Format::TarGz,
        &progress,
    )
    .unwrap_err();
    assert!(matches!(err, Error::Cancelled), "{err}");
    assert!(!dest.exists());

    compress(&[source], &dest, Format::TarGz, &Progress::default()).unwrap();
    let err = extract(&dest, &progress).unwrap_err();
    assert!(matches!(err, Error::Cancelled), "{err}");
    assert!(!s.0.join("out").exists());
}

#[test]
fn a_plain_tar_lists_like_a_compressed_one_and_notices_a_missing_end() {
    let s = Scratch::new();
    let plain = s.0.join("mixed.tar");
    let mut tar = tar::Builder::new(File::create(&plain).unwrap());
    for (i, size) in [0, 1, 511, 512, 513, 9_000, 100_000]
        .into_iter()
        .enumerate()
    {
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o644);
        header.set_size(size);
        // Every other name is too long for a header, so it has an entry of its own.
        let name = format!("{}{i}.bin", "folder/".repeat(i % 2 * 20));
        tar.append_data(&mut header, name, io::repeat(b'x').take(size))
            .unwrap();
    }
    tar.finish().unwrap();
    drop(tar);
    let data = fs::read(&plain).unwrap();
    let compressed = s.0.join("mixed.tar.gz");
    fs::write(&compressed, encode(Codec::Gzip, &data)).unwrap();
    let items = list(&plain, &Progress::default()).unwrap();
    assert_eq!(items, list(&compressed, &Progress::default()).unwrap());
    let sizes: Vec<_> = items.iter().map(|i| i.size).collect();
    assert_eq!(sizes, [0, 1, 511, 512, 513, 9_000, 100_000]);

    // Cut inside the last file, then right after its header.
    for cut in [50_000, 101_000 + 1024] {
        fs::write(&plain, &data[..data.len() - cut]).unwrap();
        let error = list(&plain, &Progress::default()).unwrap_err();
        assert!(error.to_string().contains("damaged"), "{error}");
    }
}

#[test]
fn cancel_stops_listing_every_format() {
    let s = Scratch::new();
    let source = sample(&s.0);
    let cancelled = Progress::default();
    cancelled.cancel();
    for format in Format::ALL {
        let archive = s.0.join(format!("out.{}", format.extension()));
        compress(
            std::slice::from_ref(&source),
            &archive,
            format,
            &Progress::default(),
        )
        .unwrap();
        let result = list(&archive, &cancelled);
        assert!(matches!(result, Err(Error::Cancelled)), "{format:?}");
    }
}

#[test]
fn damaged_archives_explain_themselves() {
    let s = Scratch::new();
    for name in ["bad.zip", "bad.tar.gz"] {
        let path = s.0.join(name);
        fs::write(&path, b"not an archive at all").unwrap();
        let message = list(&path, &Progress::default()).unwrap_err().to_string();
        assert!(message.contains("damaged"), "{name}: {message}");
    }
}

#[test]
fn names_and_children() {
    assert_eq!(Format::of(Path::new("A.TGZ")), Some(Format::TarGz));
    assert_eq!(Format::of(Path::new("a.tar.gz")), Some(Format::TarGz));
    assert_eq!(Format::of(Path::new(".zip")), None);
    assert_eq!(Format::of(Path::new("a.rar")), None);
    assert_eq!(stem("Photos.Tar.Gz"), "Photos");
    assert_eq!(stem("notes.txt"), "notes.txt");

    let items = [
        Item::new("./b/deep/x.txt", Kind::File, 1),
        Item::new("a.txt", Kind::File, 2),
        Item::new("b/", Kind::Folder, 0),
        Item::new("C/", Kind::Folder, 0),
    ];
    let names = |folder| {
        children(&items, folder)
            .iter()
            .map(|i| i.path.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(""), ["b", "C", "a.txt"]);
    assert_eq!(names("b"), ["b/deep"]);
    assert_eq!(names("b/deep"), ["b/deep/x.txt"]);
}

#[cfg(unix)]
#[test]
fn keeps_restrictive_modes_without_special_bits() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o7777;
    let set = |p: &Path, m: u32| fs::set_permissions(p, fs::Permissions::from_mode(m)).unwrap();
    for format in Format::ALL {
        let s = Scratch::new();
        let source = s.0.join("modes");
        fs::create_dir_all(source.join("private")).unwrap();
        fs::write(source.join("secret"), "x").unwrap();
        fs::write(source.join("setuid"), "x").unwrap();
        set(&source.join("secret"), 0o600);
        set(&source.join("setuid"), 0o4755);
        set(&source.join("private"), 0o700);
        let dest = s.0.join(format!("modes.{}", format.extension()));
        compress(&[source], &dest, format, &Progress::default()).unwrap();
        let out = extract(&dest, &Progress::default())
            .unwrap()
            .to
            .join("modes");
        assert_eq!(mode(&out.join("secret")), 0o600, "{format:?}");
        assert_eq!(mode(&out.join("setuid")) & 0o7100, 0o100, "{format:?}");
        assert_eq!(mode(&out.join("private")) & 0o077, 0, "{format:?}");
    }
}

#[cfg(unix)]
#[test]
fn new_archives_are_private() {
    use std::os::unix::fs::PermissionsExt;
    for format in Format::ALL {
        let s = Scratch::new();
        let source = s.0.join("shared.txt");
        fs::write(&source, "x").unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(0o644)).unwrap();
        let dest = s.0.join(format!("shared.{}", format.extension()));
        compress(&[source], &dest, format, &Progress::default()).unwrap();
        let mode = fs::metadata(&dest).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "{format:?}");
    }
}

#[test]
fn a_source_that_shrinks_fails_the_archive() {
    let s = Scratch::new();
    let source = sample(&s.0);
    let items = compress::collect(std::slice::from_ref(&source)).unwrap();
    fs::write(source.join("bytes.bin"), b"short").unwrap();
    let progress = Progress::default();
    let tar = tarball::write(Vec::new(), &items, &progress).map(drop);
    let zip = zipfile::write(io::Cursor::new(Vec::new()), &items, &progress);
    for result in [tar, zip] {
        let message = result.unwrap_err().to_string();
        assert!(message.contains("got shorter"), "{message}");
    }
}

#[test]
fn extraction_staging_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new();
    let staging = Staging::new(&scratch.0).unwrap();
    let mode = fs::metadata(staging.item().parent().unwrap())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
}

#[test]
fn publishing_never_replaces() {
    let s = Scratch::new();
    let dest = s.0.join("taken.zip");
    fs::write(&dest, "keep").unwrap();
    let staging = Staging::new(&s.0).unwrap();
    fs::write(staging.item(), "new").unwrap();
    let err = staging.publish(&dest).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    drop(staging);
    assert_eq!(fs::read(&dest).unwrap(), b"keep");
    assert_eq!(
        tree(&s.0),
        [("taken.zip".to_string(), Some(b"keep".to_vec()))]
    );
}

#[test]
fn replacing_an_extraction_before_recording_keeps_it_out_of_undo() {
    let scratch = Scratch::new();
    let archive = tar_with(&scratch.0, &[("original.txt", EntryKind::File)]);
    let placed = extract(&archive, &Progress::default()).unwrap();
    assert!(matches!(
        extraction_undo(placed.clone()),
        Some(Change::Trash(_))
    ));

    fs::rename(&placed.to, scratch.0.join("extracted")).unwrap();
    fs::create_dir(&placed.to).unwrap();
    let replacement = placed.to.join("replacement.txt");
    fs::write(&replacement, "keep").unwrap();
    assert!(extraction_undo(placed).is_none());
    assert_eq!(fs::read(replacement).unwrap(), b"keep");
}

#[test]
fn refuses_fifo_without_waiting_for_a_writer() {
    let scratch = Scratch::new();
    let fifo = scratch.0.join("pipe.tar");
    let path = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    let (send, receive) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        send.send(extract(&fifo, &Progress::default())).unwrap();
    });
    let error = receive
        .recv_timeout(std::time::Duration::from_secs(2))
        .expect("extract waited for a FIFO writer")
        .unwrap_err();
    worker.join().unwrap();
    assert!(error.to_string().contains("regular file"), "{error}");
    assert!(!scratch.0.join("pipe").exists());
}

#[test]
fn stops_helpers_that_exceed_the_staging_entry_limit() {
    if external::write_rules()
        .and_then(landlock::Ruleset::create)
        .is_err()
    {
        eprintln!("Skipping the helper limit test. Landlock is unavailable.");
        return;
    }
    let scratch = Scratch::new();
    let staging = Staging::new(&scratch.0).unwrap();
    let root = staging.item();
    let temporary = root.with_file_name("scratch");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&temporary).unwrap();
    let mut helper = std::process::Command::new("/bin/sh");
    helper.args([
        "-c",
        "mkdir packed; printf 12345678 > packed/a; chmod 400 packed; \
             printf 12345678 > \"$TMPDIR/b\"; sleep 2; printf late > late",
    ]);
    let error = external::run(
        &mut helper,
        &root,
        &temporary,
        10,
        (100, 2),
        &Progress::default(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("too many entries"), "{error}");
    assert!(!root.join("late").exists());
    drop(staging);
    assert!(tree(&scratch.0).is_empty());
}

#[test]
fn enforces_the_7z_staging_byte_limit() {
    if external::write_rules()
        .and_then(landlock::Ruleset::create)
        .is_err()
    {
        eprintln!("Skipping the 7z byte limit test. Landlock is unavailable.");
        return;
    }
    let scratch = Scratch::new();
    fs::write(scratch.0.join("a"), b"123456789").unwrap();
    fs::write(scratch.0.join("b"), b"abcdefgh").unwrap();
    let archive = scratch.0.join("limit.7z");
    let Some(program) = write_7z_fixture(&archive, &["a"]) else {
        eprintln!("Skipping the 7z byte limit test. 7-Zip is unavailable.");
        return;
    };
    let run = |root: &Path| {
        let temporary = root.with_file_name("scratch");
        fs::create_dir(root).unwrap();
        fs::create_dir(&temporary).unwrap();
        let mut helper = std::process::Command::new(program);
        helper
            .args(external::SEVEN_ZIP_EXTRACT)
            .arg(&archive)
            .stdout(std::process::Stdio::null());
        external::run(
            &mut helper,
            root,
            &temporary,
            10,
            (12, 10),
            &Progress::default(),
        )
    };

    let staging = Staging::new(&scratch.0).unwrap();
    let root = staging.item();
    run(&root).unwrap();
    assert_eq!(fs::read(root.join("a")).unwrap(), b"123456789");
    drop(staging);

    assert_eq!(write_7z_fixture(&archive, &["b"]), Some(program));
    let staging = Staging::new(&scratch.0).unwrap();
    let root = staging.item();
    let error = run(&root).unwrap_err();
    assert!(
        error.to_string().contains("extraction size limit"),
        "{error}"
    );
    drop(staging);
    assert!(!root.parent().unwrap().exists());
}

fn encode(codec: Codec, data: &[u8]) -> Vec<u8> {
    match codec {
        Codec::Gzip => {
            let mut writer = GzEncoder::new(Vec::new(), Compression::default());
            writer.write_all(data).unwrap();
            writer.finish().unwrap()
        }
        Codec::Xz => {
            let mut writer =
                lzma_rust2::XzWriter::new(Vec::new(), lzma_rust2::XzOptions::with_preset(1))
                    .unwrap();
            writer.write_all(data).unwrap();
            writer.finish().unwrap()
        }
        Codec::Zstd => zstd::encode_all(data, 1).unwrap(),
        Codec::Bzip2 => {
            let mut writer = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
            writer.write_all(data).unwrap();
            writer.finish().unwrap()
        }
    }
}

#[test]
fn lists_and_extracts_compressed_tar_and_decompresses_single_files() {
    let scratch = Scratch::new();
    let tar = tar_with(&scratch.0, &[("nested/file.txt", EntryKind::File)]);
    let data = fs::read(tar).unwrap();

    for (codec, tar_ext, alias, ext) in [
        (Codec::Gzip, "tar.gz", "tgz", "gz"),
        (Codec::Xz, "tar.xz", "txz", "xz"),
        (Codec::Zstd, "tar.zst", "tzst", "zst"),
        (Codec::Bzip2, "tar.bz2", "tbz2", "bz2"),
    ] {
        let compressed = encode(codec, &data);
        for suffix in [tar_ext, alias] {
            let path = scratch.0.join(format!("{suffix}.{suffix}"));
            fs::write(&path, &compressed).unwrap();
            assert!(extractable(&path));
            assert_eq!(
                list(&path, &Progress::default()).unwrap()[0].path,
                "nested/file.txt"
            );
            let result = extract(&path, &Progress::default()).unwrap().to;
            assert_eq!(result, scratch.0.join(suffix));
            assert_eq!(fs::read(result.join("nested/file.txt")).unwrap(), b"pwned");
        }
        let path = scratch.0.join(format!("data-{ext}.txt.{ext}"));
        let mut concatenated = encode(codec, b"hello ");
        concatenated.extend(encode(codec, b"world"));
        fs::write(&path, concatenated).unwrap();
        let basename = format!("data-{ext}.txt");
        fs::write(scratch.0.join(&basename), b"original").unwrap();
        let result = extract(&path, &Progress::default()).unwrap().to;
        assert_eq!(result, scratch.0.join(format!("{basename} (1)")));
        assert_eq!(fs::read(result).unwrap(), b"hello world");
        assert_eq!(fs::read(scratch.0.join(basename)).unwrap(), b"original");
    }
}

#[test]
fn truncated_compressed_tar_does_not_publish() {
    let scratch = Scratch::new();
    let tar = tar_with(&scratch.0, &[("nested/file.txt", EntryKind::File)]);
    let mut compressed = encode(Codec::Gzip, &fs::read(tar).unwrap());
    compressed.truncate(compressed.len() - 3);
    let path = scratch.0.join("truncated.tar.gz");
    fs::write(&path, compressed).unwrap();
    assert_refused(&scratch.0, &path);
}

#[test]
fn extracts_7z_with_the_helper_when_installed() {
    detect_helpers();
    let scratch = Scratch::new();
    let archive = scratch.0.join("external.7z");
    if !extractable(&archive) {
        eprintln!("Skipping the 7z round trip. 7-Zip is unavailable.");
        return;
    }
    let input = scratch.0.join("nested");
    fs::create_dir(&input).unwrap();
    fs::write(input.join("file.txt"), b"through 7z").unwrap();
    if write_7z_fixture(&archive, &["nested"]).is_none() {
        eprintln!("Skipping creation of the 7z fixture. Only the extraction helper is installed.");
        return;
    }
    let result = extract(&archive, &Progress::default()).unwrap().to;
    assert_eq!(result, scratch.0.join("external"));
    assert_eq!(
        fs::read(result.join("nested/file.txt")).unwrap(),
        b"through 7z"
    );
}

fn write_7z_fixture(archive: &Path, inputs: &[&str]) -> Option<&'static str> {
    external::SEVEN_ZIP_PROGRAMS
        .into_iter()
        .find_map(|program| {
            let status = std::process::Command::new(program)
                .args(["a", "-bd", "-bb0"])
                .arg(archive)
                .args(inputs)
                .current_dir(archive.parent().unwrap())
                .stdout(std::process::Stdio::null())
                .status()
                .ok()?;
            assert!(status.success());
            Some(program)
        })
}
