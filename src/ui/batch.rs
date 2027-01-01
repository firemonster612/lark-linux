//! The batch rename dialog: renames several selected items at once by find
//! and replace or by numbering, previewing every new name as you type. A
//! batch with any blocked name can't start. Renames run on a worker through
//! `ops::rename`, so nothing is ever replaced; items that fail stay in the
//! dialog for another try.

mod plan;

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    div, prelude::*, px, uniform_list, AnyElement, Context, ScrollStrategy,
    UniformListScrollHandle, Window,
};

use super::browser::Browser;
use super::editing::stem_len;
use super::text_field::TextField;
use super::theme::Theme;
use super::widgets::controls as ui;
use super::widgets::dialog::{self, text_box, Dialog, Modal, Sheet, TextBox};
use super::widgets::{body_text, line_icon};
use plan::{Failed, Item, Move, Outcome, Row, Rule};

/// A preview row's height, and its height while any name is blocked and the
/// reason takes a second line.
const ROW_H: f32 = 29.;
const BLOCKED_ROW_H: f32 = 48.;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Replace,
    Number,
}

pub(super) struct BatchRename {
    items: Vec<Item>,
    mode: Mode,
    find: TextField,
    with: TextField,
    template: TextField,
    start: TextField,
    preview: Result<Preview, String>,
    /// The blocked name the list last went to.
    shown_problem: Option<usize>,
    list: UniformListScrollHandle,
    pub(super) modal: Modal,
    /// Names on disk in each item's folder, once read.
    taken: Option<HashMap<PathBuf, HashSet<OsString>>>,
    /// Identifies this dialog's pending read of `taken`.
    reading: Rc<()>,
    /// Identifies this dialog's renames while they run, so a run started by
    /// an earlier dialog never finishes this one.
    running: Option<Rc<()>>,
    /// Why the last run left items behind.
    error: Option<String>,
}

/// Every item's new name, kept between frames. `BatchRename::refresh` makes
/// it again when the items, the rule or the names on disk change.
#[derive(Default)]
struct Preview {
    rows: Vec<Row>,
    changing: usize,
    blocked: usize,
}

impl Preview {
    /// The first blocked name after row `after`, going round at the end.
    fn problem_after(&self, after: Option<usize>) -> Option<usize> {
        let blocked = |range: Range<usize>| {
            range
                .into_iter()
                .find(|&ix| self.rows[ix].problem.is_some())
        };
        let from = after.map_or(0, |ix| ix + 1).min(self.rows.len());
        blocked(from..self.rows.len()).or_else(|| blocked(0..from))
    }
}

impl Dialog for BatchRename {
    const NAME: &'static str = "BatchRename";
    const WIDTH: f32 = dialog::WIDE;

    fn modal(b: &mut Browser) -> Option<&mut Modal> {
        b.batch.as_mut().map(|b| &mut b.modal)
    }

    fn text(b: &mut Browser, ix: usize) -> Option<&mut TextField> {
        let batch = b.batch.as_mut()?;
        Some(match (batch.mode, ix) {
            (Mode::Replace, 0) => &mut batch.find,
            (Mode::Replace, _) => &mut batch.with,
            (Mode::Number, 0) => &mut batch.template,
            (Mode::Number, _) => &mut batch.start,
        })
    }

    fn edited(b: &mut Browser, _: usize, _: &mut Context<Browser>) {
        if let Some(batch) = &mut b.batch {
            batch.refresh();
        }
    }

    fn submit(b: &mut Browser, _: &mut Window, cx: &mut Context<Browser>) {
        b.apply_batch(cx);
    }

    fn close(b: &mut Browser, _: &mut Window, cx: &mut Context<Browser>) {
        b.close_batch(cx);
    }
}

impl BatchRename {
    /// Works out every item's new name, or why the rule itself can't be used,
    /// and brings the first blocked name into view.
    fn refresh(&mut self) {
        self.work_out();
        self.shown_problem = None;
        self.show_next_problem();
    }

