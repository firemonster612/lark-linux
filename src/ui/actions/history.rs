use super::*;
use lark::ops::Replay;

impl Browser {
    pub(in crate::ui) fn history_order(&mut self) -> u64 {
        self.ops.next_id()
    }

    pub(in crate::ui) fn record_history(&mut self, order: u64, changes: Vec<Change>) {
        let action = match changes.first() {
            Some(Change::Move(_) | Change::Renames(_)) => "Rename",
            Some(Change::Mode { .. }) => "Change Permissions",
            Some(Change::Rewrite(_)) => "Rotate",
            _ => "Create",
        };
        self.ops.push_undo(order, action, changes);
    }

    pub(in crate::ui) fn undo_label(&self) -> Option<String> {
        if self.ops.replaying {
            return None;
        }
        let action = match self.undoable_transfer() {
            Some(job) if job.transfer.what.starts_with("Moving") => "Move",
            Some(_) => "Copy",
            None => self.ops.undo.last()?.action,
        };
        Some(undo_label(action))
    }

    fn undoable_transfer(&self) -> Option<&Job<Starter>> {
        let latest = self.ops.undo.last().map_or(0, |u| u.order);
        self.ops
            .jobs
            .iter()
            .rev()
            .find(|j| j.transfer.undoable && j.id > latest)
    }

    /// Cancels a transfer newer than the latest completed action, or undoes
    /// that action. A history replay owns the window's Undo and Redo until done.
    pub(in crate::ui) fn undo(&mut self, cx: &mut Context<Self>) {
        if self.ops.replaying {
            return;
        }
        if let Some(id) = self.undoable_transfer().map(|job| job.id) {
            return self.cancel_job(id, cx);
        }
        match self.ops.undo.pop() {
            Some(entry) => self.replay_history(entry, false, cx),
            None => self.show_notice("Nothing to undo".into(), false, cx),
        }
    }

    pub(in crate::ui) fn redo(&mut self, cx: &mut Context<Self>) {
        if self.ops.replaying {
            return;
        }
        match self.ops.redo.pop() {
            Some(entry) => self.replay_history(entry, true, cx),
            None => self.show_notice("Nothing to redo".into(), false, cx),
        }
    }

    pub(in crate::ui) fn undo_order(&mut self, order: u64, cx: &mut Context<Self>) {
        self.history_by_order(order, false, cx);
    }

    pub(super) fn history_by_order(&mut self, order: u64, redo: bool, cx: &mut Context<Self>) {
        if self.ops.replaying {
            return;
        }
        let entry = if redo {
            self.ops
                .redo
                .iter()
                .position(|entry| entry.order == order)
                .map(|i| self.ops.redo.remove(i))
        } else {
            self.ops.take_undo(order)
        };
        if let Some(entry) = entry {
            self.replay_history(entry, redo, cx);
        }
    }

    fn replay_history(&mut self, entry: UndoEntry, redo: bool, cx: &mut Context<Self>) {
        let UndoEntry {
            order,
            action,
            changes,
        } = entry;
        self.ops.replaying = true;
        self.clear_drive_undo(order);
        let revision = self.ops.history_revision;
        let source = changes
            .iter()
            .find_map(Change::move_source)
            .map(Path::to_path_buf);
        let done = move |this: &mut Self,
                         Replay {
                             batch,
                             inverse,
                             pending,
                             restored,
                         },
                         cx: &mut Context<Self>| {
            this.ops.replaying = false;
            this.ops.record_restored(order, &restored);
            let can_retry = !pending.is_empty() && (!redo || revision == this.ops.history_revision);
            if can_retry {
                let entry = UndoEntry {
                    order,
                    action,
                    changes: pending,
                };
                if redo {
                    this.ops.redo.push(entry);
                } else {
                    insert_undo(&mut this.ops.undo, entry);
                }
            }
            if !inverse.is_empty() {
                let entry = UndoEntry {
                    order,
                    action,
                    changes: inverse,
                };
                if redo {
                    insert_undo(&mut this.ops.undo, entry);
                } else if revision == this.ops.history_revision {
                    this.ops.redo.push(entry);
                }
            }
            let verb = if redo { "redo" } else { "undo" };
            let done = batch.done.len();
            let changed = batch
                .failed
                .iter()
                .filter(|failure| failure.changed)
                .count();
            let first = batch.failed.iter().find(|failure| !failure.changed);
            let mut text = if done == 0 {
                format!("Nothing to {verb}.")
            } else {
                format!(
                    "{} {}.",
                    if redo { "Redid" } else { "Undid" },
                    format::items(done)
                )
            };
            if changed > 0 {
                text.push_str(&format!(
                    " Skipped {} that changed or disappeared.",
                    format::items(changed)
                ));
            }
            if !batch.skipped.is_empty() {
                text.push_str(" Stopped before finishing.");
            }
            if let Some(first) = first {
                text.push(' ');
                text.push_str(&first.error);
            }
            if can_retry {
                this.add_failed(text, "Retry", Again::History { order, redo }, cx);
            } else {
                this.show_notice(text, !batch.failed.is_empty(), cx);
            }
            let moved: Vec<_> = batch
                .done
                .iter()
                .filter(|(from, to)| from != to)
                .cloned()
                .collect();
            this.settings_moved(&moved, cx);
            let pick = batch.done.iter().map(|(_, to)| to.clone()).collect();
            this.refresh_after(&touched(&batch, &trash_files()), pick, cx);
        };
        if let Some(source) = source {
            let transfer = Transfer {
                what: if redo {
                    "Redoing file changes"
                } else {
                    "Undoing file changes"
                }
                .into(),
                dest: source.parent().unwrap_or(Path::new("/")).to_owned(),
                first: folder_name(&source),
                ..Transfer::default()
            };
            self.start_job(
                transfer,
                Control::default(),
                move |control, report| ops::replay_tracked(changes, control, redo, report),
                move |this, _, _, result, cx| done(this, result, cx),
                cx,
            );
        } else {
            self.run(move || ops::replay(changes, redo), done, cx);
        }
    }
}

fn undo_label(action: &str) -> String {
    format!("Undo {action}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_label_names_the_action() {
        assert_eq!(undo_label("Move"), "Undo Move");
        assert_eq!(undo_label("Rename"), "Undo Rename");
    }
}
