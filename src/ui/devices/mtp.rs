//! GVFS owns each MTP mount. KIOFuse instead exposes all KIO locations
//! under one session mount, which must never be ejected for a single phone.
use super::{Device, Link};
use anyhow::{bail, Context, Result};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use zbus::blocking::{Connection, Proxy};

fn run(program: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(program)
        .args(args)
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8(output.stdout)?)
}

fn phone(name: &str, link: Link) -> Device {
    Device {
        share: false,
        name: name.into(),
        icon: "phone",
        battery: None,
        link,
    }
}

fn volumes(list: &str) -> Vec<Device> {
    let mut name = None;
    let mut devices = Vec::new();
    for line in list.lines().map(str::trim) {
        if line.starts_with("Volume(") {
            name = line.split_once("): ").map(|(_, n)| n);
        }
        let item = if let Some(uri) = line.strip_prefix("activation_root=") {
            name.map(|n| (n, uri))
        } else if line.starts_with("Mount(") {
            line.split_once("): ")
                .and_then(|(_, s)| s.rsplit_once(" -> "))
        } else {
            None
        };
        if let Some((name, uri)) = item.filter(|(_, u)| u.starts_with("mtp://")) {
            let link = Link::Gvfs(uri.trim_end_matches('/').into());
            if !devices.iter().any(|d: &Device| d.link == link) {
                devices.push(phone(name, link));
            }
        }
    }
    devices
}

fn kio_devices(list: &str) -> Vec<Device> {
    list.lines()
        .map(str::trim)
        .filter(|name| !matches!(*name, "" | "." | "..") && !name.contains('/'))
        .map(|name| phone(name, kio_link(name)))
        .collect()
}

fn kio_link(name: &str) -> Link {
    let mut url = url::Url::parse("mtp:/").unwrap();
    url.path_segments_mut().unwrap().push(name);
    Link::Kio(url.into())
}

/// Whether udev has marked a USB device as a phone or player. GVFS and KIO
/// find MTP devices by the same marks. Reading them costs far less than
/// running `gio` and `kioclient`, which the places column would otherwise do
/// every few seconds. True when there is no udev database to ask.
fn attached() -> bool {
    let Ok(devices) = std::fs::read_dir("/run/udev/data") else {
        return true;
    };
    devices
        .flatten()
        // 189 is the kernel's major number for USB devices.
        .filter(|d| d.file_name().as_encoded_bytes().starts_with(b"c189:"))
        .filter_map(|d| std::fs::read_to_string(d.path()).ok())
        .any(|marks| marks_phone(&marks))
}

fn marks_phone(udev: &str) -> bool {
    udev.lines()
        .any(|l| l.starts_with("E:ID_MTP_DEVICE=") || l.starts_with("E:ID_MEDIA_PLAYER="))
}

pub(super) fn list() -> Vec<Device> {
    if !attached() {
        return Vec::new();
    }
    let devices = volumes(&run("gio", &["mount", "-li"]).unwrap_or_default());
    if !devices.is_empty() {
        return devices;
    }
    list_kio()
}

fn list_kio() -> Vec<Device> {
    for client in ["kioclient", "kioclient6", "kioclient5"] {
        if let Ok(list) = run(client, &["ls", "mtp:/"]) {
            return kio_devices(&list);
        }
    }
    Vec::new()
}

pub(super) fn open(name: &str, preferred: Link) -> Result<(PathBuf, Link)> {
    open_with(
        name,
        preferred,
        |link| match link {
            Link::Gvfs(uri) => mount(uri),
            Link::Kio(uri) => kio_mount(uri),
            Link::Connect(_) => unreachable!(),
        },
        |link| match link {
            Link::Gvfs(_) => list_kio(),
            Link::Kio(_) => volumes(&run("gio", &["mount", "-li"]).unwrap_or_default()),
            Link::Connect(_) => unreachable!(),
        },
    )
}

fn open_with(
    name: &str,
    preferred: Link,
    mount: impl Fn(&Link) -> Result<PathBuf>,
    alternatives: impl FnOnce(&Link) -> Vec<Device>,
) -> Result<(PathBuf, Link)> {
    let first = match mount(&preferred) {
        Ok(path) => return Ok((path, preferred)),
        Err(error) => error,
    };
    let alternatives = alternatives(&preferred);
    let mut matching = alternatives.iter().filter(|phone| phone.name == name);
    let alternative = match matching.next() {
        Some(phone) if matching.next().is_none() => phone.link.clone(),
        // KIOFuse can be present without a kioclient executable.
        None if matches!(preferred, Link::Gvfs(_)) => kio_link(name),
        _ => return Err(first),
    };
    mount(&alternative)
        .map(|path| (path, alternative))
        .with_context(|| format!("{first}"))
}

