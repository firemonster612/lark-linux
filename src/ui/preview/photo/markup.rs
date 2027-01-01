//! Markup commands: selection, tool settings, arranging, history, typing,
//! keys and saving.

use std::sync::Arc;

use gpui::{ClipboardItem, Context, KeyDownEvent};

use crate::ui::text_field::{FieldKey, TextField};

use super::edit::Order;
use super::marks::{Mark, Pt, Shape, Tool, COLORS, LENS_ZOOM_RANGE};
use super::{
    decode_in_turn, edit, export, marks, Notice, Photo, Typing, DUPLICATE_PX, MAX_TEXT_CHARS,
};

impl Photo {
    /// Selects mark `i` and shows its color and size in the toolbar.
    pub(super) fn select(&mut self, i: Option<usize>) {
        self.selected = i;
        let (Some(m), Some((w, h))) =
            (i.and_then(|i| self.history.marks.get(i)), self.image_size())
        else {
            return;
        };
        if let Some(c) = COLORS.iter().position(|(_, c)| *c == m.color) {
            self.color = c;
        }
        let size = |level| match m.shape {
            Shape::Text { size, .. } => (marks::text_size(level, w, h) - size).abs(),
            Shape::Step { radius, .. } => (marks::step_radius(level, w, h) - radius).abs(),
            _ => (marks::stroke_width(level, w, h) - m.width).abs(),
        };
        self.width = (0..marks::WIDTHS.len())
            .min_by(|&a, &b| size(a).total_cmp(&size(b)))
            .unwrap_or(1);
        if let Shape::Lens { zoom, .. } = m.shape {
            self.lens_zoom = zoom;
        }
    }

    /// Changes the selected mark as one undo step. While its text is being
    /// typed, the change joins the typing step instead.
    fn change_selected(&mut self, nudge: bool, f: impl FnOnce(&mut Mark)) -> bool {
        let Some(i) = self.selected else {
            return false;
        };
        let before = self.history.marks.clone();
        f(&mut self.history.marks[i]);
        if self.typing.as_ref().is_none_or(|t| t.index != i) {
            self.history.commit(before, nudge.then_some(i));
        }
        true
    }

    pub(in crate::ui) fn start_markup(&mut self, cx: &mut Context<Self>) {
        self.set_tool(Tool::Marker);
        cx.notify();
    }

    pub(super) fn set_tool(&mut self, tool: Tool) {
        self.finish_typing();
        self.tool = tool;
        self.unfolded = None;
    }

    pub(super) fn set_color(&mut self, c: usize) {
        self.color = c;
        self.unfolded = None;
        self.change_selected(false, |m| m.color = COLORS[c].1);
    }

    pub(super) fn set_width(&mut self, level: usize) {
        self.width = level;
        self.unfolded = None;
        let Some((w, h)) = self.image_size() else {
            return;
        };
        self.change_selected(false, |m| match &mut m.shape {
            Shape::Text { size, .. } => *size = marks::text_size(level, w, h),
            Shape::Step { radius, .. } => *radius = marks::step_radius(level, w, h),
            _ => m.width = marks::stroke_width(level, w, h),
        });
    }

    pub(super) fn lens_zoom(&self) -> f32 {
        match self.selected.and_then(|i| self.history.marks.get(i)) {
            Some(Mark {
                shape: Shape::Lens { zoom, .. },
                ..
            }) => *zoom,
            _ => self.lens_zoom,
        }
    }

    pub(super) fn step_lens_zoom(&mut self, factor: f32) {
        self.set_lens_zoom(self.lens_zoom() * factor);
    }

    pub(super) fn set_lens_zoom(&mut self, zoom: f32) {
        let zoom = zoom.clamp(LENS_ZOOM_RANGE.0, LENS_ZOOM_RANGE.1);
        self.lens_zoom = zoom;
        self.change_selected(false, |m| {
            if let Shape::Lens { zoom: z, .. } = &mut m.shape {
                *z = zoom;
            }
        });
    }

    /// Moves the selected mark by screen pixels. Returns whether one was
    /// selected.
    pub(super) fn nudge(&mut self, dx: f32, dy: f32) -> bool {
        let Some(zoom) = self.current_view().map(|v| v.zoom) else {
            return false;
        };
        let d = Pt::new(dx / zoom, dy / zoom);
        self.change_selected(true, |m| *m = edit::translate(m, d))
    }

    pub(super) fn delete_selected(&mut self) -> bool {
        self.finish_typing();
        let Some(i) = self.selected.take() else {
            return false;
        };
        let before = self.history.marks.clone();
        self.history.marks.remove(i);
        self.history.commit(before, None);
        self.hover = None;
        true
    }

