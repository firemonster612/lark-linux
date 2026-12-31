//! Desks saved across restarts. Each window keeps its desks in
//! `session.json` beside the settings: their order, pins, folder tiles, tile
//! ratios and companions. A tile's view isn't saved here: the settings keep
//! it, per folder or for every folder. Every Lark process writes only its own windows,
//! under a lock, so two processes never drop each other's windows.
//!
//! A process that starts claims the windows no running Lark shows, and
//! reopens them. A window closed while another stays open is forgotten; the
//! last one closed is kept for next time.

use std::fs;
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::settings::DiskPath;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub windows: Vec<WindowState>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    pub id: u64,
    /// The process showing the window.
    pub owner: u32,
    pub desks: Vec<Desk>,
    /// Index of the current desk.
    pub current: usize,
    #[serde(default)]
    pub geometry: Option<Geometry>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Geometry {
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
}

impl Geometry {
    pub fn clamped(self, screen: [f32; 2], minimum: [f32; 2]) -> [f32; 2] {
        let fit = |length: f32, limit: f32, min: f32| length.max(min).min(limit);
        [
            fit(self.width, screen[0], minimum[0]),
            fit(self.height, screen[1], minimum[1]),
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Desk {
    pub pinned: bool,
    /// One or two folder tiles.
    pub tiles: Vec<Tile>,
    /// Index of the tile that takes the keyboard.
    pub active: usize,
    /// Share of the board's width for the left column.
    pub split: f32,
    /// Share of each column's height for its top tile.
    pub rows: [f32; 2],
    pub details: bool,
    pub queue: bool,
}

impl Default for Desk {
    fn default() -> Self {
        Desk {
            pinned: false,
            tiles: Vec::new(),
            active: 0,
            split: 0.55,
            rows: [0.5; 2],
            details: false,
            queue: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tile {
    #[serde(with = "disk_path")]
    pub dir: PathBuf,
    /// Visible index of the first item on screen.
    pub scroll_top: usize,
    #[serde(with = "disk_paths")]
    pub selected: Vec<PathBuf>,
}

/// `$XDG_CONFIG_HOME/lark/session.json`, beside the settings.
pub fn file() -> Option<PathBuf> {
    super::settings::config_file().map(|f| f.with_file_name("session.json"))
}

/// A window id no other window has.
pub fn new_window_id() -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    nanos ^ (u64::from(std::process::id()) << 40)
}

/// Whether process `pid` is a running Lark.
pub fn running(pid: u32) -> bool {
    let comm = |pid: String| fs::read_to_string(format!("/proc/{pid}/comm"));
    match (comm(pid.to_string()), comm("self".into())) {
        (Ok(theirs), Ok(ours)) => theirs == ours,
        _ => false,
    }
}

impl WindowState {
    /// The window with each folder that is gone replaced by its nearest
    /// existing parent. Desks without tiles are dropped.
    pub fn resolved(mut self) -> Self {
        self.desks.retain(|d| !d.tiles.is_empty());
        for desk in &mut self.desks {
            desk.tiles.truncate(2);
            desk.active = desk.active.min(desk.tiles.len() - 1);
            for tile in &mut desk.tiles {
                tile.dir = existing_ancestor(&tile.dir);
            }
        }
        self.current = self.current.min(self.desks.len().saturating_sub(1));
        self
    }
}

/// `dir`, or its nearest parent that is still a folder. Tag and Recent
/// locations hold a NUL byte, so they never exist on disk and stay as they
/// are.
pub fn existing_ancestor(dir: &Path) -> PathBuf {
    if super::tagged::is_virtual(dir) {
        return dir.to_path_buf();
    }
    dir.ancestors()
        .find(|d| d.is_dir())
        .map_or_else(|| PathBuf::from("/"), Path::to_path_buf)
}

/// Blocking. Takes the windows no running Lark shows, marks them as `me`'s
/// and returns them. With `reopen` off they are dropped instead.
pub fn claim(file: &Path, me: u32, reopen: bool, alive: impl Fn(u32) -> bool) -> Vec<WindowState> {
    let mut claimed = Vec::new();
    let _ = update(file, |session| {
        session.windows.retain_mut(|w| {
            if w.owner != me && alive(w.owner) {
                return true;
            }
            w.owner = me;
            if reopen {
                claimed.push(w.clone());
            }
            reopen
        });
    });
    claimed
}

/// Blocking. Saves `window`, replacing its earlier state.
pub fn store(file: &Path, window: WindowState) -> Result<(), String> {
    update(file, |session| put(session, window))
}

fn put(session: &mut Session, window: WindowState) {
    match session.windows.iter_mut().find(|w| w.id == window.id) {
        Some(old) => *old = window,
        None => session.windows.push(window),
    }
}

/// Blocking. Writes the session once for a close. Retains the latest state of
/// the last window, and removes earlier windows as they close.
pub fn close(file: &Path, window: WindowState, alive: impl Fn(u32) -> bool) -> Result<(), String> {
    update(file, |session| {
        if session
            .windows
            .iter()
            .any(|w| w.id != window.id && alive(w.owner))
        {
            session.windows.retain(|w| w.id != window.id);
        } else {
            put(session, window);
        }
    })
}

/// Reads, changes and atomically replaces the session under a lock shared
/// with other Lark processes. An unreadable session counts as empty.
fn update(file: &Path, change: impl FnOnce(&mut Session)) -> Result<(), String> {
    let fail = |e: io::Error| format!("Cannot save desks to {}: {e}", file.display());
    let dir = file.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir).map_err(fail)?;
    let lock = fs::File::create(file.with_extension("lock")).map_err(fail)?;
    // SAFETY: `lock` is an open file for the whole call; the lock is
    // released when it closes.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(fail(io::Error::last_os_error()));
    }
    let mut session = load(file);
    change(&mut session);
    let mut tmp = file.as_os_str().to_owned();
    tmp.push(format!(".tmp-{}", std::process::id()));
    let tmp = PathBuf::from(tmp);
    let write = || -> io::Result<()> {
        let mut out = fs::File::create(&tmp)?;
        out.write_all(&serde_json::to_vec_pretty(&session)?)?;
        out.sync_all()?;
        fs::rename(&tmp, file)?;
        fs::File::open(dir)?.sync_all()
    };
    write().map_err(|e| {
        let _ = fs::remove_file(&tmp);
        fail(e)
    })
}

/// Blocking. The saved session, or an empty one when there is none or it
/// can't be read.
pub fn load(file: &Path) -> Session {
    fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

mod disk_path {
    use super::*;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(path: &PathBuf, s: S) -> Result<S::Ok, S::Error> {
        DiskPath::from(path).serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<PathBuf, D::Error> {
        DiskPath::deserialize(d).map(PathBuf::from)
    }
}

mod disk_paths {
    use super::*;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(paths: &[PathBuf], s: S) -> Result<S::Ok, S::Error> {
        let disk: Vec<DiskPath> = paths.iter().map(DiskPath::from).collect();
        disk.serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<PathBuf>, D::Error> {
        let disk = Vec::<DiskPath>::deserialize(d)?;
        Ok(disk.into_iter().map(PathBuf::from).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lark-session-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn tile(dir: &Path, selected: &[PathBuf]) -> Tile {
        Tile {
            dir: dir.to_path_buf(),
            scroll_top: 12,
            selected: selected.to_vec(),
        }
    }

    fn window(id: u64, owner: u32, desks: Vec<Desk>) -> WindowState {
        WindowState {
            id,
            owner,
            desks,
            current: 1,
            geometry: None,
        }
    }

    #[test]
    fn closing_before_a_periodic_write_keeps_the_last_window_with_its_latest_size() {
        let root = scratch("close");
        let file = root.join("session.json");
        let first = window(1, 10, vec![]);
        let mut last = window(2, 10, vec![]);
        store(&file, first.clone()).unwrap();
        store(&file, last.clone()).unwrap();
        close(&file, first, |_| true).unwrap();
        let geometry = Geometry {
            width: 1400.,
            height: 900.,
            maximized: true,
        };
        last.geometry = Some(geometry);
        close(&file, last.clone(), |_| true).unwrap();
        assert_eq!(
            claim(&file, 11, true, |_| false),
            [WindowState { owner: 11, ..last }]
        );
        assert_eq!(geometry.clamped([1024., 768.], [520., 320.]), [1024., 768.]);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn desks_round_trip_and_vanished_folders_fall_back() {
        let root = scratch("round-trip");
        let file = root.join("lark/session.json");
        let (kept, gone) = (root.join("kept"), root.join("gone/deeper"));
        fs::create_dir_all(&kept).unwrap();
        fs::create_dir_all(&gone).unwrap();
        let odd = root.join(OsStr::from_bytes(b"caf\xe9"));
        let desks = vec![
            Desk {
                pinned: true,
                tiles: vec![tile(&kept, &[kept.join("a.txt"), odd.clone()])],
                details: true,
                ..Desk::default()
            },
            Desk {
                tiles: vec![tile(&kept, &[]), tile(&gone, &[])],
                active: 1,
                split: 0.4,
                rows: [0.3, 0.7],
                queue: true,
                ..Desk::default()
            },
        ];
        store(&file, window(7, 1, desks.clone())).unwrap();
        assert!(
            fs::read_to_string(&file).unwrap().contains("233"),
            "raw bytes kept"
        );

        fs::remove_dir_all(root.join("gone")).unwrap();
        let claimed = claim(&file, 2, true, |_| false);
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].desks, desks, "saved as it was");
        let restored = claimed[0].clone().resolved();
        assert_eq!(restored.desks[1].tiles[1].dir, root, "nearest parent");
        assert_eq!(restored.desks[0].tiles[0].dir, kept);
        assert_eq!(restored.current, 1);
        assert_eq!(load(&file).windows[0].owner, 2, "now ours");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn running_windows_stay_with_their_process() {
        let root = scratch("claim");
        let file = root.join("session.json");
        let desk = || Desk {
            tiles: vec![tile(&root, &[])],
            ..Desk::default()
        };
        store(&file, window(1, 10, vec![desk()])).unwrap();
        store(&file, window(2, 20, vec![desk()])).unwrap();
        let alive = |pid| pid == 10;

        let claimed = claim(&file, 30, true, alive);
        assert_eq!(claimed.iter().map(|w| w.id).collect::<Vec<_>>(), [2]);

        // Window 1 closes while window 2 stays open, so it is forgotten.
        close(&file, window(1, 10, vec![desk()]), |pid| pid == 30).unwrap();
        assert_eq!(load(&file).windows.len(), 1);
        // The last window closed stays for next time.
        close(&file, window(2, 30, vec![desk()]), |_| false).unwrap();
        assert_eq!(load(&file).windows.len(), 1);

        // Reopening switched off drops what no one shows.
        assert!(claim(&file, 40, false, |_| false).is_empty());
        assert!(load(&file).windows.is_empty());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn damaged_or_empty_sessions_restore_nothing() {
        let root = scratch("damaged");
        let file = root.join("session.json");
        fs::write(&file, "{ not json").unwrap();
        assert!(claim(&file, 1, true, |_| false).is_empty());
        let empty = WindowState {
            id: 1,
            owner: 1,
            desks: vec![Desk::default()],
            current: 4,
            geometry: None,
        };
        assert!(empty.resolved().desks.is_empty());
        let virtual_dir = crate::browse::tagged::location(crate::browse::settings::Tag::Work);
        assert_eq!(existing_ancestor(&virtual_dir), virtual_dir);
        fs::remove_dir_all(&root).unwrap();
    }
}
