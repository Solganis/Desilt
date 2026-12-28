//! How far a scan of many rules has come, for whoever watches it from another thread.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::found::RuleScan;
use crate::rule::Rule;

/// What a scan has got through, read a number at a time while it runs, so the numbers of one
/// reading can be a rule apart. A file that two rules list counts twice here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seen {
    /// The rules looked at, those that do not apply among them.
    pub rules: usize,
    pub files: usize,
    pub bytes: u64,
    /// The rule that was begun last, of those that apply.
    pub latest: String,
}

/// The scan writes it, and whoever watches reads it.
#[derive(Debug, Default)]
pub struct Progress {
    rules: AtomicUsize,
    files: AtomicUsize,
    bytes: AtomicU64,
    latest: Mutex<String>,
}

impl Progress {
    #[must_use]
    pub fn seen(&self) -> Seen {
        Seen {
            rules: self.rules.load(Ordering::Relaxed),
            files: self.files.load(Ordering::Relaxed),
            bytes: self.bytes.load(Ordering::Relaxed),
            latest: self.latest().clone(),
        }
    }

    pub(super) fn begin(&self, rule: &Rule) {
        self.latest().clone_from(&rule.name);
    }

    /// A rule was looked at. `found` is what it found when it applies.
    pub(super) fn end(&self, found: Option<&RuleScan>) {
        let (files, bytes) = found.map_or((0, 0), |scan| (scan.len(), scan.bytes()));
        self.rules.fetch_add(1, Ordering::Relaxed);
        self.files.fetch_add(files, Ordering::Relaxed);
        self.bytes.fetch_add(bytes, Ordering::Relaxed);
    }

    /// What a scan that was made up for a test has seen.
    #[cfg(any(test, feature = "testing"))]
    pub fn tell(&self, seen: &Seen) {
        self.rules.store(seen.rules, Ordering::Relaxed);
        self.files.store(seen.files, Ordering::Relaxed);
        self.bytes.store(seen.bytes, Ordering::Relaxed);
        self.latest().clone_from(&seen.latest);
    }

    fn latest(&self) -> MutexGuard<'_, String> {
        self.latest.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::thread;

    use super::*;

    #[test]
    fn what_was_told_is_what_is_seen_also_after_a_thread_died_holding_the_name() {
        let progress = Arc::new(Progress::default());
        let told = Seen {
            rules: 12,
            files: 1104,
            bytes: 2048,
            latest: "Program Caches".to_owned(),
        };
        let held = Arc::clone(&progress);

        let at_first = progress.seen();
        progress.tell(&told);
        let died = thread::spawn(move || {
            let _name = held.latest();
            panic!("the thread of this test dies on purpose");
        });

        assert_eq!(at_first, Seen::default());
        assert!(died.join().is_err());
        assert_eq!(progress.seen(), told);
    }
}
