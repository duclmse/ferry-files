//! The terminal under a pane: a shell in a pseudo-terminal on the pane's device (this computer, a
//! phone over adb, an SFTP server over ssh), through ferry-core's `terminal`. `vt100` keeps the
//! screen and 5,000 lines of scrollback; each row is drawn as runs of characters with the same
//! colours. Hiding the terminal keeps the shell running.

use crate::icons::Icon;
use crate::theme::{MONO, Theme, theme};
use crate::widgets::icon_button;
use ferry_core::device::Device;
use ferry_core::terminal;
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{
    App, Bounds, ClipboardItem, Context, EventEmitter, FocusHandle, Focusable, KeyBinding,
    KeyDownEvent, Keystroke, NoAction, Pixels, Rgba, ScrollEvent, SharedString, Window, actions,
    canvas, div, prelude::*, px, rgb,
};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const CONTEXT: &str = "Terminal";
const SCROLLBACK: usize = 5000;
const FONT: f32 = 13.;
/// Output waiting for the screen, at most about this much: the shell's reader waits for room, so
/// a flood (`yes`) pushes back on the shell instead of piling up in memory.
const PENDING_MAX: usize = 1 << 20;
/// How much is parsed between two looks at the clock, and how long one turn on the UI thread
/// may parse before it lets the window draw.
const CHUNK: usize = 4096;
const BUDGET: Duration = Duration::from_millis(4);
/// The PTY is told of a new size when the window has stopped changing it for this long.
const RESIZE_AFTER: Duration = Duration::from_millis(50);

actions!(terminal, [TermPaste]);

