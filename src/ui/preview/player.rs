//! The inline player in the Space preview. `ffmpeg` decodes video into frames
//! drawn here, and `ffplay -nodisp` plays the sound, both started at the same
//! position with the same clock. Pausing or seeking stops both processes and
//! starts new ones, so nothing decodes while paused. Volume changes restart
//! only the sound.
//!
//! The parent owns the keyboard and gives the player a definite size.

mod stream;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    canvas, div, fill, img, point, prelude::*, px, Bounds, Context, CursorStyle, DispatchPhase,
    Entity, ImageSource, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit,
    Pixels, RenderImage, SharedString, Task, Window,
};

use super::retired::Retired;
use super::viewer_bar::{bar, FRAME_R};
use crate::ui::theme::Theme;
use crate::ui::widgets::icon_button::icon_button;
use crate::ui::widgets::{body_text, line_icon, tip};
use stream::{Decoder, Frame, Info, Proc};

const AUDIO_EXTS: &[&str] = &[
    "mp3", "flac", "ogg", "oga", "opus", "wav", "m4a", "aac", "wma", "aif", "aiff", "mka",
];
/// How often the clock moves while playing. Video checks for its next frame
/// at about twice the 30 fps cap; audio only moves the time and bar. A tick
/// redraws only if something on screen changed.
const VIDEO_TICK: Duration = Duration::from_millis(15);
const AUDIO_TICK: Duration = Duration::from_millis(100);

pub(super) struct Player {
    path: PathBuf,
    pub(super) theme: Theme,
    /// The picture is narrower than the bar, with black beside it.
    pub(super) pillared: bool,
    load: Load,
    /// Seconds. Moves with the clock while playing.
    position: f64,
    /// 0 to 1.
    volume: f32,
    muted: bool,
    ended: bool,
    session: Option<Session>,
    /// The frame to draw.
    frame: Option<Arc<RenderImage>>,
    /// Whether `frame` was drawn, so the GPU may still use it.
    drawn: bool,
    retired: Retired,
    /// The seek bar's width in device pixels at the last paint.
    bar_px: f32,
    drag: Option<Drag>,
    ticker: Option<Task<()>>,
    /// A one-frame decode for the poster or a paused seek.
    still: Option<Task<()>>,
    _probe: Task<()>,
    cancel_probe: Arc<AtomicBool>,
}

enum Load {
    Probing,
    Ready(Info),
    Failed(SharedString),
}

/// What plays now: processes started together at `from` seconds.
struct Session {
    started: Instant,
    from: f64,
    video: Option<Decoder>,
    /// A decoded frame whose time hasn't come.
    pending: Option<Frame>,
    audio: Option<Proc>,
}

impl Session {
    fn position(&self) -> f64 {
        self.from + self.started.elapsed().as_secs_f64()
    }

    /// The latest frame due by `now`, skipping any that are already late.
    fn due_frame(&mut self, now: f64) -> Option<Arc<RenderImage>> {
        let decoder = self.video.as_ref()?;
        let mut due = None;
        while let Some(frame) = self
            .pending
            .take()
            .or_else(|| decoder.frames.try_recv().ok())
        {
            if frame.pts > now {
                self.pending = Some(frame);
                break;
            }
            due = Some(frame.image);
        }
        due
    }
}

/// A slider's height, and its knob's size at rest and while dragged.
const SLIDER_H: f32 = 28.;
const KNOB: f32 = 12.;
const KNOB_HELD: f32 = 16.;

#[derive(Clone, Copy, PartialEq)]
enum Slider {
    Seek,
    Volume,
}

struct Drag {
    slider: Slider,
    /// Seeking paused playback, so letting go resumes it.
    resume: bool,
}

