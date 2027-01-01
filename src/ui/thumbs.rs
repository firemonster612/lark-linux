//! Thumbnail bookkeeping: which files have one, which are queued and how many
//! workers run. The newest request runs first, so what is on screen wins.

mod cache;
pub(super) use cache::ThumbCache;

use super::browser::Browser;
use crate::browse::listing::Entry;
use gpui::Context;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Pixel bound passed to `lark::media::thumbnail`.
pub const THUMB_PX: u32 = 192;
const WORKERS: usize = 4;
const QUEUE_MAX: usize = 256;

#[derive(Clone, Debug)]
pub struct Thumb {
    pub png: PathBuf,
    pub width: u32,
    pub height: u32,
}

type Key = (PathBuf, Option<SystemTime>);

enum State {
    Queued,
    Running,
    Ready(Thumb),
    Failed,
}

#[derive(Default)]
pub struct Thumbs {
    states: HashMap<Key, State>,
    queue: Vec<Key>,
    running: usize,
}

impl Thumbs {
    pub fn get(&self, path: &Path, modified: Option<SystemTime>) -> Option<&Thumb> {
        match self.states.get(&(path.to_path_buf(), modified)) {
            Some(State::Ready(t)) => Some(t),
            _ => None,
        }
    }

    /// Queues a thumbnail of `entry` if it is an image, a PDF or a video.
    pub fn request_for(&mut self, entry: &Entry) {
        if !entry.is_dir && lark::media::can_thumbnail(&entry.path) {
            self.request(&entry.path, entry.modified);
        }
    }

    /// Queues a thumbnail unless one exists or is on its way.
    fn request(&mut self, path: &Path, modified: Option<SystemTime>) {
        let key = (path.to_path_buf(), modified);
        if self.states.contains_key(&key) {
            return;
        }
        if self.queue.len() >= QUEUE_MAX {
            let dropped = self.queue.remove(0);
            self.states.remove(&dropped);
        }
        self.states.insert(key.clone(), State::Queued);
        self.queue.push(key);
    }

    /// Forgets queued work, for example after leaving a folder.
    pub fn cancel_queued(&mut self) {
        for key in self.queue.drain(..) {
            self.states.remove(&key);
        }
    }

    /// Next file to start a worker on, if a worker is free.
    pub fn start_next(&mut self) -> Option<(PathBuf, Option<SystemTime>)> {
        if self.running >= WORKERS {
            return None;
        }
        let key = self.queue.pop()?;
        self.states.insert(key.clone(), State::Running);
        self.running += 1;
        Some(key)
    }

    pub fn finish(&mut self, path: PathBuf, modified: Option<SystemTime>, thumb: Option<Thumb>) {
        self.running -= 1;
        let state = thumb.map_or(State::Failed, State::Ready);
        self.states.insert((path, modified), state);
    }
}

/// Blocking: makes or finds the cached thumbnail and reads its size.
pub fn make(path: &Path) -> Option<Thumb> {
    let png = lark::media::thumbnail(path, THUMB_PX)?;
    let (width, height) = image::image_dimensions(&png).ok()?;
    Some(Thumb { png, width, height })
}

impl Browser {
    // ----- Thumbnails -----

    /// Queues thumbnails for the files at visible `positions`.
    pub(super) fn request_thumbs(&mut self, positions: Range<usize>, cx: &mut Context<Self>) {
        let end = positions.end.min(self.pane.visible.len());
        let start = positions.start.min(end);
        // Borrow the pane through `tabs` so `thumbs` stays free to update.
        let (tab, pane) = self.current_slot();
        let pane = &self.tabs[tab].panes[pane].pane;
        for &ix in &pane.visible[start..end] {
            self.thumbs.request_for(&pane.entries()[ix]);
        }
        self.pump_thumbs(cx);
    }

    pub(super) fn pump_thumbs(&mut self, cx: &mut Context<Self>) {
        while let Some((path, modified)) = self.thumbs.start_next() {
            cx.spawn(async move |this, cx| {
                let source = path.clone();
                let thumb = cx
                    .background_executor()
                    .spawn(async move { make(&source) })
                    .await;
                this.update(cx, |this, cx| {
                    this.thumbs.finish(path, modified, thumb);
                    this.pump_thumbs(cx);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newest_request_runs_first_and_workers_are_capped() {
        let mut t = Thumbs::default();
        for i in 0..6 {
            t.request(Path::new(&format!("/p/{i}.png")), None);
        }
        t.request(Path::new("/p/0.png"), None);
        let started: Vec<_> = std::iter::from_fn(|| t.start_next()).collect();
        assert_eq!(started.len(), WORKERS);
        assert_eq!(started[0].0, PathBuf::from("/p/5.png"));

        t.cancel_queued();
        assert!(t.start_next().is_none());
        let (path, modified) = started[0].clone();
        t.finish(
            path.clone(),
            modified,
            Some(Thumb {
                png: "/c.png".into(),
                width: 3,
                height: 2,
            }),
        );
        assert_eq!(t.get(&path, None).unwrap().width, 3);
        t.request(Path::new("/p/0.png"), None);
        assert_eq!(t.start_next().unwrap().0, PathBuf::from("/p/0.png"));
    }
}