/// Keys the terminal takes for the shell, though the window or the pane has them too: they're
/// left to its key handler (`key_bytes`). ⌘ shortcuts on the Mac stay the app's.
pub fn bind_keys(cx: &mut App) {
    let c = Some(CONTEXT);
    let mut keys: Vec<String> = [
        "enter",
        "backspace",
        "delete",
        "tab",
        "shift-tab",
        "up",
        "down",
        "left",
        "right",
        "home",
        "end",
        "pageup",
        "pagedown",
        "space",
        "escape",
        "/",
        "shift-delete",
        "shift-backspace",
        "alt-left",
        "alt-right",
        "alt-up",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    keys.extend((1..=12).map(|n| format!("f{n}")));
    for ch in 'a'..='z' {
        keys.push(format!("ctrl-{ch}"));
        keys.push(format!("ctrl-shift-{ch}"));
    }
    for k in ["[", "]", ".", "\\", "up", "down", "backspace", "`"] {
        keys.push(format!("ctrl-{k}"));
    }
    keys.extend((0..=9).map(|n| format!("ctrl-{n}")));
    keys.push("alt-ctrl-s".into());
    let mut b: Vec<KeyBinding> = keys
        .iter()
        .filter(|k| k.as_str() != "ctrl-`")
        .map(|k| crate::keys::key(k, NoAction, c, cx))
        .collect();
    b.push(crate::keys::key(
        if cfg!(target_os = "macos") {
            "cmd-v"
        } else {
            "ctrl-shift-v"
        },
        TermPaste,
        c,
        cx,
    ));
    cx.bind_keys(b);
}

fn nz(v: u16) -> std::num::NonZeroU16 {
    std::num::NonZeroU16::new(v).unwrap_or(std::num::NonZeroU16::MIN)
}

/// What the shell prints, from its reader thread to the screen, bounded by `PENDING_MAX`.
struct Inbox {
    st: Mutex<InboxState>,
    room: Condvar,
}

#[derive(Default)]
struct InboxState {
    data: Vec<u8>,
    /// A `Msg::Wake` is on its way (or the screen will look anyway).
    woken: bool,
    closed: bool,
}

impl Inbox {
    fn new() -> Arc<Inbox> {
        Arc::new(Inbox {
            st: Mutex::new(InboxState::default()),
            room: Condvar::new(),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, InboxState> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Adds `d`, waiting while `max` or more is pending. Gives true when the screen has to be
    /// woken (it isn't already on its way to look).
    fn push(&self, d: &[u8], max: usize) -> bool {
        let mut st = self.lock();
        while st.data.len() >= max && !st.closed {
            st = self.room.wait(st).unwrap_or_else(|e| e.into_inner());
        }
        if st.closed {
            return false;
        }
        st.data.extend_from_slice(d);
        !std::mem::replace(&mut st.woken, true)
    }

    /// Everything pending, which lets the reader go on.
    fn take(&self) -> Vec<u8> {
        let mut st = self.lock();
        st.woken = false;
        let d = std::mem::take(&mut st.data);
        self.room.notify_all();
        d
    }

    /// Nothing more is wanted: a reader that waits goes on, and what it sends is dropped.
    fn close(&self) {
        self.lock().closed = true;
        self.room.notify_all();
    }
}

/// Which of the terminal's questions a stretch of output holds.
#[derive(Debug, Default, PartialEq)]
struct Asked {
    /// Where is the cursor (`ESC [ 6 n`).
    cursor: bool,
    /// What terminal is this (`ESC [ c`, `ESC [ 0 c`).
    device: bool,
}

/// Looks for the questions in `data`, which follows what `tail` kept of the output before it, so
/// one split between two reads is found; `tail` is left with what could start the next one.
fn scan_asked(tail: &mut Vec<u8>, data: &[u8]) -> Asked {
    const KEEP: usize = 3;
    let old = tail.len();
    tail.extend_from_slice(data);
    let mut a = Asked::default();
    let found = |needle: &[u8]| {
        tail.windows(needle.len())
            .enumerate()
            // A match counts when it ends in `data`: one wholly in the tail was counted before.
            .any(|(i, w)| w == needle && i + needle.len() > old)
    };
    a.cursor = found(b"\x1b[6n");
    a.device = found(b"\x1b[c") || found(b"\x1b[0c");
    let keep = tail.len().min(KEEP);
    tail.drain(..tail.len() - keep);
    a
}

/// Whole lines a wheel or trackpad moved, by `dy` pixels of `line_h` each; what's less than a
/// line stays in `rem` for the next turn.
fn wheel_lines(rem: &mut f32, dy: f32, line_h: f32) -> isize {
    let line_h = line_h.max(1.);
    let total = *rem + dy;
    let lines = (total / line_h).trunc();
    *rem = total - lines * line_h;
    lines as isize
}

/// What the shell's thread sends.
enum Msg {
    /// Output is waiting in the `Inbox`.
    Wake,
    /// The shell that ended (its id), and its code.
    Exit(u32, Option<u32>),
    Failed(String),
    Started(u32),
}

/// A shell's id shared with the thread that opens it, so a view dropped while the shell starts
/// still closes it.
#[derive(Default)]
struct Opening {
    /// Opened, and not yet taken by the view (`Msg::Started`).
    id: Option<u32>,
    /// The view is gone.
    dropped: bool,
}

impl Opening {
    /// The thread opened shell `id`: whether the view still wants it (else it must be closed).
    fn opened(&mut self, id: u32) -> bool {
        if self.dropped {
            return false;
        }
        self.id = Some(id);
        true
    }

    /// The view is dropped: the shell opened and not yet taken, to be closed.
    fn drop_view(&mut self) -> Option<u32> {
        self.dropped = true;
        self.id.take()
    }
}

pub enum TermEvent {
    /// Close the terminal; its shell ends.
    Hide,
    /// Go to the pane's folder.
    CdHere,
    /// Start a new shell in the pane's folder (`new_shell`).
    New,
    /// The button that changes what the pane is was clicked, at this point.
    Kinds(gpui::Point<Pixels>),
}

pub struct TermView {
    dev: Arc<Device>,
    /// Where the shell starts, and the device's name.
    dir: String,
    place: String,
    on_computer: bool,
    id: Option<u32>,
    starting: bool,
    /// The shell being opened, shared with the thread opening it.
    opening: Arc<Mutex<Opening>>,
    /// Shells that ended before `Started` told of them: id and code.
    exited: Vec<(u32, Option<u32>)>,
    /// The screen's size when the shell was started.
    started_size: (u16, u16),
    parser: vt100::Parser,
    /// Keys typed while the shell starts, sent once it runs.
    typed: Vec<u8>,
    focus: FocusHandle,
    /// The screen's size in characters.
    size: (u16, u16),
    char_w: f32,
    /// Where the screen was drawn, for its size.
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    tx: Option<UnboundedSender<Msg>>,
    inbox: Arc<Inbox>,
    /// Output taken from the inbox that isn't parsed yet, from `backlog_at`.
    backlog: Vec<u8>,
    backlog_at: usize,
    /// The end of the output so far, for questions split between reads.
    tail: Vec<u8>,
    /// A shell was started once: the terminal doesn't start another by itself.
    started_once: bool,
    line_h: f32,
    /// Part of a line the wheel moved, in pixels.
    wheel_rem: f32,
    /// The PTY's new size, when the screen's has stopped changing.
    resize: Option<gpui::Task<()>>,
    /// What's typed, to the one writer that sends it in order.
    wtx: UnboundedSender<(u32, Vec<u8>)>,
}

impl EventEmitter<TermEvent> for TermView {}

impl Focusable for TermView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TermView {
    pub fn new(
        dev: Arc<Device>,
        dir: String,
        place: String,
        on_computer: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let (tx, mut rx) = unbounded::<Msg>();
        // One writer, so what's typed reaches the shell in the order it was typed.
        let (wtx, mut wrx) = unbounded::<(u32, Vec<u8>)>();
        cx.background_executor()
            .spawn(async move {
                while let Some((id, bytes)) = wrx.next().await {
                    let _ = terminal::write(id, &bytes);
                }
            })
            .detach();
        cx.spawn(async move |this, cx| {
            'outer: while let Some(m) = rx.next().await {
                let Ok(mut more) = this.update(cx, |this, cx| this.got(m, cx)) else {
                    break;
                };
                // Parsing goes on in turns, so the window draws and takes keys in between.
                while more {
                    cx.background_executor()
                        .timer(Duration::from_millis(1))
                        .await;
                    match this.update(cx, |this, cx| this.step(cx)) {
                        Ok(m) => more = m,
                        Err(_) => break 'outer,
                    }
                }
            }
        })
        .detach();
        TermView {
            dev,
            dir,
            place,
            on_computer,
            id: None,
            starting: false,
            opening: Arc::default(),
            exited: vec![],
            started_size: (24, 80),
            parser: vt100::Parser::new(nz(24), nz(80), SCROLLBACK),
            typed: vec![],
            focus: cx.focus_handle(),
            size: (24, 80),
            char_w: 8.,
            bounds: Rc::new(Cell::new(None)),
            tx: Some(tx),
            inbox: Inbox::new(),
            backlog: vec![],
            backlog_at: 0,
            tail: vec![],
            started_once: false,
            line_h: (FONT * 1.35).round(),
            wheel_rem: 0.,
            resize: None,
            wtx,
        }
    }

    /// The folder its shell was started in.
    pub fn dir(&self) -> &str {
        &self.dir
    }

    pub fn focus(&self, window: &mut Window, cx: &mut gpui::App) {
        window.focus(&self.focus, cx);
    }

    /// Parses what's waiting for up to `BUDGET`, answering the shell's questions. Gives true
    /// when more is left for the next turn.
    fn pump(&mut self) -> bool {
        let began = Instant::now();
        loop {
            if self.backlog_at >= self.backlog.len() {
                self.backlog = self.inbox.take();
                self.backlog_at = 0;
                if self.backlog.is_empty() {
                    return false;
                }
            }
            let end = (self.backlog_at + CHUNK).min(self.backlog.len());
            let chunk = &self.backlog[self.backlog_at..end];
            self.parser.process(chunk);
            let asked = scan_asked(&mut self.tail, chunk);
            self.backlog_at = end;
            // Asked where the cursor is (Windows' ConPTY asks before it shows anything):
            // answered as a terminal would.
            if asked.cursor {
                let (r, c) = self.parser.screen().cursor_position();
                self.answer(format!("\x1b[{};{}R", r + 1, c + 1).into_bytes());
            }
            if asked.device {
                self.answer(b"\x1b[?1;2c".to_vec());
            }
            if began.elapsed() >= BUDGET {
                return self.backlog_at < self.backlog.len();
            }
        }
    }

    /// Text of our own for the screen, after what the shell printed.
    fn say(&mut self, text: &[u8]) {
        self.backlog.drain(..self.backlog_at);
        self.backlog_at = 0;
        let waiting = self.inbox.take();
        self.backlog.extend(waiting);
        self.backlog.extend_from_slice(text);
    }

    /// Another turn of parsing; one redraw for it.
    fn step(&mut self, cx: &mut Context<Self>) -> bool {
        let more = self.pump();
        cx.notify();
        more
    }

    /// Handles one message; gives true when parsing has more to do.
    fn got(&mut self, m: Msg, cx: &mut Context<Self>) -> bool {
        let more = match m {
            Msg::Wake => return self.step(cx),
            Msg::Started(id) => {
                self.starting = false;
                if let Ok(mut o) = self.opening.lock() {
                    o.id = None;
                }
                let exited = std::mem::take(&mut self.exited);
                if let Some((_, code)) = exited.iter().find(|(e, _)| *e == id) {
                    // It ended before this was told: shown as ended, with New shell to start
                    // another.
                    self.typed.clear();
                    self.ended(*code);
                    self.pump()
                } else {
                    self.id = Some(id);
                    // Sized to the screen as it is now, if it changed while the shell started.
                    if self.size != self.started_size {
                        let (rows, cols) = self.size;
                        cx.background_executor()
                            .spawn(async move {
                                let _ = terminal::resize(id, rows, cols);
                            })
                            .detach();
                    }
                    let typed = std::mem::take(&mut self.typed);
                    if !typed.is_empty() {
                        self.type_in(typed, cx);
                    }
                    false
                }
            }
            Msg::Failed(e) => {
                self.starting = false;
                // Not kept for a later shell: a command would run when nobody expects it.
                self.typed.clear();
                self.say(format!("\x1b[0;31m{e}\x1b[0m\r\n").as_bytes());
                self.pump()
            }
            Msg::Exit(id, code) => {
                // An old shell's end: the one running now is another.
                if self.id.is_some_and(|now| now != id) {
                    return false;
                }
                // Ended before `Started` came: noted, and shown when it does.
                if self.id.is_none() && self.starting {
                    self.exited.push((id, code));
                    return false;
                }
                self.id = None;
                self.ended(code);
                self.pump()
            }
        };
        cx.notify();
        more
    }

    /// Says on the screen that the shell ended.
    fn ended(&mut self, code: Option<u32>) {
        let words = match code {
            Some(0) | None => {
                "\r\n\x1b[0;2m[The shell ended. Press a key for a new one.]\x1b[0m\r\n".to_string()
            }
            Some(c) => format!(
                "\r\n\x1b[0;2m[The shell ended with code {c}. Press a key for a new \
                 one.]\x1b[0m\r\n"
            ),
        };
        // After what it printed last, which may still be waiting.
        self.say(words.as_bytes());
    }

    /// Starts a shell, unless one runs or is starting.
    fn start(&mut self, cx: &mut Context<Self>) {
        if self.id.is_some() || self.starting {
            return;
        }
        let Some(tx) = self.tx.clone() else { return };
        self.starting = true;
        self.started_once = true;
        self.started_size = self.size;
        let opening = self.opening.clone();
        let inbox = self.inbox.clone();
        let (dev, dir, (rows, cols)) = (self.dev.clone(), self.dir.clone(), self.size);
        cx.background_executor()
            .spawn(async move {
                let (out, exit) = (tx.clone(), tx.clone());
                let got = terminal::open(
                    &dev,
                    &dir,
                    rows,
                    cols,
                    // Waits while a megabyte is pending: the shell then waits too.
                    move |_, data| {
                        if inbox.push(data, PENDING_MAX) {
                            let _ = out.unbounded_send(Msg::Wake);
                        }
                    },
                    move |id, code| {
                        let _ = exit.unbounded_send(Msg::Exit(id, code));
                    },
                );
                let msg = match got {
                    Ok(id) => {
                        // The view may be gone by now: then nobody would close it.
                        let kept = opening.lock().map(|mut o| o.opened(id)).unwrap_or(true);
                        if !kept {
                            terminal::close(id);
                            return;
                        }
                        Msg::Started(id)
                    }
                    Err(e) => Msg::Failed(e),
                };
                let _ = tx.unbounded_send(msg);
            })
            .detach();
    }

    /// Ends the shell; a key, or New shell, starts another.
    fn end_shell(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.id.take() {
            cx.background_executor()
                .spawn(async move { terminal::close(id) })
                .detach();
        }
        cx.notify();
    }

    /// Starts a new shell in `dir`, when none runs.
    pub fn new_shell(&mut self, dir: &str, cx: &mut Context<Self>) {
        if self.id.is_some() || self.starting {
            return;
        }
        self.dir = dir.to_string();
        self.start(cx);
        cx.notify();
    }

    /// Sends the shell an answer to what it asked of the terminal.
    fn answer(&mut self, bytes: Vec<u8>) {
        if let Some(id) = self.id {
            let _ = self.wtx.unbounded_send((id, bytes));
        } else if self.starting {
            self.typed.extend(bytes);
        }
        // With no shell and none starting, an answer has nobody to go to: it isn't kept to be
        // typed into the next one.
    }

    fn type_in(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        // Typing goes back to the bottom of the scrollback.
        self.parser.screen_mut().set_scrollback(0);
        match self.id {
            Some(id) => {
                let _ = self.wtx.unbounded_send((id, bytes));
            }
            None => {
                self.typed.extend(bytes);
                self.start(cx);
            }
        }
        cx.notify();
    }

    /// Goes to `dir` in the shell.
    pub fn cd(&mut self, dir: &str, cx: &mut Context<Self>) {
        let line = terminal::cd_line(self.on_computer, dir);
        self.type_in(line.into_bytes(), cx);
    }

    /// Runs `command` in the shell, in `dir`.
    pub fn run(&mut self, dir: &str, command: &str, cx: &mut Context<Self>) {
        let line = terminal::run_line(self.on_computer, dir, command);
        self.type_in(line.into_bytes(), cx);
    }

    fn key(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let app_cursor = self.parser.screen().application_cursor();
        if let Some(b) = key_bytes(&ev.keystroke, app_cursor) {
            cx.stop_propagation();
            self.type_in(b, cx);
        }
    }

    fn paste(&mut self, _: &TermPaste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else {
            return;
        };
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        let data = if self.parser.screen().bracketed_paste() {
            format!("\x1b[200~{text}\x1b[201~")
        } else {
            text
        };
        self.type_in(data.into_bytes(), cx);
    }

    fn wheel(&mut self, ev: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.parser.screen().alternate_screen() {
            return;
        }
        let dy: f32 = ev.delta.pixel_delta(px(self.line_h)).y.into();
        let lines = wheel_lines(&mut self.wheel_rem, dy, self.line_h);
        let screen = self.parser.screen_mut();
        let at = screen.scrollback() as isize + lines;
        screen.set_scrollback(at.max(0) as usize);
        cx.notify();
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        self.parser.process(b"\x1b[H\x1b[2J");
        self.parser.screen_mut().set_scrollback(0);
        // The prompt again, on the cleared screen.
        if self.id.is_some() {
            self.type_in(b"\x0c".to_vec(), cx);
        }
        cx.notify();
    }

    /// The screen's text, for Copy.
    fn copy_all(&mut self, cx: &mut Context<Self>) {
        let text = self.parser.screen().contents();
        cx.write_to_clipboard(ClipboardItem::new_string(text.trim_end().to_string()));
    }

    /// Fits the screen (and the shell) to the room it has.
    fn fit(&mut self, line_h: f32, cx: &mut Context<Self>) {
        let Some(b) = self.bounds.get() else { return };
        let (w, h): (f32, f32) = (b.size.width.into(), b.size.height.into());
        let cols = ((w - 16.) / self.char_w).floor().clamp(10., 1000.) as u16;
        let rows = ((h - 8.) / line_h).floor().clamp(2., 500.) as u16;
        if (rows, cols) != self.size {
            self.size = (rows, cols);
            self.parser.screen_mut().set_size(nz(rows), nz(cols));
            // The shell hears of it once the size has settled: each step would redraw its
            // prompt. Another step replaces the wait.
            if self.id.is_some() {
                self.resize = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(RESIZE_AFTER).await;
                    let _ = this.update(cx, |this, _| {
                        if let Some(id) = this.id {
                            let (rows, cols) = this.size;
                            let _ = terminal::resize(id, rows, cols);
                        }
                    });
                }));
            }
        }
    }
}

