//! Where accounts mount and how, per platform. Lark mounts each account at
//! `~/Cloud/<name>` and only unmounts what it finds there; a mount the user
//! made elsewhere is opened but left alone.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use super::rclone::Rclone;

/// The folder Lark mounts accounts in.
pub fn base() -> PathBuf {
    dirs::home_dir().unwrap_or_default().join("Cloud")
}

/// rclone mounts as (remote name, mount point).
pub fn table() -> Vec<(String, PathBuf)> {
    std::fs::read_to_string("/proc/self/mounts")
        .map(|text| parse_proc_mounts(&text))
        .unwrap_or_default()
}

/// Lines like `gdrive: /home/u/Cloud/gdrive fuse.rclone rw,... 0 0`, with
/// spaces in paths escaped as `\040`.
pub fn parse_proc_mounts(text: &str) -> Vec<(String, PathBuf)> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split(' ');
            let (source, target, fstype) = (fields.next()?, fields.next()?, fields.next()?);
            (fstype == "fuse.rclone").then_some(())?;
            remote_of(&unescape(source)).map(|name| (name, PathBuf::from(unescape(target))))
        })
        .collect()
}

/// `gdrive` for a source of `gdrive:` or `gdrive:Photos`.
fn remote_of(source: &str) -> Option<String> {
    let (name, _) = source.split_once(':')?;
    (!name.is_empty() && !name.contains('/')).then(|| name.to_string())
}

fn unescape(field: &str) -> String {
    let mut out = String::new();
    let mut rest = field;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        let code = rest.get(at + 1..at + 4);
        match code.and_then(|c| u8::from_str_radix(c, 8).ok()) {
            Some(byte) => {
                out.push(byte as char);
                rest = &rest[at + 4..];
            }
            None => {
                out.push('\\');
                rest = &rest[at + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Why Lark won't mount at `dir`: it must be missing or an empty folder.
pub fn dir_problem(dir: &Path) -> Option<String> {
    let shown = dir.display();
    match std::fs::read_dir(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) if dir.exists() && !dir.is_dir() => {
            Some(format!("{shown} is a file, not a folder."))
        }
        Err(e) => Some(format!("Can't use {shown}: {e}")),
        Ok(mut entries) => entries
            .next()
            .is_some()
            .then(|| format!("{shown} already holds files. Move them or rename the account.")),
    }
}

/// Mounts `name` at `dir` and returns once the files are reachable.
pub fn mount(rclone: &Rclone, name: &str, remote: &str, dir: &Path) -> Result<(), String> {
    if let Some(problem) = dir_problem(dir) {
        return Err(problem);
    }
    let created = !dir.exists();
    std::fs::create_dir_all(dir).map_err(|e| format!("Can't create {}: {e}", dir.display()))?;
    let result = start(rclone, name, remote, dir);
    if result.is_err() && created {
        // Only an empty folder Lark just made; remove_dir refuses anything else.
        let _ = std::fs::remove_dir(dir);
    }
    result
}

fn start(rclone: &Rclone, name: &str, remote: &str, dir: &Path) -> Result<(), String> {
    // --daemon returns once the mount is ready, or with rclone's error.
    let socket = super::control::socket(name)?;
    let out = rclone
        .command()
        .arg("mount")
        .arg(remote)
        .arg(dir)
        .args(["--vfs-cache-mode", "writes", "--volname", name, "--daemon"])
        .arg(format!("--devname={name}:"))
        .args(["--rc", "--rc-no-auth"])
        .arg(format!("--rc-addr=unix://{}", socket.display()))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| super::rclone::spawn_error(&e))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(super::rclone::friendly(
            &err.lines().map(String::from).collect::<Vec<_>>(),
        ))
    }
}

/// Unmounts `dir` and removes the empty mount point.
pub fn unmount(dir: &Path) -> Result<(), String> {
    let commands: &[(&str, &[&str])] = &[("fusermount3", &["-u"]), ("fusermount", &["-u"])];
    let mut last = String::new();
    for (program, flags) in commands {
        let out = std::process::Command::new(program)
            .args(*flags)
            .arg(dir)
            .stdin(Stdio::null())
            .output();
        match out {
            Ok(o) if o.status.success() => {
                let _ = std::fs::remove_dir(dir);
                return Ok(());
            }
            Ok(o) => last = String::from_utf8_lossy(&o.stderr).trim().to_string(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => last = e.to_string(),
        }
    }
    Err(if last.contains("busy") {
        "Files in this account are still open. Close them and try again.".into()
    } else if last.is_empty() {
        "Can't disconnect: no unmount tool found (install fuse3).".into()
    } else {
        format!("Can't disconnect: {last}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_linux_mounts() {
        let text = "proc /proc proc rw 0 0\n\
            gdrive: /home/u/Cloud/gdrive fuse.rclone rw,nosuid 0 0\n\
            Work\\040Drive:Docs /mnt/work\\040drive fuse.rclone rw 0 0\n\
            sshfs#x: /mnt/x fuse.sshfs rw 0 0\n";
        assert_eq!(
            parse_proc_mounts(text),
            vec![
                ("gdrive".into(), PathBuf::from("/home/u/Cloud/gdrive")),
                ("Work Drive".into(), PathBuf::from("/mnt/work drive")),
            ]
        );
    }

    #[test]
    fn only_mounts_on_missing_or_empty_folders() {
        let root = std::env::temp_dir().join(format!("lark-cloud-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&root);
        assert_eq!(dir_problem(&root.join("missing")), None);
        let empty = root.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(dir_problem(&empty), None);
        let full = root.join("full");
        std::fs::create_dir_all(&full).unwrap();
        std::fs::write(full.join("keep.txt"), "mine").unwrap();
        assert!(dir_problem(&full).unwrap().contains("already holds files"));
        let file = root.join("file");
        std::fs::write(&file, "x").unwrap();
        assert!(dir_problem(&file).is_some());
        // Files in the fixture stay untouched.
        assert_eq!(
            std::fs::read_to_string(full.join("keep.txt")).unwrap(),
            "mine"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
