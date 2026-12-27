//! Files another computer downloads from web addresses itself (`Device::download_from_web`): what's
//! asked of it, and following how its downloads go. They're that computer's: they go on without
//! Ferry, and are found again when it's connected again.

use crate::device::{Device, Result};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// A download to ask for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    pub url: String,
    /// The folder on that computer it goes in.
    pub folder: String,
    /// Empty: the web server's, or else the address's last part.
    pub name: String,
    /// In hex; empty: not checked.
    pub sha256: String,
}

impl Ask {
    /// From what was typed, or what's wrong with it. The computer that downloads checks the rest:
    /// only it can tell where the address leads.
    pub fn typed(
        url: &str,
        folder: &str,
        name: &str,
        sha256: &str,
    ) -> std::result::Result<Ask, String> {
        let url = url.trim();
        if url.is_empty() {
            return Err("Type or paste the address of the file.".into());
        }
        if !is_address(url) {
            return Err(
                "The address starts with https:// or http://, with no spaces in it.".into(),
            );
        }
        let name = name.trim();
        if name.contains(['/', '\\']) || matches!(name, "." | "..") {
            return Err("A name can't have / or \\ in it.".into());
        }
        let sha256: String = sha256.split_whitespace().collect();
        if !sha256.is_empty()
            && (sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err("A SHA-256 is 64 digits and letters from a to f.".into());
        }
        Ok(Ask {
            url: url.into(),
            folder: folder.into(),
            name: name.into(),
            sha256,
        })
    }
}