impl Drop for TermView {
    fn drop(&mut self) {
        // A reader waiting for room goes on, and ends with its shell.
        self.inbox.close();
        if let Some(id) = self.id {
            terminal::close(id);
        }
        // A shell still starting is closed once opened, by the thread opening it (or here, if it
        // was already).
        let opened = self.opening.lock().ok().and_then(|mut o| o.drop_view());
        if let Some(id) = opened {
            terminal::close(id);
        }
    }
}

/// The bytes a key sends to the shell, or None for keys left to the app (⌘ shortcuts).
fn key_bytes(k: &Keystroke, app_cursor: bool) -> Option<Vec<u8>> {
    let m = &k.modifiers;
    if m.platform {
        return None;
    }
    let csi = |s: &str| format!("\x1b[{s}").into_bytes();
    let arrow = |c: char| {
        if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        }
    };
    let bytes = match k.key.as_str() {
        "enter" => b"\r".to_vec(),
        "backspace" if m.alt => b"\x1b\x7f".to_vec(),
        "backspace" => b"\x7f".to_vec(),
        "tab" if m.shift => csi("Z"),
        "tab" => b"\t".to_vec(),
        "escape" => b"\x1b".to_vec(),
        "up" => arrow('A'),
        "down" => arrow('B'),
        "right" => arrow('C'),
        "left" => arrow('D'),
        "home" => arrow('H'),
        "end" => arrow('F'),
        "pageup" => csi("5~"),
        "pagedown" => csi("6~"),
        "delete" => csi("3~"),
        "insert" => csi("2~"),
        "f1" => b"\x1bOP".to_vec(),
        "f2" => b"\x1bOQ".to_vec(),
        "f3" => b"\x1bOR".to_vec(),
        "f4" => b"\x1bOS".to_vec(),
        f if f.len() > 1 && f.starts_with('f') && f[1..].parse::<u8>().is_ok() => {
            let n = match f[1..].parse::<u8>().ok()? {
                5 => "15",
                6 => "17",
                7 => "18",
                8 => "19",
                9 => "20",
                10 => "21",
                11 => "23",
                12 => "24",
                _ => return None,
            };
            csi(&format!("{n}~"))
        }
        "space" if m.control => vec![0],
        key if m.control && key.chars().count() == 1 => {
            let c = key.chars().next()?.to_ascii_lowercase();
            let b = match c {
                'a'..='z' => c as u8 - b'a' + 1,
                '[' => 0x1b,
                '\\' => 0x1c,
                ']' => 0x1d,
                '^' | '6' => 0x1e,
                '_' | '-' => 0x1f,
                '@' | '2' => 0,
                _ => return None,
            };
            let mut v = vec![];
            if m.alt {
                v.push(0x1b);
            }
            v.push(b);
            v
        }
        _ => {
            let text = k
                .key_char
                .clone()
                .or_else(|| (k.key == "space").then(|| " ".to_string()))?;
            let mut v = vec![];
            if m.alt && !cfg!(target_os = "macos") {
                v.push(0x1b);
            }
            v.extend(text.into_bytes());
            v
        }
    };
    Some(bytes)
}

