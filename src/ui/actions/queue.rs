//! The transfer queue: one job runs at a time, and the rest wait in the order
//! they were started. `S` is what starts a job.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::ui::motion::Spring;

use lark::ops::Control;

/// Progress moves on screen in steps of this share, under half a pixel of the
/// queue's bar.
const STEP: f32 = 0.001;
/// A step this large glides. Smaller ones are too short to see gliding, and a
/// long copy that glided would redraw the window on every refresh.
const GLIDE: f32 = 0.005;

#[derive(Default)]
pub(super) struct Transfer {
    pub dest: PathBuf,
    pub resolved_dest: Option<PathBuf>,
    pub what: String,
    pub first: String,
    /// What Ctrl+Z calls this transfer, or `None` when it can't cancel it.
    pub action: Option<&'static str>,
}

pub(super) struct Job<S> {
    pub id: u64,
    pub transfer: Transfer,
    pub progress: Spring,
    pub prompted: bool,
    pub apply_remaining: bool,
    samples: VecDeque<(Instant, u64)>,
    total: u64,
    /// The status, file and taken path at the last sample.
    said: (Option<String>, Option<OsString>, Option<PathBuf>),
    pub control: Arc<Control>,
    /// Present until the job starts.
    start: Option<S>,
}

impl<S> Job<S> {
    pub fn new(id: u64, transfer: Transfer, control: Arc<Control>, start: S) -> Self {
        Self {
            id,
            transfer,
            progress: Spring::new(0.),
            samples: VecDeque::new(),
            prompted: false,
            apply_remaining: false,
            total: 0,
            said: (None, None, None),
            control,
            start: Some(start),
        }
    }

    /// Takes in the bytes copied so far. Gives true when that changes what the
    /// job shows. While it isn't `on_screen`, nothing advances its progress,
    /// which then follows at once so it is right when it appears.
    pub fn sample(&mut self, now: Instant, done: u64, total: u64, on_screen: bool) -> bool {
        self.estimate(now, done, total);
        let progress = (done as f32 / total.max(1) as f32).min(1.);
        let step = (progress - self.progress.target()).abs();
        let moved = step >= STEP || (step > 0. && progress == 1.);
        if !on_screen || (moved && step < GLIDE) {
            self.progress.jump(progress);
        } else if moved {
            self.progress.set(progress);
        }
        let control = &self.control;
        let said = (self.status(), control.current(), control.taken());
        let changed = moved || said != self.said;
        self.said = said;
        on_screen && changed
    }

    /// Keeps the last few seconds of samples, which the time left comes from.
    fn estimate(&mut self, now: Instant, done: u64, total: u64) {
        self.total = total;
        if self.control.is_paused() || self.control.taken().is_some() || total == 0 {
            self.samples.clear();
            return;
        }
        while self
            .samples
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) > Duration::from_secs(4))
        {
            self.samples.pop_front();
        }
        self.samples.push_back((now, done));
    }

    fn seconds_left(&self) -> Option<u64> {
        let &(start, first) = self.samples.front()?;
        let &(now, done) = self.samples.back()?;
        let elapsed = now.duration_since(start).as_secs_f64();
        if elapsed < 0.3 || done <= first || done >= self.total {
            return None;
        }
        Some(((self.total - done) as f64 * elapsed / (done - first) as f64).ceil() as u64)
    }

    pub fn status(&self) -> Option<String> {
        if self.control.is_cancelled() {
            Some("Stopping…".into())
        } else if self.is_waiting() {
            Some("Waiting".into())
        } else if self.control.is_paused() {
            Some("Paused".into())
        } else {
            self.seconds_left().map(|n| format!("{n} s left"))
        }
    }

    pub fn is_waiting(&self) -> bool {
        self.start.is_some()
    }
}

pub(super) struct Queue<S>(Vec<Job<S>>);

impl<S> Default for Queue<S> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<S> Queue<S> {
    pub fn push(&mut self, job: Job<S>) {
        self.0.push(job);
    }

    /// Takes the oldest waiting job's start once no job is running.
    pub fn next(&mut self) -> Option<S> {
        if self.0.iter().any(|job| !job.is_waiting()) {
            return None;
        }
        self.0.first_mut()?.start.take()
    }

    /// Stops job `id`. Returns the start of a job that was still waiting, to
    /// run at once so it reports that nothing changed and can be restarted.
    pub fn cancel(&mut self, id: u64) -> Option<S> {
        let job = self.get_mut(id)?;
        job.control.cancel();
        job.start.take()
    }

