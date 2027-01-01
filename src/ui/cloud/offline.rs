//! Each pin has editable files and a private staging tree. Before bisync,
//! copy the visible files to staging and record their identities. Publish only
//! staged changes, checking the original identity after an atomic rename and
//! saving incoming versions as conflicted copies if the user edited meanwhile.
//! Keep the last published bisync listings until publication succeeds so a retry
//! can still detect remote changes. Resync only when creating a new pin.
//! Online-only verifies the visible files and removes only matching originals.
mod staging;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

use super::rclone::Rclone;
use super::service::{execute, Target};
#[cfg(test)]
use staging::HOLD;
use staging::{Snapshot, Stage, Tree, CONFLICT};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(in crate::ui) struct Pin {
    pub account: String,
    pub remote: String,
    pub relative: String,
    pub folder: bool,
    #[serde(skip)]
    dir: PathBuf,
}

fn root() -> Result<PathBuf, String> {
    dirs::data_local_dir()
        .map(|d| d.join("lark/offline"))
        .ok_or("No local data folder.".into())
}

pub(super) fn load() -> Vec<Pin> {
    root().ok().map_or_else(Vec::new, |dir| load_from(&dir))
}

fn load_from(dir: &Path) -> Vec<Pin> {
    fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            if !entry.file_type().ok()?.is_dir() {
                return None;
            }
            let dir = entry.path();
            let mut pin: Pin =
                serde_json::from_slice(&fs::read(dir.join("pin.json")).ok()?).ok()?;
            pin.dir = dir;
            if pin.relative.is_empty()
                || pin.relative.ends_with('/')
                || !pin.files().symlink_metadata().is_ok_and(|m| m.is_dir())
                || Path::new(&pin.relative)
                    .components()
                    .any(|c| !matches!(c, std::path::Component::Normal(_)))
            {
                return None;
            }
            Some(pin)
        })
        .collect()
}

fn error(e: io::Error) -> String {
    format!("Offline copy: {e}")
}

impl Pin {
    pub fn matches(&self, target: &Target) -> bool {
        self.remote == target.account.remote()
            && Path::new(&target.relative).starts_with(&self.relative)
    }

    pub fn local(&self) -> PathBuf {
        self.files().join(self.name())
    }

    /// The folder that holds the visible offline copy.
    fn files(&self) -> PathBuf {
        self.dir.join("files")
    }

    fn name(&self) -> &str {
        self.relative.rsplit('/').next().unwrap()
    }

    pub fn make(rc: &Rclone, target: &Target) -> Result<Self, String> {
        Self::create(rc, target, &root()?)
    }

    fn create(rc: &Rclone, target: &Target, base: &Path) -> Result<Self, String> {
        fs::create_dir_all(base).map_err(error)?;
        let _lock = lock(base)?;
        if load_from(base).iter().any(|pin| {
            pin.matches(target)
                || (pin.remote == target.account.remote()
                    && Path::new(&pin.relative).starts_with(&target.relative))
        }) {
            return Err("This item overlaps an existing offline copy.".into());
        }
        let tmp = tempfile::Builder::new()
            .prefix("mirror-")
            .tempdir_in(base)
            .map_err(error)?;
        let pin = Pin {
            account: target.account.name.clone(),
            remote: target.account.remote(),
            relative: target.relative.clone(),
            folder: target.folder,
            dir: tmp.path().to_owned(),
        };
        fs::create_dir(pin.files()).map_err(error)?;
        if pin.folder {
            fs::create_dir(pin.local()).map_err(error)?;
        }
        let pin_lock = lock(&pin.dir)?;
        pin.bisync(rc, &pin_lock, true)?;
        pin.verify(rc, &pin_lock, false)?;
        fs::write(
            pin.dir.join("pin.json"),
            serde_json::to_vec(&pin).map_err(|e| e.to_string())?,
        )
        .map_err(error)?;
        let _ = tmp.keep();
        Ok(pin)
    }

    fn bisync_local(&self, files: &Path) -> PathBuf {
        if self.folder {
            files.join(self.name())
        } else {
            files.to_owned()
        }
    }

