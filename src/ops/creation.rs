use std::env;
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io;
use std::os::unix::fs::{symlink, OpenOptionsExt};
use std::path::{Path, PathBuf};

use super::{check_name, create_unique, fail, invalid, rename_noreplace};

/// Creates a folder, numbering the name if it is taken.
pub fn new_folder(parent: &Path, name: &str) -> Result<PathBuf, String> {
    check_name(name)?;
    create_unique(parent, OsStr::new(name), true, |p| fs::create_dir(p))
        .map(|(p, ())| p)
        .map_err(|e| fail("Cannot create folder in", parent, e))
}

/// Reads the XDG user-dirs setting without evaluating it as shell code.
pub fn templates() -> Vec<PathBuf> {
    let Some(home) = env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    let config = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    let setting = fs::read_to_string(config.join("user-dirs.dirs")).ok();
    let dir = env::var_os("XDG_TEMPLATES_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            let value = setting.as_deref()?.lines().find_map(|line| {
                let value = line.trim().strip_prefix("XDG_TEMPLATES_DIR=")?;
                value.strip_prefix('"')?.strip_suffix('"')
            })?;
            match value {
                "$HOME" => Some(home.clone()),
                _ => value
                    .strip_prefix("$HOME/")
                    .map(|relative| home.join(relative))
                    .or_else(|| Path::new(value).is_absolute().then(|| PathBuf::from(value))),
            }
        })
        .unwrap_or_else(|| home.join("Templates"));
    if dir == home {
        return Vec::new();
    }
    let mut files: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.path())
        .collect();
    files.sort_unstable();
    files
}

/// Creates an empty file or copies a template, publishing under an unused name.
pub fn create_file(dest: &Path, name: &OsStr, template: Option<&Path>) -> Result<PathBuf, String> {
    let result = (|| {
        if Path::new(name).file_name() != Some(name) {
            return Err(invalid("Choose a file name"));
        }
        if let Some(template) = template {
            let mut input = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(template)?;
            if !input.metadata()?.is_file() {
                return Err(invalid("The template is no longer a file"));
            }
            let mut temporary = tempfile::NamedTempFile::new_in(dest)?;
            io::copy(&mut input, &mut temporary)?;
            let (path, ()) = create_unique(dest, name, false, |to| {
                rename_noreplace(temporary.path(), to)
            })?;
            Ok(path)
        } else {
            create_unique(dest, name, false, |to| {
                OpenOptions::new().write(true).create_new(true).open(to)
            })
            .map(|(path, _)| path)
        }
    })();
    result.map_err(|e| fail("Cannot create file in", dest, e))
}

/// Creates a relative symlink, preserving a source which is itself a symlink.
pub fn create_link(source: &Path, dest: &Path) -> Result<PathBuf, String> {
    let result = (|| {
        let source = super::trash::absolute(source)?;
        fs::symlink_metadata(&source)?;
        let dest = dest.canonicalize()?;
        let mut common = dest.as_path();
        let mut relative = PathBuf::new();
        while !source.starts_with(common) {
            relative.push("..");
            common = common
                .parent()
                .ok_or_else(|| invalid("No common directory"))?;
        }
        relative.push(source.strip_prefix(common).expect("common ancestor"));
        if relative.as_os_str().is_empty() {
            relative.push(".");
        }
        let mut name = OsString::from(source.file_name().ok_or_else(|| invalid("No file name"))?);
        name.push(" link");
        create_unique(&dest, &name, true, |to| symlink(&relative, to)).map(|(path, ())| path)
    })();
    result.map_err(|e| fail("Cannot create link for", source, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_creation_keeps_existing_files() {
        let tmp = tempfile::tempdir().unwrap();
        let template = tmp.path().join("source");
        fs::write(&template, b"new").unwrap();
        let existing = tmp.path().join("notes.txt");
        fs::write(&existing, b"old").unwrap();
        let created = create_file(tmp.path(), OsStr::new("notes.txt"), Some(&template)).unwrap();
        assert_eq!(created.file_name().unwrap(), "notes (1).txt");
        assert_eq!(fs::read(created).unwrap(), b"new");
        assert_eq!(fs::read(existing).unwrap(), b"old");
    }
}
