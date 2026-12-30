//! Quick open: the files of a folder found by name. They're listed in the background
//! (`ferry_core::walk`) and searched as they come (`ferry_core::quick`), off the UI thread.

use super::{Cmd, PaletteEvent, PaletteView};
use crate::pane::grouped;
use ferry_core::device::Device;
use ferry_core::quick::{Found, Matcher, Paths, Query};
use ferry_core::walk::{self, Batch, Walked};
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::{Context, SharedString, Window};
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The folder looked in: its device, its path, and whether hidden files are shown.
pub struct Source {
    pub src: String,
    pub dev: Arc<Device>,
    pub root: String,
    pub hidden: bool,
}

/// A file listed.
pub(super) struct Row {
    /// Its number among the files.
    id: u32,
    pub(super) label: SharedString,
    /// The bytes of `label` that matched.
    pub(super) marks: Vec<Range<usize>>,
}

fn row(paths: &Paths, query: &Query, matcher: &mut Matcher, id: u32) -> Row {
    let path = paths.get(id);
    Row {
        id,
        // A name can have a new line in it: shown as spaces, as many as keep the marks right.
        label: path
            .chars()
            .map(|c| match c.is_control() {
                true => " ".repeat(c.len_utf8()),
                false => c.to_string(),
            })
            .collect::<String>()
            .into(),
        marks: matcher.marks(query, path),
    }
}

/// What the listing sends.
enum Step {
    Files(Batch),
    End(Result<Walked, String>),
}

pub(super) struct Quick {
    src: String,
    dev: Arc<Device>,
    root: String,
    paths: Paths,
    /// How the listing ended; None while it goes on.
    end: Option<Result<Walked, String>>,
    stop_listing: Arc<AtomicBool>,
    /// While a search runs: what stops it. One runs at a time.
    searching: Option<Arc<AtomicBool>>,
    /// The last search shown.
    found: Option<Arc<Found>>,
    pub(super) rows: Vec<Row>,
    /// The file moved to with the keys, which stays picked as more come.
    picked: Option<u32>,
    /// Enter pressed before what's typed was searched for: the first found is opened.
    open: bool,
}

impl Drop for Quick {
    fn drop(&mut self) {
        self.stop_listing.store(true, Ordering::Relaxed);
        if let Some(stop) = &self.searching {
            stop.store(true, Ordering::Relaxed);
        }
    }
}

impl PaletteView {
    /// Quick open: the palette finding a file of a folder by its name, `hint` saying which
    /// folder.
    pub fn quick(hint: String, from: Source, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::new(vec![], window, cx);
        this.field.update(cx, |f, _| f.set_hint(&hint));
        this.special = None;
        let stop = Arc::new(AtomicBool::new(false));
        this.quick = Some(Quick {
            src: from.src.clone(),
            dev: from.dev.clone(),
            root: from.root.clone(),
            paths: Paths::default(),
            end: None,
            stop_listing: stop.clone(),
            searching: None,
            found: None,
            rows: vec![],
            picked: None,
            open: false,
        });
        this.quick_status();
        this.list(from, stop, cx);
        this
    }