/// Whether `s` is a web address and nothing else, as a clipboard's text may be.
pub fn is_address(s: &str) -> bool {
    let rest = ["https://", "http://"].iter().find_map(|scheme| {
        let start = s.get(..scheme.len())?;
        start
            .eq_ignore_ascii_case(scheme)
            .then(|| &s[start.len()..])
    });
    rest.is_some_and(|r| {
        !r.is_empty()
            && !r.starts_with('/')
            && s.len() <= 8192
            && !s.chars().any(|c| c.is_whitespace() || c.is_control())
    })
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Waiting,
    Running,
    Finished,
    /// Why.
    Failed(String),
    Cancelled,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Download {
    pub id: String,
    /// Where it goes, an app path.
    pub path: String,
    /// The web server's name.
    pub host: String,
    pub done: u64,
    /// 0: not known.
    pub total: u64,
    pub state: State,
}

impl Download {
    fn over(&self) -> bool {
        !matches!(self.state, State::Waiting | State::Running)
    }
}

/// How a download that was followed came to its end.
#[derive(Clone, Debug, PartialEq)]
pub enum End {
    Over(Download),
    /// That computer no longer knows of it: its fsd was started again.
    Gone(Download),
    /// It couldn't be asked for a long time.
    Unreached(Download),
}

/// What `Follow::run` tells.
#[derive(Clone, Debug, PartialEq)]
pub enum Told {
    Changed,
    Ended(End),
}

/// How long a computer that doesn't answer is asked again, and how long between.
const GIVE_UP: Duration = Duration::from_secs(10 * 60);
const AGAIN: Duration = Duration::from_secs(5);
/// Silences (`QUIET` each) after which the computer is asked anew: one that went away without a
/// word looks the same as one with nothing to tell.
const SILENCES: u32 = 20;
/// How long nothing comes before `Transport::watch_web_downloads` says so.
pub const QUIET: Duration = Duration::from_secs(3);

/// What's known of one computer's downloads.
#[derive(Default)]
struct Track {
    live: Vec<Download>,
    /// Told of since the computer was last asked.
    heard: HashSet<String>,
    /// Those of them that were over and weren't followed: the answer to a start can come after
    /// the news that it's done.
    past: Vec<Download>,
    running: bool,
    /// Why the computer can't be asked now.
    away: Option<String>,
}

impl Track {
    fn asked_anew(&mut self) {
        self.heard.clear();
        self.past.clear();
    }

    fn got(&mut self, d: Download) -> Option<End> {
        self.away = None;
        self.heard.insert(d.id.clone());
        let at = self.live.iter().position(|l| l.id == d.id);
        match (at, d.over()) {
            (Some(at), true) => {
                self.live.remove(at);
                Some(End::Over(d))
            }
            (Some(at), false) => {
                self.live[at] = d;
                None
            }
            (None, true) => {
                self.past.push(d);
                None
            }
            (None, false) => {
                self.live.push(d);
                None
            }
        }
    }

    /// The list has all come: those followed that aren't in it are gone.
    fn listed(&mut self) -> Vec<End> {
        self.away = None;
        let (live, gone) = std::mem::take(&mut self.live)
            .into_iter()
            .partition(|d| self.heard.contains(&d.id));
        self.live = live;
        gone.into_iter().map(End::Gone).collect()
    }

    fn started(&mut self, d: Download) -> Option<End> {
        self.heard.insert(d.id.clone());
        if self.live.iter().any(|l| l.id == d.id) {
            return None;
        }
        if let Some(at) = self.past.iter().position(|p| p.id == d.id) {
            return Some(End::Over(self.past.remove(at)));
        }
        self.live.push(d);
        None
    }
}

/// Follows the downloads of one computer, while there are any.
#[derive(Default)]
pub struct Follow {
    track: Mutex<Track>,
    stop: AtomicBool,
}

impl Follow {
    fn track(&self) -> MutexGuard<'_, Track> {
        self.track.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The downloads waiting or running, and why the computer can't be asked about them now.
    pub fn live(&self) -> (Vec<Download>, Option<String>) {
        let t = self.track();
        (t.live.clone(), t.away.clone())
    }

    /// Follows a download just asked for; how it ended, when that's known already. `run` is to be
    /// called after it.
    pub fn started(&self, d: Download) -> Option<End> {
        self.track().started(d)
    }

    /// Ends `run`, wherever it is: the computer was disconnected.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Follows `dev`'s downloads until none is left, telling `told` of each change, until it says
    /// to stop (false). Returns at once when it runs already. Blocking.
    pub fn run(&self, dev: &Device, told: &mut dyn FnMut(Told) -> bool) {
        if std::mem::replace(&mut self.track().running, true) {
            return;
        }
        let mut since: Option<Instant> = None;
        loop {
            self.track().asked_anew();
            let mut silences = 0;
            let mut told_all = true;
            let r = dev.watch_web_downloads(&mut |d| {
                let ends: Vec<End> = match d {
                    Some(d) => {
                        silences = 0;
                        self.track().got(d).into_iter().collect()
                    }
                    None => {
                        silences += 1;
                        match silences {
                            1 => self.track().listed(),
                            _ => vec![],
                        }
                    }
                };
                since = None;
                told_all = told(Told::Changed) && ends.into_iter().all(|e| told(Told::Ended(e)));
                told_all
                    && !self.stopped()
                    && silences < SILENCES
                    && (silences == 0 || !self.track().live.is_empty())
            });
            let mut t = self.track();
            if !told_all || self.stopped() || t.live.is_empty() {
                t.running = false;
                return;
            }
            let Err(e) = r else { continue };
            if since.get_or_insert_with(Instant::now).elapsed() > GIVE_UP {
                let left = std::mem::take(&mut t.live);
                t.running = false;
                drop(t);
                for d in left {
                    told(Told::Ended(End::Unreached(d)));
                }
                return;
            }
            t.away = Some(e.to_string());
            drop(t);
            told(Told::Changed);
            let again = Instant::now() + AGAIN;
            while Instant::now() < again && !self.stopped() {
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

/// Stops download `id` on `dev`.
pub fn cancel(dev: &Device, id: &str) -> Result<()> {
    dev.cancel_web_download(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(id: &str, state: State) -> Download {
        Download {
            id: id.into(),
            path: format!("/in/{id}"),
            host: "example.com".into(),
            done: 0,
            total: 0,
            state,
        }
    }

    #[test]
    fn an_address_is_told_from_other_text() {
        for yes in [
            "https://a.example/b.zip",
            "HTTP://a.example",
            "http://a/?q=1#x",
        ] {
            assert!(is_address(yes), "{yes}");
        }
        for no in [
            "",
            "https://",
            "https:///x",
            "a.example/b",
            "ftp://a/b",
            "see https://a.example",
            "https://a.example b",
            "https://a.example\nhttps://b.example",
            "é",
        ] {
            assert!(!is_address(no), "{no}");
        }
    }

    #[test]
    fn what_was_typed_is_checked() {
        let a = Ask::typed(" https://a.example/b ", "/in", " c.zip ", "").unwrap();
        assert_eq!((&*a.url, &*a.name), ("https://a.example/b", "c.zip"));
        assert!(Ask::typed("", "/in", "", "").is_err());
        assert!(Ask::typed("a.example", "/in", "", "").is_err());
        assert!(Ask::typed("https://a.example", "/in", "../x", "").is_err());
        assert!(Ask::typed("https://a.example", "/in", "", "abc").is_err());
        let sum = "0A".repeat(32);
        assert_eq!(
            Ask::typed("https://a.example", "/in", "", &format!(" {sum}\n"))
                .unwrap()
                .sha256,
            sum
        );
    }

    #[test]
    fn only_downloads_seen_going_are_told_of_when_they_end() {
        let mut t = Track::default();
        assert_eq!(t.got(d("old", State::Finished)), None);
        assert_eq!(t.got(d("a", State::Running)), None);
        assert_eq!(
            t.got(d("a", State::Finished)),
            Some(End::Over(d("a", State::Finished)))
        );
        assert!(t.live.is_empty());
    }

    #[test]
    fn one_that_is_over_before_its_start_is_answered_is_told_of() {
        let mut t = Track::default();
        t.got(d("a", State::Finished));
        assert_eq!(
            t.started(d("a", State::Waiting)),
            Some(End::Over(d("a", State::Finished)))
        );
        assert!(t.live.is_empty());
        // The other way round, once.
        assert_eq!(t.started(d("b", State::Waiting)), None);
        assert!(t.got(d("b", State::Cancelled)).is_some());
    }

    #[test]
    fn those_a_restarted_computer_does_not_know_are_gone() {
        let mut t = Track::default();
        t.got(d("a", State::Running));
        t.got(d("b", State::Running));
        t.asked_anew();
        t.got(d("b", State::Running));
        assert_eq!(t.started(d("c", State::Waiting)), None);
        assert_eq!(t.listed(), [End::Gone(d("a", State::Running))]);
        assert_eq!(t.live.len(), 2);
    }
}
