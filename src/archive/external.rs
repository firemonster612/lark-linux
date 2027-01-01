//! 7-Zip and Unarchiver run with writes confined to the private staging tree.
//! Check their listing before extraction and verify the actual tree before it
//! can be published. Landlock also prevents links and special files at creation.

use std::collections::BTreeMap;
use std::ffi::CString;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use landlock::{
    AccessFs, CompatLevel, Compatible, PathBeneath, PathFd, Ruleset, RulesetAttr,
    RulesetCreatedAttr, RulesetStatus, ABI,
};
use serde::Deserialize;

use super::{Error, Kind, Output, Progress, MAX_BYTES, MAX_ITEMS};

const LIST_BYTES: u64 = 64 * 1024 * 1024;
/// 7-Zip's command names, in order of preference.
pub(super) const SEVEN_ZIP_PROGRAMS: [&str; 3] = ["7zz", "7z", "7za"];
/// 7-Zip extraction that skips existing names and never prompts for a password.
pub(super) const SEVEN_ZIP_EXTRACT: [&str; 7] = ["x", "-bd", "-bb0", "-aos", "-p-", "-spd", "--"];

#[derive(Clone, Copy)]
pub(super) enum Format {
    SevenZip,
    Rar,
}

#[derive(Clone)]
enum Helper {
    SevenZip(PathBuf),
    Unar {
        extract: PathBuf,
        list: PathBuf,
        multiarch: Option<String>,
    },
}

static HELPERS: OnceLock<[Option<Helper>; 2]> = OnceLock::new();

pub(super) fn write_rules() -> Result<Ruleset, landlock::RulesetError> {
    Ruleset::default()
        .set_compatibility(CompatLevel::HardRequirement)
        .handle_access(AccessFs::from_write(ABI::V3))
}

pub(super) fn detect() {
    HELPERS.get_or_init(|| {
        if write_rules().and_then(Ruleset::create).is_err() {
            return [None, None];
        }
        let unar = || {
            Some(Helper::Unar {
                extract: executable("unar")?,
                list: executable("lsar")?,
                multiarch: debian_multiarch(),
            })
        };
        let seven = SEVEN_ZIP_PROGRAMS.into_iter().find_map(executable);
        let rar = ["7zz", "7z"]
            .into_iter()
            .filter_map(executable)
            .find(|program| {
                Command::new(program)
                    .arg("i")
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .output()
                    .is_ok_and(|output| {
                        output.status.success()
                            && String::from_utf8_lossy(&output.stdout)
                                .lines()
                                .any(|line| line.split_whitespace().any(|field| field == "Rar"))
                    })
            });
        let unar = if seven.is_none() || rar.is_none() {
            unar()
        } else {
            None
        };
        [
            seven.map(Helper::SevenZip).or(unar.clone()),
            rar.map(Helper::SevenZip).or(unar),
        ]
    });
}

// Debian's GNUstep otherwise runs a shell command that writes directly to
// /tmp during initialization. Resolve the triplet before confining unar.
fn debian_multiarch() -> Option<String> {
    let output = Command::new(executable("dpkg-architecture")?)
        .args(["--query", "DEB_HOST_MULTIARCH"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let value = String::from_utf8(output.stdout).ok()?;
    (output.status.success() && !value.trim().is_empty()).then(|| value.trim().to_owned())
}

fn executable(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).find_map(|dir| {
        let path = std::path::absolute(dir.join(name)).ok()?;
        let meta = fs::metadata(&path).ok()?;
        (meta.is_file() && meta.mode() & 0o111 != 0).then_some(path)
    })
}

fn configured(format: Format) -> Option<&'static Helper> {
    HELPERS.get()?.get(format as usize)?.as_ref()
}

pub(super) fn available(format: Format) -> bool {
    HELPERS.get().is_none() || configured(format).is_some()
}