fn local_path(info: &str) -> Option<PathBuf> {
    info.lines()
        .find_map(|l| l.strip_prefix("local path: "))
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

pub(super) fn mount(uri: &str) -> Result<PathBuf> {
    // gio mount fails for already mounted volumes. Ask GVFS for the exact
    // FUSE path, including any escaping or disambiguation it chose.
    let result = run("gio", &["mount", uri]);
    let info = run("gio", &["info", "-a", "standard::name", uri]).unwrap_or_default();
    if let Some(path) = local_path(&info).filter(|p| p.is_dir()) {
        return Ok(path);
    }
    result?;
    bail!("GVFS has no local folder for this phone. Check that gvfsd-fuse is running")
}

pub(super) fn kio_mount(uri: &str) -> Result<PathBuf> {
    let bus = Connection::session()?;
    let kio = Proxy::new(
        &bus,
        "org.kde.KIOFuse",
        "/org/kde/KIOFuse",
        "org.kde.KIOFuse.VFS",
    )?;
    let path: String = kio
        .call("mountUrl", &(uri,))
        .context("Could not open the phone through KIOFuse")?;
    let path = PathBuf::from(path);
    if !path.is_absolute() || !path.is_dir() {
        bail!("KIOFuse returned no accessible folder");
    }
    Ok(path)
}

pub(super) fn eject(uri: &str) -> Result<()> {
    run("gio", &["mount", "-u", uri])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_phone_detected_by_gvfs_can_open_through_kio() {
        let gvfs = Link::Gvfs("mtp://[usb:001,005]".into());
        let kio = Link::Kio("mtp:/My%20Phone".into());
        let path = PathBuf::from("/run/user/1000/kio-fuse/My Phone");
        let result = open_with(
            "My Phone",
            gvfs,
            |link| {
                if *link == kio {
                    Ok(path.clone())
                } else {
                    bail!("no GVFS FUSE path")
                }
            },
            |_| {
                vec![
                    phone("Other Phone", Link::Kio("mtp:/Other".into())),
                    phone("My Phone", kio.clone()),
                ]
            },
        )
        .unwrap();
        assert_eq!(result, (path, kio));
    }

    #[test]
    fn udev_marks_tell_phones_from_other_usb_devices() {
        let mouse = "I:1\nE:ID_BUS=usb\nE:ID_MODEL=ID_MTP_DEVICE\nG:seat\n";
        assert!(!marks_phone(mouse));
        assert!(marks_phone(&format!("{mouse}E:ID_MTP_DEVICE=1\n")));
        assert!(marks_phone(&format!("{mouse}E:ID_MEDIA_PLAYER=1\n")));
    }

    #[test]
    fn only_mtp_volumes_and_no_duplicate_mounts() {
        let list = "Volume(0): My Phone\n  activation_root=mtp://My_Phone_01/\n  Mount(0): Phone -> mtp://My_Phone_01/\nVolume(1): Disk\n  activation_root=file:///media/Disk\nMount(2): Camera -> mtp://[usb:001,005]/";
        let phones = volumes(list);
        assert_eq!(phones.len(), 2);
        assert_eq!(phones[0].name, "My Phone");
        assert_eq!(phones[1].link, Link::Gvfs("mtp://[usb:001,005]".into()));
    }
    #[test]
    fn fuse_paths_and_kio_device_names() {
        for p in [
            "/run/user/1000/gvfs/mtp:host=Pixel_2",
            "/home/tb/.local/share/gvfs/mtp:host=My Phone",
        ] {
            assert_eq!(
                local_path(&format!("uri: mtp://x/\nlocal path: {p}\n")),
                Some(PathBuf::from(p))
            );
        }
        assert_eq!(local_path("local path: ../x"), None);
        let phones = kio_devices(".\n..\nMy #1\n\n");
        assert_eq!(phones.len(), 1);
        assert_eq!(phones[0].link, Link::Kio("mtp:/My%20%231".into()));
    }
}