impl Player {
    pub(super) fn supports(path: &Path) -> bool {
        lark::media::is_video(path)
            || path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| AUDIO_EXTS.contains(&e.to_ascii_lowercase().as_str()))
    }

    pub(super) fn new(path: PathBuf, theme: Theme, cx: &mut Context<Self>) -> Self {
        let cancel_probe = Arc::new(AtomicBool::new(false));
        let probe = cx.spawn({
            let path = path.clone();
            let cancel = cancel_probe.clone();
            async move |this, cx| {
                let result = cx
                    .background_spawn(async move { stream::probe(&path, &cancel) })
                    .await;
                this.update(cx, |p, cx| p.loaded(result, cx)).ok();
            }
        });
        cx.on_release(|p: &mut Self, cx| {
            p.cancel_probe.store(true, Ordering::Relaxed);
            p.retired.release(p.frame.take(), cx);
        })
        .detach();
        Player {
            path,
            theme,
            pillared: false,
            load: Load::Probing,
            position: 0.,
            volume: 1.,
            muted: false,
            ended: false,
            session: None,
            frame: None,
            drawn: false,
            retired: Retired::default(),
            bar_px: 0.,
            drag: None,
            ticker: None,
            still: None,
            _probe: probe,
            cancel_probe,
        }
    }

    /// Whether there is nothing to show yet: no answer from the probe, or no
    /// first frame.
    pub(super) fn loading(&self) -> bool {
        match self.load {
            Load::Probing => true,
            Load::Ready(_) => self.frame.is_none() && self.still.is_some(),
            Load::Failed(_) => false,
        }
    }

    fn info(&self) -> Option<Info> {
        match self.load {
            Load::Ready(info) => Some(info),
            _ => None,
        }
    }

    /// The least width that holds the bar's buttons, time and both sliders.
    /// From an hour on, the time is longer.
    pub(super) fn min_width(&self) -> f32 {
        if self.info().is_some_and(|info| info.duration >= 3600.) {
            360.
        } else {
            280.
        }
    }

    /// The size of a video's frames, upright.
    pub(super) fn frame_size(&self) -> Option<(u32, u32)> {
        let video = self.info()?.video?;
        Some((video.width, video.height))
    }

    fn loaded(&mut self, result: Result<Info, &'static str>, cx: &mut Context<Self>) {
        match result {
            Ok(info) => {
                self.load = Load::Ready(info);
                self.grab(cx);
            }
            Err(message) => self.load = Load::Failed(message.into()),
        }
        cx.notify();
    }

    fn fail(&mut self, message: &'static str, cx: &mut Context<Self>) {
        self.stop();
        self.show(None);
        self.load = Load::Failed(message.into());
        cx.notify();
    }

    pub(super) fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.session.is_some() {
            self.pause(cx);
        } else {
            self.play(cx);
        }
    }

    fn play(&mut self, cx: &mut Context<Self>) {
        let Some(info) = self.info() else { return };
        if self.ended || self.position >= info.duration {
            self.position = 0.;
        }
        self.ended = false;
        self.still = None;
        let video = match info.video {
            Some(v) => match stream::decode(&self.path, v, self.position, None) {
                Ok(decoder) => Some(decoder),
                Err(_) => {
                    return self.fail("Playing video needs FFmpeg, which isn't installed.", cx)
                }
            },
            None => None,
        };
        let audio = self.sound(info, self.position);
        if info.video.is_none() && self.audible() && audio.is_none() {
            return self.fail("Playing sound needs ffplay, part of FFmpeg.", cx);
        }
        self.session = Some(Session {
            started: Instant::now(),
            from: self.position,
            video,
            pending: None,
            audio,
        });
        let tick = if info.video.is_some() {
            VIDEO_TICK
        } else {
            AUDIO_TICK
        };
        self.ticker = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(tick).await;
            if !this.update(cx, |p, cx| p.tick(cx)).unwrap_or(false) {
                break;
            }
        }));
        cx.notify();
    }

    fn pause(&mut self, cx: &mut Context<Self>) {
        self.stop();
        cx.notify();
    }

    /// Stops the processes and the clock, keeping the position and frame.
    fn stop(&mut self) {
        if let Some(session) = self.session.take() {
            let end = self.info().map_or(f64::MAX, |i| i.duration);
            self.position = session.position().min(end);
        }
        self.ticker = None;
    }

    /// Moves the clock and shows the frame due. Returns false to stop ticking.
    fn tick(&mut self, cx: &mut Context<Self>) -> bool {
        let (Some(info), Some(session)) = (self.info(), self.session.as_mut()) else {
            return false;
        };
        let now = session.position();
        let frame = session.due_frame(now);
        // The clock's text and the end of the bar, which in a video moves
        // with the next frame.
        let bar_px = match info.video {
            Some(_) => 0.,
            None => f64::from(self.bar_px),
        };
        let drawn = |at: f64| (at as u64, (at / info.duration * bar_px) as u64);
        let position = now.min(info.duration);
        let ended = now >= info.duration;
        if ended || frame.is_some() || drawn(position) != drawn(self.position) {
            cx.notify();
        }
        self.position = position;
        if let Some(image) = frame {
            self.show(Some(image));
        }
        if !ended {
            return true;
        }
        self.session = None;
        self.ended = true;
        false
    }

    fn show(&mut self, frame: Option<Arc<RenderImage>>) {
        let old = std::mem::replace(&mut self.frame, frame);
        // A hidden window isn't drawn, and its frames would pile up.
        if std::mem::take(&mut self.drawn) {
            old.into_iter().for_each(|old| self.retired.push(old));
        }
    }

    /// Decodes one frame at the position, for the poster or a paused seek.
    fn grab(&mut self, cx: &mut Context<Self>) {
        let Some((duration, video)) = self.info().and_then(|i| Some((i.duration, i.video?))) else {
            return;
        };
        // Nothing decodes at the very end, and sometimes a little before it,
        // so aim one frame early and step back a second if that fails.
        let at = self.position.min(duration - 1. / video.fps).max(0.);
        let path = self.path.clone();
        self.still = Some(cx.spawn(async move |this, cx| {
            let mut frame = None;
            for from in [at, (at - 1.).max(0.)] {
                let Ok(decoder) = stream::decode(&path, video, from, Some(1)) else {
                    break;
                };
                frame = decoder.frames.recv().await.ok();
                if frame.is_some() {
                    break;
                }
            }
            this.update(cx, |p, cx| {
                p.still = None;
                if let Some(frame) = frame {
                    p.show(Some(frame.image));
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn audible(&self) -> bool {
        !self.muted && self.volume > 0.
    }

    fn sound(&self, info: Info, from: f64) -> Option<Proc> {
        if !info.audio || !self.audible() {
            return None;
        }
        let volume = (self.volume * 100.).round() as u8;
        stream::play_audio(&self.path, from, volume).ok()
    }

    /// Applies a volume or mute change to the sound that is playing.
    fn restart_sound(&mut self) {
        let Some(info) = self.info() else { return };
        // Stop the old sound before starting the new one.
        let Some(now) = self.session.as_mut().map(|s| {
            s.audio = None;
            s.position()
        }) else {
            return;
        };
        let audio = self.sound(info, now);
        if let Some(session) = &mut self.session {
            session.audio = audio;
        }
    }

    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        if self.volume == 0. {
            self.volume = 1.;
            self.muted = false;
        } else {
            self.muted = !self.muted;
        }
        self.restart_sound();
        cx.notify();
    }

    fn drag_start(&mut self, slider: Slider, fraction: f32, cx: &mut Context<Self>) {
        let resume = slider == Slider::Seek && self.session.is_some();
        if resume {
            self.stop();
        }
        self.drag = Some(Drag { slider, resume });
        self.drag_to(fraction, cx);
    }

    fn drag_to(&mut self, fraction: f32, cx: &mut Context<Self>) {
        let (Some(drag), Some(info)) = (&self.drag, self.info()) else {
            return;
        };
        match drag.slider {
            Slider::Seek => {
                self.position = f64::from(fraction) * info.duration;
                self.ended = self.position >= info.duration;
                // One decode at a time keeps scrubbing from piling up processes.
                if self.still.is_none() {
                    self.grab(cx);
                }
            }
            Slider::Volume => {
                self.volume = fraction;
                self.muted = false;
            }
        }
        cx.notify();
    }

    fn drag_end(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else { return };
        match drag.slider {
            Slider::Seek if drag.resume && !self.ended => self.play(cx),
            Slider::Seek => self.grab(cx),
            Slider::Volume => self.restart_sound(),
        }
        cx.notify();
    }
}

impl Render for Player {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for frame in self.retired.next_render() {
            window.drop_image(frame).ok();
        }
        self.drawn = self.frame.is_some();
        let t = self.theme.clone();
        let root = div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(FRAME_R))
            .bg(t.paper_low);
        let info = match &self.load {
            Load::Ready(info) => *info,
            Load::Probing => return root.child(message("", &t)),
            Load::Failed(text) => return root.child(message(text.clone(), &t)),
        };
        let playing = self.session.is_some();
        let start = if self.ended { "replay" } else { "play" };
        let entity = cx.entity();

        // Audio shows a note while playing and the play disc otherwise.
        let picture = match (&self.frame, info.video) {
            (Some(frame), Some(_)) => img(ImageSource::Render(frame.clone()))
                .size_full()
                .rounded_t(px(FRAME_R))
                // Unless pillared, the stage has the video's shape to within a
                // pixel, which Contain would leave black beside it.
                .object_fit(if self.pillared {
                    ObjectFit::Contain
                } else {
                    ObjectFit::Cover
                })
                .into_any_element(),
            (_, None) if playing => line_icon("music", 72., t.fg2.opacity(0.5)).into_any_element(),
            _ => div().into_any_element(),
        };
        let stage = div()
            .id("player-stage")
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded_t(px(FRAME_R))
            .when(info.video.is_some(), |d| d.bg(gpui::black()))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(cx.listener(|p, _, _, cx| {
                cx.stop_propagation();
                p.toggle(cx);
            }))
            .child(picture)
            .when(!playing, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(60.))
                                .rounded_full()
                                .bg(gpui::hsla(0., 0., 0., 0.5))
                                .child(line_icon(start, 26., gpui::white())),
                        ),
                )
            });

        let audible = self.audible();
        let volume = if audible { self.volume } else { 0. };
        let speaker = match volume {
            v if v <= 0. => "volume-muted",
            v if v < 0.5 => "volume-low",
            _ => "volume-high",
        };
        let held = |kind| self.drag.as_ref().is_some_and(|drag| drag.slider == kind);
        let progress = (self.position / info.duration).clamp(0., 1.) as f32;
        let bar = bar(&t)
            .gap(px(8.))
            // The seek bar ends as far in as a button's glyph.
            .when(!info.audio, |d| d.pr(px(12.)))
            .child(
                icon_button(
                    "player-play",
                    if playing { "pause" } else { start },
                    true,
                    &t,
                )
                .tooltip(tip(
                    match (playing, self.ended) {
                        (true, _) => "Pause",
                        (false, true) => "Play again",
                        (false, false) => "Play",
                    },
                    &t,
                ))
                .on_click(cx.listener(|p, _, _, cx| {
                    cx.stop_propagation();
                    p.toggle(cx);
                })),
            )
            .child(div().flex_none().child(format!(
                "{} / {}",
                clock(self.position),
                clock(info.duration)
            )))
            .child(
                slider(
                    entity.clone(),
                    Slider::Seek,
                    progress,
                    held(Slider::Seek),
                    &t,
                )
                .flex_1(),
            )
            .when(info.audio, |d| {
                d.child(
                    icon_button("player-mute", speaker, true, &t)
                        .tooltip(tip(if volume > 0. { "Mute" } else { "Unmute" }, &t))
                        .on_click(cx.listener(|p, _, _, cx| {
                            cx.stop_propagation();
                            p.toggle_mute(cx);
                        })),
                )
                .child(
                    slider(entity, Slider::Volume, volume, held(Slider::Volume), &t)
                        .w(px(72.))
                        .flex_none(),
                )
            });

        root.child(stage).child(bar)
    }
}