/// The 16 colours.
fn ansi(dark: bool) -> [u32; 16] {
    if dark {
        [
            0x484f58, 0xff7b72, 0x3fb950, 0xd29922, 0x58a6ff, 0xbc8cff, 0x39c5cf, 0xb1bac4,
            0x6e7681, 0xffa198, 0x56d364, 0xe3b341, 0x79c0ff, 0xd2a8ff, 0x56d4dd, 0xf0f6fc,
        ]
    } else {
        [
            0x1b1f27, 0xc4372b, 0x1f8a4c, 0x9a6700, 0x2f6fed, 0x8250df, 0x1b7c83, 0x8c959f,
            0x57606a, 0xe5534b, 0x2da44e, 0xbf8700, 0x5b8cff, 0xa475f9, 0x3192aa, 0xd0d7de,
        ]
    }
}

/// Terminal colour `c`; None for the default.
fn colour(c: vt100::Color, pal: &[u32; 16]) -> Option<Rgba> {
    match c {
        vt100::Color::Default => None,
        vt100::Color::Idx(i @ 0..=15) => Some(rgb(pal[i as usize])),
        vt100::Color::Idx(i @ 16..=231) => {
            let i = i - 16;
            let level = |v: u8| if v == 0 { 0u32 } else { 55 + v as u32 * 40 };
            Some(rgb((level(i / 36) << 16)
                | (level(i / 6 % 6) << 8)
                | level(i % 6)))
        }
        vt100::Color::Idx(i) => {
            let g = 8 + (i as u32 - 232) * 10;
            Some(rgb((g << 16) | (g << 8) | g))
        }
        vt100::Color::Rgb(r, g, b) => Some(rgb(((r as u32) << 16) | ((g as u32) << 8) | b as u32)),
    }
}

