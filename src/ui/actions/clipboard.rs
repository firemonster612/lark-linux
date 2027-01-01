//! The system clipboard on Wayland, through `wl-copy` and `wl-paste`. Copy and
//! Cut also offer the items to other apps as `text/uri-list`. Paste takes files
//! another app copied, always as a copy. Lark's own clip, a cut included, only
//! applies while the system clipboard still holds the list Lark put there.
//! Helpers run on workers with a timeout and an output limit. Without Wayland
//! or the helpers, the clip stays internal as before.

use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStringExt;
use std::path::{Component, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use gpui::Context;

use super::{Browser, Clip, NOTHING_TO_PASTE};

const URI_LIST: &str = "text/uri-list";
const TIMEOUT: Duration = Duration::from_secs(2);
/// Room for hundreds of thousands of files. It only stops an endless list.
const MAX_BYTES: usize = 64 << 20;

/// What the system clipboard held when Paste read it.
#[derive(Debug, PartialEq)]
enum Probe {
    /// No Wayland helper answered in time.
    Unavailable,
    /// Something other than a list of local files, such as text.
    NoFiles,
    UriList {
        bytes: Vec<u8>,
        paths: Option<Vec<PathBuf>>,
    },
}

impl Probe {
    fn uri_list(bytes: Vec<u8>) -> Self {
        let paths = parse(&bytes);
        Self::UriList { bytes, paths }
    }
}

#[derive(Debug, PartialEq)]
enum Source {
    /// Lark's own clip, which may be empty after a finished cut.
    Internal,
    /// Files another app copied.
    External(Vec<PathBuf>),
    /// Another app replaced Lark's items with something that isn't files.
    Nothing,
    /// Lark published a list, but Paste couldn't check whether it still owns it.
    Unreadable,
}

impl Browser {
    /// Offers the current clip to other apps. Lark owns the system clipboard
    /// once `wl-copy` succeeds, unless a newer copy or cut came first.
    pub(super) fn publish_clip(&mut self, cx: &mut Context<Self>) {
        self.ops.owned = None;
        self.ops.clip_publishing = None;
        let Some(clip) = &self.ops.clip else {
            return;
        };
        if !available() {
            return;
        }
        let (epoch, paths, ticket) = (self.ops.clip_epoch, clip.paths.clone(), ticket());
        let (finished, pending) = async_channel::bounded(1);
        self.ops.clip_publishing = Some(pending);
        self.run(
            move || publish(ticket, &paths),
            move |this, owned, cx| {
                if this.ops.clip_epoch == epoch {
                    this.ops.can_paste_system = owned.is_some() || this.ops.clip.is_some();
                    this.ops.owned = owned;
                    cx.notify();
                    this.ops.clip_publishing = None;
                }
                finished.close();
            },
            cx,
        );
    }

    pub(in crate::ui) fn refresh_paste_availability(&mut self, cx: &mut Context<Self>) {
        if !available() || self.ops.clip_publishing.is_some() {
            return;
        }
        let epoch = self.ops.clip_epoch;
        self.run(
            probe,
            move |this, probe, cx| {
                if this.ops.clip_epoch != epoch {
                    return;
                }
                this.ops.can_paste_system = match choose(this.ops.owned.as_deref(), probe) {
                    Source::External(_) => true,
                    Source::Internal => this
                        .ops
                        .clip
                        .as_ref()
                        .is_some_and(|clip| !clip.paths.is_empty()),
                    Source::Nothing | Source::Unreadable => false,
                };
                cx.notify();
            },
            cx,
        );
    }

    /// Reads the system clipboard on a worker, then pastes into `dest` either
    /// Lark's clip or, as a copy, the files another app put there.
    pub(super) fn paste_from_system(&mut self, dest: PathBuf, cx: &mut Context<Self>) {
        let epoch = self.ops.clip_epoch;
        if let Some(pending) = self.ops.clip_publishing.clone() {
            cx.spawn(async move |this, cx| {
                let _ = pending.recv().await;
                this.update(cx, |this, cx| {
                    if this.ops.clip_epoch == epoch {
                        this.paste_from_system(dest, cx);
                    }
                })
                .ok();
            })
            .detach();
            return;
        }
        self.run(
            probe,
            move |this, probe, cx| {
                // A newer copy or cut replaced what this paste read.
                if this.ops.clip_epoch != epoch {
                    return;
                }
                match choose(this.ops.owned.as_deref(), probe) {
                    Source::Internal => match this.ops.clip.clone() {
                        Some(clip) => this.transfer(clip, dest, true, cx),
                        None => this.show_notice(NOTHING_TO_PASTE.into(), false, cx),
                    },
                    Source::External(paths) => {
                        this.forget_clip();
                        this.transfer(Clip { paths, cut: false }, dest, false, cx);
                    }
                    Source::Nothing => {
                        this.forget_clip();
                        let text = "Nothing to paste. The clipboard no longer holds files.";
                        this.show_notice(text.into(), false, cx);
                    }
                    Source::Unreadable => {
                        this.show_notice(
                            "Couldn't read the clipboard. Try Paste again.".into(),
                            true,
                            cx,
                        );
                    }
                }
            },
            cx,
        );
    }

    /// Drops Lark's clip after another app took the system clipboard, so a
    /// stale cut can't move anything later.
    fn forget_clip(&mut self) {
        self.ops.set_clip(None);
        self.ops.clip_sources = None;
        self.ops.owned = None;
    }
}

fn choose(owned: Option<&[u8]>, probe: Probe) -> Source {
    match probe {
        Probe::UriList { bytes, .. } if owned == Some(bytes.as_slice()) => Source::Internal,
        Probe::UriList {
            paths: Some(paths), ..
        } => Source::External(paths),
        Probe::Unavailable if owned.is_some() => Source::Unreadable,
        _ if owned.is_some() => Source::Nothing,
        _ => Source::Internal,
    }
}

pub(super) fn available() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty())
}

