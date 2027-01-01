//! The FFmpeg side of the player: `ffprobe` reads a file's streams, `ffmpeg`
//! decodes video into BGRA frames for GPUI, and `ffplay -nodisp` plays the
//! sound. Every helper reads only the local file it is given (`file:` input,
//! file protocol only) and dies with the value that owns it.

use std::ffi::OsString;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::RenderImage;
use serde_json::Value;

/// Frames are scaled down to fit this box, about the preview's size on a 1.5x
/// screen. Each frame is at most 1280 x 720 x 4 bytes = 3.7 MB.
const MAX_W: f64 = 1280.;
const MAX_H: f64 = 720.;
const MAX_FPS: f64 = 30.;
/// Decoded frames waiting for their time. Once it is full, the reader thread
/// blocks, the pipe fills and `ffmpeg` waits, so decoding never runs ahead.
const QUEUE: usize = 2;
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const PROBE_MAX_BYTES: u64 = 256 * 1024;

const NO_FFMPEG: &str = "Playing media needs FFmpeg, which isn't installed.";
const UNPLAYABLE: &str = "This file can't be played.";

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Info {
    /// Seconds.
    pub duration: f64,
    /// `None` for audio, including audio with cover art.
    pub video: Option<Video>,
    pub audio: bool,
}

/// The frames `decode` produces: display-oriented and fitted to `MAX_W` x
/// `MAX_H`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Video {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
}

/// Reads the file's streams and length. Returns early, killing `ffprobe`,
/// once `cancel` is set.
pub(super) fn probe(path: &Path, cancel: &AtomicBool) -> Result<Info, &'static str> {
    let path = local_file(path).ok_or(UNPLAYABLE)?;
    let mut proc = Proc(Some(
        helper("ffprobe")
            .args(["-v", "error", "-show_entries"])
            .arg(
                "format=duration\
                 :stream=codec_type,width,height,avg_frame_rate,sample_aspect_ratio\
                 :stream_disposition=attached_pic:stream_side_data=rotation",
            )
            .args(["-of", "json"])
            .arg(input(&path))
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|_| NO_FFMPEG)?,
    ));
    let stdout = proc.child().stdout.take().ok_or(UNPLAYABLE)?;
    // Read on another thread so a full pipe can't stall the wait below.
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        stdout
            .take(PROBE_MAX_BYTES)
            .read_to_end(&mut out)
            .map(|_| out)
    });
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let status = loop {
        if let Some(status) = proc.child().try_wait().map_err(|_| UNPLAYABLE)? {
            break status;
        }
        if cancel.load(Ordering::Relaxed) || Instant::now() > deadline {
            return Err(UNPLAYABLE);
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let out = reader.join().ok().and_then(Result::ok);
    match out {
        Some(out) if status.success() => parse(&out).ok_or(UNPLAYABLE),
        _ => Err(UNPLAYABLE),
    }
}

fn parse(json: &[u8]) -> Option<Info> {
    let v: Value = serde_json::from_slice(json).ok()?;
    let duration = v["format"]["duration"]
        .as_str()?
        .parse::<f64>()
        .ok()
        .filter(|d| d.is_finite() && *d > 0.)?;
    let streams = v["streams"].as_array()?;
    let audio = streams.iter().any(|s| s["codec_type"] == "audio");
    let video = streams
        .iter()
        .find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1)
        .and_then(video);
    (video.is_some() || audio).then_some(Info {
        duration,
        video,
        audio,
    })
}

