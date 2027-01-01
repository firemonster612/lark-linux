//! Pause, cancel and the name-conflict choice for one transfer, shared between
//! the worker running it and the UI.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// What a transfer does with an item whose name is taken in the destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conflict {
    /// Place it under a numbered name, "a (1).txt".
    KeepBoth,
    /// Leave it where it is and report it in `Batch::existing`.
    Skip,
    /// Send the existing item to the Trash and use its name.
    Replace,
    /// Put the children of one folder into the other.
    Merge,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConflictOptions {
    pub replace: bool,
    pub merge: bool,
}

impl ConflictOptions {
    fn allows(self, conflict: Conflict) -> bool {
        match conflict {
            Conflict::KeepBoth | Conflict::Skip => true,
            Conflict::Replace => self.replace,
            Conflict::Merge => self.merge,
        }
    }
}

pub struct Control {
    cancel: AtomicBool,
    state: Mutex<State>,
    wake: Condvar,
}

#[derive(Default)]
struct State {
    paused: bool,
    current: Option<OsString>,
    conflict: Option<Conflict>,
    answer: Option<Conflict>,
    options: ConflictOptions,
    /// The path taken while the worker waits for `choose_for`.
    taken: Option<PathBuf>,
}

/// How often a waiting worker rechecks, in case a wakeup is missed.
const RECHECK: Duration = Duration::from_millis(200);

impl Default for Control {
    fn default() -> Self {
        Self::new(Some(Conflict::KeepBoth))
    }
}

impl Control {
    /// With `None`, a transfer that finds taken names waits for `choose_for`.
    pub fn new(conflict: Option<Conflict>) -> Self {
        Self {
            cancel: AtomicBool::new(false),
            state: Mutex::new(State {
                conflict,
                ..State::default()
            }),
            wake: Condvar::new(),
        }
    }

    /// Stops the transfer between items or mid-copy, also while paused or
    /// waiting for a choice.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        let _state = self.state();
        self.wake.notify_all();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// A paused transfer holds before its next item or block of bytes.
    pub fn set_paused(&self, paused: bool) {
        self.state().paused = paused;
        self.wake.notify_all();
    }

    /// The leaf currently being copied, including inside directory trees.
    pub fn current(&self) -> Option<OsString> {
        self.state().current.clone()
    }

    pub(super) fn copying(&self, path: &std::path::Path) {
        self.state().current = path.file_name().map(OsString::from);
    }

    pub fn is_paused(&self) -> bool {
        self.state().paused
    }

    /// The path in the destination whose name is taken, while the transfer
    /// waits for `choose_for`. Merging reaches paths inside its folders.
    pub fn taken(&self) -> Option<PathBuf> {
        self.state().taken.clone()
    }

    pub fn conflict_options(&self) -> ConflictOptions {
        self.state().options
    }

    pub fn choose_for(&self, conflict: Conflict, remaining: bool) {
        let mut state = self.state();
        if state.taken.is_some() && state.answer.is_none() && state.options.allows(conflict) {
            state.answer = Some(conflict);
            if remaining {
                state.conflict = Some(conflict);
            }
            self.wake.notify_all();
        }
    }

    /// Holds while paused, then reports whether to stop.
    pub(super) fn stopped(&self) -> bool {
        let mut state = self.state();
        while state.paused && !self.is_cancelled() {
            state = self.wait(state);
        }
        self.is_cancelled()
    }

    /// Whether `decide` can answer with Replace, given the choice already made
    /// for all remaining names.
    pub(super) fn may_replace(&self, options: ConflictOptions) -> bool {
        let standing = self.state().conflict.filter(|&c| options.allows(c));
        options.replace && standing.is_none_or(|choice| choice == Conflict::Replace)
    }

    /// The choice for the `taken` path, waiting for one if none was made.
    /// `None` once cancelled.
    pub(super) fn decide(&self, taken: PathBuf, options: ConflictOptions) -> Option<Conflict> {
        let mut state = self.state();
        if self.is_cancelled() {
            return None;
        }
        if let Some(choice) = state.conflict.filter(|&choice| options.allows(choice)) {
            return Some(choice);
        }
        state.options = options;
        state.taken = Some(taken);
        while state.answer.is_none() && !self.is_cancelled() {
            state = self.wait(state);
        }
        state.taken = None;
        state.answer.take().filter(|_| !self.is_cancelled())
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.wake
            .wait_timeout(state, RECHECK)
            .unwrap_or_else(PoisonError::into_inner)
            .0
    }
}