/// The newest publish request. Publishing runs one at a time, and a request
/// that is no longer the newest is skipped, so an older list can't land last.
static LATEST: AtomicU64 = AtomicU64::new(0);
static PUBLISHING: Mutex<()> = Mutex::new(());

fn ticket() -> u64 {
    LATEST.fetch_add(1, Ordering::SeqCst) + 1
}

fn publish(ticket: u64, paths: &[PathBuf]) -> Option<Vec<u8>> {
    let _turn = PUBLISHING.lock().unwrap_or_else(PoisonError::into_inner);
    if LATEST.load(Ordering::SeqCst) != ticket
        || paths.is_empty()
        || paths.iter().any(|p| !p.is_absolute())
    {
        return None;
    }
    // Keep an internal clip when only the write helper is installed.
    run_bounded("wl-paste", &["--version"], None, TIMEOUT)?;
    let mut nonce = [0; 16];
    File::open("/dev/urandom")
        .ok()?
        .read_exact(&mut nonce)
        .ok()?;
    let list = encode(paths, u128::from_ne_bytes(nonce));
    let args = ["--type", URI_LIST];
    run_bounded("wl-copy", &args, Some(list.clone()), TIMEOUT)?;
    Some(list)
}

fn probe() -> Probe {
    let Some(types) = run_bounded("wl-paste", &["--list-types"], None, TIMEOUT) else {
        return Probe::Unavailable;
    };
    let types = String::from_utf8_lossy(&types);
    if !types.lines().any(|t| t.trim() == URI_LIST) {
        return Probe::NoFiles;
    }
    let args = ["--no-newline", "--type", URI_LIST];
    match run_bounded("wl-paste", &args, None, TIMEOUT) {
        Some(list) => Probe::uri_list(list),
        None => Probe::Unavailable,
    }
}

/// Runs `program` and returns its output if it succeeds within `timeout`
/// and prints at most `MAX_BYTES`. With `input`, it feeds that to stdin and
/// discards stdout, since `wl-copy` leaves a child serving the clipboard.
fn run_bounded(
    program: &str,
    args: &[&str],
    input: Option<Vec<u8>>,
    timeout: Duration,
) -> Option<Vec<u8>> {
    let (stdin, stdout) = match input {
        Some(_) => (Stdio::piped(), Stdio::null()),
        None => (Stdio::null(), Stdio::piped()),
    };
    let mut child = Command::new(program)
        .args(args)
        .stdin(stdin)
        .stdout(stdout)
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        thread::spawn(move || stdin.write_all(&input));
    }
    let (sent, output) = mpsc::channel();
    match child.stdout.take() {
        Some(stdout) => {
            thread::spawn(move || {
                let mut out = Vec::new();
                let read = stdout.take(MAX_BYTES as u64 + 1).read_to_end(&mut out);
                sent.send(read.ok().map(|_| out)).ok();
            });
        }
        None => sent.send(Some(Vec::new())).unwrap_or_default(),
    }
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
            _ => {
                child.kill().ok();
                child.wait().ok();
                break None;
            }
        }
    };
    let grace = deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(100);
    let out = output.recv_timeout(grace).ok().flatten()?;
    (status?.success() && out.len() <= MAX_BYTES).then_some(out)
}

/// A comment identifies this publish. Other apps can skip it and read the URIs.
fn encode(paths: &[PathBuf], nonce: u128) -> Vec<u8> {
    let mut out = format!("# Lark {nonce:032x}\r\n");
    for path in paths {
        out.push_str("file://");
        out.push_str(&lark::percent::encode(path));
        out.push_str("\r\n");
    }
    out.into_bytes()
}

/// The local paths in a `text/uri-list`, or `None` unless every entry is a
/// local `file://` URI. Comment lines are skipped.
fn parse(list: &[u8]) -> Option<Vec<PathBuf>> {
    let paths = std::str::from_utf8(list)
        .ok()?
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(file_path)
        .collect::<Option<Vec<_>>>()?;
    (!paths.is_empty()).then_some(paths)
}

