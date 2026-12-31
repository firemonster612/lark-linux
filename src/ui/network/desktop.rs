//! The desktop's network services, the only code here that runs programs.
//! Lark never talks to a server itself: KIOFuse or GVFS mounts it as a local
//! folder, and asks for any password through the desktop's own dialogs or
//! keyring. Discovery reads what GVFS or Avahi already found on the local
//! network; nothing here probes hosts. Every function blocks.

use std::io;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use super::address::{Address, Protocol};

/// Runs a program with arguments, as `run` does. Tests pass a fake.
pub type Run<'a> = &'a dyn Fn(&str, &[&str]) -> io::Result<Output>;

/// Runs `program` with no input, so nothing can prompt on a terminal.
pub fn run(program: &str, args: &[&str]) -> io::Result<Output> {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    KioFuse,
    Gvfs,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    pub path: PathBuf,
    pub backend: Backend,
}

/// Mounts `address` and returns its local folder. KIOFuse comes first, as on
/// Plasma; GVFS is used only when KIOFuse is not installed.
pub fn mount(address: &Address, run: Run) -> Result<Mount, String> {
    if let Some(result) = kiofuse(address, run) {
        return result.map(|path| Mount {
            path,
            backend: Backend::KioFuse,
        });
    }
    gvfs(address, run).map(|path| Mount {
        path,
        backend: Backend::Gvfs,
    })
}

/// Unmounts a GVFS mount. KIOFuse has no per-location unmount; its mounts
/// expire on their own.
pub fn unmount(address: &Address, run: Run) -> Result<(), String> {
    let out = run("gio", &["mount", "-u", &address.gio()]).map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(gio_error(&out))
    }
}

/// `None` when KIOFuse is not available.
fn kiofuse(address: &Address, run: Run) -> Option<Result<PathBuf, String>> {
    const ARGS: [&str; 10] = [
        "call",
        "--session",
        // Room for the user to answer the desktop's password dialog.
        "--timeout",
        "600",
        "--dest",
        "org.kde.KIOFuse",
        "--object-path",
        "/org/kde/KIOFuse",
        "--method",
        "org.kde.KIOFuse.VFS.mountUrl",
    ];
    let mut args = ARGS.to_vec();
    args.push(address.as_str());
    let out = run("gdbus", &args).ok()?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    if stderr.contains("ServiceUnknown") || stderr.contains("NameHasNoOwner") {
        return None;
    }
    if !out.status.success() {
        // `GDBus.Error:org.kde.KIOFuse.VFS.Error.CouldNotMount: why`
        let why = stderr
            .rsplit_once("GDBus.Error:")
            .map_or(&*stderr, |(_, e)| e);
        let why = why.split_once(": ").map_or(why, |(_, e)| e);
        return Some(Err(why.trim().to_string()));
    }
    Some(
        gvariant_string(&String::from_utf8_lossy(&out.stdout))
            .map(PathBuf::from)
            .ok_or_else(|| "KIOFuse gave no folder".to_string()),
    )
}

/// The string in gdbus's one-string reply, `('/path',)`.
fn gvariant_string(reply: &str) -> Option<String> {
    let inner = reply.trim().strip_prefix('(')?.strip_suffix(",)")?;
    let quote = inner.chars().next().filter(|q| *q == '\'' || *q == '"')?;
    let body = inner.strip_prefix(quote)?.strip_suffix(quote)?;
    let mut out = String::new();
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        out.push(if c == '\\' { chars.next()? } else { c });
    }
    Some(out)
}

fn gvfs(address: &Address, run: Run) -> Result<PathBuf, String> {
    let url = address.gio();
    // Mounting fails when the location is already mounted, so the local
    // path decides.
    let mounted = run("gio", &["mount", &url]);
    let info = run("gio", &["info", "-a", "standard::name", &url]);
    let local = info.ok().filter(|o| o.status.success()).and_then(|o| {
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .find_map(|l| l.strip_prefix("local path: ").map(PathBuf::from))
    });
    match (local, mounted) {
        (Some(path), _) => Ok(path),
        (None, Err(e)) if e.kind() == io::ErrorKind::NotFound => {
            Err("Connecting to servers needs kio-fuse or GVFS".into())
        }
        (None, Err(e)) => Err(e.to_string()),
        (None, Ok(out)) if out.status.success() => {
            Err("GVFS has no local folder for it. Start gvfsd-fuse or install kio-fuse".into())
        }
        (None, Ok(out)) => Err(gio_error(&out)),
    }
}

fn gio_error(out: &Output) -> String {
    let text =
        String::from_utf8_lossy(&out.stderr).to_string() + &String::from_utf8_lossy(&out.stdout);
    if text.to_lowercase().contains("password") {
        return "It needs a password, and GVFS can only use one from the keyring. Install kio-fuse so the desktop can ask".into();
    }
    let line = text
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("gio failed");
    // `gio: smb://nas/: why`
    let line = line.strip_prefix("gio: ").unwrap_or(line);
    let line = match line.split_once("://") {
        Some((_, rest)) => rest.split_once(": ").map_or(line, |(_, why)| why),
        None => line,
    };
    line.trim().to_string()
}

