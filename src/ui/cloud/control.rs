//! One rclone process per mount. The control socket is never TCP, and its
//! parent must be private because rclone's RC also exposes config commands.
use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::rclone::Rclone;
use super::service::json;
use super::Account;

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

fn rc(rclone: &Rclone, socket: &Path, args: &[&str]) -> Result<Value, String> {
    json(
        rclone
            .command()
            .args(["rc", "--unix-socket"])
            .arg(socket)
            .args(args)
            .args(["--timeout", "4s", "--contimeout", "2s"]),
        "contact this mount",
    )
}

pub(super) fn throttle(rclone: &Rclone, name: &str, pause: bool) -> Result<(), String> {
    let rate = if pause { "rate=1B:off" } else { "rate=off" };
    rc(rclone, &socket(name)?, &["core/bwlimit", rate]).map(drop)
}

pub(super) fn paused(rclone: &Rclone, name: &str) -> Option<bool> {
    let result = rc(rclone, &socket(name).ok()?, &["core/bwlimit"]).ok()?;
    match result["bytesPerSecondTx"].as_i64()? {
        1 => Some(true),
        -1 => Some(false),
        _ => None, // Keep user-defined bandwidth limits intact.
    }
}

#[derive(Default, Debug, PartialEq)]
pub(super) struct Queue {
    pub files: Vec<(PathBuf, bool)>,
    pub failed: bool,
    pub open: bool,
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
            open: stats["inUse"].as_u64().unwrap_or(0) > 0,
        })
    }

    pub fn read(rclone: &Rclone, name: &str) -> Result<Self, String> {
        let socket = socket(name)?;
        Self::parse(
            &rc(rclone, &socket, &["vfs/stats"])?,
            &rc(rclone, &socket, &["vfs/queue"])?,
        )
    }

    pub fn pending(&self, relative: &Path) -> bool {
        self.failed || self.open || self.files.iter().any(|(p, _)| p.starts_with(relative))
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Space {
    pub total: u64,
    pub used: u64,
}

pub(super) fn space(rclone: &Rclone, account: &Account) -> Option<Space> {
    let info = json(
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
    use serde_json::json;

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
    fn open_files_are_pending_even_before_they_queue() {
        let queue = json!({"queue":[]});
        for (in_use, pending) in [(0, false), (1, true)] {
            let q = Queue::parse(&json!({"inUse":in_use}), &queue).unwrap();
            assert_eq!(q.pending(Path::new("file")), pending);
            assert!(!q.failed);
        }
    }
}
