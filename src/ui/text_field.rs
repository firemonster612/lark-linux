//! A single-line text field: the text, a cursor and a selection, edited by
//! keystrokes and the pointer. Rename, the location bar and the filter share
//! it, and tests drive it directly. It draws its own text so it knows where
//! each grapheme sits, which clicks, drags and scrolling need.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use unicode_segmentation::UnicodeSegmentation;

use gpui::{
    canvas, div, fill, point, prelude::*, px, size, App, Bounds, ClipboardItem, Context,
    DispatchPhase, Div, Keystroke, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, TextAlign,
    TextRun,
};

use super::theme::Theme;

const CARET_W: f32 = 1.;
const CARET_H: f32 = 14.;

#[derive(Default)]
pub(super) struct TextField {
    text: String,
    /// Byte offsets on grapheme boundaries. The selection runs between them.
    cursor: usize,
    anchor: usize,
    /// The pointer drag in progress, from the press until the release.
    drag: Option<Drag>,
    /// Where the last frame drew the text. The paint closures write it.
    view: Rc<RefCell<View>>,
}

/// How a drag extends the selection.
#[derive(Clone)]
enum Drag {
    /// Grapheme by grapheme, from the anchor.
    Graphemes,
    /// Whole words around the words a double or triple click selected.
    Words(Range<usize>),
}

/// The text as last drawn, in window pixels.
#[derive(Default)]
struct View {
    /// The text these stops measure. Clicks ignore a stale view.
    text: String,
    /// Window x of the unscrolled text's left edge.
    left: f32,
    /// How far the text is scrolled left.
    scroll: f32,
    /// Each grapheme boundary with its x from the text's left edge.
    stops: Vec<(usize, f32)>,
}

impl View {
    fn measure(text: &str, x_for: impl Fn(usize) -> f32) -> Vec<(usize, f32)> {
        text.grapheme_indices(true)
            .map(|(at, _)| at)
            .chain([text.len()])
            .map(|at| (at, x_for(at)))
            .collect()
    }

    fn x(&self, at: usize) -> f32 {
        self.stops
            .iter()
            .find(|&&(stop, _)| stop >= at)
            .map_or(0., |&(_, x)| x)
    }

    /// The boundary nearest window `x`, and the start of the grapheme under
    /// it, which is the last grapheme past the end.
    fn hit(&self, x: f32) -> (usize, usize) {
        let x = x - self.left + self.scroll;
        let nearest = self
            .stops
            .iter()
            .min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs()))
            .map_or(0, |&(at, _)| at);
        let under = self
            .stops
            .iter()
            .rev()
            .skip(1)
            .find(|&&(_, stop)| stop <= x)
            .or(self.stops.first())
            .map_or(0, |&(at, _)| at);
        (nearest, under)
    }

    /// Scrolls as little as possible to show the caret at `at`, without
    /// leaving blank space after the end of the text.
    fn follow(&mut self, at: usize, width: f32) {
        let room = (width - CARET_W).max(0.);
        let caret = self.x(at);
        let end = self.stops.last().map_or(0., |s| s.1);
        self.scroll = self
            .scroll
            .min(caret)
            .max(caret - room)
            .min((end - room).max(0.))
            .max(0.);
    }
}

/// What a keystroke did to the field.
#[derive(Debug, PartialEq)]
pub(super) enum FieldKey {
    /// The text or the selection changed.
    Changed,
    /// The text to put on the clipboard. Cut has already removed it.
    Copied(String),
    Submit,
    Cancel,
    /// Not a key the field uses.
    Ignored,
}

impl TextField {
    /// A field holding `text` with `select` (byte offsets) selected.
    pub fn new(text: String, select: Range<usize>) -> Self {
        let end = select.end.min(text.len());
        TextField {
            anchor: select.start.min(end),
            cursor: end,
            text,
            ..TextField::default()
        }
    }

    /// A field holding `text` with the cursor after it.
    pub fn at_end(text: String) -> Self {
        let len = text.len();
        TextField::new(text, len..len)
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.cursor = self.text.len();
    }