    /// One-file mirrors use an exact files-from list. A glob could select
    /// other files whose names match the requested one.
    fn paths(&self, cmd: &mut Command, files: &Path) -> Result<(String, PathBuf), String> {
        let local = self.bisync_local(files);
        if self.folder {
            return Ok((format!("{}{}", self.remote, self.relative), local));
        }
        let (parent, name) = self
            .relative
            .rsplit_once('/')
            .unwrap_or(("", &self.relative));
        if name.contains(['\n', '\r']) || name.trim() != name || name.contains('\\') {
            return Err("This filename can't be represented safely by rclone's file list.".into());
        }
        let file = tempfile::NamedTempFile::new_in(&self.dir).map_err(error)?;
        fs::write(file.path(), format!("{name}\n")).map_err(error)?;
        let include = self.dir.join("include");
        file.persist(&include).map_err(|e| e.to_string())?;
        cmd.arg("--files-from-raw").arg(include);
        Ok((format!("{}{parent}", self.remote), local))
    }

    fn bisync_command(
        &self,
        rc: &Rclone,
        lock: &Lock,
        stage: &Stage,
        initial: bool,
    ) -> Result<Command, String> {
        let mut cmd = lock.command(rc);
        cmd.arg("bisync");
        let (remote, local) = self.paths(&mut cmd, &stage.files)?;
        cmd.arg(remote).arg(local);
        cmd.arg("--workdir").arg(&stage.state).args([
            "--compare",
            "size,modtime,checksum",
            "--download-hash",
            "--resilient",
            "--recover",
            "--conflict-resolve",
            "none",
            "--conflict-loser",
            "num",
            "--conflict-suffix",
            CONFLICT,
            "--suffix-keep-extension",
            "--create-empty-src-dirs",
            "--max-lock",
            "2m",
        ]);
        if initial {
            cmd.arg("--resync");
        } else if !self.folder {
            // With a one-file list any edit trips bisync's "all files
            // changed" guard. The caller checks that both files still exist.
            let version = chrono::Utc::now().format("%Y%m%dT%H%M%S%.9f").to_string();
            cmd.arg("--force")
                .arg("--backup-dir2")
                .arg(self.dir.join("versions").join(version));
        }
        Ok(cmd)
    }

    fn bisync(&self, rc: &Rclone, lock: &Lock, initial: bool) -> Result<(), String> {
        let stage = Stage::new(&self.dir).map_err(error)?;
        let snapshot =
            Snapshot::read(&self.local(), Some(&stage.files.join(self.name()))).map_err(error)?;
        let before = Tree::read(&stage.files, None).map_err(error)?;
        let state = self.dir.join("state");
        if !initial {
            self.preflight(rc, lock, &stage)?;
            let legacy = self.bisync_local(&self.files());
            let staged = self.bisync_local(&stage.files);
            copy_listings(&state, &stage.state, &legacy, &staged).map_err(error)?;
        }
        execute(
            &mut self.bisync_command(rc, lock, &stage, initial)?,
            "sync the offline copy. Both locations are still available",
        )?;
        let matched = stage.publish(snapshot, &before, &self.dir).map_err(error)?;
        let flag = if initial {
            libc::RENAME_NOREPLACE
        } else {
            libc::RENAME_EXCHANGE
        };
        lark::ops::renameat2(&stage.state, &state, flag).map_err(error)?;
        if !matched {
            return Err(self.conflict_notice());
        }
        Ok(())
    }

    fn preflight(&self, rc: &Rclone, lock: &Lock, stage: &Stage) -> Result<(), String> {
        let staged = stage.files.join(self.name());
        if self.folder {
            if !staged.is_dir() {
                return Err("The offline folder moved. Check its location.".into());
            }
        } else {
            if !staged.is_file() {
                return Err(self.conflict_notice());
            }
            let stat = super::service::json(
                lock.command(rc).args([
                    "lsjson",
                    "--stat",
                    &format!("{}{}", self.remote, self.relative),
                ]),
                "verify the remote file",
            )?;
            if stat["IsDir"] != false {
                return Err("The remote file moved.".into());
            }
        }
        Ok(())
    }

    pub fn sync(&self, rc: &Rclone) -> Result<(), String> {
        let lock = self.lock()?;
        self.bisync(rc, &lock, false)?;
        self.verify(rc, &lock, false)
    }

    fn lock(&self) -> Result<Lock, String> {
        let lock = lock(&self.dir)?;
        if !self.files().symlink_metadata().is_ok_and(|m| m.is_dir())
            || !self.dir.join("pin.json").is_file()
        {
            return Err("The offline copy moved. Check its location.".into());
        }
        Ok(lock)
    }

    fn conflict_notice(&self) -> String {
        let files = if self.folder {
            self.local()
        } else {
            self.files()
        };
        format!("Check for conflicted copies in {}", files.display())
    }