/// One row's runs: (text, colour, background, bold).
fn runs(
    screen: &vt100::Screen,
    row: u16,
    cols: u16,
    cursor: Option<u16>,
    t: &Theme,
    pal: &[u32; 16],
) -> Vec<(String, Rgba, Option<Rgba>, bool)> {
    let mut out: Vec<(String, Rgba, Option<Rgba>, bool)> = vec![];
    for col in 0..cols {
        let Some(cell) = screen.cell(row, col) else {
            break;
        };
        if cell.is_wide_continuation() {
            continue;
        }
        let mut fg = colour(cell.fgcolor(), pal).unwrap_or(t.text);
        let mut bg = colour(cell.bgcolor(), pal);
        if cell.inverse() {
            let was = fg;
            fg = bg.unwrap_or(t.bg);
            bg = Some(was);
        }
        if cursor == Some(col) {
            bg = Some(t.accent);
            fg = t.on_accent;
        }
        let text = match cell.contents() {
            "" => " ",
            s => s,
        };
        let bold = cell.bold();
        match out.last_mut() {
            Some(last) if last.1 == fg && last.2 == bg && last.3 == bold => last.0.push_str(text),
            _ => out.push((text.to_string(), fg, bg, bold)),
        }
    }
    // Spaces at the end of a row, with no background, aren't drawn.
    if let Some(last) = out.last_mut()
        && last.2.is_none()
    {
        let trimmed = last.0.trim_end().len();
        last.0.truncate(trimmed);
    }
    out
}

