use std::collections::HashMap;
use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use zbus::blocking::{fdo::DBusProxy, Connection, Proxy};
use zbus::proxy::MethodFlags;
use zbus::zvariant::{Fd, OwnedObjectPath, Value};

const UDISKS: &str = "org.freedesktop.UDisks2";

pub(super) fn available() -> bool {
    let check = || -> zbus::Result<bool> {
        Ok(DBusProxy::new(&Connection::system()?)?.name_has_owner(UDISKS.try_into()?)?)
    };
    check().unwrap_or(false)
}

pub(super) fn mount(path: &Path) -> anyhow::Result<(PathBuf, Option<String>)> {
    let image = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    anyhow::ensure!(image.metadata()?.is_file(), "Choose a regular ISO file");
    let bus = Connection::system()?;
    let manager = proxy(&bus, "/org/freedesktop/UDisks2/Manager", "Manager")?;
    let options = HashMap::from([("read-only", Value::from(true))]);
    let device: OwnedObjectPath = manager
        .call_with_flags(
            "LoopSetup",
            MethodFlags::AllowInteractiveAuth.into(),
            &(Fd::from(&image), options),
        )?
        .ok_or_else(|| zbus::Error::Failure("UDisks2 did not return a loop device".into()))?;
    let mounted = proxy(&bus, device.as_str(), "Filesystem").and_then(|filesystem| {
        let options: HashMap<&str, Value<'_>> = HashMap::new();
        filesystem
            .call_with_flags::<_, _, String>(
                "Mount",
                MethodFlags::AllowInteractiveAuth.into(),
                &(options,),
            )
            .and_then(|path| {
                path.ok_or_else(|| {
                    zbus::Error::Failure("UDisks2 did not return a mount point".into())
                })
            })
    });
    let loop_device = || proxy(&bus, device.as_str(), "Loop");
    let options = HashMap::<&str, Value<'_>>::new();
    match mounted {
        Ok(dir) => {
            let notice = loop_device()
                .and_then(|device| device.call::<_, _, ()>("SetAutoclear", &(true, options)))
                .err()
                .map(|error| {
                    format!(
                        "The ISO is mounted. Loop device {device} may need manual cleanup. {error}"
                    )
                });
            Ok((dir.into(), notice))
        }
        Err(error) => {
            if let Err(cleanup) =
                loop_device().and_then(|device| device.call::<_, _, ()>("Delete", &(options,)))
            {
                anyhow::bail!(
                    "Mount failed: {error}. Couldn't delete loop device {device}: {cleanup}"
                );
            }
            Err(error.into())
        }
    }
}

fn proxy<'a>(bus: &Connection, path: &'a str, interface: &str) -> zbus::Result<Proxy<'a>> {
    Proxy::new(bus, UDISKS, path, format!("{UDISKS}.{interface}"))
}
