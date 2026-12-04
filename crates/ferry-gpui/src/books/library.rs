//! The Library panel (the Tauri app's `src/app/books.rs`): every EPUB under the pane's folder,
//! with its title and authors, filtered by what's typed; Check, Make smaller and Open on one, and
//! on the books picked, one after another: Check, Change info… and Make smaller…, until done or
//! stopped. Changes go through `Device::write`, which backs each book up first.

use super::*;
use crate::scrollbar::Scrollbars;
use ferry_core::books::batch::Change;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// What one book's turn of a batch gave: its note (and whether it's good news), whether it
/// counts (changed, or a copy made), and a folder whose listing changed.
struct Turn {
    text: String,
    ok: bool,
    counts: bool,
    changed_dir: Option<String>,
}

/// How often, at most, reading the books' info redraws the list.
const INFO_REDRAW: Duration = Duration::from_millis(100);

/// What the filter looks in for a book: its file name, title and authors, in lower case, one to
/// a line (so a word can't run across two).
fn haystack(e: &Entry, info: Option<&Result<Info, String>>) -> String {
    let mut s = e.name.to_lowercase();
    if let Some(Ok(i)) = info {
        s.push('\n');
        s.push_str(&i.title.to_lowercase());
        for c in &i.creators {
            s.push('\n');
            s.push_str(&c.to_lowercase());
        }
    }
    s
}

/// The places in `books` of those whose haystack holds `q` (lower case); all when `q` is empty.
fn filter_indices(books: &[Entry], hay: &HashMap<String, String>, q: &str) -> Vec<usize> {
    if q.is_empty() {
        return (0..books.len()).collect();
    }
    (0..books.len())
        .filter(|&i| hay.get(&books[i].path).is_some_and(|h| h.contains(q)))
        .collect()
}

/// The filter's words and `view_gen`, and the places of the books they let through.
type ShownView = ((String, u64), Rc<Vec<usize>>);

type Job = Arc<dyn Fn(&Device, &Entry) -> Turn + Send + Sync>;

/// The form shown above the list.
enum Form {
    /// Authors, language, publisher, subjects to add.
    Change([Entity<TextField>; 4]),
    /// Longest side of pictures, photo quality.
    Shrink([Entity<TextField>; 2]),
}

fn names(s: &str) -> Vec<String> {
    s.split(';')
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect()
}

