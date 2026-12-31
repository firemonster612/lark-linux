//! Commands outside account setup. Never use "link" to discover a web URL.
//! As of rclone 1.76.1 all three PublicLink implementations ignore unlink
//! and can CREATE a public link even with --unlink.
use serde_json::Value;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use url::Url;

use super::rclone::{Provider, Rclone};
use super::{Account, Cloud};

impl Account {
    pub fn provider(&self) -> Option<Provider> {
        match self.kind.as_str() {
            "dropbox" | "dropbox-app" => Some(Provider::Dropbox),
            "drive" => Some(Provider::Drive),
            "onedrive" => Some(Provider::OneDrive),
            _ => None,
        }
    }

    pub fn is_view(&self) -> bool {
        self.view.is_some()
    }

    pub fn native(&self) -> bool {
        self.kind == "dropbox-app"
    }

    pub fn icon(&self) -> &'static str {
        match self.provider() {
            Some(Provider::Dropbox) => "dropbox",
            Some(Provider::Drive) => "google-drive",
            Some(Provider::OneDrive) => "onedrive",
            _ => "cloud",
        }
    }

    pub fn remote(&self) -> String {
        self.view
            .as_ref()
            .map_or_else(|| format!("{}:", self.name), |v| v.remote())
    }

    pub fn target(&self, path: &Path, folder: bool) -> Option<Target> {
        // An external mount can start at any subdirectory. Do not guess its
        // remote root and publish a link to a different file.
        if !(self.owned || self.native()) {
            return None;
        }
        let rel = path.strip_prefix(self.mount.as_ref()?).ok()?;
        if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            return None;
        }
        Some(Target {
            account: self.clone(),
            relative: rel.to_str()?.into(),
            folder,
        })
    }
}

impl Cloud {
    pub(in crate::ui) fn target(&self, path: &Path, folder: bool) -> Option<Target> {
        self.accounts
            .iter()
            .filter(|a| a.provider().is_some())
            .filter_map(|a| a.target(path, folder))
            .min_by_key(|t| t.relative.len())
    }
}

#[derive(Clone, Debug)]
pub(in crate::ui) struct Target {
    pub account: Account,
    pub relative: String,
    pub folder: bool,
}

impl Target {
    pub fn path(&self) -> PathBuf {
        self.account.mount.as_ref().unwrap().join(&self.relative)
    }
    pub fn remote(&self) -> String {
        format!("{}{}", self.account.remote(), self.relative)
    }

    pub fn link_command(&self, rclone: &Rclone, expires: bool) -> Command {
        let mut cmd = rclone.command();
        cmd.arg("link");
        if expires && self.account.provider() != Some(Provider::Drive) {
            cmd.args(["--expire", "7d"]);
        }
        cmd.arg(self.remote());
        cmd
    }

    pub fn link(&self, rclone: &Rclone, expires: bool) -> Result<String, String> {
        let text = execute(
            &mut self.link_command(rclone, expires),
            "create a public link",
        )?;
        let link = text.lines().last().unwrap_or("").trim();
        if !Url::parse(link).is_ok_and(|url| url.scheme() == "https" && url.has_host()) {
            return Err("The provider didn't return a secure link.".into());
        }
        Ok(link.into())
    }

    fn stat(&self, rclone: &Rclone) -> Result<Value, String> {
        json(
            rclone
                .command()
                .args(["lsjson", "--stat", "--original", &self.remote()]),
            "look up this item",
        )
    }

    pub fn web(
        &self,
        rclone: Option<&Rclone>,
        history: bool,
    ) -> Result<(String, Option<&'static str>), String> {
        match self.account.provider() {
            Some(Provider::Dropbox) => Ok((dropbox_url(&self.relative, history), None)),
            Some(Provider::Drive) => {
                let info = self.stat(rclone.ok_or(super::rclone::NOT_INSTALLED)?)?;
                Ok((drive_url(&info, self.folder, false)?, None))
            }
            Some(Provider::OneDrive) => {
                let rc = rclone.ok_or(super::rclone::NOT_INSTALLED)?;
                if let Some(url) = onedrive_url(&self.stat(rc)?) {
                    return Ok((url, None));
                }
                let mut parent = self.clone();
                parent.relative = Path::new(&self.relative)
                    .parent()
                    .and_then(Path::to_str)
                    .unwrap_or("")
                    .to_string();
                if let Some(url) = parent.stat(rc).ok().and_then(|v| onedrive_url(&v)) {
                    Ok((
                        url,
                        Some("OneDrive only supplied a link to the parent folder."),
                    ))
                } else {
                    Ok((
                        "https://onedrive.live.com/".into(),
                        Some("No item or folder URL. Opened OneDrive home."),
                    ))
                }
            }
            _ => Err("No website for this provider.".into()),
        }
    }

    /// Drive exposes these documents as exports with an unknown size.
    /// A real Office file has a size and must keep its desktop handler.
    pub fn google_document(&self, rclone: &Rclone) -> Result<Option<String>, String> {
        let info = self.stat(rclone)?;
        if info["Size"].as_i64() != Some(-1) {
            return Ok(None);
        }
        drive_url(&info, false, true).map(Some)
    }