fn video(s: &Value) -> Option<Video> {
    let mut w = s["width"].as_f64()?;
    let mut h = s["height"].as_f64()?;
    if let Some(sar) = s["sample_aspect_ratio"]
        .as_str()
        .and_then(|r| ratio(r, ':'))
    {
        w *= sar;
    }
    // `ffmpeg` rotates frames upright by itself, so the output turns too.
    let rotation = s["side_data_list"]
        .as_array()
        .and_then(|list| list.iter().find_map(|d| d["rotation"].as_i64()))
        .unwrap_or(0);
    if rotation % 180 != 0 {
        std::mem::swap(&mut w, &mut h);
    }
    let (width, height) = fit(w, h)?;
    let fps = s["avg_frame_rate"]
        .as_str()
        .and_then(|r| ratio(r, '/'))
        .unwrap_or(MAX_FPS)
        .min(MAX_FPS);
    Some(Video { width, height, fps })
}

/// "30000/1001" to 29.97. `None` for "0/0" and "N/A".
fn ratio(text: &str, sep: char) -> Option<f64> {
    let (a, b) = text.split_once(sep)?;
    let r = a.parse::<f64>().ok()? / b.parse::<f64>().ok()?;
    (r.is_finite() && r > 0.).then_some(r)
}

/// Scales `w` x `h` down to fit `MAX_W` x `MAX_H`, never up.
fn fit(w: f64, h: f64) -> Option<(u32, u32)> {
    if !(w >= 1. && h >= 1.) {
        return None;
    }
    let s = (MAX_W / w).min(MAX_H / h).min(1.);
    Some(((w * s).round() as u32, (h * s).round() as u32))
}

pub(super) struct Frame {
    /// Seconds from the start of the file.
    pub pts: f64,
    pub image: Arc<RenderImage>,
}

/// A running `ffmpeg` that sends frames into `frames`. Dropping it kills the
/// process; the reader thread then sees the pipe close and ends.
pub(super) struct Decoder {
    pub frames: async_channel::Receiver<Frame>,
    _proc: Proc,
}

/// Decodes from `from` seconds to the end, or `limit` frames. Spawning is
/// quick and doesn't wait for output.
pub(super) fn decode(
    path: &Path,
    video: Video,
    from: f64,
    limit: Option<u32>,
) -> io::Result<Decoder> {
    let mut cmd = helper("ffmpeg");
    cmd.args(["-nostdin", "-hide_banner", "-v", "error"])
        .args(["-protocol_whitelist", "file", "-ss"])
        .arg(seconds(from))
        .arg("-i")
        .arg(input(path))
        .args(["-map", "0:v:0", "-an", "-sn", "-dn", "-vf"])
        .arg(format!(
            "fps={:.3},scale={}:{},setsar=1",
            video.fps, video.width, video.height
        ));
    if let Some(n) = limit {
        cmd.arg("-frames:v").arg(n.to_string());
    }
    cmd.args(["-f", "rawvideo", "-pix_fmt", "bgra", "pipe:1"])
        .stdout(Stdio::piped());
    let mut proc = Proc(Some(cmd.spawn()?));
    let stdout = proc
        .child()
        .stdout
        .take()
        .ok_or(io::ErrorKind::BrokenPipe)?;
    let (tx, frames) = async_channel::bounded(QUEUE);
    std::thread::Builder::new()
        .name("lark-video".into())
        .spawn(move || read_frames(stdout, video, from, tx))?;
    Ok(Decoder {
        frames,
        _proc: proc,
    })
}

impl Decoder {
    #[cfg(test)]
    fn pid(&mut self) -> u32 {
        self._proc.child().id()
    }
}

fn read_frames(mut out: impl Read, v: Video, from: f64, tx: async_channel::Sender<Frame>) {
    let len = v.width as usize * v.height as usize * 4;
    for n in 0u32.. {
        let mut buf = vec![0; len];
        if out.read_exact(&mut buf).is_err() {
            return;
        }
        // GPUI keeps image bytes as BGRA, which is what `ffmpeg` sends.
        let Some(pixels) = image::RgbaImage::from_raw(v.width, v.height, buf) else {
            return;
        };
        let frame = Frame {
            pts: from + f64::from(n) / v.fps,
            image: Arc::new(RenderImage::new([image::Frame::new(pixels)])),
        };
        if tx.send_blocking(frame).is_err() {
            return;
        }
    }
}