pub(super) fn extract(format: Format, archive: &Path, out: &Output) -> Result<(), Error> {
    detect();
    let helper = configured(format).ok_or_else(|| {
        Error::Refused(
            "Extracting this archive needs 7-Zip or unar and a Linux kernel with Landlock.".into(),
        )
    })?;
    let failed = || Error::io("Couldn't prepare the archive helper");
    let archive = std::path::absolute(archive).map_err(failed())?;
    let root = out.root.canonicalize().map_err(failed())?;
    let staging = root.parent().ok_or_else(Error::damaged)?;
    let scratch = tempfile::tempdir_in(staging).map_err(failed())?;
    let mut listing = tempfile::tempfile_in(staging).map_err(failed())?;

    let (mut list, mut extract) = match helper {
        Helper::SevenZip(program) => {
            let mut list = Command::new(program);
            list.args(["l", "-ba", "-slt", "-sccUTF-8", "-p-", "-spd", "--"])
                .arg(&archive);
            let mut extract = Command::new(program);
            extract.args(SEVEN_ZIP_EXTRACT).arg(&archive);
            (list, extract)
        }
        Helper::Unar {
            extract,
            list,
            multiarch,
        } => {
            let mut list_command = Command::new(list);
            list_command
                .args(["-json", "-jss", "-nr", "-p", "-"])
                .arg(&archive);
            let mut extract_command = Command::new(extract);
            extract_command
                .args(["-q", "-D", "-s", "-nr", "-p", "-"])
                .arg(&archive);
            if let Some(value) = multiarch {
                list_command.env("DEB_HOST_MULTIARCH", value);
                extract_command.env("DEB_HOST_MULTIARCH", value);
            }
            (list_command, extract_command)
        }
    };
    list.stdout(listing.try_clone().map_err(failed())?);
    run(
        &mut list,
        &root,
        scratch.path(),
        LIST_BYTES,
        (MAX_BYTES, MAX_ITEMS),
        out.progress,
    )?;
    listing.seek(SeekFrom::Start(0)).map_err(failed())?;
    let mut data = String::new();
    listing
        .take(LIST_BYTES + 1)
        .read_to_string(&mut data)
        .map_err(Error::reading)?;
    let mut expected = BTreeMap::new();
    let mut total = 0u64;
    let mut add = |name: &str, kind: Kind, size: u64| -> Result<(), Error> {
        let item = out.check(name, kind)?;
        total = total
            .checked_add(size)
            .filter(|&n| n <= MAX_BYTES)
            .ok_or_else(Error::size_limit)?;
        let item = item
            .strip_prefix(out.root)
            .map_err(|_| Error::escapes(name))?;
        if item.as_os_str().is_empty() && kind == Kind::Folder {
            return Ok(());
        }
        if item.as_os_str().is_empty() || expected.insert(item.to_owned(), (kind, size)).is_some() {
            return Err(Error::listed_twice(name));
        }
        if expected.len() > MAX_ITEMS {
            return Err(Error::too_many_entries());
        }
        Ok(())
    };
    match helper {
        Helper::SevenZip(_) => read_seven_zip(&data, &mut add)?,
        Helper::Unar { .. } => read_unar(&data, &mut add)?,
    }
    // Account for directories implied by file paths as well as listed entries.
    let paths = expected.keys().cloned().collect::<Vec<_>>();
    for path in &paths {
        for parent in path
            .ancestors()
            .skip(1)
            .take_while(|p| !p.as_os_str().is_empty())
        {
            if expected
                .entry(parent.to_owned())
                .or_insert((Kind::Folder, 0))
                .0
                != Kind::Folder
            {
                return Err(Error::damaged());
            }
            if expected.len() > MAX_ITEMS {
                return Err(Error::too_many_entries());
            }
        }
    }
    out.progress.start(total);
    extract.stdout(Stdio::null());
    let result = run(
        &mut extract,
        &root,
        scratch.path(),
        total.max(4096),
        (MAX_BYTES, MAX_ITEMS),
        out.progress,
    );
    // Inspect even after failure so staged directories with restrictive
    // permissions can be removed by TempDir.
    let verified = verify(&root, &mut expected, out.progress);
    result?;
    verified
}

fn read_seven_zip(
    data: &str,
    mut add: impl FnMut(&str, Kind, u64) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut lines = data.lines();
    while let Some(first) = lines.by_ref().find(|line| !line.is_empty()) {
        let name = first.strip_prefix("Path = ").ok_or_else(Error::damaged)?;
        let mut size = None;
        let mut kind = Kind::File;
        for line in lines.by_ref().take_while(|line| !line.is_empty()) {
            let (field, value) = line.split_once(" = ").ok_or_else(Error::damaged)?;
            match field {
                "Path" => return Err(Error::damaged()),
                "Size" => size = value.parse().ok(),
                "Encrypted" if value == "+" => return Err(Error::password_protected()),
                "Symbolic Link" | "Hard Link" | "Copy Link" if !value.is_empty() => {
                    kind = Kind::Link;
                }
                "Folder" if value == "+" && kind == Kind::File => kind = Kind::Folder,
                "Attributes" if kind != Kind::Link => {
                    let unix_type = value
                        .split_whitespace()
                        .find(|field| {
                            field.len() == 10
                                && field.starts_with(['-', 'd', 'l', 'b', 'c', 'p', 's'])
                        })
                        .and_then(|mode| mode.chars().next());
                    kind = match unix_type {
                        Some('l') => Kind::Link,
                        Some('d') => Kind::Folder,
                        Some('b' | 'c' | 'p' | 's') => Kind::Other,
                        _ if value.trim_start().starts_with('D') => Kind::Folder,
                        _ => kind,
                    };
                }
                _ => {}
            }
        }
        add(name, kind, size.ok_or_else(Error::damaged)?)?;
    }
    Ok(())
}

