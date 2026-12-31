//! Server addresses: what the user types, cleaned of anything secret.

use url::Url;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    Smb,
    Sftp,
    WebDav,
}

impl Protocol {
    pub const ALL: [Protocol; 3] = [Protocol::Smb, Protocol::Sftp, Protocol::WebDav];

    pub fn name(self) -> &'static str {
        match self {
            Protocol::Smb => "SMB",
            Protocol::Sftp => "SFTP",
            Protocol::WebDav => "WebDAV",
        }
    }

    /// An example of what to type without a scheme.
    pub fn hint(self) -> &'static str {
        match self {
            Protocol::Smb => "server/share",
            Protocol::Sftp => "user@server/folder",
            Protocol::WebDav => "server/folder",
        }
    }

    /// The scheme for an address typed without one. WebDAV defaults to HTTPS.
    fn scheme(self) -> &'static str {
        match self {
            Protocol::Smb => "smb",
            Protocol::Sftp => "sftp",
            Protocol::WebDav => "webdavs",
        }
    }
}

/// A server location in KIO's spelling (`smb`, `sftp`, `webdav`, `webdavs`)
/// with no password, query or fragment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    url: Url,
    /// Whether the typed text held a password, which was dropped.
    pub dropped_password: bool,
}

impl Address {
    /// Reads `text` as a URL, or as a location on a `default` server when it
    /// has no scheme. `\\server\share` reads as SMB.
    pub fn parse(text: &str, default: Protocol) -> Result<Address, String> {
        let text = text.trim();
        let full = if let Some(unc) = text.strip_prefix(r"\\") {
            format!("smb://{}", unc.replace('\\', "/"))
        } else if text.contains("://") {
            text.to_string()
        } else {
            format!("{}://{text}", default.scheme())
        };
        let mut url =
            Url::parse(&full).map_err(|_| format!("\"{text}\" is not a server address"))?;
        let scheme = match url.scheme().to_ascii_lowercase().as_str() {
            "smb" => "smb",
            "sftp" => "sftp",
            "dav" | "webdav" => "webdav",
            "davs" | "webdavs" => "webdavs",
            _ => return Err("Lark connects to SMB, SFTP and WebDAV servers".into()),
        };
        // `set_scheme` refuses some changes, so rebuild from the parts.
        if url.scheme() != scheme {
            url = Url::parse(&format!("{scheme}{}", &full[url.scheme().len()..]))
                .map_err(|_| format!("\"{text}\" is not a server address"))?;
        }
        if url.host_str().is_none_or(str::is_empty) {
            return Err("Type a server name".into());
        }
        let dropped_password = url.password().is_some();
        let _ = url.set_password(None);
        url.set_query(None);
        url.set_fragment(None);
        Ok(Address {
            url,
            dropped_password,
        })
    }

    pub fn protocol(&self) -> Protocol {
        match self.url.scheme() {
            "smb" => Protocol::Smb,
            "sftp" => Protocol::Sftp,
            _ => Protocol::WebDav,
        }
    }

    /// The address for KIO, and the key saved locations go by.
    pub fn as_str(&self) -> &str {
        self.url.as_str()
    }

    /// The address for GIO, which spells WebDAV `dav` and `davs`.
    pub fn gio(&self) -> String {
        let s = self.url.as_str();
        match s.strip_prefix("web") {
            Some(dav) if self.protocol() == Protocol::WebDav => dav.to_string(),
            _ => s.to_string(),
        }
    }

    /// A short label: the server and its path, as in `nas/media`.
    pub fn label(&self) -> String {
        let host = self.url.host_str().unwrap_or_default();
        let path = self.url.path().trim_end_matches('/');
        match lark::percent::decode(path) {
            Some(path) => format!("{host}{}", String::from_utf8_lossy(&path)),
            None => format!("{host}{path}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Address {
        Address::parse(text, Protocol::Smb).unwrap()
    }

    #[test]
    fn bare_text_uses_the_chosen_protocol() {
        assert_eq!(parse("nas/media").as_str(), "smb://nas/media");
        let sftp = Address::parse("me@host/srv", Protocol::Sftp).unwrap();
        assert_eq!(sftp.as_str(), "sftp://me@host/srv");
        let dav = Address::parse("cloud.example/dav", Protocol::WebDav).unwrap();
        assert_eq!(dav.as_str(), "webdavs://cloud.example/dav");
        assert_eq!(parse(r"\\nas\media\film").as_str(), "smb://nas/media/film");
    }

    #[test]
    fn gio_and_kio_spellings_map_to_each_other() {
        assert_eq!(parse("DAV://h/x").as_str(), "webdav://h/x");
        assert_eq!(parse("davs://h/x").gio(), "davs://h/x");
        assert_eq!(parse("webdav://h:8080/x").gio(), "dav://h:8080/x");
        assert_eq!(parse("sftp://h/").gio(), "sftp://h/");
        assert_eq!(parse("davs://h").protocol(), Protocol::WebDav);
    }

    #[test]
    fn secrets_are_dropped() {
        let a = parse("smb://me:hunter2@nas/share?token=abc#frag");
        assert_eq!(a.as_str(), "smb://me@nas/share");
        assert!(a.dropped_password);
        assert!(!parse("smb://me@nas/share").dropped_password);
    }

    #[test]
    fn refuses_other_schemes_and_missing_servers() {
        assert!(Address::parse("ftp://h/", Protocol::Smb).is_err());
        assert!(Address::parse("smb:///share", Protocol::Smb).is_err());
        assert!(Address::parse("  ", Protocol::Smb).is_err());
    }

    #[test]
    fn labels_read_like_paths() {
        assert_eq!(parse("smb://nas/My%20Media/").label(), "nas/My Media");
        assert_eq!(parse("sftp://me@[::1]:2222").label(), "[::1]");
    }
}