fn file_path(uri: &str) -> Option<PathBuf> {
    let scheme = uri.get(..7)?;
    if !scheme.eq_ignore_ascii_case("file://") {
        return None;
    }
    let rest = &uri[7..];
    // An empty host or localhost. Other hosts name another machine.
    let path = rest.strip_prefix("localhost").unwrap_or(rest);
    if !path.starts_with('/') || path.contains(['?', '#']) {
        return None;
    }
    let bytes = lark::percent::decode(path)?;
    if bytes.contains(&0) {
        return None;
    }
    let path = PathBuf::from(OsString::from_vec(bytes));
    (!path.components().any(|c| c == Component::ParentDir)).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(list: &[&str]) -> Vec<PathBuf> {
        list.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn uri_lists_round_trip_odd_names() {
        let odd = PathBuf::from(OsString::from_vec(b"/tmp/raw\xff name".to_vec()));
        let list = vec![
            PathBuf::from("/home/u/My File #1.txt"),
            PathBuf::from("/home/u/café/100%"),
            odd,
        ];
        let encoded = encode(&list, 1);
        let text = std::str::from_utf8(&encoded).unwrap();
        assert_eq!(
            text.lines().nth(1),
            Some("file:///home/u/My%20File%20%231.txt")
        );
        assert_eq!(parse(&encoded), Some(list));
        let other_app = b"# copied\r\nfile://localhost/a/b\nFILE:///c\n";
        assert_eq!(parse(other_app), Some(paths(&["/a/b", "/c"])));
    }

    #[test]
    fn a_large_selection_comes_back_from_a_helper_whole() {
        let list: Vec<PathBuf> = (0..12_000)
            .map(|i| PathBuf::from(format!("/home/u/Été à la mer (côte d'azur)/photo {i}.jpg")))
            .collect();
        let published = encode(&list, 1);
        let held = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(held.path(), &published).unwrap();
        let read = run_bounded("cat", &[held.path().to_str().unwrap()], None, TIMEOUT).unwrap();
        assert_eq!(
            choose(Some(&published), Probe::uri_list(read.clone())),
            Source::Internal
        );
        assert_eq!(parse(&read), Some(list));
    }

    #[test]
    fn text_and_foreign_uris_are_not_files() {
        for list in [
            "/home/u/file.txt",
            "hello world",
            "https://example.com/file",
            "file://otherhost/etc/passwd",
            "file://localhostevil/x",
            "file:relative",
            "file:///a%2",
            "file:///a%zz",
            "file:///a%00b",
            "file:///a/../etc",
            "file:///a?x=1",
            "file:///ok\nnot a uri",
            "# only a comment",
            "",
        ] {
            assert_eq!(parse(list.as_bytes()), None, "{list:?}");
        }
        assert_eq!(parse(b"file:///\xff"), None);
    }

    #[test]
    fn paste_uses_internal_clip_only_while_lark_owns_the_clipboard() {
        let ours = paths(&["/a/x"]);
        let published = encode(&ours, 1);
        let owned = Some(published.as_slice());
        assert_eq!(
            choose(owned, Probe::uri_list(published.clone())),
            Source::Internal
        );
        let dolphin = Probe::uri_list(b"file:///a/x\r\n".to_vec());
        assert_eq!(choose(owned, dolphin), Source::External(ours.clone()));
        let older = Probe::uri_list(encode(&ours, 2));
        assert_eq!(choose(owned, older), Source::External(ours.clone()));
        assert_eq!(choose(owned, Probe::NoFiles), Source::Nothing);
        assert_eq!(choose(None, Probe::NoFiles), Source::Internal);
        assert_eq!(choose(None, Probe::Unavailable), Source::Internal);
        assert_eq!(choose(owned, Probe::Unavailable), Source::Unreadable);
        assert_eq!(
            choose(None, Probe::uri_list(published)),
            Source::External(ours)
        );
    }

    #[test]
    fn helpers_are_cut_off_by_time_and_output_size() {
        let quick = Duration::from_millis(200);
        let started = Instant::now();
        assert_eq!(run_bounded("sleep", &["5"], None, quick), None);
        assert_eq!(run_bounded("yes", &[], None, quick), None);
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(
            run_bounded("printf", &["ok"], None, quick),
            Some(b"ok".to_vec())
        );
        assert_eq!(run_bounded("false", &[], None, quick), None);
        assert_eq!(run_bounded("lark-missing-helper", &[], None, quick), None);
        let fed = run_bounded("cat", &[], Some(b"x".to_vec()), quick);
        assert_eq!(fed, Some(Vec::new()), "feeding input discards stdout");
    }

    #[test]
    fn an_older_publish_never_runs_after_a_newer_one() {
        let older = ticket();
        ticket();
        assert_eq!(publish(older, &paths(&["/a/x"])), None);
    }
}