#[derive(Deserialize)]
struct UnarList {
    #[serde(rename = "lsarContents")]
    entries: Vec<UnarEntry>,
}

#[derive(Deserialize)]
struct UnarEntry {
    #[serde(rename = "XADFileName")]
    name: String,
    #[serde(rename = "XADFileSize", default)]
    size: u64,
    #[serde(rename = "XADIsDirectory", default, deserialize_with = "unar_flag")]
    directory: bool,
    #[serde(rename = "XADIsLink", default, deserialize_with = "unar_flag")]
    link: bool,
    #[serde(rename = "XADIsHardLink", default, deserialize_with = "unar_flag")]
    hard_link: bool,
    #[serde(rename = "XADIsEncrypted", default, deserialize_with = "unar_flag")]
    encrypted: bool,
    #[serde(rename = "XADPosixPermissions", default)]
    mode: u32,
    #[serde(
        rename = "XADIsCharacterDevice",
        default,
        deserialize_with = "unar_flag"
    )]
    char_device: bool,
    #[serde(rename = "XADIsBlockDevice", default, deserialize_with = "unar_flag")]
    block_device: bool,
}

fn unar_flag<'de, D: serde::Deserializer<'de>>(source: D) -> Result<bool, D::Error> {
    // GNUstep versions emit 0/1 where other Unarchiver builds emit booleans.
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Flag {
        Bool(bool),
        Number(u8),
    }
    Flag::deserialize(source).map(|flag| match flag {
        Flag::Bool(value) => value,
        Flag::Number(value) => value != 0,
    })
}

fn read_unar(
    data: &str,
    mut add: impl FnMut(&str, Kind, u64) -> Result<(), Error>,
) -> Result<(), Error> {
    let contents: UnarList = serde_json::from_str(data).map_err(|_| Error::damaged())?;
    for entry in contents.entries {
        if entry.encrypted {
            return Err(Error::password_protected());
        }
        let kind = if entry.link || entry.hard_link {
            Kind::Link
        } else if entry.directory {
            Kind::Folder
        } else if entry.char_device
            || entry.block_device
            || !matches!(entry.mode & 0o170000, 0 | 0o100000)
        {
            Kind::Other
        } else {
            Kind::File
        };
        add(&entry.name, kind, entry.size)?;
    }
    Ok(())
}

fn make_accessible(dir: &Path) -> io::Result<()> {
    let mode = fs::symlink_metadata(dir)?.mode();
    fs::set_permissions(dir, fs::Permissions::from_mode(mode & 0o777 | 0o700))
}

fn verify(
    root: &Path,
    expected: &mut BTreeMap<PathBuf, (Kind, u64)>,
    progress: &Progress,
) -> Result<(), Error> {
    let mut pending = vec![root.to_owned()];
    let mut verdict = Ok(());
    let failed = || Error::io("Couldn't check the extracted files");
    while let Some(dir) = pending.pop() {
        make_accessible(&dir).map_err(failed())?;
        for entry in fs::read_dir(dir).map_err(failed())? {
            let path = entry.map_err(failed())?.path();
            let meta = fs::symlink_metadata(&path).map_err(failed())?;
            let relative = path.strip_prefix(root).map_err(|_| Error::damaged())?;
            if meta.is_dir() {
                if !expected
                    .remove(relative)
                    .is_some_and(|(kind, _)| kind == Kind::Folder)
                {
                    verdict = Err(Error::damaged());
                }
                pending.push(path);
            } else if meta.is_file() && meta.nlink() == 1 {
                if expected.remove(relative) != Some((Kind::File, meta.len())) {
                    verdict = Err(Error::damaged());
                }
                let mode = meta.mode();
                if mode & 0o7000 != 0 {
                    fs::set_permissions(&path, fs::Permissions::from_mode(mode & 0o777))
                        .map_err(failed())?;
                }
                if let Err(e) = progress.advance(meta.len()) {
                    verdict = Err(Error::reading(e));
                }
            } else {
                verdict = Err(Error::special(&relative.to_string_lossy()));
            }
        }
    }
    if !expected.is_empty() {
        return Err(Error::damaged());
    }
    verdict
}

