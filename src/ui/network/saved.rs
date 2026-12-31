//! Saved network locations in `$XDG_CONFIG_HOME/lark/network.json`. The file
//! holds names and addresses only; addresses pass through `Address::parse` on
//! the way in and out, so no password, query or fragment is ever written.
//! Each window queues its own changes and applies them to the file as it
//! stands under a lock, so windows saving at once keep each other's changes.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use super::address::{Address, Protocol};

#[derive(Clone, Debug, PartialEq)]
pub struct Location {
    pub name: String,
    pub address: Address,
}

#[derive(Clone, Debug)]
pub enum Change {
    Add(Location),
    Remove(Address),
}

/// A window's changes not yet written, numbered in the order it made them.
pub type Queue = Mutex<Vec<(u64, Change)>>;

#[derive(Serialize, Deserialize)]
struct Disk {
    locations: Vec<DiskLocation>,
}

#[derive(Serialize, Deserialize)]
struct DiskLocation {
    name: String,
    url: String,
}

pub fn file() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("lark").join("network.json"))
}

/// The saved locations, none when the file does not exist. Entries that no
/// longer parse are skipped.
pub fn load(file: &Path) -> Result<Vec<Location>, String> {
    let bytes = match fs::read(file) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("Cannot read {}: {e}", file.display())),
    };
    let disk: Disk = serde_json::from_slice(&bytes)
        .map_err(|e| format!("Cannot read {}: {e}", file.display()))?;
    Ok(disk
        .locations
        .into_iter()
        .filter_map(|l| {
            let address = Address::parse(&l.url, Protocol::Smb).ok()?;
            Some(Location {
                name: l.name,
                address,
            })
        })
        .collect())
}

/// Writes the queued changes. Under a lock on the file it re-reads the list,
/// applies the changes in order and saves the result. Returns the number of
/// the last change written and the list as saved, or none when nothing was
/// queued. A file that doesn't parse is left alone and the changes stay
/// queued.
pub fn write_queued(file: &Path, queue: &Queue) -> Result<Option<(u64, Vec<Location>)>, String> {
    let _lock = lock(file).map_err(|e| format!("Cannot lock {}: {e}", file.display()))?;
    let changes = queue.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let Some(&(last, _)) = changes.last() else {
        return Ok(None);
    };
    let mut list = load(file)?;
    for (_, change) in &changes {
        match change {
            Change::Add(location) => {
                if !list.iter().any(|l| l.address == location.address) {
                    list.push(location.clone());
                }
            }
            Change::Remove(address) => list.retain(|l| l.address != *address),
        }
    }
    save(file, &list)?;
    queue
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .drain(..changes.len());
    Ok(Some((last, list)))
}

/// Holds `network.json.lock` beside the file until dropped. The lock belongs
/// to the open file, so it also keeps out other windows in this process.
fn lock(file: &Path) -> io::Result<fs::File> {
    fs::create_dir_all(file.parent().unwrap_or(Path::new(".")))?;
    let mut path = file.as_os_str().to_owned();
    path.push(".lock");
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    lock.lock()?;
    Ok(lock)
}