impl TermView {
    /// Whether a program runs in it, in front of the shell's prompt; None when that can't be told
    /// (a shell on another device, or on Windows). One left running in the background isn't seen.
    pub fn busy(&self) -> Option<bool> {
        match self.id {
            Some(id) => ferry_core::terminal::busy(id),
            None => Some(self.starting),
        }
    }

    /// The line at the bottom, as a file browser has: what the pane shows, to change it, and where
    /// the shell started.
    fn status_bar(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = theme(cx);
        let me = cx.entity().downgrade();
        let kind = crate::app::kind_button(Icon::Terminal, t, move |at, _, cx| {
            let _ = me.update(cx, |_, cx| cx.emit(TermEvent::Kinds(at)));
        });
        let state = match (self.id.is_some(), self.starting) {
            (true, _) => "",
            (_, true) => "Starting…",
            _ => "Its shell ended",
        };
        div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_1p5()
            .h(px(28.))
            .border_t_1()
            .border_color(t.line)
            .text_xs()
            .text_color(t.subtle)
            .child(kind)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_ellipsis()
                    .line_clamp(1)
                    .child(self.dir.clone()),
            )
            .child(state)
    }
}

impl Render for TermView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let style = window.text_style();
        let mut font = style.font();
        font.family = MONO.into();
        let m = window.text_system().shape_line(
            "M".into(),
            px(FONT),
            &[gpui::TextRun {
                len: 1,
                font,
                color: style.color,
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        );
        self.char_w = f32::from(m.width).max(1.);
        let line_h = (FONT * 1.35).round();
        self.line_h = line_h;
        self.fit(line_h, cx);
        if self.bounds.get().is_none() {
            // Its size is known once drawn: then the shell starts, that size.
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
        if self.id.is_none() && !self.starting && self.bounds.get().is_some() && self.tx.is_some() {
            // A shell starts when the terminal is first shown.
            // A test's window starts none: the user's shell would run what's in its startup files.
            if !self.started_once && !cfg!(test) {
                self.start(cx);
            }
        }
        let dark = t.bg.r < 0.5;
        let pal = ansi(dark);
        let focused = self.focus.is_focused(window);
        let screen = self.parser.screen();
        let (rows, cols) = screen.size();
        let (rows, cols) = (rows.get(), cols.get());
        let cur = (!screen.hide_cursor() && focused && screen.scrollback() == 0)
            .then(|| screen.cursor_position());
        // The scrollback's bar, in lines from its top. A full-screen program's screen has none.
        let (back, off) = if screen.alternate_screen() {
            (0, 0)
        } else {
            (screen.scrollback_len(), screen.scrollback())
        };
        let me = cx.entity().downgrade();
        let lines: Vec<_> = (0..rows)
            .map(|r| {
                let c = cur.filter(|c| c.0 == r).map(|c| c.1);
                runs(screen, r, cols, c, &t, &pal)
            })
            .collect();
        let bounds = self.bounds.clone();
        let title: SharedString = format!("Terminal · {}", self.place).into();
        let scrolled = screen.scrollback() > 0;
        // As a file browser's sheet: in Studio they meet, with only a line between them.
        let flush = crate::settings::prefs_ref(cx).layout == crate::settings::Layout::Studio;
        let grip = crate::app::pane_grip(cx.entity_id(), title.clone(), t);
        let drag = crate::app::DraggedPane {
            id: cx.entity_id(),
            name: title.clone(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .map(|d| match flush {
                true => d.border_t_1(),
                false => d.rounded(crate::theme::size::r12()).border_1(),
            })
            .border_color(if focused { t.accent } else { t.line })
            .overflow_hidden()
            .bg(t.bg)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .pl_1()
                    .pr_2()
                    .h(px(28.))
                    // It's dragged by its grip or name to another place.
                    .child(grip.debug_selector(|| "grip-term".into()))
                    .child(
                        div()
                            .id("term-title")
                            .debug_selector(|| "term-title".into())
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(t.muted)
                            .text_ellipsis()
                            .line_clamp(1)
                            .child(title)
                            .cursor_grab()
                            .tooltip(|_, cx| {
                                crate::widgets::Tip::view(crate::app::DRAG_PANE.into(), cx)
                            })
                            .on_drag(drag, |d, at, _, cx| {
                                crate::widgets::near_pointer(d.clone(), at, cx)
                            }),
                    )
                    .when(scrolled, |d| {
                        d.child(icon_button(
                            "term-bottom",
                            Icon::ArrowDown,
                            "Back to the bottom",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| {
                                this.parser.screen_mut().set_scrollback(0);
                                cx.notify();
                            }),
                        ))
                    })
                    .child(icon_button(
                        "term-cd",
                        Icon::Folder,
                        "cd here: type cd and the pane's folder into the shell",
                        true,
                        t,
                        cx.listener(|_, _, _, cx| cx.emit(TermEvent::CdHere)),
                    ))
                    .child(icon_button(
                        "term-copy",
                        Icon::Copy,
                        "Copy what's on the screen",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.copy_all(cx)),
                    ))
                    .child(icon_button(
                        "term-clear",
                        Icon::Clear,
                        "Clear the screen",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.clear(cx)),
                    ))
                    .map(|d| {
                        if self.id.is_some() || self.starting {
                            d.child(icon_button(
                                "term-end",
                                Icon::Stop,
                                "End the shell",
                                true,
                                t,
                                cx.listener(|this, _, _, cx| this.end_shell(cx)),
                            ))
                        } else {
                            d.child(icon_button(
                                "term-new",
                                Icon::Plus,
                                "New shell",
                                true,
                                t,
                                cx.listener(|_, _, _, cx| cx.emit(TermEvent::New)),
                            ))
                        }
                    })
                    .child(icon_button(
                        "term-hide",
                        Icon::Close,
                        "Close the terminal (its shell ends)",
                        true,
                        t,
                        cx.listener(|_, _, _, cx| cx.emit(TermEvent::Hide)),
                    )),
            )
            .child(crate::scrollbar::custom(
                "term-bar",
                div()
                    .id("term-screen")
                    .key_context(CONTEXT)
                    .track_focus(&self.focus)
                    .on_action(cx.listener(Self::paste))
                    .on_key_down(cx.listener(Self::key))
                    .on_scroll(cx.listener(Self::wheel))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.focus(window, cx);
                        cx.notify();
                    }))
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .overflow_hidden()
                    .px_2()
                    .py_1()
                    .font_family(MONO)
                    .text_size(px(FONT))
                    .line_height(px(line_h))
                    .child(
                        canvas(move |b, _, _| bounds.set(Some(b)), |_, _, _, _| {})
                            .absolute()
                            .size_full(),
                    )
                    .children(lines.into_iter().map(|row| {
                        div()
                            .h(px(line_h))
                            .flex()
                            .flex_row()
                            .whitespace_nowrap()
                            .children(row.into_iter().map(|(text, fg, bg, bold)| {
                                div()
                                    .text_color(fg)
                                    .when_some(bg, |d, b| d.bg(b))
                                    .when(bold, |d| d.font_weight(gpui::FontWeight::BOLD))
                                    .child(text)
                            }))
                    })),
                gpui::point(px(0.), px((back - off) as f32 * line_h)),
                gpui::size(px(0.), px(back as f32 * line_h)),
                move |to, cx| {
                    let _ = me.update(cx, |this, cx| {
                        let back = this.parser.screen().scrollback_len();
                        let lines = (f32::from(to.y) / this.line_h).round() as usize;
                        this.parser
                            .screen_mut()
                            .set_scrollback(back.saturating_sub(lines));
                        cx.notify();
                    });
                },
            ))
            .child(self.status_bar(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::Opening;

    #[test]
    fn a_shell_opened_for_a_dropped_view_is_closed() {
        // Opened before the view went: the view closes it.
        let mut o = Opening::default();
        assert!(o.opened(7));
        assert_eq!(o.drop_view(), Some(7));
        // Taken by the view first (Started): nothing left to close here.
        let mut o = Opening::default();
        assert!(o.opened(8));
        o.id = None;
        assert_eq!(o.drop_view(), None);
        // The view went before the shell opened: the opening thread closes it.
        let mut o = Opening::default();
        assert_eq!(o.drop_view(), None);
        assert!(!o.opened(9));
    }

    use super::*;

    #[test]
    fn keys_become_bytes() {
        let k = |s: &'static str| {
            let mut k = Keystroke::parse(s).unwrap();
            if k.key.chars().count() == 1 && !k.modifiers.control {
                k.key_char = Some(k.key.clone());
            }
            key_bytes(&k, false)
        };
        assert_eq!(k("enter").unwrap(), b"\r");
        assert_eq!(k("ctrl-c").unwrap(), [3]);
        assert_eq!(k("up").unwrap(), b"\x1b[A");
        assert_eq!(k("a").unwrap(), b"a");
        assert_eq!(k("f5").unwrap(), b"\x1b[15~");
        assert!(k("cmd-c").is_none());
    }

    #[test]
    fn questions_are_found_across_reads() {
        let mut tail = vec![];
        let a = scan_asked(&mut tail, b"abc\x1b[");
        assert_eq!(a, Asked::default());
        let a = scan_asked(&mut tail, b"6nxyz");
        assert!(a.cursor && !a.device);
        // Not counted a second time.
        assert_eq!(scan_asked(&mut tail, b"more"), Asked::default());
        // Split at every place, byte by byte.
        let mut tail = vec![];
        let (mut cursor, mut device) = (0, 0);
        for b in b"x\x1b[6ny\x1b[0cz\x1b[c" {
            let a = scan_asked(&mut tail, &[*b]);
            cursor += a.cursor as u32;
            device += a.device as u32;
        }
        assert_eq!((cursor, device), (1, 2));
        // Plain text that looks like one isn't.
        assert_eq!(scan_asked(&mut vec![], b"[6n [c"), Asked::default());
    }

    #[test]
    fn small_wheel_steps_add_up() {
        let mut rem = 0.;
        let mut total = 0;
        for _ in 0..10 {
            total += wheel_lines(&mut rem, 3., 17.);
        }
        // 30 px of 17 is one line, 13 px left.
        assert_eq!(total, 1);
        assert!((rem - 13.).abs() < 1e-4);
        // The other way: it counts back before it goes further.
        assert_eq!(wheel_lines(&mut rem, -30., 17.), -1);
        assert_eq!(wheel_lines(&mut rem, 40., 17.), 2);
    }

    #[test]
    fn a_flood_waits_for_the_screen() {
        let inbox = Inbox::new();
        let max = 64 * 1024;
        let sent = 2 * 1024 * 1024;
        let i2 = inbox.clone();
        let reader = std::thread::spawn(move || {
            for _ in 0..sent / 16384 {
                i2.push(&[b'y'; 16384], max);
            }
        });
        let (mut got, mut most) = (0, 0);
        while got < sent {
            most = most.max(inbox.lock().data.len());
            got += inbox.take().len();
            std::thread::yield_now();
        }
        reader.join().unwrap();
        assert_eq!(got, sent);
        assert!(most < max + 16384, "{most} pending");
    }

    #[test]
    fn a_closed_inbox_lets_the_reader_go() {
        let inbox = Inbox::new();
        let i2 = inbox.clone();
        let reader = std::thread::spawn(move || {
            for _ in 0..100 {
                i2.push(&[0; 1024], 2048);
            }
        });
        std::thread::sleep(Duration::from_millis(50));
        inbox.close();
        reader.join().unwrap();
    }

    /// Timing of a flood through the bounded inbox into the parser, as the screen does it:
    /// `cargo test --release flood_timing -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn flood_timing() {
        let inbox = Inbox::new();
        let i2 = inbox.clone();
        let line =
            b"yyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyy\r\n";
        let total = 32 << 20;
        let began = Instant::now();
        let reader = std::thread::spawn(move || {
            let chunk: Vec<u8> = line.iter().copied().cycle().take(16384).collect();
            for _ in 0..total / chunk.len() {
                i2.push(&chunk, PENDING_MAX);
            }
        });
        let mut p = vt100::Parser::new(nz(60), nz(200), SCROLLBACK);
        let (mut got, mut most, mut turns, mut worst) = (0, 0, 0, Duration::ZERO);
        // As `pump` does: what a turn leaves stays here, and nothing new is taken meanwhile.
        let (mut backlog, mut at) = (vec![], 0);
        while got < total {
            if at >= backlog.len() {
                most = most.max(inbox.lock().data.len());
                backlog = inbox.take();
                at = 0;
            }
            let turn = Instant::now();
            while at < backlog.len() {
                let end = (at + CHUNK).min(backlog.len());
                p.process(&backlog[at..end]);
                got += end - at;
                at = end;
                if turn.elapsed() >= BUDGET {
                    break;
                }
            }
            worst = worst.max(turn.elapsed());
            turns += 1;
        }
        reader.join().unwrap();
        let s = began.elapsed().as_secs_f64();
        println!(
            "{} MB in {s:.2} s = {:.1} MB/s, {turns} turns, longest {worst:?}, \
             most pending {most} bytes",
            total >> 20,
            (total >> 20) as f64 / s
        );
    }

    #[test]
    fn rows_are_runs_of_the_same_colours() {
        let mut p = vt100::Parser::new(nz(3), nz(20), 0);
        p.process(b"hi \x1b[1;31mred\x1b[0m x");
        let t = Theme::new(gpui::WindowAppearance::Light, Default::default());
        let r = runs(p.screen(), 0, 20, None, &t, &ansi(false));
        let texts: Vec<&str> = r.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(texts, ["hi ", "red", " x"]);
        assert!(r[1].3);
    }
}
