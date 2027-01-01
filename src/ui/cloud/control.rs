//! One rclone process per mount. The control socket is never TCP, and its
//! parent must be private because rclone's RC also exposes config commands.
use std::ffi::OsStr;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::ErrorKind;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use super::rclone::{post, Rclone};
use super::{service, Account};

pub(super) fn socket(name: &str) -> Result<PathBuf, String> {
    let dir = dirs::runtime_dir()
        .or_else(dirs::cache_dir)
        .ok_or("No private folder for rclone.")?
        .join("lark-rc");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|e| e.to_string())?;
    let meta = dir.symlink_metadata().map_err(|e| e.to_string())?;
    if !meta.is_dir() || meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
        return Err("The rclone socket folder must be private.".into());
    }
    let mut hash = DefaultHasher::new();
    name.hash(&mut hash);
    Ok(dir.join(format!("{:016x}.sock", hash.finish())))
}

fn rc(socket: &Path, command: &str, body: Value) -> Result<Value, String> {
    let stream = UnixStream::connect(socket)
        .map_err(|_| "Can't reach this mount. Disconnect it and connect again.")?;
    let reply = post(stream, command, &body, Duration::from_secs(4))?;
    serde_json::from_str(&reply).map_err(|_| "Unreadable rclone response.".into())
}

pub(super) fn throttle(name: &str, pause: bool) -> Result<(), String> {
    let rate = if pause { "1B:off" } else { "off" };
    rc(&socket(name)?, "core/bwlimit", json!({ "rate": rate })).map(drop)
}

pub(super) fn paused(name: &str) -> Option<bool> {
    let result = rc(&socket(name).ok()?, "core/bwlimit", json!({})).ok()?;
    match result["bytesPerSecondTx"].as_i64()? {
        1 => Some(true),
        -1 => Some(false),
        _ => None, // Keep user-defined bandwidth limits intact.
    }
}

/// Whether one of the user's processes has `item`, or a file under it, open
/// for writing. rclone queues a file only once it is closed, and its
/// `vfs/stats` has no count of open files.
pub(super) fn open_for_writing(item: &Path) -> bool {
    // `/proc` names open files by their real path.
    let item = item.canonicalize().unwrap_or_else(|_| item.to_owned());
    let Ok(processes) = std::fs::read_dir("/proc") else {
        return false;
    };
    processes.flatten().any(|process| {
        let process = process.path();
        let mut open = std::fs::read_dir(process.join("fd"))
            .into_iter()
            .flatten()
            .flatten();
        // The link's own owner-write bit says the file is open for writing.
        open.any(|fd| {
            fd.metadata().is_ok_and(|m| m.mode() & 0o200 != 0)
                && std::fs::read_link(fd.path()).is_ok_and(|path| path.starts_with(&item))
        }) || std::fs::read(process.join("maps")).is_ok_and(|maps| maps_to_write(&maps, &item))
    })
}

/// Whether any program has `file` open or mapped for writing, those whose
/// files `/proc` hides included: the kernel leases a file to a reader only
/// when none has. Scans `/proc` on a filesystem without leases. True for a
/// file of another owner, which can't be leased or its writers seen.
pub(super) fn has_writer(file: &Path) -> bool {
    const F_SETSIG: libc::c_int = 10;
    let Ok(opened) = lark::media::open_regular(file) else {
        return true;
    };
    let fd = opened.as_raw_fd();
    // Breaking the lease sends a signal. SIGURG is one that does nothing.
    // SAFETY: both calls take an open descriptor and an integer. Closing the
    // descriptor ends the lease.
    let leased = unsafe {
        libc::fcntl(fd, F_SETSIG, libc::SIGURG) == 0
            && libc::fcntl(fd, libc::F_SETLEASE, libc::F_RDLCK) == 0
    };
    if leased {
        return false;
    }
    match std::io::Error::last_os_error().kind() {
        ErrorKind::WouldBlock | ErrorKind::PermissionDenied => true,
        _ => open_for_writing(file),
    }
}

/// Whether a process's `maps` has a mapping that writes to `item` or a file
/// under it. It outlives the descriptor it was made from.
fn maps_to_write(maps: &[u8], item: &Path) -> bool {
    maps.split(|b| *b == b'\n').any(|line| {
        // Address, permissions, offset, device, inode, then a padded path.
        let mut fields = line.splitn(6, |b| *b == b' ');
        let shared = fields
            .nth(1)
            .is_some_and(|p| p.get(1) == Some(&b'w') && p.ends_with(b"s"));
        let path = fields.nth(3).unwrap_or_default().trim_ascii_start();
        shared && Path::new(OsStr::from_bytes(path)).starts_with(item)
    })
}

#[derive(Default, Debug, PartialEq)]
pub(super) struct Queue {
    pub files: Vec<(PathBuf, bool)>,
    pub failed: bool,
}

impl Queue {
    fn parse(stats: &Value, queue: &Value) -> Result<Self, String> {
        let disk = &stats["diskCache"];
        let entries = queue["queue"].as_array().ok_or("Missing upload queue.")?;
        let files = entries
            .iter()
            .filter_map(|v| {
                let retry = v["tries"].as_u64().unwrap_or(0) > 0 && v["uploading"] == false;
                Some((PathBuf::from(v["name"].as_str()?), retry))
            })
            .collect();
        Ok(Self {
            files,
            failed: disk["outOfSpace"] == true || disk["erroredFiles"].as_u64().unwrap_or(0) > 0,
        })
    }

