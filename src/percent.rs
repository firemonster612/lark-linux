//! Percent-encoding for paths in `file://` URIs and `.trashinfo` files.

use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// Escapes every byte of `path` except ASCII letters, digits and `/-._~`.
pub fn encode(path: &Path) -> String {
    let mut out = String::new();
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The bytes `text` escapes, or `None` when a `%` lacks two hex digits.
pub fn decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let digit = |b: Option<u8>| (b? as char).to_digit(16);
            out.push((digit(bytes.next())? * 16 + digit(bytes.next())?) as u8);
        } else {
            out.push(b);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn paths_round_trip() {
        let p = Path::new(OsStr::from_bytes(b"/a b/\xc3\xbc%#?\xff.txt"));
        assert_eq!(encode(p), "/a%20b/%C3%BC%25%23%3F%FF.txt");
        assert_eq!(decode(&encode(p)).unwrap(), p.as_os_str().as_bytes());
    }

    #[test]
    fn malformed_escapes_are_refused() {
        for text in ["%", "a%2", "%zz", "%+1", "%-1"] {
            assert_eq!(decode(text), None, "{text:?}");
        }
    }
}