    fn selection(&self) -> Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }

    /// A press of the primary button at window `x`. One click places the
    /// cursor, or with `extend` moves it keeping the anchor. Two select the
    /// word under the pointer and three select everything. A drag follows
    /// until `mouse_up`.
    pub fn mouse_down(&mut self, x: Pixels, clicks: usize, extend: bool) {
        let Some((nearest, under)) = self.hit(x) else {
            return;
        };
        self.drag = Some(match clicks {
            0 | 1 => {
                self.move_to(nearest, extend);
                Drag::Graphemes
            }
            2 => {
                let word = self.word_at(under);
                self.anchor = word.start;
                self.cursor = word.end;
                Drag::Words(word)
            }
            _ => {
                self.select_all();
                Drag::Words(0..self.text.len())
            }
        });
    }

    /// The pointer moved to window `x` with the button held. Returns whether
    /// the field is being dragged, so the caller knows to redraw.
    pub fn mouse_drag(&mut self, x: Pixels) -> bool {
        let (Some(drag), Some((nearest, under))) = (self.drag.clone(), self.hit(x)) else {
            return false;
        };
        match drag {
            Drag::Graphemes => self.cursor = nearest,
            Drag::Words(start) => {
                let word = self.word_at(under);
                if word.start < start.start {
                    (self.anchor, self.cursor) = (start.end, word.start);
                } else {
                    (self.anchor, self.cursor) = (start.start, word.end.max(start.end));
                }
            }
        }
        true
    }

    pub fn mouse_up(&mut self) {
        self.drag = None;
    }

    /// Where window `x` falls in the text as last drawn, or `None` before
    /// the current text has been drawn.
    fn hit(&self, x: Pixels) -> Option<(usize, usize)> {
        let view = self.view.borrow();
        (view.text == self.text).then(|| view.hit(f32::from(x)))
    }

    /// Applies `key`, reading and writing the clipboard.
    pub fn press(&mut self, key: &Keystroke, cx: &mut App) -> FieldKey {
        let paste = || cx.read_from_clipboard().and_then(|item| item.text());
        let result = self.key(key, paste);
        if let FieldKey::Copied(text) = &result {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        }
        result
    }

    /// Applies `key`. `paste` reads the clipboard, only when pasting.
    pub fn key(&mut self, key: &Keystroke, paste: impl FnOnce() -> Option<String>) -> FieldKey {
        let m = key.modifiers;
        let ctrl = m.control;
        let sel = self.selection();
        match key.key.as_str() {
            "enter" => return FieldKey::Submit,
            "escape" => return FieldKey::Cancel,
            "left" => {
                let to = if ctrl {
                    self.word_left(self.cursor)
                } else if !sel.is_empty() && !m.shift {
                    sel.start
                } else {
                    self.prev(self.cursor)
                };
                self.move_to(to, m.shift);
            }
            "right" => {
                let to = if ctrl {
                    self.word_right(self.cursor)
                } else if !sel.is_empty() && !m.shift {
                    sel.end
                } else {
                    self.next(self.cursor)
                };
                self.move_to(to, m.shift);
            }
            "home" | "up" => self.move_to(0, m.shift),
            "end" | "down" => self.move_to(self.text.len(), m.shift),
            "backspace" => {
                if sel.is_empty() {
                    self.anchor = if ctrl {
                        self.word_left(self.cursor)
                    } else {
                        self.prev(self.cursor)
                    };
                }
                self.replace("");
            }
            "delete" => {
                if sel.is_empty() {
                    self.anchor = if ctrl {
                        self.word_right(self.cursor)
                    } else {
                        self.next(self.cursor)
                    };
                }
                self.replace("");
            }
            "a" if ctrl => self.select_all(),
            "c" | "x" if ctrl => {
                if sel.is_empty() {
                    return FieldKey::Changed;
                }
                let copied = self.text[sel].to_string();
                if key.key == "x" {
                    self.replace("");
                }
                return FieldKey::Copied(copied);
            }
            "v" if ctrl => {
                let pasted = paste().unwrap_or_default();
                let line: String = pasted.chars().filter(|c| !c.is_control()).collect();
                self.replace(&line);
            }
            _ if !ctrl && !m.alt && !m.platform && !m.function => {
                match key
                    .key_char
                    .as_deref()
                    .filter(|s| !s.chars().any(char::is_control))
                {
                    Some(typed) => self.replace(typed),
                    None => return FieldKey::Ignored,
                }
            }
            _ => return FieldKey::Ignored,
        }
        FieldKey::Changed
    }

    fn move_to(&mut self, to: usize, extend: bool) {
        self.cursor = to;
        if !extend {
            self.anchor = to;
        }
    }

    fn replace(&mut self, with: &str) {
        let sel = self.selection();
        self.text.replace_range(sel.clone(), with);
        self.cursor = sel.start + with.len();
        self.anchor = self.cursor;
    }

    fn prev(&self, i: usize) -> usize {
        self.text[..i]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(start, _)| start)
    }

    fn next(&self, i: usize) -> usize {
        i + self.text[i..].graphemes(true).next().map_or(0, str::len)
    }

    /// Start of the word before `i`, skipping separators first.
    fn word_left(&self, i: usize) -> usize {
        let mut start = i;
        let mut in_word = false;
        for (at, g) in self.text[..i].grapheme_indices(true).rev() {
            if is_word(g) {
                in_word = true;
            } else if in_word {
                break;
            }
            start = at;
        }
        start
    }

    /// End of the word after `i`, skipping separators first.
    fn word_right(&self, i: usize) -> usize {
        let mut end = i;
        let mut in_word = false;
        for (at, g) in self.text[i..].grapheme_indices(true) {
            if is_word(g) {
                in_word = true;
            } else if in_word {
                break;
            }
            end = i + at + g.len();
        }
        end
    }

    /// The run of graphemes like the one starting at `at`: a word, spaces,
    /// or other symbols.
    fn word_at(&self, at: usize) -> Range<usize> {
        let kind = |g: &str| g.chars().next().map(|c| (is_word(g), c.is_whitespace()));
        let Some(g) = self.text[at..].graphemes(true).next() else {
            return at..at;
        };
        let start = self.text[..at]
            .grapheme_indices(true)
            .rev()
            .take_while(|(_, other)| kind(other) == kind(g))
            .last()
            .map_or(at, |(i, _)| i);
        let after = at + g.len();
        let end = self.text[after..]
            .grapheme_indices(true)
            .take_while(|(_, other)| kind(other) == kind(g))
            .last()
            .map_or(after, |(i, other)| after + i + other.len());
        start..end
    }

    /// The text with the selection highlighted, or a caret when nothing is
    /// selected. Without focus it is plain text. `placeholder` shows while
    /// the field is empty. Text takes the alignment around it, and when wider
    /// than the field it scrolls to keep the cursor in view. While a drag
    /// runs, the pointer moving anywhere in the window extends it; `field`
    /// finds this field in `V`.
    pub fn render<V: 'static>(
        &self,
        t: &Theme,
        focused: bool,
        placeholder: &str,
        cx: &Context<V>,
        field: impl Fn(&mut V) -> Option<&mut TextField> + Clone + 'static,
    ) -> Div {
        let text = self.text.clone();
        let placeholder = placeholder.to_string();
        let sel = self.selection();
        let cursor = self.cursor;
        let (fg2, caret_color, sel_color) = (t.fg2, t.accent, t.ring);
        let view = self.view.clone();
        let dragging = self.drag.is_some().then(|| cx.weak_entity());
        let draw = canvas(
            move |bounds, window, _| {
                let style = window.text_style();
                let font_size = style.font_size.to_pixels(window.rem_size());
                let shaped = if text.is_empty() { &placeholder } else { &text };
                let run = TextRun {
                    color: if text.is_empty() { fg2 } else { style.color },
                    ..style.to_run(shaped.len())
                };
                let line =
                    window
                        .text_system()
                        .shape_line(shaped.clone().into(), font_size, &[run], None);
                let mut view = view.borrow_mut();
                view.stops = View::measure(&text, |at| f32::from(line.x_for_index(at)));
                view.text = text;
                let width = f32::from(bounds.size.width);
                let spare = (width - CARET_W - f32::from(line.width)).max(0.);
                let indent = match style.text_align {
                    TextAlign::Left => 0.,
                    TextAlign::Center => (spare / 2.).round(),
                    TextAlign::Right => spare,
                };
                view.left = f32::from(bounds.left()) + indent;
                view.follow(cursor, width);
                let left = px(view.left - view.scroll);
                (line, left, view.x(sel.start), view.x(sel.end))
            },
            move |bounds, (line, left, sel_x0, sel_x1), window, cx| {
                let line_h = window.line_height();
                let top = bounds.center().y - line_h / 2.;
                let x = |at: f32| left + px(at);
                if focused && sel_x1 > sel_x0 {
                    let area =
                        Bounds::new(point(x(sel_x0), top), size(px(sel_x1 - sel_x0), line_h));
                    window.paint_quad(fill(area, sel_color).corner_radii(px(2.)));
                }
                let _ = line.paint(point(x(0.), top), line_h, window, cx);
                if focused && sel_x1 == sel_x0 {
                    let caret_top = bounds.center().y - px(CARET_H / 2.);
                    let caret =
                        Bounds::new(point(x(sel_x0), caret_top), size(px(CARET_W), px(CARET_H)));
                    window.paint_quad(fill(caret, caret_color));
                }
                if let Some(entity) = dragging {
                    let (moved, moving) = (entity.clone(), field.clone());
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            let _ = moved.update(cx, |v, cx| {
                                let Some(f) = moving(v) else { return };
                                let held = event.pressed_button == Some(MouseButton::Left);
                                if !held {
                                    f.mouse_up();
                                } else if f.mouse_drag(event.position.x) {
                                    cx.notify();
                                }
                            });
                        }
                    });
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                            let _ = entity.update(cx, |v, cx| {
                                if let Some(f) = field(v) {
                                    f.mouse_up();
                                    cx.notify();
                                }
                            });
                        }
                    });
                }
            },
        )
        .size_full();
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .child(draw)
    }
}