fn message(text: impl Into<SharedString>, t: &Theme) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .px(px(24.))
        .text_size(px(13.))
        .text_color(t.fg2)
        .child(body_text("player-message", text, t))
}

/// A horizontal track that starts a drag on press and follows the pointer
/// anywhere in the window until release. `held` while it does.
fn slider(
    player: Entity<Player>,
    kind: Slider,
    value: f32,
    held: bool,
    t: &Theme,
) -> gpui::Canvas<gpui::Hitbox> {
    let (track, filled, knob) = (t.fg.opacity(0.16), t.accent, t.fg);
    canvas(
        {
            let player = player.clone();
            move |bounds, window, cx| {
                if kind == Slider::Seek {
                    let width = f32::from(bounds.size.width) * window.scale_factor();
                    player.update(cx, |p, _| p.bar_px = width);
                }
                // Past the ends too, so the knob is as easy to grab there.
                let past = px((SLIDER_H - KNOB_HELD) / 2.);
                let target = Bounds::from_corners(
                    point(bounds.left() - past, bounds.top()),
                    point(bounds.right() + past, bounds.bottom()),
                );
                window.insert_hitbox(target, gpui::HitboxBehavior::Normal)
            }
        },
        move |bounds, hitbox, window, _| {
            let r = px(if held { KNOB_HELD } else { KNOB } / 2.);
            let end = px(KNOB_HELD / 2.);
            let left = bounds.left() + end;
            let width = (bounds.size.width - end * 2.).max(px(1.));
            let mid = bounds.center().y;
            let fraction = move |x: Pixels| ((x - left) / width).clamp(0., 1.);
            let x = left + width * value;
            let line = |from: Pixels, to: Pixels| {
                Bounds::from_corners(point(from, mid - px(2.)), point(to, mid + px(2.)))
            };
            window.paint_quad(fill(line(left, left + width), track).corner_radii(px(2.)));
            window.paint_quad(fill(line(left, x), filled).corner_radii(px(2.)));
            let dot = Bounds::from_corners(point(x - r, mid - r), point(x + r, mid + r));
            window.paint_quad(fill(dot, knob).corner_radii(r));
            window.set_cursor_style(CursorStyle::PointingHand, &hitbox);

            let dragging = {
                let player = player.clone();
                move |cx: &gpui::App| {
                    player
                        .read(cx)
                        .drag
                        .as_ref()
                        .is_some_and(|d| d.slider == kind)
                }
            };
            window.on_mouse_event({
                let player = player.clone();
                move |e: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble
                        && e.button == MouseButton::Left
                        && hitbox.is_hovered(window)
                    {
                        window.prevent_default();
                        cx.stop_propagation();
                        player.update(cx, |p, cx| p.drag_start(kind, fraction(e.position.x), cx));
                    }
                }
            });
            window.on_mouse_event({
                let (player, dragging) = (player.clone(), dragging.clone());
                move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && dragging(cx) {
                        player.update(cx, |p, cx| p.drag_to(fraction(e.position.x), cx));
                    }
                }
            });
            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble && dragging(cx) {
                    player.update(cx, |p, cx| p.drag_end(cx));
                }
            });
        },
    )
    .h(px(SLIDER_H))
}