/// A server the desktop found on the local network.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub name: String,
    pub address: Address,
}

/// Servers GVFS lists under `network:///`, or Avahi when GVFS has none.
pub fn discover(run: Run) -> Result<Vec<Found>, String> {
    let gio = run(
        "gio",
        &["list", "-d", "-a", "standard::target-uri", "network:///"],
    );
    let mut found = match &gio {
        Ok(out) if out.status.success() => parse_gio(&String::from_utf8_lossy(&out.stdout)),
        _ => Vec::new(),
    };
    if found.is_empty() {
        match run(
            "avahi-browse",
            &["--all", "--terminate", "--resolve", "--parsable"],
        ) {
            Ok(out) => found = parse_avahi(&String::from_utf8_lossy(&out.stdout)),
            Err(_) if gio.is_err() => {
                return Err("Browsing needs GVFS or avahi-browse".into());
            }
            Err(_) => {}
        }
    }
    found.sort_by_key(|f| f.name.to_lowercase());
    found.dedup_by(|a, b| a.address == b.address);
    Ok(found)
}

/// `gio list -d -a standard::target-uri` lines: `Name\tstandard::target-uri=url`.
fn parse_gio(text: &str) -> Vec<Found> {
    text.lines()
        .filter_map(|line| {
            let (name, attrs) = line.split_once('\t')?;
            let url = attrs.split_once("standard::target-uri=")?.1;
            let url = url.split_whitespace().next()?;
            let address = Address::parse(url, Protocol::Smb).ok()?;
            Some(Found {
                name: name.to_string(),
                address,
            })
        })
        .collect()
}

/// Resolved `avahi-browse --parsable` lines:
/// `=;iface;proto;name;type;domain;host;ip;port;"txt" ...`.
fn parse_avahi(text: &str) -> Vec<Found> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split(';').collect();
            if f.len() < 9 || f[0] != "=" {
                return None;
            }
            let (scheme, default_port) = match f[4] {
                "_smb._tcp" => ("smb", "445"),
                "_sftp-ssh._tcp" => ("sftp", "22"),
                "_webdav._tcp" => ("webdav", "80"),
                "_webdavs._tcp" => ("webdavs", "443"),
                _ => return None,
            };
            let port = match f[8] {
                p if p == default_port => String::new(),
                p => format!(":{p}"),
            };
            let txt = f.get(9).copied().unwrap_or_default();
            let path = txt
                .split('"')
                .find_map(|t| t.strip_prefix("path="))
                .unwrap_or("/");
            let url = format!("{scheme}://{}{port}{path}", unescape(f[6]));
            let address = Address::parse(&url, Protocol::Smb).ok()?;
            Some(Found {
                name: unescape(f[3]),
                address,
            })
        })
        .collect()
}

