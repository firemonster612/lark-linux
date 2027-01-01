//! Blocking KDE Connect calls. The daemon filters out unpaired and offline
//! peers. Checking its owner first avoids activating it just to draw Places.
use super::{Device, Link};
use anyhow::{bail, Context, Result};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;
use zbus::blocking::{connection::Builder, fdo::DBusProxy, Connection, Proxy};

const SERVICE: &str = "org.kde.kdeconnect";
const ROOT: &str = "/modules/kdeconnect";

/// One connection for every call, replaced once the bus has closed it.
fn bus() -> zbus::Result<Connection> {
    static BUS: Mutex<Option<Connection>> = Mutex::new(None);
    let mut shared = BUS.lock().unwrap();
    if let Some(bus) = shared.as_ref().filter(|bus| !bus.is_closed()) {
        return Ok(bus.clone());
    }
    let bus = Builder::session()?
        .method_timeout(Duration::from_secs(30))
        .build()?;
    Ok(shared.insert(bus).clone())
}

fn plugin(bus: &Connection, id: &str, name: &str) -> zbus::Result<Proxy<'static>> {
    Proxy::new(
        bus,
        SERVICE,
        format!("{ROOT}/devices/{id}/{name}"),
        format!("org.kde.kdeconnect.device.{name}"),
    )
}

fn peer(id: String, name: String, kind: &str, charge: Option<i32>, share: bool) -> Device {
    let icon = match kind {
        "tablet" => "tablet",
        "desktop" | "laptop" => "laptop",
        _ => "phone",
    };
    Device {
        link: Link::Connect(id),
        name,
        icon,
        battery: charge.filter(|n| (0..=100).contains(n)),
        share,
    }
}

fn discover(bus: &Connection) -> zbus::Result<Vec<Device>> {
    if !DBusProxy::new(bus)?.name_has_owner(SERVICE.try_into()?)? {
        return Ok(Vec::new());
    }
    let daemon = Proxy::new(bus, SERVICE, ROOT, "org.kde.kdeconnect.daemon")?;
    let ids: Vec<String> = daemon.call("devices", &(true, true))?;
    Ok(ids
        .into_iter()
        .filter_map(|id| {
            let proxy = Proxy::new(
                bus,
                SERVICE,
                format!("{ROOT}/devices/{id}"),
                "org.kde.kdeconnect.device",
            )
            .ok()?;
            let name = proxy.get_property::<String>("name").ok()?;
            let kind = proxy.get_property::<String>("type").unwrap_or_default();
            let charge = plugin(bus, &id, "battery").ok().and_then(|battery| {
                if battery.get_property::<bool>("hasBattery") == Ok(false) {
                    None
                } else {
                    battery.get_property("charge").ok()
                }
            });
            let share = proxy
                .call::<_, _, bool>("hasPlugin", &("kdeconnect_share",))
                .unwrap_or(false);
            Some(peer(id, name, &kind, charge, share))
        })
        .collect())
}

pub(super) fn list() -> Vec<Device> {
    bus().and_then(|b| discover(&b)).unwrap_or_else(|_| {
        cli(&["--list-available", "--id-name-only"])
            .map(|text| parse_cli(&text))
            .unwrap_or_default()
    })
}

fn parse_cli(text: &str) -> Vec<Device> {
    text.lines()
        .filter_map(|line| {
            let (id, name) = line.split_once(' ')?;
            if id.is_empty()
                || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                || name.trim().is_empty()
            {
                return None;
            }
            Some(peer(id.into(), name.trim().into(), "", None, true))
        })
        .collect()
}

fn cli(args: &[&str]) -> Result<String> {
    let output = Command::new("kdeconnect-cli").args(args).output()?;
    if !output.status.success() {
        bail!(
            "KDE Connect failed. {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8(output.stdout)?.trim_end().to_owned())
}

pub(super) fn mount(id: &str) -> Result<PathBuf> {
    let path: String = match bus() {
        Ok(bus) => {
            let sftp = plugin(&bus, id, "sftp")?;
            if !sftp
                .call::<_, _, bool>("mountAndWait", &())
                .context("Check that remote file browsing is enabled in KDE Connect")?
            {
                let reason: String = sftp.call("getMountError", &())?;
                bail!("KDE Connect could not mount the device. {reason}");
            }
            sftp.call("mountPoint", &())?
        }
        Err(_) => {
            cli(&["-d", id, "--mount"])?;
            cli(&["-d", id, "--get-mount-point"])?
        }
    };
    let path = PathBuf::from(path);
    if !path.is_absolute() || !path.is_dir() {
        bail!("KDE Connect returned no accessible folder");
    }
    Ok(path)
}

pub(super) fn send(id: &str, paths: &[PathBuf]) -> Result<()> {
    let urls = paths
        .iter()
        .map(|path| {
            if !path.is_file() {
                bail!("Select regular files to send");
            }
            url::Url::from_file_path(path)
                .map(String::from)
                .map_err(|_| anyhow::anyhow!("Invalid file path"))
        })
        .collect::<Result<Vec<_>>>()?;
    match bus() {
        Ok(bus) => {
            let share = plugin(&bus, id, "share")?;
            for url in urls {
                share.call::<_, _, ()>("shareUrl", &(url,))?;
            }
        }
        Err(_) => {
            for url in urls {
                cli(&["-d", id, "--share", &url])?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cli_keeps_names_and_rejects_bad_ids() {
        let items = parse_cli("abc123 Jo's Phone\na_b Office tablet\n-bad ignore\nempty \n");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name, "Jo's Phone");
        assert_eq!(items[1].link, Link::Connect("a_b".into()));
    }
    #[test]
    fn device_types_and_optional_charge() {
        let device = |kind, charge| peer("id".into(), "name".into(), kind, Some(charge), true);
        assert_eq!(device("phone", 0).battery, Some(0));
        assert_eq!(device("tablet", 100).icon, "tablet");
        assert_eq!(device("desktop", -1).battery, None);
        assert_eq!(device("laptop", 101).icon, "laptop");
    }
}
