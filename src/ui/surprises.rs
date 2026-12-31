//! Small hidden delights. Each plays a short overlay over the window and
//! changes nothing else: no files, settings, selection or focus. The overlay
//! has no mouse handlers, so clicks pass through to the window underneath.

use std::f32::consts::PI;
use std::time::Duration;

use gpui::{
    div, linear_color_stop, linear_gradient, prelude::*, px, rgb, Animation, AnimationExt,
    AnyElement, Context, Hsla, KeystrokeEvent, Pixels, Size, Subscription, Window,
};

use super::browser::Browser;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Show {
    /// A lark crosses the window, trailing notes.
    Flight,
    /// A sun rises behind the files while notes drift up.
    Dawn,
}

impl Show {
    fn duration(self) -> Duration {
        match self {
            Show::Flight => Duration::from_millis(3200),
            Show::Dawn => Duration::from_millis(4200),
        }
    }
}

const SEQUENCES: &[(&[&str], Show)] = &[
    (&["l", "a", "r", "k"], Show::Flight),
    (
        &[
            "up", "up", "down", "down", "left", "right", "left", "right", "b", "a",
        ],
        Show::Dawn,
    ),
];

/// The last plain keys pressed in the file area.
#[derive(Default)]
struct Keys(Vec<String>);

impl Keys {
    /// Records a key, or forgets everything on `None`, and returns the show
    /// whose sequence the recent keys just completed.
    fn push(&mut self, key: Option<&str>) -> Option<Show> {
        let Some(key) = key else {
            self.0.clear();
            return None;
        };
        self.0.push(key.to_owned());
        let longest = SEQUENCES
            .iter()
            .map(|(seq, _)| seq.len())
            .max()
            .unwrap_or(0);
        if self.0.len() > longest {
            self.0.remove(0);
        }
        let ends_with = |seq: &[&str]| {
            self.0.len() >= seq.len()
                && self.0[self.0.len() - seq.len()..]
                    .iter()
                    .zip(seq)
                    .all(|(a, b)| a == b)
        };
        let show = SEQUENCES
            .iter()
            .find(|(seq, _)| ends_with(seq))
            .map(|(_, show)| *show);
        if show.is_some() {
            self.0.clear();
        }
        show
    }
}

struct Playing {
    show: Show,
    id: u64,
}

pub(super) struct Surprises {
    keys: Keys,
    playing: Option<Playing>,
    plays: u64,
    _keys: Subscription,
}

impl Surprises {
    pub fn new(cx: &mut Context<Browser>) -> Self {
        let keys = cx.observe_keystrokes(|this, event, _, cx| {
            this.heard(file_area_key(event), cx);
        });
        Surprises {
            keys: Keys::default(),
            playing: None,
            plays: 0,
            _keys: keys,
        }
    }
}

/// The key when it is unmodified and the file area, not a text field, had
/// it. Typing in the file area opens the one field, so keys it takes count.
fn file_area_key(event: &KeystrokeEvent) -> Option<&str> {
    let has = |name| event.context_stack.iter().any(|c| c.contains(name));
    let plain = !event.keystroke.modifiers.modified();
    let files = has("Files") && !has("TextInput");
    (plain && (files || has("Field"))).then_some(event.keystroke.key.as_str())
}

impl Browser {
    fn heard(&mut self, key: Option<&str>, cx: &mut Context<Self>) {
        if let Some(show) = self.surprises.keys.push(key) {
            self.play_surprise(show, cx);
        }
    }

