//! The inline player in the Space preview. `ffmpeg` decodes video into frames
//! drawn here, and `ffplay -nodisp` plays the sound, both started at the same
//! position with the same clock. Pausing or seeking stops both processes and
//! starts new ones, so nothing decodes while paused. Volume changes restart
//! only the sound.
//!
//! The parent owns the keyboard and gives the player a definite size.

mod stream;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    canvas, div, fill, img, point, prelude::*, px, Bounds, Context, CursorStyle, DispatchPhase,
    Entity, Hsla, ImageSource, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ObjectFit, PathBuilder, Pixels, RenderImage, SharedString, Task, Window,
};

use crate::ui::theme::Theme;
use crate::ui::widgets::{body_text, line_icon};
use stream::{Decoder, Frame, Info, Proc};

const AUDIO_EXTS: &[&str] = &[
    "mp3", "flac", "ogg", "oga", "opus", "wav", "m4a", "aac", "wma", "aif", "aiff", "mka",
];
/// How often the clock moves while playing. Video checks for its next frame
/// at about twice the 30 fps cap; audio only moves the time and bar.
const VIDEO_TICK: Duration = Duration::from_millis(15);
const AUDIO_TICK: Duration = Duration::from_millis(100);
/// GPUI's atlas destroys a texture as soon as an image is dropped, without
/// waiting for the GPU, and the renderer waits for frame N - 1 only after
/// submitting frame N. So a frame stays in the atlas until three renders
/// after it was last on screen.
const KEEP_RENDERS: u64 = 3;
/// On close no more renders come, so wait this long instead.
const RELEASE_DELAY: Duration = Duration::from_millis(250);
const BAR_H: f32 = 40.;
const MONO: &str = "Noto Sans Mono";