    fn verify(&self, rc: &Rclone, lock: &Lock, one_way: bool) -> Result<(), String> {
        let files = self.files();
        if !self.local().exists() {
            return Err(self.conflict_notice());
        }
        if !self.folder && fs::read_dir(&files).map_err(error)?.count() != 1 {
            return Err("Extra files in the offline folder. Move them out first.".into());
        }
        let mut cmd = lock.command(rc);
        cmd.args(["check", "--download"]);
        if one_way {
            cmd.arg("--one-way");
        }
        let (remote, local) = self.paths(&mut cmd, &files)?;
        cmd.arg(local).arg(remote);
        execute(&mut cmd, "verify the remote bytes. Kept the offline copy").map(drop)
    }

    pub fn release(&self, rc: &Rclone) -> Result<String, String> {
        let lock = self.lock()?;
        let files = self.files();
        let snapshot = Snapshot::read(&self.local(), None).map_err(error)?;
        let mut leftovers = Vec::new();
        if snapshot.is_missing() {
            for path in staging::leftovers(&self.dir).map_err(error)? {
                leftovers.push(path.display().to_string());
            }
            for entry in fs::read_dir(&files).map_err(error)? {
                leftovers.push(entry.map_err(error)?.path().display().to_string());
            }
        } else {
            self.verify(rc, &lock, true)?;
            // An editor that opened the copy meanwhile would save into a deleted file.
            if snapshot.has_writer() {
                return Err("Close the files you are editing in this item first.".into());
            }
            if !snapshot.remove(&self.dir).map_err(error)? {
                return Err("Local changes during verification were kept.".into());
            }
        }
        fs::remove_file(self.dir.join("pin.json")).map_err(error)?;
        // `remove_dir` keeps any folder that still holds leftovers.
        let _ = fs::remove_dir_all(self.dir.join("state"));
        let _ = fs::remove_file(self.dir.join("include"));
        let _ = fs::remove_dir(&files);
        let _ = fs::remove_dir(&self.dir);
        if leftovers.is_empty() {
            return Ok("Online-only".into());
        }
        leftovers.sort();
        Ok(format!(
            "Online-only. Local files kept at {}",
            leftovers.join(", ")
        ))
    }
}

// Rclone 1.76 keys listings on both paths. Older Lark pins used the visible
// path as Path2. Keep Path1's backend-generated prefix and migrate only Path2.
fn copy_listings(state: &Path, work: &Path, legacy: &Path, staged: &Path) -> io::Result<()> {
    fn key(path: &Path) -> String {
        let text = path.to_string_lossy();
        let mut key = text.trim_matches(['/', '\\']).replace(
            [' ', '\t', '\n', '\r', '\x0c', '\\', '/', ':', '?', '*'],
            "_",
        );
        if let Some((open, close)) = key
            .find('{')
            .zip(key.find('}'))
            .filter(|(open, close)| open < close)
        {
            key.replace_range(open..=close, "");
        }
        key
    }
    let legacy = format!("..{}", key(legacy));
    let staged = format!("..{}", key(staged));
    for entry in fs::read_dir(state)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        for suffix in [".path1.lst", ".path2.lst"] {
            let Some(session) = name.strip_suffix(suffix) else {
                continue;
            };
            let name = session.strip_suffix(&legacy).map_or_else(
                || name.to_owned(),
                |remote| format!("{remote}{staged}{suffix}"),
            );
            fs::copy(entry.path(), work.join(name))?;
        }
    }
    Ok(())
}

struct Lock(fs::File);

impl Lock {
    /// An rclone command that holds this lock until rclone exits and stops
    /// when Lark exits.
    fn command(&self, rc: &Rclone) -> Command {
        use std::os::fd::AsRawFd;
        use std::os::unix::process::CommandExt;

        let mut cmd = rc.command();
        let parent = std::process::id() as libc::pid_t;
        let fd = self.0.as_raw_fd();
        // SAFETY: this closure uses only async-signal-safe syscalls after fork.
        unsafe {
            cmd.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
                }
                // Keep the pin locked while rclone handles SIGTERM.
                if libc::fcntl(fd, libc::F_DUPFD, 3) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        cmd
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn lock(dir: &Path) -> Result<Lock, String> {
    let file = fs::File::open(dir).map_err(error)?;
    file.try_lock()
        .map_err(|_| "Another offline operation is in progress.".to_string())?;
    Ok(Lock(file))
}

#[cfg(test)]
mod properties;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod memory;
