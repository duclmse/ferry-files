//! How many small files are copied at once while a copy runs: as many as the disks take, fewer
//! while the computer is busy, so that copying leaves it usable.

use crate::platform;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Never fewer than this for a busy computer: what every fast disk was given before.
const LEAST: usize = 4;
/// How often the computer is looked at.
const EVERY: Duration = Duration::from_millis(250);

pub(super) struct Pace {
    most: usize,
    now: AtomicUsize,
    /// When it was last looked at, and the processors' times then. None: the number stays.
    last: Option<Mutex<(Instant, platform::CpuTimes)>>,
}

impl Pace {
    /// `most` at once. With `gives_way`, fewer while the computer is busy, where the system says
    /// how busy it is and there is anything to give up.
    pub fn new(most: usize, gives_way: bool) -> Pace {
        let last = (gives_way && most > LEAST)
            .then(platform::cpu_times)
            .flatten()
            .map(|t| Mutex::new((Instant::now(), t)));
        Pace {
            most,
            now: AtomicUsize::new(most),
            last,
        }
    }

    /// Whether thread `n` (from 0) may take another file. Thread 0 always may.
    pub fn lets(&self, n: usize) -> bool {
        n < self.now.load(Ordering::Relaxed).max(1)
    }

    /// Looks at the computer again, if it's time to. Called between files, by any thread.
    pub fn look(&self) {
        // Another thread looking already is enough.
        let Some(mut last) = self.last.as_ref().and_then(|l| l.try_lock().ok()) else {
            return;
        };
        if last.0.elapsed() < EVERY {
            return;
        }
        let Some(t) = platform::cpu_times() else {
            return;
        };
        let cpu = t.busy_since(&last.1);
        *last = (Instant::now(), t);
        let now = self.now.load(Ordering::Relaxed);
        let to = next(now, self.most, cpu, platform::memory_used());
        self.now.store(to, Ordering::Relaxed);
    }
}

/// How many at once after `now`, with the processors `cpu` percent busy and `memory` percent of
/// the memory used: half as many when either runs short, two more when there's room again. In
/// between it stays, so it doesn't swing.
fn next(now: usize, most: usize, cpu: Option<u32>, memory: Option<u32>) -> usize {
    let (cpu, memory) = (cpu.unwrap_or(0), memory.unwrap_or(0));
    if cpu >= 90 || memory >= 92 {
        (now / 2).max(LEAST).min(most)
    } else if cpu < 75 && memory < 88 {
        (now + 2).min(most)
    } else {
        now
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_busy_computer_gets_fewer_at_once_and_an_idle_one_more_again() {
        // Down at once, to what it always was, and no further.
        assert_eq!(next(16, 16, Some(95), Some(40)), 8);
        assert_eq!(next(8, 16, Some(100), Some(40)), 4);
        assert_eq!(next(4, 16, Some(100), Some(99)), 4);
        // Memory running short does it too.
        assert_eq!(next(16, 16, Some(10), Some(95)), 8);
        // It stays between the two, and comes back slowly.
        assert_eq!(next(8, 16, Some(80), Some(40)), 8);
        assert_eq!(next(8, 16, Some(20), Some(90)), 8);
        assert_eq!(next(8, 16, Some(20), Some(40)), 10);
        assert_eq!(next(15, 16, Some(20), Some(40)), 16);
        // Not known: as an idle one.
        assert_eq!(next(6, 8, None, None), 8);
        // Never more than the disk takes, and a thread is always left.
        assert_eq!(next(2, 2, Some(100), None), 2);
        assert!(Pace::new(0, true).lets(0));
    }

    #[test]
    fn a_number_asked_for_stays() {
        let p = Pace::new(16, false);
        p.look();
        assert!(p.last.is_none() && p.lets(15) && !p.lets(16));
        // One no bigger than the least has nothing to give up.
        assert!(Pace::new(LEAST, true).last.is_none());
    }
}