/// The Make smaller form's numbers: the longest side of pictures and the photo quality.
fn shrink_settings(side: &str, quality: &str) -> Result<(u32, u8), String> {
    let side = match side.trim().parse::<u32>() {
        Ok(n) if (100..=10_000).contains(&n) => n,
        _ => return Err("The longest side must be a whole number from 100 to 10000.".into()),
    };
    let quality = match quality.trim().parse::<u8>() {
        Ok(n) if (30..=95).contains(&n) => n,
        _ => return Err("The photo quality must be a whole number from 30 to 95.".into()),
    };
    Ok((side, quality))
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

pub enum LibraryEvent {
    Close,
    /// Open this book in the active pane.
    Open(Entry),
    /// A copy was made in this folder: panes showing it list it again.
    Changed(String),
}

pub struct LibraryView {
    src: String,
    dev: Arc<Device>,
    dir: String,
    books: Option<Vec<Entry>>,
    complete: bool,
    infos: HashMap<String, Result<Info, String>>,
    /// Bumped when a book's info is forgotten (it changed), so a read begun before is dropped.
    info_rev: HashMap<String, u64>,
    /// Each book's name, title and authors in lower case, to filter by without lowering them
    /// again on each draw.
    hay: HashMap<String, String>,
    /// Bumped when the books or what `hay` holds change; with the filter's words it keys `view`.
    view_gen: u64,
    /// The places of the books shown, for the filter and `view_gen` they were made for.
    view: Option<ShownView>,
    /// Each book's check, once asked for.
    checks: HashMap<String, Result<Vec<Issue>, String>>,
    note: Option<(String, bool)>,
    filter: Entity<TextField>,
    _filter_sub: Subscription,
    /// The books picked (paths), and each one's note from the last batch.
    picked: HashSet<String>,
    notes: HashMap<String, (String, bool)>,
    form: Option<Form>,
    /// The batch running: what it's doing ("Checking 3 of 10: name"); Stop asks it to end.
    busy: Option<String>,
    stop: bool,
}

impl EventEmitter<LibraryEvent> for LibraryView {}

impl LibraryView {
    pub fn new(
        src: String,
        dev: Arc<Device>,
        dir: String,
        hidden: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let (d, at) = (dev.clone(), dir.clone());
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { lib::library(&d, &at, hidden) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.complete = found.complete;
                this.hay = found
                    .entries
                    .iter()
                    .map(|e| (e.path.clone(), haystack(e, None)))
                    .collect();
                this.view_gen += 1;
                this.books = Some(found.entries.clone());
                cx.notify();
                this.read_infos(found.entries, cx);
            });
        })
        .detach();
        let filter = cx.new(|cx| {
            let mut f = TextField::new("", 0..0, cx);
            f.set_hint("Filter by title, author or file name");
            f
        });
        let _filter_sub = cx.subscribe(&filter, |_, _, _: &FieldEvent, cx| cx.notify());
        LibraryView {
            src,
            dev,
            dir,
            books: None,
            complete: true,
            infos: HashMap::new(),
            info_rev: HashMap::new(),
            hay: HashMap::new(),
            view_gen: 0,
            view: None,
            checks: HashMap::new(),
            note: None,
            filter,
            _filter_sub,
            picked: HashSet::new(),
            notes: HashMap::new(),
            form: None,
            busy: None,
            stop: false,
        }
    }

    /// The places in `books` the filter lets through, kept until the filter, the books or their
    /// info change.
    fn shown(&mut self, cx: &App) -> Rc<Vec<usize>> {
        let q = self.filter.read(cx).text().trim().to_lowercase();
        let key = (q, self.view_gen);
        if let Some((k, v)) = &self.view {
            if *k == key {
                return v.clone();
            }
        }
        let books = self.books.as_deref().unwrap_or_default();
        let v = Rc::new(filter_indices(books, &self.hay, &key.0));
        self.view = Some((key, v.clone()));
        v
    }

    /// The picked books, in the list's order.
    fn targets(&self) -> Vec<Entry> {
        self.books
            .iter()
            .flatten()
            .filter(|e| self.picked.contains(&e.path))
            .cloned()
            .collect()
    }

    fn toggle_pick(&mut self, path: String, cx: &mut Context<Self>) {
        if !self.picked.remove(&path) {
            self.picked.insert(path);
        }
        cx.notify();
    }

    /// Picks every book shown, or none when some are picked.
    fn pick_all(&mut self, cx: &mut Context<Self>) {
        if self.picked.is_empty() {
            let shown = self.shown(cx);
            let books = self.books.as_deref().unwrap_or_default();
            self.picked = shown.iter().map(|&i| books[i].path.clone()).collect();
        } else {
            self.picked.clear();
        }
        cx.notify();
    }

    /// Runs `job` on each picked book in turn, in the background, noting each one's outcome;
    /// then says `done(counted, tried)`. Books whose info changed are read again.
    fn run(
        &mut self,
        verb: &'static str,
        job: Job,
        done: fn(usize, usize) -> String,
        cx: &mut Context<Self>,
    ) {
        let books = self.targets();
        if books.is_empty() || self.busy.is_some() {
            if books.is_empty() {
                self.note = Some(("Pick books to work on first.".into(), true));
                cx.notify();
            }
            return;
        }
        self.form = None;
        self.note = None;
        self.stop = false;
        let n = books.len();
        let dev = self.dev.clone();
        cx.spawn(async move |this, cx| {
            let (mut tried, mut counted) = (0, 0);
            let mut reread = vec![];
            for (i, e) in books.into_iter().enumerate() {
                let go = this.update(cx, |this, cx| {
                    this.busy = Some(format!("{verb} {} of {n}: {}", i + 1, e.name));
                    cx.notify();
                    !this.stop
                });
                if !go.unwrap_or(false) {
                    break;
                }
                let (d, j, e2) = (dev.clone(), job.clone(), e.clone());
                let turn = cx
                    .background_executor()
                    .spawn(async move { j(&d, &e2) })
                    .await;
                tried += 1;
                if turn.counts {
                    counted += 1;
                    reread.push(e.clone());
                }
                let _ = this.update(cx, |this, cx| {
                    this.checks.remove(&e.path);
                    this.notes.insert(e.path.clone(), (turn.text, turn.ok));
                    if let Some(dir) = turn.changed_dir {
                        cx.emit(LibraryEvent::Changed(dir));
                    }
                    cx.notify();
                });
            }
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                this.note = Some((done(counted, tried), false));
                for e in &reread {
                    this.infos.remove(&e.path);
                    this.hay.insert(e.path.clone(), haystack(e, None));
                    this.view_gen += 1;
                    *this.info_rev.entry(e.path.clone()).or_default() += 1;
                }
                this.read_infos(reread, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn check_picked(&mut self, cx: &mut Context<Self>) {
        let job: Job = Arc::new(|dev, e| match lib::check(dev, &e.path) {
            Ok(is) => {
                let serious = is.iter().filter(|i| i.serious).count();
                let text = match (serious, is.len()) {
                    (_, 0) => "No problems found.".to_string(),
                    (0, n) => format!("{} minor.", plural(n, "issue", "issues")),
                    (s, n) => format!(
                        "{} (and {} minor): {}",
                        plural(s, "problem", "problems"),
                        n - s,
                        is.iter()
                            .filter(|i| i.serious)
                            .map(|i| i.text.as_str())
                            .collect::<Vec<_>>()
                            .join(" · ")
                    ),
                };
                Turn {
                    text,
                    ok: serious == 0,
                    counts: false,
                    changed_dir: None,
                }
            }
            Err(err) => Turn {
                text: err,
                ok: false,
                counts: false,
                changed_dir: None,
            },
        });
        self.run(
            "Checking",
            job,
            |_, n| format!("Checked {}.", plural(n, "book", "books")),
            cx,
        );
    }

    fn open_form(&mut self, shrink: bool, cx: &mut Context<Self>) {
        if self.picked.is_empty() || self.busy.is_some() {
            self.note = Some(("Pick books to work on first.".into(), true));
            cx.notify();
            return;
        }
        let field = |text: &str, hint: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut f = TextField::new(text, text.len()..text.len(), cx);
                f.set_hint(hint);
                f
            })
        };
        self.form = Some(if shrink {
            Form::Shrink([field("1600", "1600", cx), field("80", "80", cx)])
        } else {
            Form::Change([
                field("", "Ann Smith; Bob Jones (replaces the authors)", cx),
                field("", "en", cx),
                field("", "", cx),
                field("", "Fiction; Poetry", cx),
            ])
        });
        self.note = None;
        cx.notify();
    }

    fn submit_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.form else {
            return;
        };
        let get = |f: &Entity<TextField>| f.read(cx).text().trim().to_string();
        match form {
            Form::Change(f) => {
                let some = |s: String| (!s.is_empty()).then_some(s);
                let authors = names(&get(&f[0]));
                let c = Change {
                    creators: (!authors.is_empty()).then_some(authors),
                    language: some(get(&f[1])),
                    publisher: some(get(&f[2])),
                    add_subjects: names(&get(&f[3]).replace(',', ";")),
                };
                if c.creators.is_none()
                    && c.language.is_none()
                    && c.publisher.is_none()
                    && c.add_subjects.is_empty()
                {
                    self.note = Some((
                        "Fill in at least one field. Empty fields are left as they are.".into(),
                        true,
                    ));
                    cx.notify();
                    return;
                }
                let job: Job = Arc::new(move |dev, e| match lib::change(dev, &e.path, &c) {
                    Ok((true, _)) => Turn {
                        text: "Info changed. The old file is backed up.".into(),
                        ok: true,
                        counts: true,
                        changed_dir: None,
                    },
                    Ok((false, _)) => Turn {
                        text: "Already had this info.".into(),
                        ok: true,
                        counts: false,
                        changed_dir: None,
                    },
                    Err(err) => Turn {
                        text: err,
                        ok: false,
                        counts: false,
                        changed_dir: None,
                    },
                });
                self.run(
                    "Changing",
                    job,
                    |k, n| format!("Changed {k} of {}.", plural(n, "book", "books")),
                    cx,
                );
            }
            Form::Shrink(f) => {
                let (side, quality) = match shrink_settings(&get(&f[0]), &get(&f[1])) {
                    Ok(v) => v,
                    Err(e) => {
                        self.note = Some((e, true));
                        cx.notify();
                        return;
                    }
                };
                let job: Job =
                    Arc::new(
                        move |dev, e| match lib::shrink(dev, &e.path, side, quality) {
                            Ok((s, Some(to))) => Turn {
                                text: format!(
                                    "{} → {} ({} made smaller): saved as {}.",
                                    crate::folder::human_size(s.before),
                                    crate::folder::human_size(s.after),
                                    plural(s.images as usize, "image", "images"),
                                    ferry_core::device::basename(&to)
                                ),
                                ok: true,
                                counts: true,
                                changed_dir: Some(ferry_core::device::dirname(&to)),
                            },
                            Ok((_, None)) => Turn {
                                text: "Already as small as it gets: no copy made.".into(),
                                ok: true,
                                counts: false,
                                changed_dir: None,
                            },
                            Err(err) => Turn {
                                text: err,
                                ok: false,
                                counts: false,
                                changed_dir: None,
                            },
                        },
                    );
                self.run(
                    "Shrinking",
                    job,
                    |k, n| {
                        format!(
                            "Made {} from {n}. The books themselves are unchanged.",
                            plural(k, "smaller copy", "smaller copies")
                        )
                    },
                    cx,
                );
            }
        }
    }

    /// The Change info… or Make smaller… form.
    fn form_view(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let t = theme(cx);
        let form = self.form.as_ref()?;
        let n = self.picked.len();
        let row = |label: &'static str, f: &Entity<TextField>| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .child(div().w(px(240.)).text_color(t.muted).child(label))
                .child(div().flex_1().flex().flex_col().child(f.clone()))
        };
        let (about, rows, ok): (String, Vec<_>, &'static str) = match form {
            Form::Change(f) => (
                format!(
                    "Sets these on the {} picked; empty fields stay as they are. Each book is backed up first.",
                    plural(n, "book", "books")
                ),
                vec![
                    row("Authors", &f[0]),
                    row("Language", &f[1]),
                    row("Publisher", &f[2]),
                    row("Add subjects", &f[3]),
                ],
                "Change",
            ),
            Form::Shrink(f) => (
                "Saves “… (smaller).epub” next to each book, with big pictures scaled down and photos at the quality below. The books aren't changed.".into(),
                vec![
                    row("Longest side of pictures (pixels)", &f[0]),
                    row("Photo quality (30–95)", &f[1]),
                ],
                "Make copies",
            ),
        };
        let fields = match form {
            Form::Change(f) => f.to_vec(),
            Form::Shrink(f) => f.to_vec(),
        };
        Some(
            crate::text_field::tab_between(div(), fields)
                .mx_3()
                .my_2()
                .p_3()
                .rounded(crate::theme::size::r8())
                .bg(t.hover)
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_sm().child(about))
                .children(rows)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap_2()
                        .child(word_button(
                            "library-form-cancel",
                            None,
                            "Cancel",
                            false,
                            t,
                            cx.listener(|this, _, _, cx| {
                                this.form = None;
                                cx.notify();
                            }),
                        ))
                        .child(word_button(
                            "library-form-ok",
                            None,
                            ok,
                            true,
                            t,
                            cx.listener(|this, _, _, cx| this.submit_form(cx)),
                        )),
                )
                .into_any_element(),
        )
    }

    /// Each book's title and authors, one after another in the background.
    fn read_infos(&mut self, books: Vec<Entry>, cx: &mut Context<Self>) {
        let (src, dev) = (self.src.clone(), self.dev.clone());
        cx.spawn(async move |this, cx| {
            // Each read doesn't redraw the list: at most every `INFO_REDRAW`, and once at the end.
            let mut last = Instant::now();
            // A redraw skipped is made by a timer a moment later, not at the next read (which
            // can take seconds); one timer at a time.
            let trailing = std::rc::Rc::new(std::cell::Cell::new(false));
            for e in books {
                let (s, d) = (src.clone(), dev.clone());
                let p = e.path.clone();
                let rev = this
                    .update(cx, |this, _| this.info_rev.get(&e.path).copied())
                    .ok();
                let Some(rev) = rev else {
                    break;
                };
                let info = cx
                    .background_executor()
                    .spawn(async move { lib::info(&s, &d, &p, e.size, e.mtime) })
                    .await;
                let due = last.elapsed() >= INFO_REDRAW;
                let alive = this.update(cx, |this, cx| {
                    // Not if the book changed while this was read: the read is of the old file.
                    if this.info_rev.get(&e.path).copied() == rev {
                        this.hay.insert(e.path.clone(), haystack(&e, Some(&info)));
                        this.infos.insert(e.path.clone(), info);
                        this.view_gen += 1;
                        if due {
                            cx.notify();
                        } else if !trailing.replace(true) {
                            let trailing = trailing.clone();
                            cx.spawn(async move |this, cx| {
                                cx.background_executor().timer(INFO_REDRAW).await;
                                trailing.set(false);
                                let _ = this.update(cx, |_, cx| cx.notify());
                            })
                            .detach();
                        }
                        true
                    } else {
                        false
                    }
                });
                match alive {
                    Err(_) => return,
                    Ok(changed) => {
                        if changed && due {
                            last = Instant::now();
                        }
                    }
                }
            }
        })
        .detach();
    }

    fn check(&mut self, path: String, cx: &mut Context<Self>) {
        let dev = self.dev.clone();
        let p = path.clone();
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { lib::check(&dev, &p) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.checks.insert(path, r);
                cx.notify();
            });
        })
        .detach();
    }

    fn shrink(&mut self, path: String, cx: &mut Context<Self>) {
        let dev = self.dev.clone();
        self.note = Some(("Making a smaller copy…".into(), false));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { lib::shrink(&dev, &path, 1600, 80) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.note = Some(match r {
                    Ok((s, Some(to))) => {
                        cx.emit(LibraryEvent::Changed(ferry_core::device::dirname(&to)));
                        (
                            format!(
                                "Made {}: {} instead of {}.",
                                ferry_core::device::basename(&to),
                                crate::folder::human_size(s.after),
                                crate::folder::human_size(s.before)
                            ),
                            false,
                        )
                    }
                    Ok((_, None)) => ("It wouldn't be any smaller.".into(), false),
                    Err(e) => (e, true),
                });
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for LibraryView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let shown = self.shown(cx);
        let n = shown.len();
        let n_picked = self.picked.len();
        let busy = self.busy.clone();
        let idle = busy.is_none();
        let words = match &self.books {
            None => format!("Looking for books under {}…", self.dir),
            Some(b) if b.is_empty() => format!("No EPUB books under {}.", self.dir),
            Some(b) => format!(
                "{} books under {}{}",
                b.len(),
                self.dir,
                if self.complete {
                    ""
                } else {
                    " (the first ones)"
                }
            ),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(40.))
                    .border_b_1()
                    .border_color(t.line)
                    .child(icon(Icon::FileText, t.muted))
                    .child(div().text_base().child("Library"))
                    .child(div().text_xs().text_color(t.muted).child(words))
                    .child(div().flex_1())
                    .child(icon_button(
                        "library-close",
                        Icon::Close,
                        "Close",
                        true,
                        t,
                        cx.listener(|_, _, _, cx| cx.emit(LibraryEvent::Close)),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .border_b_1()
                    .border_color(t.line)
                    .child(
                        div()
                            .w(px(260.))
                            .flex()
                            .flex_col()
                            .child(self.filter.clone()),
                    )
                    .child(word_button(
                        "library-pick-all",
                        None,
                        if n_picked > 0 {
                            "Pick none"
                        } else {
                            "Pick all"
                        },
                        false,
                        t,
                        cx.listener(|this, _, _, cx| this.pick_all(cx)),
                    ))
                    .child(div().text_xs().text_color(t.muted).child(match n_picked {
                        0 => "Pick books to work on".to_string(),
                        n => format!("{n} picked"),
                    }))
                    .child(div().flex_1())
                    .child(icon_button(
                        "library-check",
                        Icon::Check,
                        "Check",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.check_picked(cx)),
                    ))
                    .child(icon_button(
                        "library-change",
                        Icon::Edit,
                        "Change info",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.open_form(false, cx)),
                    ))
                    .child(word_button(
                        "library-shrink",
                        None,
                        "Make smaller…",
                        false,
                        t,
                        cx.listener(|this, _, _, cx| this.open_form(true, cx)),
                    )),
            )
            .children(self.form_view(cx))
            .when_some(busy, |d, words| {
                d.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_1()
                        .child(div().flex_1().truncate().text_color(t.muted).child(words))
                        .child(icon_button(
                            "library-stop",
                            Icon::Stop,
                            "Stop",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| {
                                this.stop = true;
                                cx.notify();
                            }),
                        )),
                )
            })
            .child(
                uniform_list(
                    "books",
                    n,
                    // Reads the rows' data from the view, so nothing is copied for the whole list.
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        let t = theme(cx);
                        let (infos, checks) = (&this.infos, &this.checks);
                        let (picked, notes) = (&this.picked, &this.notes);
                        let books = this.books.as_deref().unwrap_or_default();
                        range
                            .filter_map(|i| Some((i, books.get(*shown.get(i)?)?.clone())))
                            .map(|(i, e)| {
                                let (title, by) = match infos.get(&e.path) {
                                    Some(Ok(info)) if !info.title.is_empty() => {
                                        (info.title.clone(), info.creators.join(", "))
                                    }
                                    Some(Ok(info)) => {
                                        (e.name.clone(), info.problem.clone().unwrap_or_default())
                                    }
                                    Some(Err(err)) => (e.name.clone(), err.clone()),
                                    None => (e.name.clone(), String::new()),
                                };
                                let check = match checks.get(&e.path) {
                                    None => notes.get(&e.path).cloned().map(|(w, ok)| (w, !ok)),
                                    Some(Err(err)) => Some((err.clone(), true)),
                                    Some(Ok(v)) if v.is_empty() => {
                                        Some(("Nothing wrong found.".to_string(), false))
                                    }
                                    Some(Ok(v)) => Some((
                                        v.iter()
                                            .take(3)
                                            .map(|x| x.text.clone())
                                            .collect::<Vec<_>>()
                                            .join(" · ")
                                            + &if v.len() > 3 {
                                                format!(" · and {} more", v.len() - 3)
                                            } else {
                                                String::new()
                                            },
                                        v.iter().any(|x| x.serious),
                                    )),
                                };
                                let (e1, p1, p2) = (e.clone(), e.path.clone(), e.path.clone());
                                let p3 = e.path.clone();
                                let on = picked.contains(&e.path);
                                div()
                                    .w_full()
                                    .h(px(54.))
                                    .px_3()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .border_b_1()
                                    .border_color(t.line)
                                    .when(on, |d| d.bg(t.selected))
                                    .child(icon_button(
                                        ("book-pick", i),
                                        if on { Icon::Check } else { Icon::Blank },
                                        if on { "Unpick" } else { "Pick" },
                                        idle,
                                        t,
                                        cx.listener(move |this, _, _, cx| {
                                            this.toggle_pick(p3.clone(), cx)
                                        }),
                                    ))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .child(
                                                div().truncate().child(SharedString::from(title)),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(t.muted)
                                                    .truncate()
                                                    .child(SharedString::from(by)),
                                            )
                                            .when_some(check, |d, (w, bad)| {
                                                d.child(
                                                    div()
                                                        .text_xs()
                                                        .truncate()
                                                        .text_color(if bad {
                                                            t.danger
                                                        } else {
                                                            t.ok
                                                        })
                                                        .child(SharedString::from(w)),
                                                )
                                            }),
                                    )
                                    .child(icon_button(
                                        ("book-check", i),
                                        Icon::Check,
                                        "Check",
                                        true,
                                        t,
                                        cx.listener(move |this, _, _, cx| {
                                            this.check(p1.clone(), cx)
                                        }),
                                    ))
                                    .child(word_button(
                                        ("book-shrink", i),
                                        None,
                                        "Make smaller",
                                        false,
                                        t,
                                        cx.listener(move |this, _, _, cx| {
                                            this.shrink(p2.clone(), cx)
                                        }),
                                    ))
                                    .child(icon_button(
                                        ("book-open", i),
                                        Icon::FileText,
                                        "Open",
                                        true,
                                        t,
                                        cx.listener(move |_, _, _, cx| {
                                            cx.emit(LibraryEvent::Open(e1.clone()))
                                        }),
                                    ))
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                .scrollbars(),
            )
            // Notices are at the bottom.
            .when_some(self.note.clone(), |d, (w, bad)| {
                d.child(
                    div()
                        .px_3()
                        .py_1()
                        .text_color(if bad { t.danger } else { t.ok })
                        .child(w),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrink_numbers_are_checked() {
        assert_eq!(shrink_settings(" 1600", "80 "), Ok((1600, 80)));
        assert!(shrink_settings("", "80").is_err());
        assert!(shrink_settings("abc", "80").is_err());
        assert!(shrink_settings("50", "80").is_err());
        assert!(shrink_settings("1600", "99").is_err());
        assert!(shrink_settings("1600", "-1").is_err());
        assert!(shrink_settings("1600", "").is_err());
    }

    #[test]
    fn the_filter_looks_in_names_titles_and_authors() {
        let entry = |n: &str| Entry {
            name: n.into(),
            path: format!("/b/{n}"),
            ..Default::default()
        };
        let books = vec![entry("Alpha.epub"), entry("Beta.epub"), entry("Gamma.epub")];
        let info = Info {
            title: "The Long Road".into(),
            creators: vec!["Ann SMITH".into()],
            ..Default::default()
        };
        let mut hay: HashMap<String, String> = books
            .iter()
            .map(|e| (e.path.clone(), haystack(e, None)))
            .collect();
        assert_eq!(filter_indices(&books, &hay, ""), vec![0, 1, 2]);
        assert_eq!(filter_indices(&books, &hay, "beta"), vec![1]);
        assert!(filter_indices(&books, &hay, "road").is_empty());
        hay.insert(books[2].path.clone(), haystack(&books[2], Some(&Ok(info))));
        assert_eq!(filter_indices(&books, &hay, "long road"), vec![2]);
        assert_eq!(filter_indices(&books, &hay, "smith"), vec![2]);
        assert_eq!(filter_indices(&books, &hay, "gamma"), vec![2]);
        // A word doesn't run across the lines.
        assert!(filter_indices(&books, &hay, "epub the").is_empty());
    }

    #[test]
    fn names_split_at_semicolons() {
        assert_eq!(names("Smith, Ann; Bob "), vec!["Smith, Ann", "Bob"]);
    }
}
