//! Desks that come back after a restart. A window restores the desks it
//! was given at startup, then saves them every few seconds while they change
//! and once more on quit. `browse::session` owns the file.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gpui::{Context, Subscription, Task, Window, WindowBounds};

use crate::browse::pane::Pick;
use crate::browse::session::{self, Desk, Geometry, Tile as SavedTile, WindowState};

use super::super::browser::Browser;
use super::{tiles::Board, Tab};

/// How often a window checks whether its desks changed.
const EVERY: Duration = Duration::from_secs(3);

/// A window's place in the saved session.
#[derive(Default)]
pub(in crate::ui) struct Session {
    id: u64,
    file: Option<PathBuf>,
    /// The desks as last written, so unchanged desks aren't written again.
    written: Option<WindowState>,
    geometry: Option<Geometry>,
    closed: Arc<Mutex<bool>>,
    /// Quitting saves every window, so closing them then forgets none.
    quitting: bool,
    _saver: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Browser {
    /// Restores `saved` desks, when there are any, opens `extra` on a new
    /// desk after them, and starts saving the window as `id`.
    pub(in crate::ui) fn begin_session(
        &mut self,
        id: u64,
        saved: Option<WindowState>,
        extra: Option<(PathBuf, Pick)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(saved) = saved.map(WindowState::resolved) {
            if !saved.desks.is_empty() {
                self.restore_desks(saved, cx);
                if let Some((dir, pick)) = extra {
                    self.open_tab_at_end(dir, pick, cx);
                }
            }
        }
        self.reveal_tab();
        window.focus(&self.files_focus);
        self.session = Session {
            id,
            file: session::file(),
            written: None,
            geometry: None,
            closed: Arc::default(),
            quitting: false,
            _saver: Some(cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(EVERY).await;
                let Ok(changed) = this.update(cx, |this, _| this.unsaved_desks()) else {
                    return;
                };
                if let Some((file, state, closed)) = changed {
                    let _ = cx
                        .background_executor()
                        .spawn(async move {
                            let closed = closed.lock().unwrap_or_else(PoisonError::into_inner);
                            if !*closed {
                                let _ = session::store(&file, state);
                            }
                        })
                        .await;
                }
            })),
            _subscriptions: vec![
                cx.on_app_quit(|this, cx| {
                    this.session.quitting = true;
                    let state = this.desks_state();
                    let closed = this.session.closed.clone();
                    let task = this.session.file.clone().map(|file| {
                        cx.background_executor().spawn(async move {
                            let mut closed = closed.lock().unwrap_or_else(PoisonError::into_inner);
                            *closed = true;
                            session::store(&file, state)
                        })
                    });
                    async move {
                        if let Some(task) = task {
                            let _ = task.await;
                        }
                    }
                }),
                // The window is gone and the process may exit right after,
                // so this write can't wait for a worker.
                cx.on_release(|this, _| {
                    if let (Some(file), false) = (this.session.file.clone(), this.session.quitting)
                    {
                        let state = this.desks_state();
                        let mut closed = this
                            .session
                            .closed
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner);
                        *closed = true;
                        let _ = session::close(&file, state, session::running);
                    }
                }),
            ],
        };
        self.capture_geometry(window);
        // Register immediately, so another window can close before the first timer tick.
        if let Some(file) = self.session.file.clone() {
            let state = self.desks_state();
            if session::store(&file, state.clone()).is_ok() {
                self.session.written = Some(state);
            }
        }
    }

    pub(in crate::ui) fn capture_geometry(&mut self, window: &Window) {
        let bounds = window.window_bounds();
        let size = bounds.get_bounds().size;
        self.session.geometry = Some(Geometry {
            width: f32::from(size.width),
            height: f32::from(size.height),
            maximized: matches!(bounds, WindowBounds::Maximized(_)),
        });
    }

    /// The window's desks when they changed since the last write, with
    /// the file to write them to.
    fn unsaved_desks(&mut self) -> Option<(PathBuf, WindowState, Arc<Mutex<bool>>)> {
        let file = self.session.file.clone()?;
        let state = self.desks_state();
        if self.session.written.as_ref() == Some(&state) {
            return None;
        }
        self.session.written = Some(state.clone());
        Some((file, state, self.session.closed.clone()))
    }

    /// Every desk as it stands, for the session file.
    fn desks_state(&mut self) -> WindowState {
        let desks = (0..self.tabs.len())
            .map(|ix| {
                let current = ix == self.tab;
                let ids: Vec<_> = self.tabs[ix].panes.iter().map(|p| p.pane_id).collect();
                let tiles = ids
                    .into_iter()
                    .filter_map(|id| {
                        self.with_pane(id, |this| SavedTile {
                            dir: this.pane.dir.clone(),
                            scroll_top: this.scroll_top(),
                            selected: this.pane.lasting_selection(),
                        })
                    })
                    .collect();
                let tab = &self.tabs[ix];
                let (split, rows) = tab.board.ratios();
                Desk {
                    pinned: tab.pinned,
                    tiles,
                    active: tab.active,
                    split,
                    rows,
                    details: if current {
                        self.preview.inspector
                    } else {
                        tab.inspector
                    },
                    queue: tab.queue,
                }
            })
            .collect();
        WindowState {
            id: self.session.id,
            owner: std::process::id(),
            desks,
            current: self.tab,
            geometry: self.session.geometry,
        }
    }

    /// Replaces the window's desks with `saved`, which must hold at least
    /// one desk with a tile.
    fn restore_desks(&mut self, saved: WindowState, cx: &mut Context<Self>) {
        let mut tabs = Vec::with_capacity(saved.desks.len());
        for desk in saved.desks {
            let panes = desk
                .tiles
                .into_iter()
                .map(|tile| {
                    let mut pane = self.new_pane_picking(tile.dir, Pick::Paths(tile.selected), cx);
                    pane.pane.scroll_on_load(tile.scroll_top);
                    pane
                })
                .collect();
            let mut tab = Tab::with_panes(panes);
            tab.active = desk.active;
            tab.pinned = desk.pinned;
            tab.queue = desk.queue;
            tab.inspector = desk.details;
            tab.board = Board::restored(desk.split, desk.rows);
            tabs.push(tab);
        }
        self.tabs = tabs;
        self.tab = saved.current.min(self.tabs.len() - 1);
        self.restore_companions();
        let ids: Vec<_> = self.pane_ids();
        for id in ids {
            self.with_pane(id, |this| this.after_begin(cx));
        }
    }

    /// Opens `dir` on a new last desk and makes it current, for a folder
    /// named on the command line.
    fn open_tab_at_end(&mut self, dir: PathBuf, pick: Pick, cx: &mut Context<Self>) {
        let pane = self.new_pane_picking(dir, pick, cx);
        self.park_companions(cx);
        self.tabs.push(Tab::new(pane));
        self.tab = self.tabs.len() - 1;
        self.restore_companions();
        self.after_begin(cx);
    }
}
