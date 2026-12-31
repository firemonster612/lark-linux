//! Dropbox's Linux command socket. See nautilus-dropbox's
//! dropbox-command-client.c and nautilus_dropbox_parse_menu. The daemon
//! owns the verbs (including localized labels) and the clipboard.
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::badge::Status;
use super::Account;

const FAILED: &str = "Dropbox didn't answer. Check that the desktop app is running.";

pub(super) fn accounts() -> Vec<Account> {
    #[derive(serde::Deserialize)]
    struct Root {
        path: PathBuf,
    }
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    if Client::connect().is_err() {
        return Vec::new();
    }
    let info = std::fs::File::open(home.join(".dropbox/info.json")).ok();
    let roots: std::collections::BTreeMap<String, Root> = info
        .and_then(|f| serde_json::from_reader(f.take(64 * 1024)).ok())
        .unwrap_or_default();
    let mut paths: Vec<_> = roots.into_values().map(|r| r.path).collect();
    if paths.is_empty() {
        paths.push(home.join("Dropbox"));
    }
    paths
        .into_iter()
        .filter(|p| p.is_absolute() && p.is_dir())
        .map(|p| Account {
            name: p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            kind: "dropbox-app".into(),
            mount: Some(p),
            owned: false,
            view: None,
        })
        .collect()
}

pub(super) struct Client(BufReader<UnixStream>);

fn escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
}

fn unescape(value: &str) -> String {
    let mut chars = value.chars();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        out.push(if c == '\\' {
            match chars.next() {
                Some('n') => '\n',
                Some('t') => '\t',
                Some(other) => other,
                None => '\\',
            }
        } else {
            c
        });
    }
    out
}

impl Client {
    pub fn connect() -> Result<Self, String> {
        Self::at(
            &dirs::home_dir()
                .ok_or(FAILED)?
                .join(".dropbox/command_socket"),
        )
    }

    fn at(socket: &Path) -> Result<Self, String> {
        let stream = UnixStream::connect(socket).map_err(|_| FAILED)?;
        let timeout = Some(Duration::from_secs(2));
        stream.set_read_timeout(timeout).map_err(|_| FAILED)?;
        stream.set_write_timeout(timeout).map_err(|_| FAILED)?;
        Ok(Self(BufReader::new(stream)))
    }

    fn line(&mut self) -> Result<String, String> {
        let mut line = String::new();
        (&mut self.0)
            .take(65536)
            .read_line(&mut line)
            .map_err(|_| FAILED)?;
        if !line.ends_with('\n') {
            return Err(FAILED.into());
        }
        line.pop();
        Ok(line)
    }

    /// Drain through done even on an unsupported command, so the same
    /// connection can serve a whole folder, including legacy clients.
    fn request(
        &mut self,
        command: &str,
        args: &[(&str, &str)],
        field: &str,
    ) -> Result<Vec<String>, String> {
        let mut query = format!("{command}\n");
        for (key, value) in args {
            query.push_str(&format!("{key}\t{}\n", escape(value)));
        }
        query.push_str("done\n");
        self.0
            .get_mut()
            .write_all(query.as_bytes())
            .map_err(|_| FAILED)?;
        let ok = self.line()? == "ok";
        let mut values = Vec::new();
        for _ in 0..21 {
            let line = self.line()?;
            if line == "done" {
                return if ok {
                    Ok(values)
                } else {
                    Err("Dropbox declined this action.".into())
                };
            }
            let mut columns = line.split('\t');
            if columns.next() == Some(field) {
                values.extend(columns.map(unescape));
            }
        }
        Err(FAILED.into())
    }

    pub fn status(&mut self, path: &Path, folder: bool) -> Option<Status> {
        let args = [("path", path.to_str()?)];
        if let Ok(emblems) = self.request("get_emblems", &args, "emblems") {
            if let Some(state) = emblems.iter().find_map(|s| status(s)) {
                return Some(state);
            }
        }
        let values = self
            .request("icon_overlay_file_status", &args, "status")
            .ok()?;
        if folder {
            // A legacy folder tag indicates sharing, never sync progress.
            let _ = self.request("get_folder_tag", &args, "tag");
        }
        values.iter().find_map(|s| status(s))
    }

    pub fn options(&mut self, path: &Path) -> Result<Vec<Verb>, String> {
        let mut verbs = Vec::new();
        let options = self.request(
            "icon_overlay_context_options",
            &[("paths", path.to_str().ok_or(FAILED)?)],
            "options",
        )?;
        for option in options {
            parse_option(&option, 0, &mut verbs);
        }
        Ok(verbs)
    }