/// Replaces the file in one rename, so a crash leaves the old or new list.
fn save(file: &Path, locations: &[Location]) -> Result<(), String> {
    let disk = Disk {
        locations: locations
            .iter()
            .map(|l| DiskLocation {
                name: l.name.clone(),
                url: l.address.as_str().to_string(),
            })
            .collect(),
    };
    let mut tmp = file.as_os_str().to_owned();
    tmp.push(format!(".tmp-{}", std::process::id()));
    let tmp = PathBuf::from(tmp);
    let write = || -> io::Result<()> {
        let dir = file.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(dir)?;
        let mut out = fs::File::create(&tmp)?;
        out.write_all(&serde_json::to_vec_pretty(&disk)?)?;
        out.sync_all()?;
        fs::rename(&tmp, file)?;
        fs::File::open(dir)?.sync_all()
    };
    write().map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Cannot save {}: {e}", file.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("lark-net-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn location(name: &str, url: &str) -> Location {
        Location {
            name: name.into(),
            address: Address::parse(url, Protocol::Smb).unwrap(),
        }
    }

    #[test]
    fn round_trips_without_secrets() {
        let s = Scratch::new("round");
        let file = s.0.join("lark/network.json");
        assert_eq!(load(&file), Ok(Vec::new()));
        let list = vec![
            location("Media", "smb://me:secret@nas/media?x=1"),
            location("Box", "davs://cloud.example/dav"),
        ];
        save(&file, &list).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(!text.contains("secret") && !text.contains("x=1"), "{text}");
        let loaded = load(&file).unwrap();
        assert_eq!(loaded[0].address.as_str(), "smb://me@nas/media");
        assert_eq!(loaded[1].address.as_str(), "webdavs://cloud.example/dav");
        let names: Vec<_> = fs::read_dir(file.parent().unwrap()).unwrap().collect();
        assert_eq!(names.len(), 1, "no temporary file left behind");
    }

    #[test]
    fn hand_edited_passwords_are_dropped_and_bad_entries_skipped() {
        let s = Scratch::new("edited");
        let file = s.0.join("network.json");
        fs::write(
            &file,
            r#"{"locations":[{"name":"A","url":"sftp://u:pw@h/"},{"name":"B","url":"ftp://h/"}]}"#,
        )
        .unwrap();
        let loaded = load(&file).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].address.as_str(), "sftp://u@h/");
    }

    fn queue(changes: Vec<Change>) -> Queue {
        Mutex::new((1..).zip(changes).collect())
    }

    fn urls(list: &[Location]) -> Vec<&str> {
        list.iter().map(|l| l.address.as_str()).collect()
    }

    #[test]
    fn windows_keep_each_others_changes() {
        let s = Scratch::new("windows");
        let file = s.0.join("lark/network.json");
        save(&file, &[location("Old", "sftp://old/")]).unwrap();
        // Both windows loaded [old]. One adds a, the other removes old and adds b.
        let one = queue(vec![Change::Add(location("A", "sftp://a/"))]);
        let two = queue(vec![
            Change::Remove(location("Old", "sftp://old/").address),
            Change::Add(location("B", "sftp://b/")),
        ]);
        let (last, list) = write_queued(&file, &one).unwrap().unwrap();
        assert_eq!((last, urls(&list)), (1, vec!["sftp://old/", "sftp://a/"]));
        let (last, list) = write_queued(&file, &two).unwrap().unwrap();
        assert_eq!((last, urls(&list)), (2, vec!["sftp://a/", "sftp://b/"]));
        assert_eq!(urls(&load(&file).unwrap()), ["sftp://a/", "sftp://b/"]);
        assert!(one.lock().unwrap().is_empty() && two.lock().unwrap().is_empty());
        assert_eq!(write_queued(&file, &one), Ok(None));
    }

    #[test]
    fn simultaneous_saves_all_land() {
        let s = Scratch::new("threads");
        let file = s.0.join("network.json");
        std::thread::scope(|scope| {
            for i in 0..8 {
                let file = &file;
                scope.spawn(move || {
                    let q = queue(vec![Change::Add(location("S", &format!("sftp://h{i}/")))]);
                    write_queued(file, &q).unwrap();
                });
            }
        });
        let list = load(&file).unwrap();
        let mut saved = urls(&list);
        saved.sort();
        let want: Vec<_> = (0..8).map(|i| format!("sftp://h{i}/")).collect();
        assert_eq!(saved, want);
    }

    #[test]
    fn changes_apply_in_order() {
        let s = Scratch::new("order");
        let file = s.0.join("network.json");
        let a = location("A", "sftp://a/");
        let q = queue(vec![
            Change::Add(a.clone()),
            Change::Remove(a.address.clone()),
            Change::Add(location("B", "sftp://b/")),
            Change::Add(a),
        ]);
        let (last, list) = write_queued(&file, &q).unwrap().unwrap();
        assert_eq!((last, urls(&list)), (4, vec!["sftp://b/", "sftp://a/"]));
    }

    #[test]
    fn malformed_file_is_left_alone_and_changes_stay_queued() {
        let s = Scratch::new("malformed");
        let file = s.0.join("network.json");
        fs::write(&file, "{not json").unwrap();
        let q = queue(vec![Change::Add(location("A", "sftp://a/"))]);
        assert!(write_queued(&file, &q).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "{not json");
        assert_eq!(q.lock().unwrap().len(), 1);
    }

    #[test]
    fn unreadable_file_is_an_error() {
        let s = Scratch::new("corrupt");
        let file = s.0.join("network.json");
        fs::write(&file, "{not json").unwrap();
        assert!(load(&file).is_err());
    }
}
