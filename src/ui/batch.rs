//! The batch rename dialog: renames several selected items at once by find
//! and replace or by numbering, previewing every new name as you type. A
//! batch with any blocked name can't start. Renames run on a worker through
//! `ops::rename`, so nothing is ever replaced; items that fail stay in the
//! dialog for another try.

mod plan;

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    div, prelude::*, px, AnyElement, ClipboardItem, Context, KeyDownEvent, MouseButton,
    MouseDownEvent, SharedString, Window,
};

use super::browser::Browser;
use super::text_field::{FieldKey, TextField};
use super::theme::Theme;
use super::widgets::controls as ui;
use super::widgets::dialog::{self, Modal};
use super::widgets::{body_text, line_icon};
use plan::{Failed, Item, Move, Outcome, Row, Rule};

const SHEET_W: f32 = 560.;
/// Preview rows drawn at most; the rest are counted below the list.
const MAX_ROWS: usize = 500;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Replace,
    Number,
}

#[derive(Clone, Copy, PartialEq)]
enum Field {
    Find,
    With,
    Template,
    Start,
}

impl Field {
    fn of(mode: Mode) -> [Field; 2] {
        match mode {
            Mode::Replace => [Field::Find, Field::With],
            Mode::Number => [Field::Template, Field::Start],
        }
    }

    /// Finds this field in the browser, for `TextField::render`.
    fn getter(self) -> fn(&mut Browser) -> Option<&mut TextField> {
        match self {
            Field::Find => |b| b.batch.as_mut().map(|x| &mut x.find),
            Field::With => |b| b.batch.as_mut().map(|x| &mut x.with),
            Field::Template => |b| b.batch.as_mut().map(|x| &mut x.template),
            Field::Start => |b| b.batch.as_mut().map(|x| &mut x.start),
        }
    }
}

pub(super) struct BatchRename {
    items: Vec<Item>,
    mode: Mode,
    find: TextField,
    with: TextField,
    template: TextField,
    start: TextField,
    active: Field,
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

impl BatchRename {
    fn field(&mut self, f: Field) -> &mut TextField {
        match f {
            Field::Find => &mut self.find,
            Field::With => &mut self.with,
            Field::Template => &mut self.template,
            Field::Start => &mut self.start,
        }
    }

    /// Every item's new name, or why the rule itself can't be used.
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

    /// The renames to run, or why Rename is unavailable.
    fn moves(&self) -> Result<Vec<Move>, String> {
        if self.running.is_some() {
            return Err("Renaming…".into());
        }
        if self.taken.is_none() {
            return Err("Checking names…".into());
        }
        let rows = self.rows()?;
        let blocked = rows.iter().filter(|r| r.problem.is_some()).count();
        if blocked > 0 {
            return Err(match blocked {
                1 => "1 name can't be used".into(),
                n => format!("{n} names can't be used"),
            });
        }
        let moves: Vec<_> = self
            .items
            .iter()
            .zip(rows)
            .filter(|(item, row)| row.changes(item))
            .map(|(item, row)| Move {
                path: item.path.clone(),
                identity: item.identity,
                name: row.to,
            })
            .collect();
        if moves.is_empty() {
            return Err("No names change".into());
        }
        Ok(moves)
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
        let stem = items[0].name();
        let stem = match stem.rfind('.') {
            Some(dot) if dot > 0 && !items[0].is_dir => stem[..dot].to_string(),
            _ => stem,
        };
        let fallback = self.files_focus.clone();
        let previous = self.batch.as_mut().map(|b| &mut b.modal);
        let modal = Modal::open(previous, &fallback, window, cx);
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
            active: Field::Find,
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

    fn set_batch_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(batch) = self.batch.as_mut() {
            batch.mode = mode;
            batch.active = Field::of(mode)[0];
            window.focus(&batch.modal.focus);
            cx.notify();
        }
    }

    fn apply_batch(&mut self, cx: &mut Context<Self>) {
        let Some(batch) = self.batch.as_mut() else {
            return;
        };
        let Ok(moves) = batch.moves() else {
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

    fn batch_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(batch) = self.batch.as_mut() else {
            return;
        };
        cx.stop_propagation();
        let key = &event.keystroke;
        if key.key == "tab" {
            let [a, b] = Field::of(batch.mode);
            batch.active = if batch.active == a { b } else { a };
            batch.field(batch.active).select_all();
            return cx.notify();
        }
        let paste = || cx.read_from_clipboard().and_then(|c| c.text());
        let active = batch.active;
        match batch.field(active).key(key, paste) {
            FieldKey::Changed => cx.notify(),
            FieldKey::Copied(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                cx.notify();
            }
            FieldKey::Submit => self.apply_batch(cx),
            FieldKey::Cancel => self.close_batch(cx),
            FieldKey::Ignored => {}
        }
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
        let focused = batch.modal.focus.is_focused(window);
        let list_h = (f32::from(window.viewport_size().height) - 360.).clamp(96., 320.);

        let rows = batch.rows();
        let moves = batch.moves();
        let changing = rows.as_ref().map_or(0, |rows| {
            batch
                .items
                .iter()
                .zip(rows)
                .filter(|(i, r)| r.changes(i))
                .count()
        });
        let status: SharedString = match (&batch.error, &moves) {
            (Some(error), _) => error.clone().into(),
            (None, Err(why)) => why.clone().into(),
            (None, Ok(_)) => match changing {
                1 => "1 name changes".into(),
                n => format!("{n} names change").into(),
            },
        };
        let blocked = rows
            .as_ref()
            .map_or(true, |rows| rows.iter().any(|r| r.problem.is_some()));
        let status_is_error = batch.error.is_some() || blocked;
        let can_apply = moves.is_ok();

        let modes =
            ui::segments(t)
                .child(
                    ui::segment(
                        "Find and replace",
                        "Find and replace",
                        batch.mode == Mode::Replace,
                        t,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.set_batch_mode(Mode::Replace, window, cx)
                    })),
                )
                .child(
                    ui::segment("Numbered", "Numbered", batch.mode == Mode::Number, t).on_click(
                        cx.listener(|this, _, window, cx| {
                            this.set_batch_mode(Mode::Number, window, cx)
                        }),
                    ),
                );