    /// Lists the folder's files in the background, taking them as they come.
    fn list(&mut self, from: Source, stop: Arc<AtomicBool>, cx: &mut Context<Self>) {
        let (tx, mut rx) = mpsc::unbounded();
        cx.background_executor()
            .spawn(async move {
                let Source {
                    src,
                    dev,
                    root,
                    hidden,
                } = from;
                let emit = |batch| {
                    let _ = tx.unbounded_send(Step::Files(batch));
                };
                // The computer's folders are read side by side; a device's, an archive's and
                // Windows' list of drives through the device.
                let on_disk = src == "pc"
                    && !ferry_core::inside::is_inside(&root)
                    && !ferry_core::platform::lists_drives(&root);
                let end = if on_disk {
                    walk::on_disk(&root, walk::Options::quick(hidden), &stop, &emit)
                } else {
                    walk::through(&dev, &root, hidden, &stop, &emit)
                };
                let _ = tx.unbounded_send(Step::End(end));
            })
            .detach();
        cx.spawn(async move |this, cx| {
            while let Some(step) = rx.next().await {
                let mut steps = vec![step];
                while let Ok(step) = rx.try_recv() {
                    steps.push(step);
                }
                if this.update(cx, |this, cx| this.listed(steps, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn listed(&mut self, steps: Vec<Step>, cx: &mut Context<Self>) {
        let Some(q) = &mut self.quick else {
            return;
        };
        for step in steps {
            match step {
                Step::Files(batch) => q.paths.push(batch),
                Step::End(end) => q.end = Some(end),
            }
        }
        self.search(cx);
        self.quick_status();
        cx.notify();
    }

    /// The text typed changed: a search under way is for the old one.
    pub(super) fn filter_quick(&mut self, cx: &mut Context<Self>) {
        let Some(q) = &mut self.quick else {
            return;
        };
        if let Some(stop) = q.searching.take() {
            stop.store(true, Ordering::Relaxed);
        }
        q.picked = None;
        q.open = false;
        // What's listed stays until the new results come.
        self.search(cx);
        self.quick_status();
        cx.notify();
    }

    fn typed(&self, cx: &Context<Self>) -> Query {
        Query::new(self.field.read(cx).text(), ferry_core::platform::BACKSLASH)
    }

    /// Searches the files listed for what's typed, unless that's shown already or a search
    /// runs: it asks again when it's done.
    fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.typed(cx);
        let Some(q) = &mut self.quick else {
            return;
        };
        let done = |f: &Arc<Found>| *f.query() == query && f.seen() == q.paths.len();
        if q.searching.is_some() || q.found.as_ref().is_some_and(done) {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        q.searching = Some(stop.clone());
        let (paths, last, stopped) = (q.paths.clone(), q.found.clone(), stop.clone());
        let task = cx.background_executor().spawn(async move {
            let found = ferry_core::quick::search(&paths, &query, last.as_deref(), &stopped)?;
            let mut matcher = Matcher::default();
            let rows: Vec<Row> = found
                .best
                .iter()
                .map(|h| row(&paths, &query, &mut matcher, h.id))
                .collect();
            Some((found, rows))
        });
        cx.spawn(async move |this, cx| {
            let out = task.await;
            let _ = this.update(cx, |this, cx| {
                // Stopped: another is for what's typed now.
                if !stop.load(Ordering::Relaxed)
                    && let Some((found, rows)) = out
                {
                    this.show_found_files(found, rows, cx);
                }
            });
        })
        .detach();
    }

    fn show_found_files(&mut self, found: Found, mut rows: Vec<Row>, cx: &mut Context<Self>) {
        let at = self.at;
        let Some(q) = &mut self.quick else {
            return;
        };
        q.searching = None;
        let new_text = q.found.as_ref().is_none_or(|f| f.query() != found.query());
        self.at = 0;
        match q.picked.filter(|&id| found.finds(id)) {
            // The one picked stays picked, wherever it went: at the end when it's no longer
            // among the best.
            Some(id) => match rows.iter().position(|r| r.id == id) {
                Some(i) => self.at = i,
                None => {
                    self.at = rows.len();
                    rows.push(row(&q.paths, found.query(), &mut Matcher::default(), id));
                }
            },
            None => q.picked = None,
        }
        q.rows = rows;
        // Enter waits on while no file has come to be searched.
        let open = q.open && (found.seen() > 0 || q.end.is_some());
        q.open &= !open;
        q.found = Some(Arc::new(found));
        if (new_text && q.picked.is_none()) || self.at != at {
            self.scroll
                .scroll_to_item(self.at, gpui::ScrollStrategy::Top);
        }
        // For what's been listed since it started.
        self.search(cx);
        if open {
            self.run_quick(cx);
        }
        self.quick_status();
        cx.notify();
    }

    /// The row moved to with the keys.
    pub(super) fn pick(&mut self) {
        if let Some(q) = &mut self.quick {
            q.picked = q.rows.get(self.at).map(|r| r.id);
        }
    }

    /// Enter: the file picked, once what's shown is for what's typed.
    pub(super) fn run_quick(&mut self, cx: &mut Context<Self>) {
        let query = self.typed(cx);
        let at = self.at;
        let Some(q) = &mut self.quick else {
            return;
        };
        let none_yet = |f: &Arc<Found>| f.seen() == 0 && q.end.is_none();
        if q.found
            .as_ref()
            .is_none_or(|f| *f.query() != query || none_yet(f))
        {
            q.open = true;
            return;
        }
        self.open_row(at, cx);
    }

    /// Opens the file of row `i`.
    pub(super) fn open_row(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(q) = &self.quick else {
            return;
        };
        let Some(r) = q.rows.get(i) else {
            return;
        };
        let path = format!("{}/{}", q.root.trim_end_matches('/'), q.paths.get(r.id));
        cx.emit(PaletteEvent::Run(Cmd::Open(
            q.src.clone(),
            q.dev.clone(),
            path,
        )));
    }

    /// The line above the files: how far the listing is, or why there's nothing.
    fn quick_status(&mut self) {
        let Some(q) = &self.quick else {
            return;
        };
        let none = q.rows.is_empty()
            && q.found
                .as_ref()
                .is_some_and(|f| !f.query().is_empty() && f.seen() == q.paths.len());
        let files = q.paths.len();
        self.finding = match &q.end {
            None => {
                let reading = match files {
                    0 => "Reading the folder…".to_string(),
                    1 => "Reading the folder… 1 file".to_string(),
                    n => format!("Reading the folder… {} files", grouped(n.into())),
                };
                Some(if none {
                    format!("Nothing matches yet. {reading}")
                } else {
                    reading
                })
            }
            Some(Err(e)) => Some(format!("Can't read this folder: {e}")),
            Some(Ok(walked)) => {
                let mut says = vec![];
                if files == 0 {
                    says.push("No files here.".to_string());
                } else if none {
                    says.push("Nothing matches.".to_string());
                }
                if walked.limited {
                    says.push(format!(
                        "Only the first {} files are looked through.",
                        grouped(files.into())
                    ));
                }
                (!says.is_empty()).then(|| says.join(" "))
            }
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;

    fn set_up(name: &str, files: &[&str], cx: &mut TestAppContext) -> (PathBuf, Source) {
        let dir = std::env::temp_dir().join(format!("ferry-quick-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for f in files {
            let p = dir.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        }
        cx.update(|cx| {
            cx.set_global(crate::theme::Theme::new(
                gpui::WindowAppearance::Light,
                Default::default(),
            ));
            cx.set_global(crate::settings::Prefs::default());
            crate::keys::bind_all(&Default::default(), cx);
        });
        let from = Source {
            src: "pc".into(),
            dev: Arc::new(Device::new(Box::new(ferry_core::local::Local))),
            root: ferry_core::platform::app_path(&dir),
            hidden: false,
        };
        (dir, from)
    }

    fn draw(cx: &mut VisualTestContext) {
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.simulate_next_frame(cx);
                window.refresh();
                window.draw(cx).clear(cx)
            });
        }
    }

    type View<'a> = (Entity<PaletteView>, &'a mut VisualTestContext);

    /// Quick open on its own, and the paths it asks to open.
    fn view(from: Source, cx: &mut TestAppContext) -> (View<'_>, Rc<RefCell<Vec<String>>>) {
        let (v, cx) =
            cx.add_window_view(|window, cx| PaletteView::quick("A file".into(), from, window, cx));
        let opened = Rc::new(RefCell::new(vec![]));
        let got = opened.clone();
        cx.update(|_, cx| {
            cx.subscribe(&v, move |_, ev: &PaletteEvent, _| {
                if let PaletteEvent::Run(Cmd::Open(_, _, path)) = ev {
                    got.borrow_mut().push(path.clone());
                }
            })
            .detach()
        });
        draw(cx);
        ((v, cx), opened)
    }

    fn labels(v: &Entity<PaletteView>, cx: &mut VisualTestContext) -> Vec<String> {
        v.read_with(cx, |v, _| {
            let q = v.quick.as_ref().unwrap();
            q.rows.iter().map(|r| r.label.to_string()).collect()
        })
    }

    fn picked(v: &Entity<PaletteView>, cx: &mut VisualTestContext) -> String {
        let at = v.read_with(cx, |v, _| v.at);
        labels(v, cx)[at].clone()
    }

    fn says(v: &Entity<PaletteView>, cx: &mut VisualTestContext) -> String {
        v.read_with(cx, |v, _| v.finding.clone().unwrap_or_default())
    }

    fn come(v: &Entity<PaletteView>, paths: &[&str], cx: &mut VisualTestContext) {
        let mut batch = Batch::default();
        paths.iter().for_each(|p| batch.push(p));
        v.update(cx, |v, cx| v.listed(vec![Step::Files(batch)], cx));
        draw(cx);
    }

    #[gpui::test]
    fn files_are_found_marked_and_opened(cx: &mut TestAppContext) {
        let (dir, from) = set_up(
            "found",
            &["src/code.rs", "src/pane/mod.rs", ".env", "target/code", "b"],
            cx,
        );
        let root = from.root.clone();
        let ((v, cx), opened) = view(from, cx);
        assert_eq!(labels(&v, cx), ["b", "src/code.rs", "src/pane/mod.rs"]);
        assert_eq!(says(&v, cx), "");
        cx.simulate_input("cod");
        draw(cx);
        // The second has the letters too, spread out.
        assert_eq!(labels(&v, cx), ["src/code.rs", "src/pane/mod.rs"]);
        let marks = v.read_with(cx, |v, _| v.quick.as_ref().unwrap().rows[0].marks.clone());
        assert_eq!(marks, vec![4..7]);
        cx.simulate_keystrokes("enter");
        draw(cx);
        assert_eq!(*opened.borrow(), [format!("{root}/src/code.rs")]);
        cx.simulate_input("zzz");
        draw(cx);
        assert_eq!(says(&v, cx), "Nothing matches.");
        assert!(labels(&v, cx).is_empty());
        cx.simulate_keystrokes("enter down up tab");
        draw(cx);
        assert_eq!(opened.borrow().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[gpui::test]
    fn enter_before_the_results_opens_the_first_of_them(cx: &mut TestAppContext) {
        let (dir, from) = set_up("early", &["aaa", "main.rs"], cx);
        let root = from.root.clone();
        let ((v, cx), opened) = view(from, cx);
        // Typed and entered before the search has run.
        v.update(cx, |v, cx| {
            v.field.update(cx, |f, cx| f.set_text("main", cx));
            v.filter("main", cx);
            v.run(cx);
        });
        assert!(opened.borrow().is_empty());
        draw(cx);
        assert_eq!(*opened.borrow(), [format!("{root}/main.rs")]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[gpui::test]
    fn enter_before_any_file_waits_for_them(cx: &mut TestAppContext) {
        let (dir, from) = set_up("waits", &[], cx);
        let ((v, cx), opened) = view(from, cx);
        v.update(cx, |v, _| v.quick.as_mut().unwrap().end = None);
        cx.simulate_input("main");
        cx.simulate_keystrokes("enter");
        draw(cx);
        assert!(opened.borrow().is_empty());
        come(&v, &["main.rs"], cx);
        assert_eq!(opened.borrow().len(), 1);
        // Once only.
        come(&v, &["x/main.rs"], cx);
        assert_eq!(opened.borrow().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[gpui::test]
    fn what_was_picked_stays_picked_as_files_come(cx: &mut TestAppContext) {
        let (dir, from) = set_up("stays", &[], cx);
        let ((v, cx), opened) = view(from, cx);
        assert_eq!(says(&v, cx), "No files here.");
        // As if the listing still went on.
        v.update(cx, |v, _| v.quick.as_mut().unwrap().end = None);
        cx.simulate_input("main");
        come(&v, &["x/y/main_one.rs", "x/y/main_two.rs"], cx);
        assert_eq!(says(&v, cx), "Reading the folder… 2 files");
        // Not moved: the first stays picked, whichever it is.
        come(&v, &["x/main.rs"], cx);
        assert_eq!(picked(&v, cx), "x/main.rs");
        cx.simulate_keystrokes("down");
        let mine = picked(&v, cx);
        come(&v, &["main.rs"], cx);
        assert_eq!(picked(&v, cx), mine);
        assert_eq!(labels(&v, cx)[0], "main.rs");
        // Pushed out of the best: still there, and picked.
        let more: Vec<String> = (0..300).map(|i| format!("main{i}")).collect();
        come(&v, &more.iter().map(String::as_str).collect::<Vec<_>>(), cx);
        assert_eq!(picked(&v, cx), mine);
        assert_eq!(labels(&v, cx).len(), ferry_core::quick::BEST + 1);
        cx.simulate_keystrokes("enter");
        draw(cx);
        assert!(opened.borrow()[0].ends_with(&mine));
        // Another text: from the top.
        cx.simulate_input(".");
        draw(cx);
        assert_eq!(v.read_with(cx, |v, _| v.at), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[gpui::test]
    fn a_limit_is_said(cx: &mut TestAppContext) {
        let (dir, from) = set_up("limit", &["a"], cx);
        let ((v, cx), _) = view(from, cx);
        v.update(cx, |v, cx| {
            v.listed(
                vec![Step::End(Ok(Walked {
                    limited: true,
                    unread: 0,
                }))],
                cx,
            )
        });
        assert_eq!(says(&v, cx), "Only the first 1 files are looked through.");
        cx.simulate_input("q");
        draw(cx);
        assert_eq!(
            says(&v, cx),
            "Nothing matches. Only the first 1 files are looked through."
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[gpui::test]
    fn odd_and_long_names_are_drawn(cx: &mut TestAppContext) {
        let (dir, from) = set_up("odd", &[], cx);
        let ((v, cx), _) = view(from, cx);
        let long = format!("{}/é\u{301}日本👩‍👩‍👧.txt", "Ünïcode 日本/".repeat(20));
        come(
            &v,
            &[&long, "two\nlines\u{85}é.txt", "a\tb/c\r\nd", "\u{202e}x"],
            cx,
        );
        for typed in ["", "é", "日 txt", "x", "lines é"] {
            v.update(cx, |v, cx| {
                v.field.update(cx, |f, cx| f.set_text(typed, cx));
                v.filter(typed, cx);
            });
            draw(cx);
            v.read_with(cx, |v, _| {
                let rows = &v.quick.as_ref().unwrap().rows;
                assert!(!rows.is_empty(), "{typed:?}");
                for r in rows {
                    assert!(!r.label.contains(char::is_control));
                    for m in &r.marks {
                        assert!(r.label.get(m.clone()).is_some(), "{:?} {m:?}", r.label);
                    }
                }
            });
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[gpui::test]
    fn closing_stops_the_listing_and_the_search(cx: &mut TestAppContext) {
        let (dir, from) = set_up("closed", &["a"], cx);
        let cx = cx.add_empty_window();
        let v = cx.update(|window, cx| {
            cx.new(|cx| PaletteView::quick("A file".into(), from, window, cx))
        });
        let (listing, searching) = v.update(cx, |v, cx| {
            v.filter("a", cx);
            v.search(cx);
            let q = v.quick.as_mut().unwrap();
            let searching = q.searching.get_or_insert_default().clone();
            (q.stop_listing.clone(), searching)
        });
        drop(v);
        cx.update(|_, _| {});
        cx.run_until_parked();
        assert!(listing.load(Ordering::Relaxed));
        assert!(searching.load(Ordering::Relaxed));
        let _ = std::fs::remove_dir_all(dir);
    }
}
