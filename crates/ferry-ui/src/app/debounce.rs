//! Gathers the folders fsd says changed, and gives them once things have been quiet for a while
//! (or, when changes keep coming, once a longest wait is up), so a busy folder is listed once
//! rather than for each message. Time is passed in, so it's tested without waiting.

use std::collections::HashSet;
use std::time::{Duration, Instant};

pub(super) struct Debounce {
    quiet: Duration,
    max: Duration,
    /// When the first change not yet given came, and the last.
    first: Option<Instant>,
    last: Instant,
    /// Every folder may have changed.
    all: bool,
    dirs: HashSet<String>,
}

/// What changed: every folder (fsd left some out), or these.
#[derive(Debug, PartialEq)]
pub(super) enum Changed {
    All,
    Some(HashSet<String>),
}

impl Debounce {
    pub fn new(quiet: Duration, max: Duration, now: Instant) -> Self {
        Debounce {
            quiet,
            max,
            first: None,
            last: now,
            all: false,
            dirs: HashSet::new(),
        }
    }

    /// A message from fsd (no folders: any of them may have changed).
    pub fn push(&mut self, dirs: Vec<String>, now: Instant) {
        self.first.get_or_insert(now);
        self.last = now;
        if dirs.is_empty() {
            self.all = true;
        } else {
            self.dirs.extend(dirs);
        }
    }

    /// How long until what's gathered is due, if anything is.
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        let first = self.first?;
        let at = (self.last + self.quiet).min(first + self.max);
        Some(at.saturating_duration_since(now))
    }

    /// What's gathered, when it's due.
    pub fn take(&mut self, now: Instant) -> Option<Changed> {
        if self.wait(now)? > Duration::ZERO {
            return None;
        }
        self.first = None;
        Some(if std::mem::take(&mut self.all) {
            self.dirs.clear();
            Changed::All
        } else {
            Changed::Some(std::mem::take(&mut self.dirs))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUIET: Duration = Duration::from_millis(300);
    const MAX: Duration = Duration::from_secs(2);

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn dirs(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn nothing_is_due_until_it_has_been_quiet() {
        let t0 = Instant::now();
        let mut d = Debounce::new(QUIET, MAX, t0);
        assert_eq!(d.wait(t0), None);
        d.push(dirs(&["/a"]), t0);
        assert_eq!(d.wait(t0), Some(QUIET));
        assert_eq!(d.take(t0 + ms(100)), None);
        // Another message pushes the quiet period out.
        d.push(dirs(&["/b"]), t0 + ms(200));
        assert_eq!(d.take(t0 + ms(400)), None);
        let got = d.take(t0 + ms(500));
        assert_eq!(
            got,
            Some(Changed::Some(
                ["/a".into(), "/b".into()].into_iter().collect()
            ))
        );
        // Given once.
        assert_eq!(d.take(t0 + ms(900)), None);
        assert_eq!(d.wait(t0 + ms(900)), None);
    }

    #[test]
    fn constant_changes_are_still_given_by_the_longest_wait() {
        let t0 = Instant::now();
        let mut d = Debounce::new(QUIET, MAX, t0);
        let mut t = t0;
        while t < t0 + MAX {
            d.push(dirs(&["/a"]), t);
            assert_eq!(d.take(t), None);
            t += ms(100);
        }
        assert!(d.take(t0 + MAX).is_some());
    }

    #[test]
    fn a_message_with_no_folders_means_all() {
        let t0 = Instant::now();
        let mut d = Debounce::new(QUIET, MAX, t0);
        d.push(dirs(&["/a"]), t0);
        d.push(vec![], t0);
        assert_eq!(d.take(t0 + QUIET), Some(Changed::All));
        d.push(dirs(&["/c"]), t0 + ms(1000));
        assert_eq!(
            d.take(t0 + ms(1300)),
            Some(Changed::Some(["/c".into()].into_iter().collect()))
        );
    }
}