    /// Scrolls the list to the next blocked name.
    fn show_next_problem(&mut self) {
        let Ok(preview) = &self.preview else {
            return;
        };
        self.shown_problem = preview.problem_after(self.shown_problem);
        if let Some(ix) = self.shown_problem {
            self.list.scroll_to_item(ix, ScrollStrategy::Center);
        }
    }

    fn work_out(&mut self) {
        self.preview = self.rows().map(|rows| Preview {
            changing: self
                .items
                .iter()
                .zip(&rows)
                .filter(|(item, row)| row.changes(item))
                .count(),
            blocked: rows.iter().filter(|row| row.problem.is_some()).count(),
            rows,
        });
    }

    /// Why Rename is unavailable, or `None` when it can run.
    fn obstacle(&self) -> Option<String> {
        if self.running.is_some() {
            return Some("Renaming…".into());
        }
        if self.taken.is_none() {
            return Some("Checking names…".into());
        }
        match &self.preview {
            Err(why) => Some(why.clone()),
            Ok(Preview { blocked, rows, .. }) if *blocked > 0 => {
                let row = self.shown_problem.and_then(|ix| rows.get(ix));
                let why = row.and_then(|row| row.problem.as_ref().map(|why| (&row.to, why)));
                let first = why.map(|(to, why)| format!("\"{to}\": {why}"));
                Some(match (first, blocked) {
                    (Some(first), 1) => first,
                    (Some(first), n) => format!("{first}. {n} names can't be used."),
                    (None, n) => format!("{n} names can't be used"),
                })
            }
            Ok(Preview { changing: 0, .. }) => Some("No names change".into()),
            Ok(_) => None,
        }
    }

    fn rows(&self) -> Result<Vec<Row>, String> {
        let rule = match self.mode {
            Mode::Replace => Rule::Replace {
                find: self.find.text(),
                with: self.with.text(),
            },
            Mode::Number => Rule::Number {
                template: self.template.text(),
                start: self
                    .start
                    .text()
                    .trim()
                    .parse()
                    .map_err(|_| "Start at needs a whole number".to_string())?,
            },
        };
        let empty = HashMap::new();
        Ok(plan::preview(
            &self.items,
            &rule,
            self.taken.as_ref().unwrap_or(&empty),
        ))
    }

    /// The renames to run, or `None` while Rename is unavailable.
    fn moves(&self) -> Option<Vec<Move>> {
        let preview = self.preview.as_ref().ok()?;
        if self.obstacle().is_some() {
            return None;
        }
        let moves = self
            .items
            .iter()
            .zip(&preview.rows)
            .filter(|(item, row)| row.changes(item))
            .map(|(item, row)| Move {
                path: item.path.clone(),
                identity: item.identity,
                name: row.to.clone(),
            });
        Some(moves.collect())
    }
}