/// Undoes Avahi's escapes: `\032` is a decimal byte, `\.` a literal dot.
fn unescape(s: &str) -> String {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let digits = b
            .get(i + 1..i + 4)
            .and_then(|d| std::str::from_utf8(d).ok());
        match (b[i], digits.and_then(|d| d.parse::<u8>().ok())) {
            (b'\\', Some(byte)) => {
                out.push(byte);
                i += 4;
            }
            (b'\\', None) if i + 1 < b.len() => {
                out.push(b[i + 1]);
                i += 2;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;
    use std::rc::Rc;

    fn out(code: i32, stdout: &str, stderr: &str) -> io::Result<Output> {
        Ok(Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: stdout.into(),
            stderr: stderr.into(),
        })
    }

    fn missing() -> io::Result<Output> {
        Err(io::ErrorKind::NotFound.into())
    }

    fn addr(url: &str) -> Address {
        Address::parse(url, Protocol::Smb).unwrap()
    }

    type Calls = Rc<RefCell<Vec<String>>>;

    /// Answers each call with `answer` and records the command lines.
    fn fake(
        answer: impl Fn(&str, &[&str]) -> io::Result<Output>,
    ) -> (impl Fn(&str, &[&str]) -> io::Result<Output>, Calls) {
        let calls = Calls::default();
        let log = calls.clone();
        let run = move |p: &str, a: &[&str]| {
            log.borrow_mut().push(format!("{p} {}", a.join(" ")));
            answer(p, a)
        };
        (run, calls)
    }

    #[test]
    fn kiofuse_mounts_first() {
        let (run, calls) = fake(|_, _| out(0, "('/run/user/1/kio-fuse-x/smb/nas/it\\'s',)\n", ""));
        let m = mount(&addr("smb://nas/it's"), &run).unwrap();
        assert_eq!(m.backend, Backend::KioFuse);
        assert_eq!(m.path, PathBuf::from("/run/user/1/kio-fuse-x/smb/nas/it's"));
        let calls = calls.borrow();
        assert_eq!(calls.len(), 1);
        assert!(
            calls[0].ends_with("org.kde.KIOFuse.VFS.mountUrl smb://nas/it's"),
            "{}",
            calls[0]
        );
    }

    #[test]
    fn kiofuse_errors_are_reported_without_falling_back() {
        let err = "Error: GDBus.Error:org.kde.KIOFuse.VFS.Error.CouldNotMount: User canceled.\n";
        let (run, calls) = fake(|_, _| out(1, "", err));
        assert_eq!(
            mount(&addr("smb://nas/x"), &run),
            Err("User canceled.".into())
        );
        assert_eq!(calls.borrow().len(), 1);
    }

    #[test]
    fn falls_back_to_gvfs_without_kiofuse() {
        let unknown = "Error: GDBus.Error:org.freedesktop.DBus.Error.ServiceUnknown: nope";
        let (run, calls) = fake(|p, a| match (p, a[0]) {
            ("gdbus", _) => out(1, "", unknown),
            ("gio", "mount") => out(2, "", "gio: dav://h/x: Location is already mounted\n"),
            ("gio", "info") => out(
                0,
                "display name: x\nlocal path: /run/user/1/gvfs/dav:host=h\n",
                "",
            ),
            _ => missing(),
        });
        let m = mount(&addr("webdav://h/x"), &run).unwrap();
        assert_eq!(m.backend, Backend::Gvfs);
        assert_eq!(m.path, PathBuf::from("/run/user/1/gvfs/dav:host=h"));
        assert!(calls.borrow()[1].ends_with("mount dav://h/x"));
    }

    #[test]
    fn gvfs_failures_read_plainly() {
        let (run, _) = fake(|p, a| match (p, a[0]) {
            ("gio", "mount") => out(
                2,
                "Password:\n",
                "gio: smb://nas/: Operation was cancelled\n",
            ),
            ("gio", _) => out(1, "", ""),
            _ => missing(),
        });
        assert!(mount(&addr("smb://nas/"), &run)
            .unwrap_err()
            .contains("kio-fuse"));

        let (run, _) = fake(|p, a| match (p, a[0]) {
            ("gio", "mount") => out(2, "", "gio: smb://nas/: Host is down\n"),
            ("gio", _) => out(1, "", ""),
            _ => missing(),
        });
        assert_eq!(mount(&addr("smb://nas/"), &run), Err("Host is down".into()));

        let (run, _) = fake(|_, _| missing());
        assert!(mount(&addr("smb://nas/"), &run)
            .unwrap_err()
            .contains("needs"));
    }

    #[test]
    fn discovers_through_gvfs() {
        let listing = "NAS\tstandard::target-uri=smb://nas/\n\
                       Windows Network\tstandard::target-uri=smb:///\n\
                       Laptop (SSH)\tstandard::target-uri=sftp://laptop.local:22/\n\
                       Printer\n";
        let (run, calls) = fake(move |p, _| match p {
            "gio" => out(0, listing, ""),
            _ => missing(),
        });
        let found = discover(&run).unwrap();
        let names: Vec<_> = found
            .iter()
            .map(|f| (f.name.as_str(), f.address.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("Laptop (SSH)", "sftp://laptop.local:22/"),
                ("NAS", "smb://nas/")
            ]
        );
        assert_eq!(calls.borrow().len(), 1);
    }

    #[test]
    fn discovers_through_avahi_without_gvfs() {
        let listing = "+;eth0;IPv4;My\\032NAS;_smb._tcp;local\n\
            =;eth0;IPv4;My\\032NAS;_smb._tcp;local;nas.local;192.168.1.2;445;\n\
            =;eth0;IPv6;My\\032NAS;_smb._tcp;local;nas.local;fe80::1;445;\n\
            =;eth0;IPv4;Files;_webdavs._tcp;local;box.local;192.168.1.3;8443;\"path=/dav\" \"u=x\"\n\
            =;eth0;IPv4;Printer;_ipp._tcp;local;p.local;192.168.1.4;631;\n";
        let (run, _) = fake(move |p, _| match p {
            "avahi-browse" => out(0, listing, ""),
            _ => missing(),
        });
        let found = discover(&run).unwrap();
        let names: Vec<_> = found
            .iter()
            .map(|f| (f.name.as_str(), f.address.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("Files", "webdavs://box.local:8443/dav"),
                ("My NAS", "smb://nas.local/")
            ]
        );
    }

    #[test]
    fn discovery_says_what_is_missing() {
        let (run, _) = fake(|_, _| missing());
        assert!(discover(&run).is_err());
    }
}