    pub fn read(name: &str) -> Result<Self, String> {
        let socket = socket(name)?;
        Self::parse(
            &rc(&socket, "vfs/stats", json!({}))?,
            &rc(&socket, "vfs/queue", json!({}))?,
        )
    }

    pub fn pending(&self, relative: &Path) -> bool {
        self.failed || self.files.iter().any(|(p, _)| p.starts_with(relative))
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Space {
    pub total: u64,
    pub used: u64,
}

pub(super) fn space(rclone: &Rclone, account: &Account) -> Option<Space> {
    let info = service::json(
        rclone
            .command()
            .args(["about", &account.remote(), "--json", "--timeout", "8s"]),
        "read storage",
    )
    .ok()?;
    let total = info["total"].as_u64().filter(|n| *n > 0)?;
    let used = info["used"]
        .as_u64()
        .or_else(|| Some(total.saturating_sub(info["free"].as_u64()?)))?;
    Some(Space { total, used })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_queue_includes_ancestors_and_errors() {
        let q = Queue::parse(
            &json!({"diskCache":{"erroredFiles":0}}),
            &json!({"queue":[
                {"name":"abc/file","uploading":true,"tries":1},
                {"name":"failed","uploading":false,"tries":3}
            ]}),
        )
        .unwrap();
        assert!(q.pending(Path::new("abc")));
        assert!(!q.pending(Path::new("a")));
        assert_eq!(
            q.files,
            vec![("abc/file".into(), false), ("failed".into(), true)]
        );
        let full = Queue::parse(
            &json!({"diskCache":{"outOfSpace":true}}),
            &json!({"queue":[]}),
        )
        .unwrap();
        assert!(full.pending(Path::new("x")));
    }

    #[test]
    fn asks_the_mount_over_its_socket() {
        use std::io::{Read, Write};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rc.sock");
        assert!(rc(&path, "vfs/queue", json!({})).is_err());

        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            [
                ("200 OK", r#"{"bytesPerSecondTx":1}"#),
                ("500 Internal Server Error", r#"{"error":"bad rate"}"#),
            ]
            .map(|(status, body)| {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0; 512];
                let n = stream.read(&mut request).unwrap();
                write!(stream, "HTTP/1.0 {status}\r\n\r\n{body}").unwrap();
                String::from_utf8_lossy(&request[..n]).into_owned()
            })
        });
        let call = || rc(&path, "core/bwlimit", json!({"rate":"off"}));
        assert_eq!(call().unwrap()["bytesPerSecondTx"], 1);
        assert_eq!(call().unwrap_err(), "bad rate");
        let [request, _] = server.join().unwrap();
        assert!(request.starts_with("POST /core/bwlimit HTTP/1.0\r\n"));
        assert!(request.ends_with("\r\n\r\n{\"rate\":\"off\"}"), "{request}");
    }

    #[test]
    fn an_idle_mount_is_not_pending() {
        // rclone 1.76.1's reply: `inUse` counts the mount itself.
        let stats = json!({
            "diskCache":{"erroredFiles":0,"outOfSpace":false,"uploadsInProgress":0,"uploadsQueued":0},
            "inUse":1
        });
        let q = Queue::parse(&stats, &json!({"queue":[]})).unwrap();
        assert!(!q.pending(Path::new("")));
    }

    /// Nobody but root can see who writes to root's files.
    #[test]
    fn a_file_that_cannot_be_checked_counts_as_written_to() {
        if unsafe { libc::geteuid() } != 0 {
            assert!(has_writer(Path::new("/etc/passwd")));
        }
    }

    #[test]
    fn finds_files_open_for_writing_under_an_item() {
        let dir = tempfile::tempdir().unwrap();
        let item = dir.path().join("item");
        std::fs::create_dir(&item).unwrap();
        let path = item.join("draft.txt");
        let writer = std::fs::File::create(&path).unwrap();
        let _reader = std::fs::File::open(&path).unwrap();
        assert!(open_for_writing(&item));
        assert!(open_for_writing(&path));
        assert!(!open_for_writing(&dir.path().join("ite")));
        drop(writer);
        // A child another test is forking can hold the file for a moment.
        let closed = || {
            (0..100).any(|_| {
                std::thread::sleep(std::time::Duration::from_millis(10));
                !open_for_writing(&item)
            })
        };
        assert!(closed());

        // A mapping goes on writing after its descriptor is closed.
        std::fs::write(&path, b"draft").unwrap();
        let file = std::fs::File::options()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        let map = |prot| unsafe {
            let fd = std::os::fd::AsRawFd::as_raw_fd(&file);
            libc::mmap(std::ptr::null_mut(), 5, prot, libc::MAP_SHARED, fd, 0)
        };
        let (reads, writes) = (
            map(libc::PROT_READ),
            map(libc::PROT_READ | libc::PROT_WRITE),
        );
        assert!(reads != libc::MAP_FAILED && writes != libc::MAP_FAILED);
        drop(file);
        assert!(open_for_writing(&item), "a writable mapping counts");
        unsafe { libc::munmap(writes, 5) };
        assert!(closed(), "a mapping that only reads doesn't");
        unsafe { libc::munmap(reads, 5) };

        let mut other = std::process::Command::new("sleep")
            .arg("30")
            .stdout(std::fs::File::create(&path).unwrap())
            .spawn()
            .unwrap();
        let seen = open_for_writing(&item);
        other.kill().unwrap();
        other.wait().unwrap();
        assert!(seen);
        assert!(closed());
    }
}