fn below_free_space_reserve(available: u128, total: u128) -> bool {
    const GIB: u128 = 1024 * 1024 * 1024;
    available < GIB.max(total.div_ceil(20))
}

fn check_free_space(staging: &Path) -> Result<(), Error> {
    let failed = || Error::io("Couldn't check free space for extraction");
    let path =
        CString::new(staging.as_os_str().as_bytes()).map_err(|error| failed()(error.into()))?;
    let mut space = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::statvfs(path.as_ptr(), space.as_mut_ptr()) } != 0 {
        return Err(failed()(io::Error::last_os_error()));
    }
    let space = unsafe { space.assume_init() };
    let fragment_size = u128::from(space.f_frsize);
    let available = u128::from(space.f_bavail) * fragment_size;
    let total = u128::from(space.f_blocks) * fragment_size;
    if below_free_space_reserve(available, total) {
        return Err(Error::Refused(
            "Not enough free space to finish extracting".into(),
        ));
    }
    Ok(())
}

fn check_staging(
    root: &Path,
    scratch: &Path,
    (max_bytes, max_items): (u64, usize),
) -> Result<(), Error> {
    let failed = || Error::io("Couldn't check the archive helper's output");
    let mut pending = vec![root.to_owned(), scratch.to_owned()];
    let mut bytes = 0u64;
    let mut items = 0;
    while let Some(dir) = pending.pop() {
        let entries = fs::symlink_metadata(&dir).and_then(|meta| {
            if meta.mode() & 0o500 != 0o500 {
                make_accessible(&dir)?;
            }
            fs::read_dir(dir)
        });
        let entries = match entries {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            entries => entries.map_err(failed())?,
        };
        for entry in entries {
            let entry = entry.map_err(failed())?;
            let meta = match entry.metadata() {
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                meta => meta.map_err(failed())?,
            };
            items += 1;
            if items > max_items {
                return Err(Error::too_many_entries());
            }
            if meta.is_dir() {
                pending.push(entry.path());
            } else {
                bytes = bytes.saturating_add(meta.len());
                if bytes > max_bytes {
                    return Err(Error::size_limit());
                }
            }
        }
    }
    Ok(())
}

/// How often a running helper is checked for a cancel and for free space.
const TICK: Duration = Duration::from_millis(100);

/// Waits until the process exits, for at most one tick.
fn wait_for_exit(process: &OwnedFd) {
    let mut fds = [libc::pollfd {
        fd: process.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    }];
    // SAFETY: `fds` is a valid array of one pollfd.
    unsafe { libc::poll(fds.as_mut_ptr(), 1, TICK.as_millis() as libc::c_int) };
}

fn open_process(pid: libc::pid_t) -> io::Result<OwnedFd> {
    // SAFETY: a plain syscall. A new descriptor is owned here alone.
    unsafe {
        match libc::syscall(libc::SYS_pidfd_open, pid, 0) {
            -1 => Err(io::Error::last_os_error()),
            fd => Ok(OwnedFd::from_raw_fd(fd as RawFd)),
        }
    }
}

