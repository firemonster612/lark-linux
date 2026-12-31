//! Selectable, read-only prose. GPUI lays out the text once for both
//! painting and hit testing. All offsets are UTF-8 byte offsets.
use std::{cell::RefCell, ops::Range, rc::Rc};

use gpui::{
    canvas, combine_highlights, div, prelude::*, px, uniform_list, App, ClipboardItem, Context,
    DispatchPhase, ElementId, Entity, FocusHandle, HighlightStyle, Hsla, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, StyledText,
    TextLayout, UnderlineStyle, Window,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::ui::{actions::CopySelection, menu::TextMenu, theme::Theme, SelectAll};

pub(in crate::ui) fn body_text(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    t: &Theme,
) -> BodyText {
    BodyText {
        id: id.into(),
        text: text.into(),
        accent: t.accent,
        selection: super::Mark::Selected.fill(t),
        rows: None,
    }
}

#[derive(Clone, IntoElement)]
pub(in crate::ui) struct BodyText {
    id: ElementId,
    text: SharedString,
    accent: Hsla,
    selection: Option<Hsla>,
    rows: Option<(Pixels, Hsla)>,
}

impl BodyText {
    /// Keep a single selection across a virtual list of fixed-height preview lines.
    pub(in crate::ui) fn scroll_lines(mut self, height: Pixels, ink: Hsla) -> Self {
        self.rows = Some((height, ink));
        self
    }
}

/// A paragraph has one layout. A file preview has one per visible line,
/// each with its starting byte in the complete preview.
#[derive(Clone, Default)]
struct Layout(Rc<RefCell<Vec<(usize, TextLayout)>>>);

impl Layout {
    fn index_for_position(&self, position: Point<Pixels>) -> Result<usize, usize> {
        let lines = self.0.borrow();
        let row = lines
            .iter()
            .find(|(_, line)| position.y < line.bounds().bottom())
            .or_else(|| lines.last());
        let Some((start, line)) = row else {
            return Err(0);
        };
        match line.index_for_position(position) {
            Ok(i) => Ok(start + i),
            Err(i) => Err(start + i),
        }
    }
}

struct State {
    focus: FocusHandle,
    text: SharedString,
    links: Vec<Range<usize>>,
    lines: Vec<Range<usize>>,
    hover: Option<usize>,
    selection: Range<usize>,
    press: Option<Press>,
}

struct Press {
    at: Point<Pixels>,
    anchor: usize,
    link: Option<usize>,
    dragged: bool,
}

impl State {
    fn new(text: SharedString, focus: FocusHandle, scroll: bool) -> Self {
        let mut lines = Vec::new();
        if scroll {
            let mut start = 0;
            for line in text.split('\n') {
                lines.push(start..start + line.len());
                start += line.len() + 1;
            }
        }
        Self {
            focus,
            links: links(&text),
            lines,
            text,
            hover: None,
            selection: 0..0,
            press: None,
        }
    }

    fn link_at(&self, index: usize) -> Option<usize> {
        self.links.iter().position(|link| link.contains(&index))
    }

    fn press(
        &mut self,
        event: &MouseDownEvent,
        layout: &Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.focus.is_focused(window) {
            self.selection = 0..0;
        }
        window.focus(&self.focus);
        window.prevent_default();
        let hit = layout.index_for_position(event.position);
        let link = hit.ok().and_then(|i| self.link_at(i));
        let index = boundary(&self.text, hit.unwrap_or_else(|i| i));
        if event.button == MouseButton::Right {
            cx.stop_propagation();
            let text = selected(&self.text, self.selection.clone()).unwrap_or(&self.text);
            let menu = TextMenu {
                position: event.position,
                text: text.to_owned().into(),
                link: link.map(|i| address(&self.text[self.links[i].clone()])),
            };
            window.dispatch_action(Box::new(menu), cx);
            return;
        }
        if link.is_some() || event.click_count > 1 {
            cx.stop_propagation();
        }
        self.selection = match event.click_count {
            1 => index..index,
            2 => word(&self.text, index),
            _ => paragraph(&self.text, index),
        };
        self.press = Some(Press {
            at: event.position,
            anchor: index,
            link: link.filter(|_| event.click_count == 1),
            dragged: false,
        });
        cx.notify();
    }

    fn drag(&mut self, position: Point<Pixels>, layout: &Layout, cx: &mut Context<Self>) {
        let Some(press) = &mut self.press else { return };
        if !press.dragged && (position - press.at).magnitude() < 3. {
            return;
        }
        press.dragged = true;
        let hit = layout.index_for_position(position).unwrap_or_else(|i| i);
        let end = boundary(&self.text, hit);
        let range = press.anchor.min(end)..press.anchor.max(end);
        if self.selection != range {
            self.selection = range;
            cx.notify();
        }
    }

    fn release(&mut self, position: Point<Pixels>, layout: &Layout, cx: &mut Context<Self>) {
        self.drag(position, layout, cx);
        let Some(press) = self.press.take() else {
            return;
        };
        if press.dragged {
            cx.stop_propagation();
        } else if let Some(i) = press.link {
            if layout
                .index_for_position(position)
                .is_ok_and(|at| self.links[i].contains(&at))
            {
                cx.open_url(&address(&self.text[self.links[i].clone()]));
                cx.stop_propagation();
            }
        }
    }
}

impl BodyText {
    fn styled(&self, s: &State, range: Range<usize>, window: &Window) -> StyledText {
        let local = |r: &Range<usize>| {
            r.start.max(range.start) - range.start..r.end.min(range.end).saturating_sub(range.start)
        };
        let first = s.links.partition_point(|r| r.end <= range.start);
        let links = s
            .links
            .iter()
            .enumerate()
            .skip(first)
            .take_while(|(_, r)| r.start < range.end)
            .map(|(i, link)| {
                (
                    local(link),
                    HighlightStyle {
                        color: Some(self.accent),
                        underline: (s.hover == Some(i)).then(|| UnderlineStyle {
                            thickness: px(1.),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                )
            });
        let selection = s.focus.is_focused(window).then(|| {
            (
                local(&s.selection),
                HighlightStyle {
                    background_color: self.selection,
                    ..Default::default()
                },
            )
        });
        let text = if self.rows.is_none() {
            s.text.clone()
        } else {
            SharedString::new(&s.text[range.clone()])
        };
        StyledText::new(text).with_highlights(combine_highlights(links, selection))
    }

    fn content(
        &self,
        state: Entity<State>,
        layout: Layout,
        window: &Window,
        cx: &App,
    ) -> gpui::AnyElement {
        let s = state.read(cx);
        let Some((height, ink)) = self.rows else {
            let text = self.styled(s, 0..s.text.len(), window);
            layout.0.borrow_mut().push((0, text.layout().clone()));
            return text.into_any_element();
        };
        let style = self.clone();
        let list = uniform_list("text-lines", s.lines.len(), move |range, window, cx| {
            let s = state.read(cx);
            let mut visible = layout.0.borrow_mut();
            visible.clear();
            range
                .map(|i| {
                    let bytes = s.lines[i].clone();
                    let text = style.styled(s, bytes.clone(), window);
                    visible.push((bytes.start, text.layout().clone()));
                    div()
                        .h(height)
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(text)
                })
                .collect()
        })
        .size_full();
        crate::ui::scroll::list(list, None, ink).into_any_element()
    }
}

impl RenderOnce for BodyText {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let init = |focus| State::new(self.text.clone(), focus, self.rows.is_some());
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| init(cx.focus_handle()));
        if state.read(cx).text != self.text {
            state.update(cx, |s, _| *s = init(s.focus.clone()));
        }
        let layout = Layout::default();
        let content = self.content(state.clone(), layout.clone(), window, cx);
        let s = state.read(cx);
        let down = layout.clone();
        let mut view = div()
            .id(self.id)
            .min_w_0()
            .when(self.rows.is_some(), |d| d.size_full())
            .key_context("BodyText")
            .track_focus(&s.focus)
            .cursor_text()
            .when(s.hover.is_some(), |d| d.cursor_pointer())
            .child(content);

        let handlers = state.clone();
        view = view.on_any_mouse_down(move |event, window, cx| {
            if matches!(event.button, MouseButton::Left | MouseButton::Right) {
                handlers.update(cx, |s, cx| s.press(event, &down, window, cx));
            }
        });
        if !s.links.is_empty() {
            let hovered = state.clone();
            let left = state.clone();
            let hit = layout.clone();
            view = view
                .on_mouse_move(move |event, _, cx| {
                    hovered.update(cx, |s, cx| {
                        let link = hit
                            .index_for_position(event.position)
                            .ok()
                            .and_then(|i| s.link_at(i));
                        if link != s.hover {
                            s.hover = link;
                            cx.notify();
                        }
                    });
                })
                .on_hover(move |inside, _, cx| {
                    if !inside {
                        left.update(cx, |s, cx| {
                            if s.hover.take().is_some() {
                                cx.notify();
                            }
                        });
                    }
                });
        }
        let copy = state.clone();
        let all = state.clone();
        view.on_action(move |_: &CopySelection, _, cx| {
            let s = copy.read(cx);
            if let Some(text) = selected(&s.text, s.selection.clone()) {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
            }
        })
        .on_action(move |_: &SelectAll, _, cx| {
            all.update(cx, |s, cx| {
                s.selection = 0..s.text.len();
                cx.notify();
            });
        })
        .on_key_down(|e, _, cx| {
            // A dialog's field must not edit its previous value while prose owns focus.
            if !matches!(e.keystroke.key.as_str(), "escape" | "tab" | "enter") {
                cx.stop_propagation();
            }
        })
        // Keep tracking the pointer even if it leaves the paragraph during a drag.
        .child(
            canvas(
                |_, _, _| (),
                move |_, _, window, _| {
                    let moving = state.clone();
                    let hit = layout.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture && moving.read(cx).press.is_some() {
                            moving.update(cx, |s, cx| {
                                if event.pressed_button == Some(MouseButton::Left) {
                                    s.drag(event.position, &hit, cx);
                                } else {
                                    s.press = None;
                                }
                            });
                        }
                    });
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Bubble
                            && event.button == MouseButton::Left
                            && state.read(cx).press.is_some()
                        {
                            state.update(cx, |s, cx| s.release(event.position, &layout, cx));
                        }
                    });
                },
            )
            .absolute(),
        )
    }
}