    pub(super) fn duplicate_selected(&mut self) -> bool {
        self.finish_typing();
        let (Some(i), Some(zoom)) = (self.selected, self.current_view().map(|v| v.zoom)) else {
            return false;
        };
        let before = self.history.marks.clone();
        let offset = Pt::new(DUPLICATE_PX / zoom, DUPLICATE_PX / zoom);
        let mut copy = edit::translate(&self.history.marks[i], offset);
        if let Shape::Step { n, .. } = &mut copy.shape {
            *n = self.next_step();
        }
        self.history.marks.push(copy);
        self.history.commit(before, None);
        self.selected = Some(self.history.marks.len() - 1);
        true
    }

    pub(super) fn arrange_selected(&mut self, order: Order) -> bool {
        self.finish_typing();
        let Some(i) = self.selected else {
            return false;
        };
        let before = self.history.marks.clone();
        self.selected = Some(edit::arrange(&mut self.history.marks, i, order));
        self.history.commit(before, None);
        true
    }

    /// Undo or redo. Returns false before anything was drawn, so the key
    /// can reach the file browser's undo.
    pub(super) fn step_history(&mut self, back: bool) -> bool {
        self.finish_typing();
        if !self.history.can_undo() && !self.history.can_redo() {
            return false;
        }
        let count = self.history.marks.len();
        if back {
            self.history.undo();
        } else {
            self.history.redo();
        }
        // The same index may now be another mark, unless the count held.
        if self.history.marks.len() != count {
            self.selected = None;
        }
        self.hover = None;
        true
    }

    pub(super) fn start_typing(&mut self, index: usize) {
        self.finish_typing();
        let Some(Shape::Text { text, .. }) = self.history.marks.get(index).map(|m| &m.shape) else {
            return;
        };
        self.typing = Some(Typing {
            index,
            field: TextField::at_end(text.clone()),
            before: self.history.marks.clone(),
        });
        self.selected = Some(index);
    }

    /// Ends typing as one undo step. A label left blank is removed.
    pub(super) fn finish_typing(&mut self) {
        let Some(t) = self.typing.take() else {
            return;
        };
        let blank = matches!(
            self.history.marks.get(t.index).map(|m| &m.shape),
            Some(Shape::Text { text, .. }) if text.trim().is_empty()
        );
        if blank {
            self.history.marks.remove(t.index);
            self.selected = None;
            self.hover = None;
        }
        self.history.commit(t.before, None);
    }

    pub(super) fn key_down(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(t) = &mut self.typing else {
            // Plain letters pick tools.
            let k = &e.keystroke;
            let m = k.modifiers;
            if m.control || m.alt || m.platform || m.function {
                return;
            }
            if let Some(&tool) = Tool::ALL.iter().find(|t| k.key.chars().eq([t.shortcut()])) {
                self.set_tool(tool);
                cx.stop_propagation();
                cx.notify();
            }
            return;
        };
        cx.stop_propagation();
        let result = t.field.key(&e.keystroke, || {
            cx.read_from_clipboard().and_then(|c| c.text())
        });
        let typed: String = t
            .field
            .text()
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_TEXT_CHARS)
            .collect();
        if let Some(Shape::Text { text, .. }) =
            self.history.marks.get_mut(t.index).map(|m| &mut m.shape)
        {
            *text = typed;
        }
        match result {
            FieldKey::Submit | FieldKey::Cancel => self.finish_typing(),
            FieldKey::Copied(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            FieldKey::Changed | FieldKey::Ignored => {}
        }
        cx.notify();
    }

    pub(super) fn save(&mut self, cx: &mut Context<Self>) {
        self.finish_typing();
        let Some(p) = self.picture() else {
            return;
        };
        if self.saving || self.history.marks.is_empty() {
            return;
        }
        let version = p.version;
        let (image, marks, source) = (
            p.pixels().cloned(),
            self.history.marks.clone(),
            self.path.clone(),
        );
        self.saving = true;
        self.notice = Some(Notice {
            text: "Saving a full-size copy…".into(),
            error: false,
        });
        cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            let image = match image {
                Some(image) => Ok(image),
                None => {
                    decode_in_turn(&executor, source.clone(), Some(version), |source| {
                        Ok(Arc::new(export::decode(&source)?.into_rgba8()))
                    })
                    .await
                }
            };
            let saved = match image {
                Ok(image) => {
                    executor
                        .spawn(async move {
                            let drawn = export::render(&image, &marks)?;
                            export::save_copy(&source, &drawn).map_err(|e| e.to_string())
                        })
                        .await
                }
                Err(e) => Err(e),
            };
            this.update(cx, |p, cx| {
                p.saving = false;
                p.notice = Some(match saved {
                    Ok(path) => Notice {
                        text: format!(
                            "Saved as {}",
                            path.file_name().unwrap_or_default().to_string_lossy()
                        )
                        .into(),
                        error: false,
                    },
                    Err(e) => Notice {
                        text: format!("Couldn't save: {e}").into(),
                        error: true,
                    },
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}
