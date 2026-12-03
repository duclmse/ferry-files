//! The terminal under a pane (the Tauri app's `src/app/terminal.rs`): a shell in a
//! pseudo-terminal on the pane's device (this computer, a phone over adb, an SFTP server over
//! ssh), through ferry-core's `terminal`. `vt100` keeps the screen and 5,000 lines of
//! scrollback; each row is drawn as runs of characters with the same colours. Hiding the
//! terminal keeps the shell running.

use crate::icons::Icon;
use crate::theme::{theme, Theme, MONO};
use crate::widgets::{icon_button, word_button};
use ferry_core::device::Device;
use ferry_core::terminal;
use futures::channel::mpsc::{unbounded, UnboundedSender};
use futures::StreamExt;
use gpui::{
    actions, canvas, div, prelude::*, px, rgb, App, Bounds, ClipboardItem, Context, EventEmitter,
    FocusHandle, Focusable, KeyBinding, KeyDownEvent, Keystroke, NoAction, Pixels, Rgba,
    ScrollWheelEvent, SharedString, Window,
};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

const CONTEXT: &str = "Terminal";
const SCROLLBACK: usize = 5000;
const FONT: f32 = 13.;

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
        .map(|k| KeyBinding::new(k, NoAction, c))
        .collect();
    b.push(KeyBinding::new(
        if cfg!(target_os = "macos") {
            "cmd-v"
        } else {
            "ctrl-shift-v"
        },
        TermPaste,
        c,
    ));
    cx.bind_keys(b);
}

fn nz(v: u16) -> std::num::NonZeroU16 {
    std::num::NonZeroU16::new(v).unwrap_or(std::num::NonZeroU16::MIN)
}

/// What the shell's thread sends.
enum Msg {
    Out(Vec<u8>),
    /// The shell that ended (its id), and its code.
    Exit(u32, Option<u32>),
    Failed(String),
    Started(u32),
}

pub enum TermEvent {
    /// Hide the terminal (the shell keeps running).
    Hide,
    /// Go to the pane's folder.
    CdHere,
    /// Start a new shell in the pane's folder (`new_shell`).
    New,
}

pub struct TermView {
    dev: Arc<Device>,
    /// Where the shell starts, and the device's name.
    dir: String,
    place: String,
    on_computer: bool,
    id: Option<u32>,
    starting: bool,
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
            while let Some(m) = rx.next().await {
                if this.update(cx, |this, cx| this.got(m, cx)).is_err() {
                    break;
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
            parser: vt100::Parser::new(nz(24), nz(80), SCROLLBACK),
            typed: vec![],
            focus: cx.focus_handle(),
            size: (24, 80),
            char_w: 8.,
            bounds: Rc::new(Cell::new(None)),
            tx: Some(tx),
            wtx,
        }
    }

    pub fn focus(&self, window: &mut Window) {
        window.focus(&self.focus);
    }

    fn got(&mut self, m: Msg, cx: &mut Context<Self>) {
        match m {
            Msg::Out(b) => {
                self.parser.process(&b);
                // Asked where the cursor is (Windows' ConPTY asks before it shows anything):
                // answered as a terminal would.
                if contains(&b, b"[6n") {
                    let (r, c) = self.parser.screen().cursor_position();
                    self.answer(format!("[{};{}R", r + 1, c + 1).into_bytes());
                }
                if contains(&b, b"[c") || contains(&b, b"[0c") {
                    self.answer(b"[?1;2c".to_vec());
                }
            }
            Msg::Started(id) => {
                self.starting = false;
                self.id = Some(id);
                let typed = std::mem::take(&mut self.typed);
                if !typed.is_empty() {
                    self.type_in(typed, cx);
                }
            }
            Msg::Failed(e) => {
                self.starting = false;
                self.parser
                    .process(format!("\x1b[0;31m{e}\x1b[0m\r\n").as_bytes());
            }
            Msg::Exit(id, code) => {
                // An old shell's end: the one running now is another.
                if self.id.is_some_and(|now| now != id) {
                    return;
                }
                self.id = None;
                let words = match code {
                    Some(0) | None => {
                        "\r\n\x1b[0;2m[The shell ended. Press a key for a new one.]\x1b[0m\r\n"
                            .to_string()
                    }
                    Some(c) => format!(
                        "\r\n\x1b[0;2m[The shell ended with code {c}. Press a key for a new \
                         one.]\x1b[0m\r\n"
                    ),
                };
                self.parser.process(words.as_bytes());
            }
        }
        cx.notify();
    }

