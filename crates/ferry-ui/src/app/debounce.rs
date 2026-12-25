//! Gathers the folders said to have changed, and gives them once things have been quiet for a
//! while (or, when changes keep coming, once a longest wait is up), so a busy folder is listed
//! once rather than for each message. For what's shown, the first change after a quiet while is
//! given at once (`at_once`), and only those following it wait. Time is passed in, so it's tested
//! without waiting.

use std::collections::HashSet;
use std::time::{Duration, Instant};

pub(super) struct Debounce {
    quiet: Duration,
    max: Duration,
    /// When the first change not yet given came, and the last.
    first: Option<Instant>,
    last: Instant,
    /// The first change after `quiet` without one given is due at once.
    at_once: bool,
    /// When changes were last given.
    given: Option<Instant>,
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
            at_once: false,
            given: None,
            all: false,
            dirs: HashSet::new(),
        }
    }

    /// The first change after a quiet while is given at once, not after `quiet`.
    pub fn at_once(mut self) -> Self {
        self.at_once = true;
        self
    }

    /// A message of changes (no folders: any of them may have changed).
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
        let at = if self.at_once && self.given.is_none_or(|g| first >= g + self.quiet) {
            first
        } else {
            (self.last + self.quiet).min(first + self.max)
        };
        Some(at.saturating_duration_since(now))
    }

    /// What's gathered, when it's due.
    pub fn take(&mut self, now: Instant) -> Option<Changed> {
        if self.wait(now)? > Duration::ZERO {
            return None;
        }
        self.first = None;
        self.given = Some(now);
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
    fn at_once_gives_the_first_change_and_gathers_the_next() {
        let t0 = Instant::now();
        let mut d = Debounce::new(QUIET, MAX, t0).at_once();
        d.push(dirs(&["/a"]), t0);
        assert_eq!(d.wait(t0), Some(Duration::ZERO));
        assert!(d.take(t0).is_some());
        // Soon after it, changes are gathered as ever.
        d.push(dirs(&["/a"]), t0 + ms(100));
        assert_eq!(d.take(t0 + ms(100)), None);
        d.push(dirs(&["/b"]), t0 + ms(200));
        assert_eq!(d.take(t0 + ms(400)), None);
        assert!(d.take(t0 + ms(500)).is_some());
        // Quiet since: at once again.
        d.push(dirs(&["/c"]), t0 + ms(800));
        assert!(d.take(t0 + ms(800)).is_some());
    }

    #[test]
    fn at_once_lists_a_folder_that_keeps_changing_now_and_then() {
        let t0 = Instant::now();
        let mut d = Debounce::new(QUIET, MAX, t0).at_once();
        let given = (0..60)
            .filter(|i| {
                let t = t0 + ms(i * 100);
                d.push(dirs(&["/a"]), t);
                d.take(t).is_some()
            })
            .count();
        // The first, then one a MAX: not one a message.
        assert_eq!(given, 3);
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