impl Browser {
    /// Renames the selection: inline for one item, in the batch dialog for
    /// several.
    pub(super) fn begin_batch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(batch) = self.batch.as_ref().filter(|b| b.modal.is_open()) {
            return window.focus(&batch.modal.focus);
        }
        let entries = self.pane.selected_entries();
        if entries.len() < 2 {
            return self.begin_rename(cx);
        }
        if self.in_trash() {
            let text = "Items in the Trash can't be renamed. Put them back first.";
            return self.show_notice(text.into(), true, cx);
        }
        let items: Vec<Item> = entries
            .into_iter()
            .enumerate()
            .map(|(index, e)| Item {
                path: e.path.clone(),
                is_dir: e.is_dir,
                index,
                identity: None,
            })
            .collect();
        let mut stem = items[0].name();
        stem.truncate(stem_len(&stem, items[0].is_dir));
        let fallback = self.files_focus.clone();
        let previous = self.batch.as_mut().map(|b| &mut b.modal);
        let mut modal = Modal::open(previous, &fallback, window, cx);
        modal.focus_first();
        self.preview.open = false;
        self.menu = None;
        self.edit = None;
        self.batch = Some(BatchRename {
            items,
            mode: Mode::Replace,
            find: TextField::default(),
            with: TextField::default(),
            template: TextField::at_end(format!("{stem} #")),
            start: TextField::at_end("1".into()),
            preview: Ok(Preview::default()),
            shown_problem: None,
            list: UniformListScrollHandle::new(),
            modal,
            taken: None,
            reading: Rc::new(()),
            running: None,
            error: None,
        });
        self.read_batch_names(true, cx);
        cx.notify();
    }

    /// Reads the names in the items' folders on a worker, and with
    /// `identify` what each item is, so renames skip anything that later
    /// takes an item's place. Only the first read identifies: a retry must
    /// not adopt a replacement.
    fn read_batch_names(&mut self, identify: bool, cx: &mut Context<Self>) {
        let Some(batch) = self.batch.as_mut() else {
            return;
        };
        let dirs: HashSet<PathBuf> = batch
            .items
            .iter()
            .filter_map(|i| i.path.parent().map(PathBuf::from))
            .collect();
        let paths: Vec<PathBuf> = match identify {
            true => batch.items.iter().map(|i| i.path.clone()).collect(),
            false => Vec::new(),
        };
        batch.taken = None;
        batch.refresh();
        batch.reading = Rc::new(());
        let reading = batch.reading.clone();
        self.run(
            move || {
                let identities: Vec<_> = paths.iter().map(|p| plan::identify(p)).collect();
                (plan::read_taken(dirs), identities)
            },
            move |this, (taken, identities), cx| {
                if let Some(batch) = this
                    .batch
                    .as_mut()
                    .filter(|b| Rc::ptr_eq(&b.reading, &reading))
                {
                    for (item, identity) in batch.items.iter_mut().zip(identities) {
                        item.identity = identity;
                    }
                    batch.taken = Some(taken);
                    batch.refresh();
                    cx.notify();
                }
            },
            cx,
        );
    }

    fn close_batch(&mut self, cx: &mut Context<Self>) {
        if let Some(batch) = &mut self.batch {
            batch.modal.close();
            cx.notify();
        }
    }

    fn set_batch_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if let Some(batch) = self.batch.as_mut() {
            batch.mode = mode;
            batch.refresh();
            cx.notify();
        }
    }

    fn apply_batch(&mut self, cx: &mut Context<Self>) {
        let Some(batch) = self.batch.as_mut() else {
            return;
        };
        let Some(moves) = batch.moves() else {
            return;
        };
        let run = Rc::new(());
        batch.running = Some(run.clone());
        batch.error = None;
        cx.notify();
        let order = self.history_order();
        self.run(
            move || {
                let prior: HashMap<_, _> = moves
                    .iter()
                    .map(|m| {
                        (
                            m.path.clone(),
                            lark::ops::Placed::new(m.path.clone(), m.path.clone()),
                        )
                    })
                    .collect();
                let outcome = plan::apply(moves);
                let placed: Vec<_> = outcome
                    .done
                    .iter()
                    .map(|(from, to)| prior[from].moved_to(to.clone()))
                    .collect();
                (outcome, placed)
            },
            move |this, (outcome, placed), cx| {
                if !placed.is_empty() {
                    this.record_history(order, vec![lark::ops::Change::Renames(placed)]);
                }
                this.batch_done(outcome, &run, cx);
            },
            cx,
        );
    }

    /// Keeps tags, favorites and folder views with the renamed paths and
    /// selects them. Failed items stay in the dialog that started `run`, if
    /// it is still open, with their numbers; otherwise a notice says why.
    fn batch_done(&mut self, outcome: Outcome, run: &Rc<()>, cx: &mut Context<Self>) {
        let Outcome { done, failed } = outcome;
        // Items stranded at a hidden name keep their settings there too.
        let stranded = failed
            .iter()
            .filter(|f| f.at != f.origin)
            .map(|f| (f.origin.clone(), f.at.clone()));
        let moved: Vec<_> = done.iter().cloned().chain(stranded).collect();
        self.settings_moved(&moved, cx);
        let dirs: Vec<PathBuf> = done
            .iter()
            .map(|(_, to)| to)
            .chain(failed.iter().map(|f| &f.at))
            .filter_map(|path| path.parent().map(PathBuf::from))
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let pick = done.iter().map(|(_, to)| to.clone()).collect();
        self.refresh_after(&dirs, pick, cx);
        let Some(batch) = self
            .batch
            .as_mut()
            .filter(|b| b.running.as_ref().is_some_and(|r| Rc::ptr_eq(r, run)))
        else {
            if !failed.is_empty() {
                self.show_notice(failure_text(&failed), true, cx);
            }
            return;
        };
        batch.running = None;
        if failed.is_empty() {
            batch.modal.close();
            cx.notify();
            return;
        }
        let index: HashMap<&PathBuf, &Item> = batch.items.iter().map(|i| (&i.path, i)).collect();
        let items = failed
            .iter()
            .filter_map(|f| {
                let item = index.get(&f.origin)?;
                Some(Item {
                    path: f.at.clone(),
                    is_dir: item.is_dir,
                    index: item.index,
                    identity: item.identity,
                })
            })
            .collect();
        batch.items = items;
        batch.error = Some(failure_text(&failed));
        self.read_batch_names(false, cx);
        cx.notify();
    }

    pub(super) fn render_batch(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Some(p) = self.batch.as_mut()?.modal.tick(window, cx) else {
            self.batch = None;
            return None;
        };
        let batch = self.batch.as_ref()?;
        let t = &self.theme;
        let list_h = (f32::from(window.viewport_size().height) - 420.).clamp(96., 320.);

        let (count, changing, blocked) = match &batch.preview {
            Ok(preview) => (preview.rows.len(), preview.changing, preview.blocked),
            Err(_) => (0, 0, 0),
        };
        let row_h = if blocked > 0 { BLOCKED_ROW_H } else { ROW_H };
        let obstacle = batch.obstacle();
        let failed = batch.error.is_some() || blocked > 0 || batch.preview.is_err();
        let status = match (batch.error.clone().or(obstacle.clone()), changing) {
            (Some(why), _) => why,
            (None, 1) => "1 name changes".into(),
            (None, n) => format!("{n} names change"),
        };

        let modes = ui::segments(
            "batch-mode",
            [
                (Mode::Replace, "Find and replace"),
                (Mode::Number, "Numbered"),
            ],
            batch.mode,
            cx.listener(|this, mode: &Mode, _, cx| this.set_batch_mode(*mode, cx)),
            t,
        );
        let mut field = |ix, label, field, placeholder, invalid| {
            let look = TextBox {
                placeholder,
                invalid,
                ..TextBox::default()
            };
            let input = text_box::<BatchRename>(ix, field, look, &batch.modal, window, cx, t);
            ui::row(label, input, t)
        };
        let fields = match batch.mode {
            Mode::Replace => [
                field(0, "Find", &batch.find, "Text to replace", false),
                field(1, "Replace with", &batch.with, "Nothing", false),
            ],
            Mode::Number => [
                field(0, "Name", &batch.template, "Photo ###", false),
                field(1, "Start at", &batch.start, "1", batch.preview.is_err()),
            ],
        };
        let hint = (batch.mode == Mode::Number).then(|| {
            ui::under(ui::note(
                "# marks the number. ### pads it to three digits. Files keep their extension.",
                t,
            ))
        });

        let list = uniform_list(
            "batch-preview",
            count,
            cx.processor(move |this, range: Range<usize>, _, _| {
                let t = &this.theme;
                range
                    .filter_map(|ix| {
                        let batch = this.batch.as_ref()?;
                        let row = batch.preview.as_ref().ok()?.rows.get(ix)?;
                        Some(preview_row(ix, batch.items.get(ix)?, row, t).h(px(row_h)))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .size_full()
        .py(px(6.));
        let list = ui::well(list_h, t).child(super::scroll::list(list, Some(&batch.list), t.fg));

        let next = (blocked > 1).then(|| {
            ui::button("batch-next", "Next problem", false, true, t).on_click(cx.listener(
                |this, _, _, cx| {
                    if let Some(batch) = &mut this.batch {
                        batch.show_next_problem();
                        cx.notify();
                    }
                },
            ))
        });
        let cancel = ui::button("batch-cancel", "Cancel", false, true, t)
            .on_click(cx.listener(|this, _, _, cx| this.close_batch(cx)));
        let ready = obstacle.is_none();
        let apply = ui::button("batch-apply", "Rename", true, ready, t)
            .why(obstacle.unwrap_or_default(), t)
            .when(ready, |d| {
                d.on_click(cx.listener(|this, _, _, cx| this.apply_batch(cx)))
            });
        let title = dialog::title(format!("Rename {} items", batch.items.len()), t);
        let sheet = Sheet::new(title)
            .row(ui::row("Rename by", div().flex().child(modes), t))
            .rows(fields)
            .rows(hint)
            .row(list)
            .status(status, failed, t)
            .buttons(next)
            .buttons([cancel, apply]);
        Some(sheet.show::<BatchRename>(&batch.modal, p, window, cx, t))
    }
}

/// Why a run left `failed` behind. `failed` is not empty.
fn failure_text(failed: &[Failed]) -> String {
    let first = &failed[0].error;
    match failed.len() {
        1 => format!("1 item wasn't renamed: {first}"),
        n => format!("{n} items weren't renamed. First: {first}"),
    }
}

/// An item's old and new name, the new one in pencil when unchanged and in
/// the error color with the reason when blocked.
fn preview_row(ix: usize, item: &Item, row: &Row, t: &Theme) -> gpui::Div {
    let one_line = || {
        div()
            .min_w_0()
            .text_ellipsis()
            .whitespace_nowrap()
            .overflow_hidden()
    };
    let changes = row.changes(item);
    // A block, not a flex column: a column measures the name at
    // no width and cuts it to an ellipsis.
    let to = div()
        .flex_1()
        .min_w_0()
        .child(
            one_line()
                .text_color(match (&row.problem, changes) {
                    (Some(_), _) => t.error,
                    (None, true) => t.fg,
                    (None, false) => t.fg2,
                })
                .child(body_text(("new-name", ix), row.to.clone(), t)),
        )
        .children(row.problem.clone().map(|problem| {
            div()
                .text_size(px(12.))
                .text_color(t.error)
                .child(one_line().child(body_text(("problem", ix), problem, t)))
        }));
    div()
        .flex()
        .w_full()
        .items_start()
        .gap(px(8.))
        .px(px(12.))
        .py(px(4.))
        .text_size(px(13.))
        .child(one_line().flex_1().text_color(t.fg2).child(body_text(
            ("old-name", ix),
            item.name(),
            t,
        )))
        .child(line_icon("forward", 14., t.fg2).mt(px(2.)))
        .child(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_blocked_name_is_reached_in_turn() {
        let row = |problem: bool| Row {
            to: "a".into(),
            problem: problem.then(|| "Another item gets this name".into()),
        };
        let mut rows: Vec<Row> = (0..10_000).map(|_| row(false)).collect();
        rows[4_000] = row(true);
        rows[9_999] = row(true);
        let preview = Preview {
            rows,
            ..Preview::default()
        };
        assert_eq!(preview.problem_after(None), Some(4_000));
        assert_eq!(preview.problem_after(Some(4_000)), Some(9_999));
        assert_eq!(preview.problem_after(Some(9_999)), Some(4_000));
        assert_eq!(Preview::default().problem_after(None), None);
    }
}