/// Plays the sound from `from` seconds at `volume` (0 to 100) with no window.
pub(super) fn play_audio(path: &Path, from: f64, volume: u8) -> io::Result<Proc> {
    helper("ffplay")
        .args(["-nodisp", "-autoexit", "-hide_banner", "-nostats"])
        .args(["-loglevel", "error", "-protocol_whitelist", "file"])
        .args(["-vn", "-sn", "-ss"])
        .arg(seconds(from))
        .arg("-volume")
        .arg(volume.min(100).to_string())
        .arg(input(path))
        .spawn()
        .map(|child| Proc(Some(child)))
}

/// A child process that is killed when dropped. A thread reaps it, since one
/// stuck reading a dead network mount ends only when the read does.
pub(super) struct Proc(Option<Child>);

impl Proc {
    fn child(&mut self) -> &mut Child {
        self.0.as_mut().expect("set until dropped")
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            std::thread::spawn(move || child.wait());
        }
    }
}

fn helper(program: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // If Lark crashes, the kernel kills the helper too. The signal follows the
    // spawning thread, so spawn from a thread that lives as long as the app,
    // such as the GPUI thread.
    #[cfg(target_os = "linux")]
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        });
    }
    cmd
}

/// The canonical path of a regular file. FIFOs and devices would block the
/// helpers, and folders can't play.
fn local_file(path: &Path) -> Option<PathBuf> {
    let path = path.canonicalize().ok()?;
    path.metadata().ok()?.is_file().then_some(path)
}

/// `file:` keeps a name containing a colon from being read as a protocol.
fn input(path: &Path) -> OsString {
    let mut s = OsString::from("file:");
    s.push(path);
    s
}

