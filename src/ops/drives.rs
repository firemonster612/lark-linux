//! Drives for the sidebar: listed through lsblk, mounted and ejected through udisksctl.

use std::collections::HashMap;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::format;

#[derive(Clone, Debug)]
pub struct Drive {
    pub name: String,
    pub device: PathBuf,
    pub mount: Option<PathBuf>,
    /// Removable or hotplug media, never the root filesystem.
    pub can_eject: bool,
    /// Size and free space of a mounted drive.
    pub space: Option<Space>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Space {
    pub total: u64,
    /// Bytes an unprivileged user can still write.
    pub free: u64,
}

impl Space {
    /// The used share, 0 to 1. Blocks reserved for root count as used, as in df.
    pub fn used(&self) -> f32 {
        1. - self.free as f32 / self.total as f32
    }
}

/// Filesystems worth showing in the sidebar: no swap, boot, loop or container
/// partitions, plus the one holding home when lsblk doesn't list it. Blocking:
/// reads the free space of every mounted drive.
pub fn drives() -> Vec<Drive> {
    let mut drives: Vec<Drive> = lsblk(&[
        "-b",
        "-o",
        "NAME,LABEL,SIZE,MOUNTPOINT,TYPE,FSTYPE,RM,HOTPLUG",
    ])
    .iter()
    .filter_map(drive)
    .collect();
    if let Some(home) = std::env::var_os("HOME") {
        drives.extend(home_filesystem(&drives, Path::new(&home)));
    }
    for d in &mut drives {
        d.space = d.mount.as_deref().and_then(space);
    }
    drives
}

/// The filesystem holding `home` when no listed drive is it, as with ZFS,
/// overlay or network homes. Btrfs subvolumes count as their own.
fn home_filesystem(drives: &[Drive], home: &Path) -> Option<Drive> {
    let device = |p: &Path| std::fs::metadata(p).ok().map(|m| m.dev());
    let home_device = device(home)?;
    let listed = drives
        .iter()
        .filter_map(|d| d.mount.as_deref())
        .any(|m| device(m) == Some(home_device));
    if listed {
        return None;
    }
    let mut mount = home;
    while let Some(parent) = mount.parent().filter(|p| device(p) == Some(home_device)) {
        mount = parent;
    }
    Some(Drive {
        name: mount_name(mount),
        device: PathBuf::new(),
        mount: Some(mount.to_path_buf()),
        can_eject: false,
        space: None,
    })
}

fn mount_name(mount: &Path) -> String {
    match mount.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => "System".into(),
    }
}

/// Blocking, and slow on a network mount that stopped answering.
fn space(mount: &Path) -> Option<Space> {
    let path = CString::new(mount.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut s) } != 0 {
        return None;
    }
    let unit = s.f_frsize as u64;
    let total = s.f_blocks as u64 * unit;
    let free = s.f_bavail as u64 * unit;
    (total > 0).then_some(Space { total, free })
}

/// Mounts through udisks (polkit may ask for a password) and returns the mount point.
pub fn mount(device: &Path) -> Result<PathBuf, String> {
    if let Some(m) = mount_point(device) {
        return Ok(m);
    }
    udisks("mount", device)?;
    mount_point(device).ok_or_else(|| format!("{} did not mount", device.display()))
}

/// Unmounts, then powers the drive off when it allows that.
pub fn eject(device: &Path) -> Result<(), String> {
    if mount_point(device).is_some() {
        udisks("unmount", device)?;
    }
    let _ = udisks("power-off", device); // Internal disks refuse; unmounted is enough.
    Ok(())
}

/// The drive an lsblk row describes, or None when the row is hidden or lacks a column.
fn drive(row: &HashMap<String, String>) -> Option<Drive> {
    const HIDDEN_FS: [&str; 5] = [
        "",
        "swap",
        "LVM2_member",
        "crypto_LUKS",
        "linux_raid_member",
    ];
    let column = |key: &str| row.get(key).map(String::as_str);
    let device = column("NAME")?;
    let (label, size, mount) = (column("LABEL")?, column("SIZE")?, column("MOUNTPOINT")?);
    let (kind, fstype) = (column("TYPE")?, column("FSTYPE")?);
    if device.is_empty()
        || HIDDEN_FS.contains(&fstype)
        || kind == "loop"
        || mount.starts_with("/boot")
    {
        return None;
    }
    let mount = Some(PathBuf::from(mount)).filter(|m| !m.as_os_str().is_empty());
    let can_eject = (column("RM") == Some("1") || column("HOTPLUG") == Some("1"))
        && mount.as_deref() != Some(Path::new("/"));
    let name = match (label, &mount) {
        // Image builders often label the root partition "rootfs".
        (label, Some(m)) if m == Path::new("/") && label.eq_ignore_ascii_case("rootfs") => {
            mount_name(m)
        }
        (label, _) if !label.is_empty() => label.to_string(),
        (_, Some(m)) => mount_name(m),
        (_, None) => match size.parse() {
            Ok(bytes) => format!("{} Volume", format::size(bytes)),
            Err(_) => "Volume".into(),
        },
    };
    Some(Drive {
        name,
        device: PathBuf::from(device),
        mount,
        can_eject,
        space: None,
    })
}

/// Rows of `lsblk -P -p`, one map of column to value per device.
fn lsblk(args: &[&str]) -> Vec<HashMap<String, String>> {
    let Ok(out) = Command::new("lsblk").args(["-P", "-p"]).args(args).output() else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(parse_pairs)
        .filter(|f| !f.is_empty())
        .collect()
}