/// 75.4 s as "1:15"; an hour or more as "1:02:03".
fn clock(seconds: f64) -> String {
    let total = seconds.max(0.) as u64;
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_video_and_audio_only() {
        assert!(Player::supports(Path::new("clip.WebM")));
        assert!(Player::supports(Path::new("song.FLAC")));
        assert!(Player::supports(Path::new("memo.opus")));
        assert!(!Player::supports(Path::new("notes.txt")));
        assert!(!Player::supports(Path::new("mp3")));
    }

    #[test]
    fn clock_reads_minutes_and_hours() {
        assert_eq!(clock(0.), "0:00");
        assert_eq!(clock(75.9), "1:15");
        assert_eq!(clock(3723.), "1:02:03");
        assert_eq!(clock(-1.), "0:00");
    }

    /// A covered window isn't drawn, but playback goes on.
    #[test]
    fn frames_that_were_never_drawn_are_not_kept() {
        gpui::Application::headless().run(|cx| {
            let path = PathBuf::from("missing.mp4");
            let player = cx.new(|cx| Player::new(path, crate::ui::theme::daylight(), cx));
            player.update(cx, |p, _| {
                let frame = || {
                    let pixels = image::RgbaImage::new(1, 1);
                    Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
                };
                p.show(frame());
                p.drawn = true;
                (0..100).for_each(|_| p.show(frame()));
                let freed: usize = (0..4).map(|_| p.retired.next_render().count()).sum();
                assert_eq!(freed, 1, "only the frame that was drawn waits");
            });
            cx.spawn(async |cx| cx.update(|cx| cx.quit()).unwrap())
                .detach();
        });
    }

    /// Waits for the player to have something to show, which it must once.
    fn settles(path: PathBuf, check: impl FnOnce(&Player) + 'static) {
        gpui::Application::headless().run(move |cx| {
            let player = cx.new(|cx| Player::new(path, crate::ui::theme::daylight(), cx));
            assert!(player.read(cx).loading());
            cx.spawn(async move |cx| {
                let started = Instant::now();
                while player.read_with(cx, |p, _| p.loading()).unwrap() {
                    assert!(started.elapsed() < Duration::from_secs(20));
                    let tick = Duration::from_millis(5);
                    cx.background_executor().timer(tick).await;
                }
                player.read_with(cx, |p, _| check(p)).unwrap();
                cx.update(|cx| cx.quit()).unwrap();
            })
            .detach();
        });
    }

    #[test]
    fn loading_ends_with_a_frame_or_sound_or_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let make = |name: &str, source: &str| {
            let path = dir.path().join(name);
            let made = std::process::Command::new("ffmpeg")
                .args(["-nostdin", "-v", "error", "-f", "lavfi", "-i", source])
                .arg(&path)
                .status();
            made.is_ok_and(|s| s.success()).then_some(path)
        };
        let video = make("clip.mkv", "testsrc=size=320x240:rate=10:duration=1");
        let sound = make("tone.ogg", "sine=duration=1");
        let (Some(video), Some(sound)) = (video, sound) else {
            return eprintln!("skipping: ffmpeg missing");
        };
        let broken = dir.path().join("broken.mp4");
        std::fs::write(&broken, "not a video").unwrap();
        settles(video, |p| assert!(p.frame.is_some()));
        settles(sound, |p| assert!(matches!(p.load, Load::Ready(_))));
        settles(broken, |p| assert!(matches!(p.load, Load::Failed(_))));
    }
}