        let [a, b] = Field::of(batch.mode);
        let fields = div()
            .flex()
            .gap(px(12.))
            .pt(px(16.))
            .child(self.batch_field(a, focused, cx).flex_1())
            .child(self.batch_field(b, focused, cx).map(|d| match b {
                Field::Start => d.w(px(96.)),
                _ => d.flex_1(),
            }));
        let hint = (batch.mode == Mode::Number).then(|| {
            ui::note(
                "# marks the number. ### pads it to three digits. Files keep their extension.",
                t,
            )
            .pt(px(6.))
        });

        let preview = match &rows {
            Ok(rows) => preview_rows(&batch.items, rows, t),
            Err(_) => Vec::new(),
        };
        let hidden = batch.items.len().saturating_sub(MAX_ROWS);
        let list = div()
            .id("batch-preview")
            .flex()
            .flex_col()
            .size_full()
            .py(px(6.))
            .children(preview)
            .when(hidden > 0, |d| {
                d.child(
                    ui::note(format!("{hidden} more not shown"), t)
                        .px(px(12.))
                        .py(px(6.)),
                )
            });
        let list = div()
            .h(px(list_h))
            .mt(px(16.))
            .rounded(px(6.))
            .bg(t.paper_low)
            .overflow_hidden()
            .child(super::scroll::vertical(list, None, t.fg));

        let sheet = div()
            .id("batch")
            .key_context("BatchRename")
            .track_focus(&batch.modal.focus)
            .flex()
            .flex_col()
            .on_key_down(cx.listener(Self::batch_key))
            .child(dialog::title(
                format!("Rename {} items", batch.items.len()),
                t,
            ))
            .child(dialog::body(
                div()
                    .id("batch-body")
                    .child(div().flex().child(modes))
                    .child(fields)
                    .children(hint)
                    .child(list),
                None,
                t,
            ))
            .child(dialog::actions(
                Some(dialog::status(status, status_is_error, t)),
                [
                    ui::button("batch-cancel", "Cancel", false, true, t)
                        .on_click(cx.listener(|this, _, _, cx| this.close_batch(cx))),
                    ui::button("batch-apply", "Rename", true, can_apply, t).when(can_apply, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| this.apply_batch(cx)))
                    }),
                ],
            ));

        Some(dialog::frame(
            &batch.modal,
            p,
            SHEET_W,
            sheet,
            cx.listener(|this, _, _, cx| this.close_batch(cx)),
            window,
            t,
        ))
    }

    /// A labeled text field of the dialog. Clicking it makes it the one that
    /// takes keys.
    fn batch_field(&self, f: Field, focused: bool, cx: &mut Context<Self>) -> gpui::Div {
        let t = &self.theme;
        let batch = self.batch.as_ref().expect("batch dialog is open");
        let (label, placeholder, field) = match f {
            Field::Find => ("Find", "Text to replace", &batch.find),
            Field::With => ("Replace with", "Nothing", &batch.with),
            Field::Template => ("Name", "Photo ###", &batch.template),
            Field::Start => ("Start at", "1", &batch.start),
        };
        let active = batch.active == f;
        let input = ui::input(label, active && focused, false, t)
            .child(field.render(t, active && focused, placeholder, cx, f.getter()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let Some(batch) = this.batch.as_mut() else {
                        return;
                    };
                    batch.active = f;
                    let (x, shift) = (event.position.x, event.modifiers.shift);
                    batch.field(f).mouse_down(x, event.click_count, shift);
                    window.focus(&batch.modal.focus);
                    cx.notify();
                }),
            );
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(ui::field_label(label, t))
            .child(input)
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

/// Old and new name per item, the new one in pencil when unchanged and in
/// the error color with the reason when blocked.
fn preview_rows(items: &[Item], rows: &[Row], t: &Theme) -> Vec<AnyElement> {
    let one_line = || {
        div()
            .min_w_0()
            .text_ellipsis()
            .whitespace_nowrap()
            .overflow_hidden()
    };
    items
        .iter()
        .zip(rows)
        .take(MAX_ROWS)
        .enumerate()
        .map(|(i, (item, row))| {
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
                        .child(body_text(("new-name", i), row.to.clone(), t)),
                )
                .children(row.problem.clone().map(|p| {
                    div()
                        .text_size(px(12.))
                        .text_color(t.error)
                        .child(body_text(("problem", i), p, t))
                }));
            div()
                .flex()
                .items_start()
                .gap(px(8.))
                .px(px(12.))
                .py(px(4.))
                .text_size(px(13.))
                .child(one_line().flex_1().text_color(t.fg2).child(body_text(
                    ("old-name", i),
                    item.name(),
                    t,
                )))
                .child(line_icon("forward", 14., t.fg2).mt(px(2.)))
                .child(to)
                .into_any_element()
        })
        .collect()
}