fn seconds(t: f64) -> String {
    format!("{:.3}", t.max(0.))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has(tool: &str) -> bool {
        Command::new(tool)
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    fn make(dir: &Path, name: &str, args: &[&str]) -> PathBuf {
        let out = dir.join(name);
        let ok = Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-y"])
            .args(args)
            .arg(&out)
            .status()
            .unwrap()
            .success();
        assert!(ok, "ffmpeg couldn't make {name}");
        out
    }

    /// 2 s of 320x240 video at 25 fps with a tone.
    fn clip(dir: &Path) -> PathBuf {
        make(
            dir,
            "clip: one.mkv",
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=320x240:rate=25:duration=2",
                "-f",
                "lavfi",
                "-i",
                "sine=duration=2",
                "-shortest",
            ],
        )
    }

    fn running(pid: u32) -> bool {
        Path::new(&format!("/proc/{pid}")).exists()
    }

    /// Whether the process ends and is reaped within a few seconds.
    fn ends(pid: u32) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while running(pid) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        !running(pid)
    }

    fn probe_ok(path: &Path) -> Result<Info, &'static str> {
        probe(path, &AtomicBool::new(false))
    }

    #[test]
    fn probes_video_audio_and_rejects_the_rest() {
        if !has("ffmpeg") {
            return eprintln!("skipping: ffmpeg missing");
        }
        let dir = tempfile::tempdir().unwrap();
        let info = probe_ok(&clip(dir.path())).unwrap();
        assert!((info.duration - 2.).abs() < 0.1, "{info:?}");
        assert!(info.audio);
        let video = info.video.unwrap();
        assert_eq!((video.width, video.height), (320, 240));
        assert!((video.fps - 25.).abs() < 0.01);

        let tone = make(
            dir.path(),
            "tone.ogg",
            &["-f", "lavfi", "-i", "sine=duration=1.5"],
        );
        let info = probe_ok(&tone).unwrap();
        assert!(info.audio && info.video.is_none());

        let fake = dir.path().join("fake.mp4");
        std::fs::write(&fake, "not a video").unwrap();
        assert_eq!(probe_ok(&fake), Err(UNPLAYABLE));
        assert_eq!(probe_ok(dir.path()), Err(UNPLAYABLE));
        assert_eq!(probe_ok(&dir.path().join("missing.mp4")), Err(UNPLAYABLE));
    }

    #[test]
    fn rotated_wide_and_odd_streams_fit_the_box() {
        let json = br#"{"streams":[
            {"codec_type":"video","width":3840,"height":2160,"sample_aspect_ratio":"1:1",
             "avg_frame_rate":"60000/1001","disposition":{"attached_pic":0},
             "side_data_list":[{"rotation":-90}]}],
            "format":{"duration":"5.5"}}"#;
        let info = parse(json).unwrap();
        assert_eq!(
            info.video,
            Some(Video {
                width: 405,
                height: 720,
                fps: 30.
            })
        );
        assert!(!info.audio);

        // Cover art is not video; no duration is not playable.
        let cover = br#"{"streams":[{"codec_type":"audio"},
            {"codec_type":"video","width":500,"height":500,"disposition":{"attached_pic":1}}],
            "format":{"duration":"3"}}"#;
        assert_eq!(parse(cover).unwrap().video, None);
        assert!(parse(br#"{"streams":[{"codec_type":"audio"}],"format":{}}"#).is_none());
        assert_eq!(fit(720., 480.), Some((720, 480)));
        assert_eq!(fit(0., 480.), None);
        assert_eq!(ratio("0/0", '/'), None);
    }

    #[test]
    fn decodes_timed_frames_from_a_seek_point() {
        if !has("ffmpeg") {
            return eprintln!("skipping: ffmpeg missing");
        }
        let dir = tempfile::tempdir().unwrap();
        let path = clip(dir.path());
        let video = probe_ok(&path).unwrap().video.unwrap();

        let decoder = decode(&path, video, 1.0, None).unwrap();
        let frames: Vec<Frame> =
            std::iter::from_fn(|| decoder.frames.recv_blocking().ok()).collect();
        assert!((24..=26).contains(&frames.len()), "{} frames", frames.len());
        assert!((frames[0].pts - 1.0).abs() < 1e-9);
        assert!((frames[1].pts - 1.04).abs() < 1e-9);
        let size = frames[0].image.size(0);
        assert_eq!((size.width.0, size.height.0), (320, 240));

        let still = decode(&path, video, 0.5, Some(1)).unwrap();
        assert!(still.frames.recv_blocking().is_ok());
        assert!(still.frames.recv_blocking().is_err());

        // The player's poster aims one frame before the end, since nothing
        // decodes at the end itself.
        let at_end = decode(&path, video, 2.0, Some(1)).unwrap();
        assert!(at_end.frames.recv_blocking().is_err());
        let last = decode(&path, video, 2.0 - 1. / video.fps, Some(1)).unwrap();
        assert!(last.frames.recv_blocking().is_ok());
    }

    #[test]
    fn decoding_waits_for_the_reader_and_dies_with_the_decoder() {
        if !has("ffmpeg") {
            return eprintln!("skipping: ffmpeg missing");
        }
        let dir = tempfile::tempdir().unwrap();
        let path = clip(dir.path());
        let video = probe_ok(&path).unwrap().video.unwrap();
        let mut decoder = decode(&path, video, 0., None).unwrap();
        let pid = decoder.pid();
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(decoder.frames.len(), QUEUE);
        assert!(running(pid), "ffmpeg should wait, not finish");
        drop(decoder);
        assert!(ends(pid));
    }

    #[test]
    fn audio_player_dies_with_its_owner() {
        if !has("ffmpeg") || !has("ffplay") {
            return eprintln!("skipping: ffplay missing");
        }
        let dir = tempfile::tempdir().unwrap();
        let tone = make(
            dir.path(),
            "tone.ogg",
            &["-f", "lavfi", "-i", "sine=duration=30"],
        );
        let mut proc = play_audio(&tone, 1., 0).unwrap();
        let pid = proc.child().id();
        drop(proc);
        assert!(ends(pid));
    }
}