fn helper_exited(pid: libc::pid_t) -> io::Result<bool> {
    loop {
        let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                info.as_mut_ptr(),
                libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
            )
        };
        if result == 0 {
            return Ok(unsafe { info.assume_init().si_pid() } != 0);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

pub(super) fn run(
    command: &mut Command,
    root: &Path,
    scratch: &Path,
    file_size_limit: u64,
    budget: (u64, usize),
    progress: &Progress,
) -> Result<(), Error> {
    let sandbox_error = || {
        Error::Refused(
            "This Linux kernel couldn't confine the archive helper with Landlock.".into(),
        )
    };
    let allowed = AccessFs::WriteFile
        | AccessFs::Truncate
        | AccessFs::MakeReg
        | AccessFs::MakeDir
        | AccessFs::RemoveFile
        | AccessFs::RemoveDir
        | AccessFs::Refer;
    let dir = PathFd::new(root).map_err(|_| sandbox_error())?;
    let temp = PathFd::new(scratch).map_err(|_| sandbox_error())?;
    let rules = write_rules()
        .and_then(Ruleset::create)
        .and_then(|rules| rules.add_rule(PathBeneath::new(dir, allowed)))
        .and_then(|rules| rules.add_rule(PathBeneath::new(temp, allowed)))
        .map_err(|_| sandbox_error())?;
    let mut rules = Some(rules);
    let limits = libc::rlimit {
        rlim_cur: file_size_limit,
        rlim_max: file_size_limit,
    };
    command
        .current_dir(root)
        .env("TMPDIR", scratch)
        .process_group(0)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    // The ruleset is built in the parent. The hook only invokes the
    // Landlock and resource-limit syscalls before exec.
    unsafe {
        command.pre_exec(move || {
            let rules = rules
                .take()
                .ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
            let status = rules
                .restrict_self()
                .map_err(|_| io::Error::from_raw_os_error(libc::EACCES))?;
            if status.ruleset != RulesetStatus::FullyEnforced {
                return Err(io::Error::from_raw_os_error(libc::EACCES));
            }
            if libc::setrlimit(libc::RLIMIT_FSIZE, &limits) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let failed = || Error::io("Couldn't run the archive helper");
    let staging = root.parent().ok_or_else(Error::damaged)?;
    check_free_space(staging)?;
    let mut child = command.spawn().map_err(failed())?;
    let pid = child.id() as libc::pid_t;
    let process = match open_process(pid) {
        Ok(process) => process,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(failed()(error));
        }
    };
    let start = Instant::now();
    // Walking the output takes longer as it grows, so walks are spaced to take
    // a fifth of the time at most. The free-space reserve, checked every tick,
    // leaves room for writes between walks.
    let mut next_walk = start;
    let watched = loop {
        let exited = match helper_exited(pid) {
            Ok(exited) => exited,
            Err(error) if error.raw_os_error() == Some(libc::ECHILD) => {
                return Err(failed()(error))
            }
            Err(error) => break Err(failed()(error)),
        };
        let state = progress.advance(0).map_err(Error::reading).and_then(|()| {
            if start.elapsed() > Duration::from_secs(3600) {
                return Err(Error::Refused("The archive helper timed out.".into()));
            }
            check_free_space(staging)?;
            let walk = Instant::now();
            if exited || walk < next_walk {
                return Ok(());
            }
            let checked = check_staging(root, scratch, budget);
            next_walk = Instant::now() + walk.elapsed() * 4;
            checked
        });
        if exited || state.is_err() {
            break state;
        }
        wait_for_exit(&process);
    };
    // WNOWAIT keeps the group leader's PID from being reused before killpg.
    unsafe { libc::killpg(pid, libc::SIGKILL) };
    let scanned = watched.and_then(|()| check_staging(root, scratch, budget));
    let status = child.wait().map_err(failed());
    scanned?;
    if !status?.success() {
        return Err(Error::Refused(
            "The archive helper couldn't unpack this archive.".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_space_reserve_is_at_least_one_gib_and_five_percent() {
        let gib = 1_073_741_824;
        assert!(below_free_space_reserve(gib - 1, 10 * gib));
        assert!(!below_free_space_reserve(gib, 10 * gib));
        assert!(below_free_space_reserve(2 * gib - 1, 40 * gib));
        assert!(!below_free_space_reserve(2 * gib, 40 * gib));
    }

    #[test]
    fn reads_unar_flags_from_gnustep_and_other_builds() {
        let listing = r#"{"lsarContents": [
            {"XADFileName": "nested", "XADIsDirectory": 1},
            {"XADFileName": "nested/file.txt", "XADIsDirectory": false, "XADFileSize": 5},
            {"XADFileName": "link", "XADIsLink": 1}
        ]}"#;
        let mut entries = Vec::new();
        read_unar(listing, |name, kind, size| {
            entries.push((name.to_owned(), kind, size));
            Ok(())
        })
        .unwrap();
        assert_eq!(
            entries,
            [
                ("nested".into(), Kind::Folder, 0),
                ("nested/file.txt".into(), Kind::File, 5),
                ("link".into(), Kind::Link, 0),
            ]
        );
    }

    #[test]
    fn finds_rar_unix_links_even_without_windows_attributes() {
        let listing = "Path = testlink
Folder = -
Size = 8
Attributes =  lrwxrwxrwx
";
        read_seven_zip(listing, |name, kind, size| {
            assert_eq!((name, kind, size), ("testlink", Kind::Link, 8));
            Ok(())
        })
        .unwrap();
    }
}