    fn play_surprise(&mut self, show: Show, cx: &mut Context<Self>) {
        let s = &mut self.surprises;
        s.plays += 1;
        let id = s.plays;
        s.playing = Some(Playing { show, id });
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(show.duration()).await;
            this.update(cx, |this, cx| {
                if this.surprises.playing.as_ref().is_some_and(|p| p.id == id) {
                    this.surprises.playing = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn render_surprise(&self, window: &Window) -> Option<AnyElement> {
        let playing = self.surprises.playing.as_ref()?;
        let size = window.viewport_size();
        let animation = Animation::new(playing.show.duration());
        let id = ("surprise", playing.id as usize);
        let overlay = div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .overflow_hidden();
        Some(match playing.show {
            Show::Flight => {
                let color = self.theme.accent;
                overlay
                    .with_animation(id, animation, move |d, t| flight(d, t, size, color))
                    .into_any_element()
            }
            Show::Dawn => overlay
                .with_animation(id, animation, move |d, t| dawn(d, t, size))
                .into_any_element(),
        })
    }
}

/// Where the lark is at `t` in 0..=1: an arc across the upper window with a
/// light bob from its wingbeats.
fn flight_point(t: f32, size: Size<Pixels>) -> (f32, f32) {
    let (w, h) = (f32::from(size.width), f32::from(size.height));
    let x = -48. + (w + 96.) * t;
    let y = h * 0.5 - (PI * t).sin() * h * 0.28 + (t * 9. * PI).sin() * 5.;
    (x, y)
}

fn flight(d: gpui::Div, t: f32, size: Size<Pixels>, color: Hsla) -> gpui::Div {
    let (x, y) = flight_point(t, size);
    let notes = (1..=3).filter_map(move |k| {
        let lag = t - k as f32 * 0.07;
        (lag > 0.).then(|| {
            let (nx, ny) = flight_point(lag, size);
            div()
                .absolute()
                .left(px(nx + 6.))
                .top(px(ny - 6. - k as f32 * 4.))
                .text_size(px(15. - k as f32))
                .text_color(color)
                .opacity(1. - k as f32 * 0.28)
                .child(if k % 2 == 0 { "♫" } else { "♪" })
        })
    });
    d.children(notes).child(
        div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .text_size(px(26.))
            .child("🐦"),
    )
}

fn dawn(d: gpui::Div, t: f32, size: Size<Pixels>) -> gpui::Div {
    let (w, h) = (f32::from(size.width), f32::from(size.height));
    // Fades in, holds, then fades out.
    let glow = (PI * t).sin().powf(0.6);
    let rise = 1. - (1. - t.min(0.6) / 0.6).powi(3);
    let sun = 140.;
    let warm: Hsla = rgb(0xffb547).into();
    let notes = (0..6).map(move |k| {
        let start = k as f32 * 0.09;
        let p = ((t - start) / 0.6).clamp(0., 1.);
        let x = w * (0.18 + 0.13 * k as f32) + (p * 3. * PI + k as f32).sin() * 10.;
        div()
            .absolute()
            .left(px(x))
            .top(px(h - 40. - p * h * 0.5))
            .text_size(px(16.))
            .text_color(rgb(0xe08a1e))
            .opacity((PI * p).sin() * glow)
            .child(if k % 2 == 0 { "♪" } else { "♫" })
    });
    d.child(
        div()
            .absolute()
            .left_0()
            .bottom_0()
            .w_full()
            .h(px(h * (0.3 + 0.25 * rise)))
            .opacity(glow * 0.55)
            .bg(linear_gradient(
                0.,
                linear_color_stop(warm.opacity(0.), 0.),
                linear_color_stop(warm, 1.),
            )),
    )
    .child(
        div()
            .absolute()
            .left(px(w / 2. - sun / 2.))
            .top(px(h + 10. - rise * (h * 0.32 + sun / 2.)))
            .size(px(sun))
            .rounded_full()
            .bg(warm)
            .opacity(glow * 0.5),
    )
    .children(notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(keys: &mut Keys, seq: &[&str]) -> Vec<Show> {
        seq.iter().filter_map(|k| keys.push(Some(k))).collect()
    }

    #[test]
    fn each_sequence_plays_its_show_once() {
        for (seq, show) in SEQUENCES {
            let mut keys = Keys::default();
            assert_eq!(feed(&mut keys, seq), vec![*show]);
        }
    }

    #[test]
    fn sequence_can_follow_other_keys() {
        let mut keys = Keys::default();
        let mut typed = vec!["down", "enter", "l"];
        typed.extend_from_slice(SEQUENCES[0].0);
        assert_eq!(feed(&mut keys, &typed), vec![SEQUENCES[0].1]);
    }

    #[test]
    fn interruptions_and_partial_sequences_play_nothing() {
        let mut keys = Keys::default();
        for (seq, _) in SEQUENCES {
            let (head, tail) = seq.split_at(seq.len() - 1);
            assert!(feed(&mut keys, head).is_empty());
            assert_eq!(keys.push(None), None);
            assert!(feed(&mut keys, tail).is_empty());
        }
    }

    #[test]
    fn routine_browsing_plays_nothing() {
        let mut keys = Keys::default();
        let browsing = ["down", "down", "up", "right", "enter", "backspace", "left"];
        for _ in 0..50 {
            assert!(feed(&mut keys, &browsing).is_empty());
        }
        assert!(keys.0.len() <= 10);
    }

    #[test]
    fn flight_crosses_the_whole_window() {
        let size = gpui::size(px(800.), px(500.));
        let (start, _) = flight_point(0., size);
        let (end, _) = flight_point(1., size);
        assert!(start < 0. && end > 800.);
        for i in 0..=20 {
            let (_, y) = flight_point(i as f32 / 20., size);
            assert!((0. ..500.).contains(&y));
        }
    }
}