/// Parses `KEY="value" KEY2="value"`, where lsblk escapes quotes and odd bytes as `\xHH`.
fn parse_pairs(line: &str) -> HashMap<String, String> {
    let mut fields = HashMap::new();
    let mut rest = line;
    while let Some((key, after)) = rest.split_once("=\"") {
        let Some((value, tail)) = after.split_once('"') else {
            break;
        };
        fields.insert(key.trim().to_string(), unescape(value));
        rest = tail;
    }
    fields
}

fn unescape(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'\\' && bytes.get(i + 1) == Some(&b'x'))
            .then(|| bytes.get(i + 2..i + 4))
            .flatten()
            .and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
        if let Some(b) = hex {
            out.push(b);
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn mount_point(device: &Path) -> Option<PathBuf> {
    let device = device.to_str()?;
    lsblk(&["--nodeps", "-o", "MOUNTPOINT", device])
        .into_iter()
        .next()
        .and_then(|f| {
            f.get("MOUNTPOINT")
                .filter(|m| !m.is_empty())
                .map(PathBuf::from)
        })
}

fn udisks(action: &str, device: &Path) -> Result<(), String> {
    let out = Command::new("udisksctl")
        .args([action, "-b"])
        .arg(device)
        .output()
        .map_err(|e| format!("Cannot run udisksctl: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lsblk_pairs() {
        let f = parse_pairs(
            r#"NAME="/dev/sdb1" LABEL="My \x22Disk\x22" MOUNTPOINT="/media/u/My\x20Disk" FSTYPE="vfat""#,
        );
        assert_eq!(f["NAME"], "/dev/sdb1");
        assert_eq!(f["LABEL"], "My \"Disk\"");
        assert_eq!(f["MOUNTPOINT"], "/media/u/My Disk");
        assert_eq!(f["FSTYPE"], "vfat");
    }

    #[test]
    fn only_a_generic_root_label_is_replaced() {
        let name = |mount: &str, label: &str| {
            let row = parse_pairs(&format!(
                r#"NAME="/dev/vda1" LABEL="{label}" SIZE="50000000000" MOUNTPOINT="{mount}" TYPE="part" FSTYPE="ext4""#
            ));
            drive(&row).unwrap().name
        };
        assert_eq!(name("/", ""), "System");
        assert_eq!(name("/", "rootfs"), "System");
        assert_eq!(name("/", "ROOTFS"), "System");
        assert_eq!(name("/", "Studio"), "Studio");
        assert_eq!(name("/mnt/backup", "rootfs"), "rootfs");
    }

    #[test]
    fn unmounted_drive_is_named_by_size() {
        let row = parse_pairs(
            r#"NAME="/dev/sdb1" LABEL="" SIZE="8589934592" MOUNTPOINT="" TYPE="part" FSTYPE="vfat""#,
        );
        let d = drive(&row).unwrap();
        assert_eq!((d.name.as_str(), d.mount), ("8.6 GB Volume", None));
        assert_eq!(d.device, Path::new("/dev/sdb1"));
    }

    #[test]
    fn only_removable_or_hotplug_non_root_drives_can_eject() {
        let can_eject = |line: &str| drive(&parse_pairs(line)).unwrap().can_eject;
        let row = |mount: &str, rm: &str, hotplug: &str| {
            format!(
                r#"NAME="/dev/sdb1" LABEL="" SIZE="8000000000" MOUNTPOINT="{mount}" TYPE="part" FSTYPE="ext4" RM="{rm}" HOTPLUG="{hotplug}""#
            )
        };
        assert!(can_eject(&row("/media/u/usb", "1", "0")));
        assert!(can_eject(&row("", "0", "1")));
        assert!(!can_eject(&row("/data", "0", "0")));
        assert!(!can_eject(&row("/", "1", "1")));
    }

    #[test]
    fn malformed_lsblk_rows_are_skipped() {
        for line in [
            "",
            "garbage",
            r#"NAME="/dev/sdb1" LABEL="unterminated"#,
            r#"NAME="/dev/sdb1" FSTYPE="vfat""#,
            r#"NAME="" LABEL="" SIZE="1G" MOUNTPOINT="" TYPE="part" FSTYPE="ext4""#,
            r#"NAME="/dev/sdb1" LABEL="\x" SIZE="\xé" MOUNTPOINT="\x4" TYPE="part""#,
        ] {
            assert!(drive(&parse_pairs(line)).is_none(), "{line}");
        }
    }

    #[test]
    fn drives_lists_real_filesystems() {
        for d in drives() {
            assert!(
                d.device.starts_with("/dev") || d.device.as_os_str().is_empty(),
                "{d:?}"
            );
            assert!(!d.name.is_empty());
            if let Some(s) = d.space {
                assert!(s.free <= s.total && (0. ..=1.).contains(&s.used()), "{d:?}");
            }
        }
    }

    #[test]
    fn root_has_space() {
        let s = space(Path::new("/")).unwrap();
        assert!(s.total > 0 && s.free <= s.total);
    }

    #[test]
    fn home_filesystem_is_added_only_when_unlisted() {
        let dir = std::env::temp_dir();
        let unlisted = home_filesystem(&[], &dir).unwrap();
        let mount = unlisted.mount.clone().unwrap();
        assert!(dir.starts_with(&mount) && !unlisted.can_eject);
        assert!(home_filesystem(&[unlisted], &dir).is_none());
    }
}