fn is_word(g: &str) -> bool {
    g.chars().next().is_some_and(char::is_alphanumeric)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(f: &mut TextField, keys: &str) -> FieldKey {
        let mut last = FieldKey::Ignored;
        for k in keys.split_whitespace() {
            last = f.key(&Keystroke::parse(k).unwrap(), || Some("pa\nste".into()));
        }
        last
    }

    fn typed(f: &mut TextField, text: &str) {
        for c in text.chars() {
            let mut key = Keystroke::parse(if c == ' ' { "space" } else { "a" }).unwrap();
            key.key_char = Some(c.to_string());
            f.key(&key, || None);
        }
    }

    #[test]
    fn typing_replaces_the_selected_stem() {
        let mut f = TextField::new("photo.jpg".into(), 0..5);
        typed(&mut f, "my pic");
        assert_eq!(f.text(), "my pic.jpg");
        press(
            &mut f,
            "shift-left shift-left shift-left shift-left backspace",
        );
        assert_eq!(f.text(), "my.jpg");
    }

    #[test]
    fn words_clipboard_and_unicode() {
        let mut f = TextField::new("café notes".into(), 0..0);
        press(&mut f, "end ctrl-backspace");
        assert_eq!(f.text(), "café ");
        press(&mut f, "left left delete");
        assert_eq!(f.text(), "caf ");
        assert_eq!(
            press(&mut f, "ctrl-a ctrl-x"),
            FieldKey::Copied("caf ".into())
        );
        assert_eq!(f.text(), "");
        press(&mut f, "ctrl-v");
        assert_eq!(f.text(), "paste");
        assert_eq!(press(&mut f, "enter"), FieldKey::Submit);
        assert_eq!(press(&mut f, "ctrl-q"), FieldKey::Ignored);
    }

    #[test]
    fn clusters_move_and_delete_whole() {
        // A decomposed é, a family emoji joined by ZWJ, a flag and CJK.
        let text = "e\u{301}👨\u{200d}👩\u{200d}👧🇫🇷写";
        let mut f = TextField::at_end(text.into());
        press(&mut f, "backspace");
        assert_eq!(f.text(), "e\u{301}👨\u{200d}👩\u{200d}👧🇫🇷");
        press(&mut f, "backspace");
        assert_eq!(f.text(), "e\u{301}👨\u{200d}👩\u{200d}👧");
        press(&mut f, "backspace");
        assert_eq!(f.text(), "e\u{301}");
        press(&mut f, "home delete");
        assert_eq!(f.text(), "");
        let mut f = TextField::at_end("ab\u{301}c".into());
        press(&mut f, "left shift-left");
        assert_eq!(press(&mut f, "ctrl-c"), FieldKey::Copied("b\u{301}".into()));
    }

    /// Lays `f` out as the last frame would, 10px per grapheme from window
    /// x 100 in a field `width` wide.
    fn draw(f: &TextField, width: f32) {
        let mut view = f.view.borrow_mut();
        view.text = f.text.clone();
        view.left = 100.;
        view.stops = View::measure(&f.text, |at| {
            f.text[..at].graphemes(true).count() as f32 * 10.
        });
        view.follow(f.cursor, width);
    }

    fn selected(f: &TextField) -> &str {
        &f.text[f.selection()]
    }

    #[test]
    fn clicks_place_the_cursor_and_drags_select() {
        let mut f = TextField::new("photo.jpg".into(), 0..5);
        draw(&f, 200.);
        f.mouse_down(px(124.), 1, false);
        assert_eq!((f.cursor, f.anchor), (2, 2));
        assert!(f.mouse_drag(px(156.)));
        assert_eq!(selected(&f), "oto.");
        assert!(f.mouse_drag(px(40.)));
        assert_eq!(selected(&f), "ph");
        f.mouse_up();
        assert!(!f.mouse_drag(px(180.)));
        f.mouse_down(px(500.), 1, true);
        assert_eq!(selected(&f), "oto.jpg");
    }

    #[test]
    fn double_click_selects_a_word_and_drags_by_words() {
        let mut f = TextField::at_end("/home/u/My Pictures".into());
        draw(&f, 400.);
        // "Pictures" starts at grapheme 11; click in the right half of its "c".
        f.mouse_down(px(100. + 13. * 10. + 7.), 2, false);
        assert_eq!(selected(&f), "Pictures");
        f.mouse_drag(px(100. + 9. * 10.));
        assert_eq!(selected(&f), "My Pictures");
        f.mouse_down(px(100. + 5. * 10. + 2.), 2, false);
        assert_eq!(selected(&f), "/");
        f.mouse_down(px(100.), 3, false);
        assert_eq!(selected(&f), "/home/u/My Pictures");
    }

    #[test]
    fn clicks_land_between_clusters() {
        let text = "e\u{301}👨\u{200d}👩\u{200d}👧写";
        let mut f = TextField::at_end(text.into());
        draw(&f, 200.);
        f.mouse_down(px(114.), 1, false);
        assert_eq!(f.cursor, "e\u{301}".len());
        f.mouse_drag(px(116.));
        assert_eq!(selected(&f), "👨\u{200d}👩\u{200d}👧");
        f.mouse_down(px(125.), 2, false);
        assert_eq!(selected(&f), "写");
        // A frame drawn for older text is not trusted.
        typed(&mut f, "x");
        f.mouse_down(px(100.), 1, false);
        assert_eq!(f.cursor, f.text.len());
    }

    #[test]
    fn scrolling_keeps_the_cursor_in_view() {
        // 30 graphemes, 300px of text, in a 101px field: 100px plus the caret.
        let mut f = TextField::at_end("abcdefghij".repeat(3));
        draw(&f, 101.);
        assert_eq!(f.view.borrow().scroll, 200.);
        // Moving left inside the view doesn't scroll; past its start does.
        press(&mut f, "left left left");
        draw(&f, 101.);
        assert_eq!(f.view.borrow().scroll, 200.);
        press(&mut f, "ctrl-left");
        draw(&f, 101.);
        assert_eq!(f.view.borrow().scroll, 0.);
        // Clicks map through the scroll.
        press(&mut f, "end");
        draw(&f, 101.);
        f.mouse_down(px(150.), 1, false);
        assert_eq!(f.cursor, 25);
        // Deleting shrinks the scroll instead of leaving blank space.
        press(&mut f, "ctrl-a backspace");
        typed(&mut f, "abc");
        draw(&f, 101.);
        assert_eq!(f.view.borrow().scroll, 0.);
    }
}