// An ellipsis can put GPUI's last hit beyond the original character.
fn boundary(text: &str, at: usize) -> usize {
    text.floor_char_boundary(at.min(text.len()))
}

fn selected(text: &str, range: Range<usize>) -> Option<&str> {
    text.get(range).filter(|s| !s.is_empty())
}

fn word(text: &str, at: usize) -> Range<usize> {
    text.split_word_bound_indices()
        .find(|(i, part)| at < i + part.len())
        .map_or(at..at, |(i, part)| i..i + part.len())
}

fn paragraph(text: &str, at: usize) -> Range<usize> {
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let end = text[at..].find('\n').map_or(text.len(), |i| i + at);
    start..end
}

fn address(text: &str) -> String {
    text.split_whitespace().collect()
}

fn links(text: &str) -> Vec<Range<usize>> {
    let mut links = Vec::new();
    let mut offset = 0;
    while let Some(i) = text[offset..].find("http") {
        let start = offset + i;
        let rest = &text[start..];
        offset = start + 4;
        if !(rest.starts_with("https://") || rest.starts_with("http://")) {
            continue;
        }
        let mut end = start;
        loop {
            let tail = &text[end..];
            end += tail
                .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\''))
                .unwrap_or(tail.len());
            // A hard line break at a URL separator can be rclone wrapping
            // a long address. Don't swallow a following line of prose.
            let Some(next) = text[end..]
                .strip_prefix("\r\n")
                .or_else(|| text[end..].strip_prefix('\n'))
            else {
                break;
            };
            let next = next.trim_start_matches([' ', '\t']);
            let part = next.split_whitespace().next().unwrap_or_default();
            if part.is_empty()
                || next.starts_with(['\r', '\n'])
                || next.starts_with("http")
                || !(next.starts_with(['/', '#', '?', '&'])
                    || text[start..end].ends_with(['-', '#', '?', '&', '='])
                    || (text[start..end].ends_with('/') && part.contains(['/', '#', '?', '-'])))
            {
                break;
            }
            end = text.len() - next.len();
        }
        offset = end;
        let url = text[start..end].trim_end_matches(['.', ',', ')', ':', '!', ';', ']', '}']);
        if url::Url::parse(&address(url)).is_ok_and(|u| u.has_host()) {
            links.push(start..start + url.len());
        }
    }
    links
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_exclude_sentence_punctuation_and_other_schemes() {
        let text = "See (https://a.org/x). http://b.test, https://c.test: ftp://d.test or https://";
        let found: Vec<_> = links(text).into_iter().map(|r| &text[r]).collect();
        assert_eq!(
            found,
            ["https://a.org/x", "http://b.test", "https://c.test"]
        );
    }

    #[test]
    fn hard_wrapped_help_link_keeps_one_target() {
        let text = "See https://rclone.org/drive/\n  #making-your-own-client-\r\nid.\nNext step.";
        let found = links(text);
        assert_eq!(found.len(), 1);
        assert_eq!(
            address(&text[found[0].clone()]),
            "https://rclone.org/drive/#making-your-own-client-id"
        );
    }

    #[test]
    fn a_new_sentence_after_a_trailing_slash_stays_plain() {
        let text = "https://rclone.org/drive/\nSecond line";
        assert_eq!(&text[links(text)[0].clone()], "https://rclone.org/drive/");
    }

    #[test]
    fn word_and_paragraph_use_utf8_offsets_and_hard_breaks() {
        let text = "one\nHéllo, 世界!\nthree";
        assert_eq!(&text[word(text, 5)], "Héllo");
        assert_eq!(&text[paragraph(text, 12)], "Héllo, 世界!");
        assert_eq!(&text[paragraph(text, text.len())], "three");
    }

    #[test]
    fn copied_text_preserves_line_breaks_and_never_splits_a_character() {
        let text = "xé\n東京";
        assert_eq!(selected(text, 1..7), Some("é\n東"));
        assert_eq!(selected(text, 2..7), None);
        assert_eq!(selected(text, 1..1), None);
    }
}