    pub fn might_be_document(&self) -> bool {
        self.account.provider() == Some(Provider::Drive)
            && matches!(
                self.relative
                    .rsplit('.')
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase()
                    .as_str(),
                "docx" | "xlsx" | "pptx" | "gdoc" | "gsheet" | "gslides"
            )
    }
}

fn dropbox_url(path: &str, history: bool) -> String {
    let mut url = Url::parse("https://www.dropbox.com/").unwrap();
    url.path_segments_mut()
        .unwrap()
        .push(if history { "history" } else { "home" })
        .extend(path.split('/'));
    url.into()
}

fn drive_url(info: &Value, folder: bool, editor: bool) -> Result<String, String> {
    let id = info["OrigID"]
        .as_str()
        .filter(|id| !id.is_empty())
        .or_else(|| info["ID"].as_str())
        // rclone encodes Drive shortcuts as target ID, tab, shortcut ID.
        .and_then(|id| id.split('\t').next())
        .filter(|id| {
            !id.is_empty()
                && id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        })
        .ok_or("Google Drive didn't supply a file ID.")?;
    Ok(if folder {
        format!("https://drive.google.com/drive/folders/{id}")
    } else if editor {
        format!("https://drive.google.com/open?id={id}")
    } else {
        format!("https://drive.google.com/file/d/{id}/view")
    })
}

fn onedrive_url(info: &Value) -> Option<String> {
    // Personal drives use a CID!item ID, sometimes prefixed by driveID#.
    // Business/SharePoint IDs are opaque and carry no tenant hostname.
    let id = info["ID"].as_str()?.rsplit('#').next()?;
    let (cid, item) = id.split_once('!')?;
    if cid.len() != 16
        || !cid.bytes().all(|b| b.is_ascii_hexdigit())
        || item.is_empty()
        || !item.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return None;
    }
    Some(format!("https://onedrive.live.com/?cid={cid}&id={id}"))
}

pub(super) fn execute(cmd: &mut Command, action: &str) -> Result<String, String> {
    let out = cmd
        .args(["--retries", "1", "--low-level-retries", "2"])
        .stderr(Stdio::null())
        .output()
        .map_err(|e| super::rclone::spawn_error(&e))?;
    if !out.status.success() {
        return Err(format!(
            "rclone couldn't {action}. Check the connection and permissions."
        ));
    }
    String::from_utf8(out.stdout).map_err(|_| "Unreadable rclone response.".into())
}

pub(super) fn json(cmd: &mut Command, action: &str) -> Result<Value, String> {
    serde_json::from_str(&execute(cmd, action)?).map_err(|_| "Unreadable rclone response.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn provider_pages_do_not_publish_links() {
        assert_eq!(
            dropbox_url("100%/x #é?", false),
            "https://www.dropbox.com/home/100%25/x%20%23%C3%A9%3F"
        );
        assert_eq!(
            dropbox_url("a/b", true),
            "https://www.dropbox.com/history/a/b"
        );
        let info = json!({"ID":"abc-_","OrigID":"file1"});
        assert_eq!(
            drive_url(&info, false, false).unwrap(),
            "https://drive.google.com/file/d/file1/view"
        );
        assert_eq!(
            drive_url(&info, true, false).unwrap(),
            "https://drive.google.com/drive/folders/file1"
        );
        assert_eq!(
            drive_url(&info, false, true).unwrap(),
            "https://drive.google.com/open?id=file1"
        );
        assert_eq!(
            drive_url(&json!({"ID":"target\tshortcut"}), false, false).unwrap(),
            "https://drive.google.com/file/d/target/view"
        );
        assert!(drive_url(&json!({"ID":"../?"}), false, false).is_err());
        assert_eq!(
            onedrive_url(&json!({"ID":"d#0123456789ABCDEF!42"})).unwrap(),
            "https://onedrive.live.com/?cid=0123456789ABCDEF&id=0123456789ABCDEF!42"
        );
        assert_eq!(onedrive_url(&json!({"ID":"tenant#opaque"})), None);
    }

    #[test]
    fn public_link_argv_and_expiry() {
        let rc = Rclone {
            bin: "rclone".into(),
            config: None,
        };
        for kind in ["drive", "onedrive", "dropbox"] {
            let a = Account {
                name: "Work".into(),
                kind: kind.into(),
                mount: Some("/cloud".into()),
                owned: true,
                view: None,
            };
            let target = a.target(Path::new("/cloud/a b;$(id)"), false).unwrap();
            let cmd = target.link_command(&rc, true);
            let mut expected = vec!["link"];
            if kind != "drive" {
                expected.extend(["--expire", "7d"]);
            }
            expected.push("Work:a b;$(id)");
            assert_eq!(cmd.get_args().collect::<Vec<_>>(), expected);
            assert!(a.target(Path::new("/cloud/../escape"), false).is_none());
        }
    }
}