    pub fn finish(&mut self, id: u64) {
        self.0.retain(|job| job.id != id);
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut Job<S>> {
        self.0.iter_mut().find(|job| job.id == id)
    }

    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, Job<S>> {
        self.0.iter_mut()
    }

    /// Oldest first.
    pub fn iter(&self) -> std::slice::Iter<'_, Job<S>> {
        self.0.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_the_leaf_being_copied_inside_a_folder() {
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("src");
        let dest = root.path().join("dest");
        std::fs::create_dir(&src).unwrap();
        std::fs::create_dir(&dest).unwrap();
        std::fs::write(src.join("leaf"), b"bytes").unwrap();
        let control = Control::default();
        let (batch, _) =
            lark::ops::transfer_tracked(&[src], &dest, false, None, &control, |done, _| {
                if done > 0 {
                    assert_eq!(
                        control.current().as_deref(),
                        Some(std::ffi::OsStr::new("leaf"))
                    );
                }
            });
        assert!(batch.failed.is_empty());
        assert_eq!(std::fs::read(dest.join("src/leaf")).unwrap(), b"bytes");
    }

    #[test]
    fn estimate_uses_recent_bytes_and_forgets_pauses() {
        let mut job = Job::new(1, Transfer::default(), Arc::default(), ());
        let start = Instant::now();
        job.sample(start, 0, 1000, true);
        assert_eq!(job.seconds_left(), None);
        job.sample(start + Duration::from_secs(1), 100, 1000, true);
        assert_eq!(job.seconds_left(), Some(9));
        job.sample(start + Duration::from_secs(5), 300, 1000, true);
        assert_eq!(job.seconds_left(), Some(14));
        job.control.set_paused(true);
        job.sample(start + Duration::from_secs(6), 300, 1000, true);
        assert_eq!(job.seconds_left(), None);
    }

    /// Samples `job` ten times a second for a minute of a copy that takes
    /// `seconds`, and counts the samples that changed what it shows.
    fn changes(job: &mut Job<()>, seconds: u64, on_screen: bool) -> usize {
        job.start = None;
        let start = Instant::now();
        let total = seconds * 10;
        (0..600)
            .filter(|&tick| {
                let now = start + Duration::from_millis(100 * tick);
                job.sample(now, tick.min(total), total, on_screen)
            })
            .count()
    }

    fn job() -> Job<()> {
        Job::new(1, Transfer::default(), Arc::default(), ())
    }

    #[test]
    fn only_what_a_job_shows_asks_for_a_redraw() {
        // An hour's copy moves a visible step about every 4 s. The time left
        // changes about once a second.
        let mut long = job();
        assert!((15..=120).contains(&changes(&mut long, 3600, true)));
        assert!(long.progress.settled(), "small steps don't glide");

        let mut paused = job();
        paused.control.set_paused(true);
        paused.start = None;
        let now = Instant::now();
        assert!(paused.sample(now, 300, 1000, true));
        assert!(!paused.sample(now + Duration::from_secs(1), 300, 1000, true));

        let mut short = job();
        short.start = None;
        assert!(short.sample(now, 300, 1000, true));
        assert!(!short.progress.settled(), "a large step glides");
    }

    #[test]
    fn a_job_out_of_sight_keeps_its_progress_ready() {
        let mut hidden = job();
        assert_eq!(changes(&mut hidden, 120, false), 0);
        assert!((hidden.progress.value() - 0.5).abs() < 0.01);
        assert!(hidden.progress.settled());
    }

    #[test]
    fn runs_one_job_at_a_time_in_start_order() {
        let mut queue = Queue::default();
        for id in 1..=4 {
            queue.push(Job::new(id, Transfer::default(), Arc::default(), id));
        }
        assert_eq!(queue.next(), Some(1));
        assert_eq!(queue.next(), None, "one job at a time");

        // A waiting job hands back its start to report the cancel; a running
        // one is told to stop.
        assert_eq!(queue.cancel(3), Some(3));
        assert_eq!(queue.cancel(1), None);
        let cancelled: Vec<_> = queue.iter().map(|j| j.control.is_cancelled()).collect();
        assert_eq!(cancelled, [true, false, true, false]);

        queue.finish(3);
        assert_eq!(queue.next(), None, "1 is still stopping");
        queue.finish(1);
        assert_eq!(queue.next(), Some(2));
        queue.finish(2);
        assert_eq!(queue.next(), Some(4));
        queue.finish(4);
        assert_eq!(queue.next(), None);
        assert_eq!(queue.iter().count(), 0);
    }
}