    /// Starts a shell, unless one runs or is starting.
    fn start(&mut self, cx: &mut Context<Self>) {
        if self.id.is_some() || self.starting {
            return;
        }
        let Some(tx) = self.tx.clone() else { return };
        self.starting = true;
        let (dev, dir, (rows, cols)) = (self.dev.clone(), self.dir.clone(), self.size);
        cx.background_executor()
            .spawn(async move {
                let (out, exit) = (tx.clone(), tx.clone());
                let got = terminal::open(
                    &dev,
                    &dir,
                    rows,
                    cols,
                    move |_, data| {
                        let _ = out.unbounded_send(Msg::Out(data.to_vec()));
                    },
                    move |id, code| {
                        let _ = exit.unbounded_send(Msg::Exit(id, code));
                    },
                );
                let _ = tx.unbounded_send(match got {
                    Ok(id) => Msg::Started(id),
                    Err(e) => Msg::Failed(e),
                });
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
        } else {
            self.typed.extend(bytes);
        }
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

    fn wheel(&mut self, ev: &ScrollWheelEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.parser.screen().alternate_screen() {
            return;
        }
        let dy: f32 = ev.delta.pixel_delta(window.line_height()).y.into();
        let lines = (dy / 16.).round() as isize;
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
    fn fit(&mut self, line_h: f32) {
        let Some(b) = self.bounds.get() else { return };
        let (w, h): (f32, f32) = (b.size.width.into(), b.size.height.into());
        let cols = ((w - 16.) / self.char_w).floor().clamp(10., 1000.) as u16;
        let rows = ((h - 8.) / line_h).floor().clamp(2., 500.) as u16;
        if (rows, cols) != self.size {
            self.size = (rows, cols);
            self.parser.screen_mut().set_size(nz(rows), nz(cols));
            if let Some(id) = self.id {
                let _ = terminal::resize(id, rows, cols);
            }
        }
    }
}

impl Drop for TermView {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            terminal::close(id);
        }
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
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

/// The 16 colours, as the web view's `--ansi-*` tokens have them.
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
            "" => " ".to_string(),
            s => s.to_string(),
        };
        let bold = cell.bold();
        match out.last_mut() {
            Some(last) if last.1 == fg && last.2 == bg && last.3 == bold => last.0.push_str(&text),
            _ => out.push((text, fg, bg, bold)),
        }
    }
    // Spaces at the end of a row, with no background, aren't drawn.
    if let Some(last) = out.last_mut() {
        if last.2.is_none() {
            let trimmed = last.0.trim_end().len();
            last.0.truncate(trimmed);
        }
    }
    out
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
        self.fit(line_h);
        if self.bounds.get().is_none() {
            // Its size is known once drawn: then the shell starts, that size.
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
        if self.id.is_none() && !self.starting && self.bounds.get().is_some() && self.tx.is_some() {
            // A shell starts when the terminal is first shown.
            if self.parser.screen().contents().is_empty() {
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
        let lines: Vec<_> = (0..rows)
            .map(|r| {
                let c = cur.filter(|c| c.0 == r).map(|c| c.1);
                runs(screen, r, cols, c, &t, &pal)
            })
            .collect();
        let bounds = self.bounds.clone();
        let title: SharedString = format!("Terminal · {}", self.place).into();
        div()
            .size_full()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(t.line)
            .bg(t.bg)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .h(px(28.))
                    .child(div().flex_1().text_xs().text_color(t.muted).child(title))
                    .child(icon_button(
                        "term-cd",
                        Icon::Folder,
                        "Go to the pane's folder",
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
                        Icon::Trash,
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
                            d.child(word_button(
                                "term-new",
                                None,
                                "New shell",
                                false,
                                t,
                                cx.listener(|_, _, _, cx| cx.emit(TermEvent::New)),
                            ))
                        }
                    })
                    .child(icon_button(
                        "term-hide",
                        Icon::Close,
                        "Hide the terminal (the shell keeps running)",
                        true,
                        t,
                        cx.listener(|_, _, _, cx| cx.emit(TermEvent::Hide)),
                    )),
            )
            .child(
                div()
                    .id("term-screen")
                    .key_context(CONTEXT)
                    .track_focus(&self.focus)
                    .on_action(cx.listener(Self::paste))
                    .on_key_down(cx.listener(Self::key))
                    .on_scroll_wheel(cx.listener(Self::wheel))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.focus(window);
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
                    .when(focused, |d| d.border_1().border_color(t.accent))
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
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_become_bytes() {
        let k = |s: &str| {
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