pub(super) struct Player {
    path: PathBuf,
    pub(super) theme: Theme,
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
    /// Frames that were rendered, each with the last render that showed it,
    /// oldest first. Frames replaced before a render never reach the atlas.
    rendered: VecDeque<(Arc<RenderImage>, u64)>,
    renders: u64,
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
            let frames: Vec<_> = p.rendered.drain(..).map(|(frame, _)| frame).collect();
            cx.spawn(async move |cx| {
                cx.background_executor().timer(RELEASE_DELAY).await;
                cx.update(|cx| frames.into_iter().for_each(|f| cx.drop_image(f, None)))
                    .ok();
            })
            .detach();
        })
        .detach();
        Player {
            path,
            theme,
            load: Load::Probing,
            position: 0.,
            volume: 1.,
            muted: false,
            ended: false,
            session: None,
            frame: None,
            rendered: VecDeque::new(),
            renders: 0,
            drag: None,
            ticker: None,
            still: None,
            _probe: probe,
            cancel_probe,
        }
    }

    fn info(&self) -> Option<Info> {
        match self.load {
            Load::Ready(info) => Some(info),
            _ => None,
        }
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
        self.frame = None;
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
        if let Some(image) = session.due_frame(now) {
            self.frame = Some(image);
        }
        self.position = now.min(info.duration);
        cx.notify();
        if now < info.duration {
            return true;
        }
        self.session = None;
        self.ended = true;
        false
    }

    /// Records the frame about to be drawn and drops frames off screen for
    /// `KEEP_RENDERS` renders from the window's atlas.
    fn track_frames(&mut self, window: &mut Window) {
        self.renders += 1;
        if let Some(frame) = &self.frame {
            match self.rendered.back_mut() {
                Some((last, n)) if Arc::ptr_eq(last, frame) => *n = self.renders,
                _ => self.rendered.push_back((frame.clone(), self.renders)),
            }
        }
        while let Some((_, n)) = self.rendered.front() {
            if self.renders - n < KEEP_RENDERS {
                break;
            }
            if let Some((old, _)) = self.rendered.pop_front() {
                window.drop_image(old).ok();
            }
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
                    p.frame = Some(frame.image);
                    cx.notify();
                }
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
        self.track_frames(window);
        let t = self.theme.clone();
        let root = div().size_full().flex().flex_col().overflow_hidden();
        let info = match &self.load {
            Load::Ready(info) => *info,
            Load::Probing => return root.child(message("", &t)),
            Load::Failed(text) => return root.child(message(text.clone(), &t)),
        };
        let playing = self.session.is_some();
        let entity = cx.entity();

        // Audio shows a note while playing and the play disc otherwise.
        let picture = match (&self.frame, info.video) {
            (Some(frame), Some(_)) => img(ImageSource::Render(frame.clone()))
                .size_full()
                .object_fit(ObjectFit::Contain)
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
            .bg(if info.video.is_some() {
                gpui::black()
            } else {
                t.preview_body
            })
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
                                .child(glyph(
                                    if self.ended {
                                        Glyph::Replay
                                    } else {
                                        Glyph::Play
                                    },
                                    26.,
                                    gpui::white(),
                                )),
                        ),
                )
            });

        let audible = self.audible();
        let volume = if audible { self.volume } else { 0. };
        let speaker = match volume {
            v if v <= 0. => Glyph::Muted,
            v if v < 0.5 => Glyph::Sound(1),
            _ => Glyph::Sound(2),
        };
        let progress = (self.position / info.duration).clamp(0., 1.) as f32;
        let bar = div()
            .flex_none()
            .h(px(BAR_H))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .bg(t.preview_bg)
            .border_t_1()
            .border_color(t.line)
            .child(
                button("player-play", &t)
                    .on_click(cx.listener(|p, _, _, cx| {
                        cx.stop_propagation();
                        p.toggle(cx);
                    }))
                    .child(glyph(
                        match (playing, self.ended) {
                            (true, _) => Glyph::Pause,
                            (false, true) => Glyph::Replay,
                            (false, false) => Glyph::Play,
                        },
                        16.,
                        t.fg,
                    )),
            )
            .child(
                div()
                    .flex_none()
                    .font_family(MONO)
                    .text_size(px(11.))
                    .text_color(t.fg2)
                    .child(format!(
                        "{} / {}",
                        clock(self.position),
                        clock(info.duration)
                    )),
            )
            .child(slider(entity.clone(), Slider::Seek, progress, &t).flex_1())
            .when(info.audio, |d| {
                d.child(
                    button("player-mute", &t)
                        .on_click(cx.listener(|p, _, _, cx| {
                            cx.stop_propagation();
                            p.toggle_mute(cx);
                        }))
                        .child(glyph(speaker, 16., t.fg)),
                )
                .child(
                    slider(entity, Slider::Volume, volume, &t)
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

/// A round 28px control. Clicking leaves keyboard focus with the parent.
fn button(id: &'static str, t: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(28.))
        .rounded_full()
        .cursor_pointer()
        .hover(|d| d.bg(t.hover))
        .active(|d| d.opacity(0.7))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
}

/// A horizontal track that starts a drag on press and follows the pointer
/// anywhere in the window until release.
fn slider(
    player: Entity<Player>,
    kind: Slider,
    value: f32,
    t: &Theme,
) -> gpui::Canvas<gpui::Hitbox> {
    let (track, filled, knob, ring) = (t.fg.opacity(0.16), t.accent, t.window_bg, t.line);
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            let r = px(6.);
            let left = bounds.left() + r;
            let width = (bounds.size.width - r * 2.).max(px(1.));
            let mid = bounds.center().y;
            let fraction = move |x: Pixels| ((x - left) / width).clamp(0., 1.);
            let x = left + width * value;
            let line = |from: Pixels, to: Pixels| {
                Bounds::from_corners(point(from, mid - px(2.)), point(to, mid + px(2.)))
            };
            window.paint_quad(fill(line(left, left + width), track).corner_radii(px(2.)));
            window.paint_quad(fill(line(left, x), filled).corner_radii(px(2.)));
            let dot = Bounds::from_corners(point(x - r, mid - r), point(x + r, mid + r));
            window.paint_quad(
                fill(dot, knob)
                    .corner_radii(r)
                    .border_widths(px(1.))
                    .border_color(ring),
            );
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
    .h(px(20.))
}

#[derive(Clone, Copy)]
enum Glyph {
    Play,
    Pause,
    Replay,
    /// A speaker with one or two waves.
    Sound(u8),
    Muted,
}

/// Control icons drawn as paths, since the icon theme has no pause or volume.
fn glyph(glyph: Glyph, size: f32, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            // Coordinates are on a 16-unit grid.
            let s = f32::from(b.size.width) / 16.;
            let p = |x: f32, y: f32| point(b.origin.x + px(x * s), b.origin.y + px(y * s));
            // Arc radii are lengths, so they scale without the origin.
            let radii = |r: f32| point(px(r * s), px(r * s));
            let mut paint = |build: &dyn Fn(&mut PathBuilder), mut path: PathBuilder| {
                build(&mut path);
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            };
            let speaker = |path: &mut PathBuilder| {
                path.add_polygon(
                    &[
                        p(1.5, 6.),
                        p(4.5, 6.),
                        p(8.5, 2.5),
                        p(8.5, 13.5),
                        p(4.5, 10.),
                        p(1.5, 10.),
                    ],
                    true,
                )
            };
            let stroke = || PathBuilder::stroke(px(1.6 * s));
            match glyph {
                Glyph::Play => paint(
                    &|path| path.add_polygon(&[p(4.5, 2.5), p(13.5, 8.), p(4.5, 13.5)], true),
                    PathBuilder::fill(),
                ),
                Glyph::Pause => paint(
                    &|path| {
                        path.add_polygon(
                            &[p(3.5, 2.5), p(6.5, 2.5), p(6.5, 13.5), p(3.5, 13.5)],
                            true,
                        );
                        path.add_polygon(
                            &[p(9.5, 2.5), p(12.5, 2.5), p(12.5, 13.5), p(9.5, 13.5)],
                            true,
                        );
                    },
                    PathBuilder::fill(),
                ),
                Glyph::Replay => {
                    // Three quarters of a circle, with an arrowhead at its start.
                    paint(
                        &|path| {
                            path.move_to(p(8., 3.));
                            path.arc_to(radii(5.), px(0.), true, true, p(3., 8.));
                        },
                        stroke(),
                    );
                    paint(
                        &|path| path.add_polygon(&[p(8., 0.5), p(11., 3.), p(8., 5.5)], true),
                        PathBuilder::fill(),
                    );
                }
                Glyph::Sound(waves) => {
                    paint(&speaker, PathBuilder::fill());
                    for (i, r) in [(1, 2.5), (2, 5.)] {
                        if waves >= i {
                            paint(
                                &|path| {
                                    path.move_to(p(9.5 + r * 0.5, 8. - r * 0.866));
                                    path.arc_to(
                                        radii(r),
                                        px(0.),
                                        false,
                                        true,
                                        p(9.5 + r * 0.5, 8. + r * 0.866),
                                    );
                                },
                                stroke(),
                            );
                        }
                    }
                }
                Glyph::Muted => {
                    paint(&speaker, PathBuilder::fill());
                    paint(
                        &|path| {
                            path.move_to(p(10.5, 5.5));
                            path.line_to(p(15., 10.5));
                            path.move_to(p(15., 5.5));
                            path.line_to(p(10.5, 10.5));
                        },
                        stroke(),
                    );
                }
            }
        },
    )
    .size(px(size))
    .flex_none()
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
}