    pub fn invoke(&mut self, path: &Path, verb: &str) -> Result<(), String> {
        let path = path.to_str().ok_or(FAILED)?;
        self.request(
            "icon_overlay_context_action",
            &[("paths", path), ("verb", verb)],
            "",
        )
        .map(drop)
    }

    pub fn excluded(&mut self) -> Result<Vec<PathBuf>, String> {
        self.request("get_ignore_set", &[], "ignore_set")
            .map(|v| v.into_iter().map(PathBuf::from).collect())
    }

    pub fn exclude(&mut self, path: &Path, exclude: bool) -> Result<(), String> {
        if exclude && self.status(path, true) != Some(Status::Synced) {
            return Err("Wait for Dropbox to finish syncing this folder first.".into());
        }
        let (command, key) = if exclude {
            ("ignore_set_add", "ignored")
        } else {
            ("ignore_set_remove", "removed")
        };
        let path = path.to_str().ok_or(FAILED)?;
        let values = self.request(command, &[("paths", path)], key)?;
        if values.iter().any(|v| v == path) {
            Ok(())
        } else {
            Err("Dropbox didn't change selective sync.".into())
        }
    }
}

fn status(s: &str) -> Option<Status> {
    match s.trim_start_matches("dropbox-") {
        "up to date" | "uptodate" => Some(Status::Synced),
        "syncing" | "uploading" => Some(Status::Syncing),
        "unsyncable" | "error" => Some(Status::Error),
        "online-only" | "online_only" | "onlineonly" => Some(Status::Online),
        "offline" | "available-offline" | "local" => Some(Status::Offline),
        _ => None,
    }
}

#[derive(Clone, Debug)]
pub(in crate::ui) struct Verb {
    pub label: String,
    pub name: String,
    pub enabled: bool,
}

fn decode(s: &str) -> Option<String> {
    let mut bytes = s.bytes();
    let mut out = Vec::new();
    while let Some(c) = bytes.next() {
        out.push(if c == b'%' {
            let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
            hex(bytes.next()?)? * 16 + hex(bytes.next()?)?
        } else {
            c
        });
    }
    String::from_utf8(out).ok()
}

fn parse_option(option: &str, depth: usize, verbs: &mut Vec<Verb>) {
    if depth > 4 {
        return;
    }
    let mut fields = option.splitn(3, '~').filter_map(decode);
    let (Some(label), Some(inner), Some(name)) = (fields.next(), fields.next(), fields.next())
    else {
        return;
    };
    if inner.contains('~') {
        for child in inner.split('|') {
            parse_option(child, depth + 1, verbs);
        }
    } else if !label.is_empty() && !name.is_empty() {
        verbs.push(Verb {
            enabled: !label.starts_with('!'),
            label: label.trim_start_matches('!').into(),
            name,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    #[test]
    fn replays_nautilus_protocol_on_one_connection() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("command_socket");
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let mut input = BufReader::new(listener.accept().unwrap().0);
            for (query, reply) in [
                ("get_emblems\npath\t/d/a\\tb\\n\\\\c\n", "ok\nemblems\tdropbox-syncing"),
                ("get_emblems\npath\t/d\n", "notok\nUnknown command"),
                ("icon_overlay_file_status\npath\t/d\n", "ok\nstatus\tup to date"),
                ("get_folder_tag\npath\t/d\n", "ok\ntag\tshared"),
                ("icon_overlay_context_options\npaths\t/d\n", "ok\noptions\tCopy%20link~~copylink\tMore~!Share%7Ehelp%7Eshare%7CBrowse%7E%7Ebrowse~ignored"),
                ("icon_overlay_context_action\npaths\t/d\nverb\tcopylink\n", "ok"),
                ("get_ignore_set\n", "ok\nignore_set\t/d/archive"),
                ("ignore_set_remove\npaths\t/d/archive\n", "ok\nremoved\t/d/archive"),
            ] {
                let mut bytes = vec![0; query.len()+5];
                input.read_exact(&mut bytes).unwrap();
                assert_eq!(String::from_utf8(bytes).unwrap(), format!("{query}done\n"));
                writeln!(input.get_mut(), "{reply}\ndone").unwrap();
            }
        });
        let mut client = Client::at(&path).unwrap();
        let root = Path::new("/d");
        assert_eq!(
            client.status(Path::new("/d/a\tb\n\\c"), false),
            Some(Status::Syncing)
        );
        assert_eq!(client.status(root, true), Some(Status::Synced));
        let verbs = client.options(root).unwrap();
        assert_eq!(verbs[0].label, "Copy link");
        assert!(!verbs[1].enabled);
        assert_eq!(verbs[2].name, "browse");
        client.invoke(root, &verbs[0].name).unwrap();
        let ignored = client.excluded().unwrap();
        client.exclude(&ignored[0], false).unwrap();
        server.join().unwrap();
    }
}
