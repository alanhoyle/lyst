//! Work done on a background thread for the browser's preview pane.
//!
//! Loading a file for display shows a spinner and watches for Esc on the
//! screen (`preprocess::with_progress`), and reads as much as the viewer
//! needs. A preview is loaded on another thread while the browser keeps
//! the keyboard, so there it must stay quiet, stop when the selection moves
//! on, and read less. That's set for the thread running the preview with
//! [`run`], and carried to the threads it starts with [`current`] and
//! [`enter`].

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How much a load may read and run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Most bytes a compressed file is decompressed to.
    pub decompress: usize,
    /// Most text a data file (BAM, BCF, a spreadsheet, ...) is converted to.
    pub text: usize,
    /// Most entries an archive listing lists.
    pub entries: usize,
    /// Most output read from a preprocessor.
    pub preprocessed: usize,
    /// How long a preprocessor may run.
    pub preprocess_time: Option<Duration>,
    /// Whether preprocessors are run at all.
    pub preprocess: bool,
}

impl Limits {
    /// For viewing a file.
    pub const FULL: Limits = Limits {
        decompress: crate::compress::MAX_OUTPUT,
        text: crate::data::MAX_TEXT,
        entries: usize::MAX,
        preprocessed: usize::MAX,
        preprocess_time: None,
        preprocess: true,
    };

    /// For previewing one: enough for a screenful, quickly.
    pub const PREVIEW: Limits = Limits {
        decompress: 4 << 20,
        text: 1 << 20,
        entries: 1_000,
        preprocessed: 4 << 20,
        preprocess_time: Some(Duration::from_secs(5)),
        preprocess: true,
    };
}

/// A background job's cancel flag and limits.
#[derive(Clone)]
pub struct Job {
    pub cancel: Arc<AtomicBool>,
    pub limits: Limits,
}

impl Job {
    pub fn canceled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Job>> = const { RefCell::new(None) };
}

/// The background job this thread works for, if any.
pub fn current() -> Option<Job> {
    CURRENT.with(|c| c.borrow().clone())
}

/// The limits for work on this thread.
pub fn limits() -> Limits {
    current().map_or(Limits::FULL, |j| j.limits)
}

/// Runs `f` as part of `job` (or of no job) on this thread.
pub fn enter<T>(job: Option<Job>, f: impl FnOnce() -> T) -> T {
    let before = CURRENT.with(|c| c.replace(job));
    let out = f();
    CURRENT.with(|c| *c.borrow_mut() = before);
    out
}

/// Runs `f` on this thread as `job`.
pub fn run<T>(job: Job, f: impl FnOnce() -> T) -> T {
    enter(Some(job), f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jobs_carry_limits_and_cancellation_to_their_thread_only() {
        assert_eq!(limits(), Limits::FULL);
        assert!(current().is_none());
        let job = Job {
            cancel: Arc::new(AtomicBool::new(false)),
            limits: Limits::PREVIEW,
        };
        run(job.clone(), || {
            assert_eq!(limits(), Limits::PREVIEW);
            assert!(!current().unwrap().canceled());
            job.cancel.store(true, Ordering::Relaxed);
            assert!(current().unwrap().canceled());
            // Another thread isn't part of it unless it enters it.
            std::thread::spawn(|| assert_eq!(limits(), Limits::FULL))
                .join()
                .unwrap();
            let carried = current();
            std::thread::spawn(move || enter(carried, || assert!(current().unwrap().canceled())))
                .join()
                .unwrap();
        });
        assert_eq!(limits(), Limits::FULL);
    }
}
