//! What two Ferrys say to each other once TLS is up (`tls`), and the checks on it. All of it comes
//! from another computer: a length is checked before room is made for it, and a path never leaves
//! the folder it's saved in.
//!
//! A message is its length (4 bytes, big-endian) and its JSON. A file's bytes are pieces: a length
//! and that many bytes, then `END`, or `FAILED` when the sender couldn't read the rest.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{self, Read, Write};

/// The longest message taken before the other computer is known to be a paired one, and of any
/// but an offer.
pub const SMALL: usize = 16 * 1024;
/// The longest offer: `MOST_ITEMS` with paths of a usual length.
pub const OFFER: usize = 32 * 1024 * 1024;
/// How many files and folders are sent at once.
pub const MOST_ITEMS: usize = 100_000;
/// How deep folders are sent.
pub const DEEPEST: usize = 64;
/// The longest piece of a file.
pub const PIECE: usize = 256 * 1024;
/// The longest name a computer has.
const NAME: usize = 60;

const END: u32 = 0;
const FAILED: u32 = u32::MAX;

/// The first thing said by the computer that connected.
#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Hello {
    /// Pair: its name, and what it holds itself to (`pair::commitment`).
    Pair { name: String, commit: String },
    /// An offer of files follows.
    Send,
}

/// The answer to `Hello::Pair`: this computer's name and its random number.
#[derive(Serialize, Deserialize, Debug)]
pub struct Number {
    pub name: String,
    pub nonce: String,
}

/// The number the other held itself to.
#[derive(Serialize, Deserialize, Debug)]
pub struct Reveal {
    pub nonce: String,
}

/// Yes or no, and why not.
#[derive(Serialize, Deserialize, Debug, Default)]
pub struct Answer {
    pub yes: bool,
    #[serde(default)]
    pub why: String,
}

/// A file or folder offered, by its path under the folder it's saved in ("photos/a.jpg").
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Item {
    pub path: String,
    #[serde(default)]
    pub dir: bool,
    #[serde(default)]
    pub size: u64,
    /// Seconds since 1970; 0 when not known.
    #[serde(default)]
    pub mtime: i64,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Offer {
    pub items: Vec<Item>,
}

/// What became of the files, said by the computer that got them.
#[derive(Serialize, Deserialize, Debug, Default, Clone)]
pub struct Done {
    pub saved: u32,
    /// Path and reason.
    pub failed: Vec<(String, String)>,
}

fn bad(why: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.into())
}

pub fn write<T: Serialize>(to: &mut dyn Write, m: &T) -> io::Result<()> {
    let body = serde_json::to_vec(m).map_err(io::Error::other)?;
    let len = u32::try_from(body.len()).map_err(|_| bad("The message is too long."))?;
    to.write_all(&len.to_be_bytes())?;
    to.write_all(&body)?;
    to.flush()
}

/// The next message, of at most `most` bytes.
pub fn read<T: DeserializeOwned>(from: &mut dyn Read, most: usize) -> io::Result<T> {
    let len = read_len(from)? as usize;
    if len > most {
        return Err(bad("The other computer sent a message that's too long."));
    }
    // Room is made as the bytes come, not for what the length says.
    let mut body = Vec::new();
    from.take(len as u64).read_to_end(&mut body)?;
    if body.len() != len {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    serde_json::from_slice(&body)
        .map_err(|_| bad("The other computer sent something Ferry doesn't understand."))
}

fn read_len(from: &mut dyn Read) -> io::Result<u32> {
    let mut b = [0; 4];
    from.read_exact(&mut b)?;
    Ok(u32::from_be_bytes(b))
}

/// Sends `size` bytes of `from` as pieces. When it can't be read, ends sooner, or `whole` finds
/// at the end that it changed, the other side is told so and it's `Ok(Err(why))`; `Err` is the
/// connection's.
pub fn send_file(
    to: &mut dyn Write,
    from: &mut dyn Read,
    size: u64,
    whole: impl FnOnce() -> Result<(), String>,
    mut sent: impl FnMut(u64),
) -> io::Result<Result<(), String>> {
    let mut buf = vec![0; PIECE];
    let mut left = size;
    while left > 0 {
        let want = left.min(PIECE as u64) as usize;
        let why = match from.read(&mut buf[..want]) {
            Ok(0) => "It got shorter while it was sent.".to_string(),
            Ok(n) => {
                to.write_all(&(n as u32).to_be_bytes())?;
                to.write_all(&buf[..n])?;
                left -= n as u64;
                sent(n as u64);
                continue;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => e.to_string(),
        };
        send_failed(to)?;
        return Ok(Err(why));
    }
    if let Err(why) = whole() {
        send_failed(to)?;
        return Ok(Err(why));
    }
    to.write_all(&END.to_be_bytes())?;
    Ok(Ok(()))
}

/// Says that the file (or what's left of it) couldn't be read.
pub fn send_failed(to: &mut dyn Write) -> io::Result<()> {
    to.write_all(&FAILED.to_be_bytes())
}

/// A file's bytes as they come. An error of the file's own (the sender couldn't read it, it's
/// longer than was said) leaves the connection good: `skip` goes past it to the next file.
pub struct Body<'a> {
    from: &'a mut dyn Read,
    /// Bytes left of the piece being read.
    piece: usize,
    /// Bytes left of the size offered.
    left: u64,
    over: bool,
    /// The connection failed: nothing more can be read.
    pub lost: bool,
}

impl<'a> Body<'a> {
    pub fn new(from: &'a mut dyn Read, size: u64) -> Self {
        Body {
            from,
            piece: 0,
            left: size,
            over: false,
            lost: false,
        }
    }

    fn next_piece(&mut self) -> io::Result<()> {
        let len = read_len(self.from).inspect_err(|_| self.lost = true)?;
        match len {
            END => self.over = true,
            FAILED => {
                self.over = true;
                return Err(bad("The other computer couldn't read it."));
            }
            n if n as usize > PIECE => {
                self.lost = true;
                return Err(bad("The other computer sent a piece that's too long."));
            }
            n => self.piece = n as usize,
        }
        Ok(())
    }

    fn some(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let want = buf.len().min(self.piece);
        let n = self
            .from
            .read(&mut buf[..want])
            .inspect_err(|e| self.lost |= e.kind() != io::ErrorKind::Interrupted)?;
        if n == 0 {
            self.lost = true;
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.piece -= n;
        Ok(n)
    }

    /// Reads past what's left of the file. An error is the connection's.
    pub fn skip(&mut self) -> io::Result<()> {
        let mut buf = vec![0; 64 * 1024];
        while !self.over && !self.lost {
            if self.piece > 0 {
                match self.some(&mut buf) {
                    Err(e) if e.kind() != io::ErrorKind::Interrupted => return Err(e),
                    _ => {}
                }
            } else if let Err(e) = self.next_piece()
                && self.lost
            {
                return Err(e);
            }
        }
        match self.lost {
            true => Err(io::ErrorKind::UnexpectedEof.into()),
            false => Ok(()),
        }
    }
}

impl Read for Body<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.lost {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if buf.is_empty() || self.over {
            return Ok(0);
        }
        if self.piece == 0 {
            self.next_piece()?;
            if self.over {
                return Ok(0);
            }
        }
        if self.piece as u64 > self.left {
            return Err(bad("It's longer than the other computer said."));
        }
        let n = self.some(buf)?;
        self.left -= n as u64;
        Ok(n)
    }
}

/// An offer that passed the checks.
#[derive(Debug)]
pub struct Checked {
    /// Each folder before what's in it, every path made of names safe on this computer.
    pub items: Vec<Item>,
    pub files: u32,
    pub bytes: u64,
}

/// Checks what's offered: paths that stay in their folder, each folder before what's in it, sizes
/// that add up.
pub fn check(offer: Offer) -> Result<Checked, String> {
    check_for(offer, cfg!(windows))
}

/// `check` as on Windows, or not.
pub fn check_for(offer: Offer, windows: bool) -> Result<Checked, String> {
    if offer.items.is_empty() {
        return Err("Nothing was offered.".into());
    }
    if offer.items.len() > MOST_ITEMS {
        return Err(too_many());
    }
    let (mut files, mut bytes) = (0u32, 0u64);
    // Each path as sent, and whether it's a folder.
    let mut seen: HashMap<String, bool> = HashMap::with_capacity(offer.items.len());
    let mut items = Vec::with_capacity(offer.items.len());
    for mut item in offer.items {
        let names: Vec<&str> = item.path.split('/').collect();
        if names.len() > DEEPEST || !names.iter().all(|n| is_name(n)) {
            return Err(format!(
                "A name in it can't be saved: {}",
                shown(&item.path, 80)
            ));
        }
        if let Some((parent, _)) = item.path.rsplit_once('/')
            && seen.get(parent) != Some(&true)
        {
            return Err("It names a file without its folder.".into());
        }
        let safe: Vec<String> = names.iter().map(|n| safe_name(n, windows)).collect();
        let safe = safe.join("/");
        if seen
            .insert(std::mem::take(&mut item.path), item.dir)
            .is_some()
        {
            return Err("It names a file twice.".into());
        }
        if !item.dir {
            files += 1;
            bytes = bytes
                .checked_add(item.size)
                .ok_or("Its sizes don't add up.")?;
        }
        item.path = safe;
        items.push(item);
    }
    Ok(Checked {
        items,
        files,
        bytes,
    })
}

pub fn too_many() -> String {
    format!("That's more than {MOST_ITEMS} files and folders. Put them in a ZIP first.")
}

/// Whether `n` is one name, not a way out of the folder.
fn is_name(n: &str) -> bool {
    !n.is_empty() && n != "." && n != ".." && n.len() <= 255 && !n.chars().any(char::is_control)
}

/// `n` as a name this computer can save. A name that marks an archive opened as a folder
/// ("a.zip!") loses its mark, or what's in that folder would go into the ZIP beside it.
fn safe_name(n: &str, windows: bool) -> String {
    let mut s = n.to_string();
    if windows {
        s = s
            .chars()
            .map(|c| match c {
                '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\\' => '_',
                c => c,
            })
            .collect();
        if s.ends_with(['.', ' ']) {
            s.pop();
            s.push('_');
        }
        let stem = s.split('.').next().unwrap_or_default().trim_end();
        let device = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"]
            .iter()
            .any(|d| stem.eq_ignore_ascii_case(d));
        let mut chars = stem.chars();
        let head: String = chars.by_ref().take(3).collect();
        let port = (head.eq_ignore_ascii_case("COM") || head.eq_ignore_ascii_case("LPT"))
            && matches!(
                (chars.next(), chars.next()),
                (Some('0'..='9' | '¹' | '²' | '³'), None)
            );
        if device || port {
            s.insert(0, '_');
        }
    }
    if s.ends_with('!') {
        s.pop();
        s.push('_');
    }
    s
}

/// Text from another computer, fit to show: one line, without characters that hide or turn
/// others round, `most` of them.
pub fn shown(s: &str, most: usize) -> String {
    let mut out: String = s
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                    | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{061c}')
        })
        .take(most + 1)
        .collect();
    if out.chars().count() > most {
        out = out.chars().take(most - 1).collect::<String>() + "…";
    }
    out.trim().to_string()
}

/// A computer's name as the other gave it.
pub fn computer(s: &str) -> String {
    match shown(s, NAME) {
        n if n.is_empty() => "A computer without a name".into(),
        n => n,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, size: u64) -> Item {
        Item {
            path: path.into(),
            dir: false,
            size,
            mtime: 0,
        }
    }

    fn dir(path: &str) -> Item {
        Item {
            dir: true,
            ..file(path, 0)
        }
    }

    fn checked(items: Vec<Item>) -> Result<Checked, String> {
        check_for(Offer { items }, false)
    }

    #[test]
    fn paths_that_leave_the_folder_are_refused() {
        for p in [
            "",
            "/etc/passwd",
            "../a",
            "a/../../b",
            "a//b",
            "./a",
            "..",
            "a/",
            "a\0b",
            "a\nb",
        ] {
            assert!(checked(vec![dir("a"), file(p, 1)]).is_err(), "{p:?}");
        }
        assert!(checked(vec![file(&"x".repeat(256), 1)]).is_err());
        let deep = vec!["d"; DEEPEST + 1].join("/");
        assert!(checked(vec![file(&deep, 1)]).is_err());
    }

    #[test]
    fn a_folder_comes_before_what_is_in_it_and_nothing_twice() {
        assert!(checked(vec![file("a/b", 1)]).is_err());
        assert!(checked(vec![file("a", 1), file("a/b", 1)]).is_err());
        assert!(checked(vec![file("a", 1), file("a", 1)]).is_err());
        assert!(checked(vec![]).is_err());
        let c = checked(vec![dir("a"), file("a/b", 3), file("c", 4)]).unwrap();
        assert_eq!((c.files, c.bytes, c.items.len()), (2, 7, 3));
    }

    #[test]
    fn sizes_that_overflow_are_refused() {
        assert!(checked(vec![file("a", u64::MAX), file("b", 1)]).is_err());
    }

    #[test]
    fn a_folder_named_as_an_opened_archive_is_not_one() {
        let c = checked(vec![dir("a.zip!"), file("a.zip!/b", 1)]).unwrap();
        assert_eq!(c.items[1].path, "a.zip_/b");
        assert!(!crate::inside::is_inside(&format!(
            "/d/{}",
            c.items[1].path
        )));
    }

    #[test]
    fn names_windows_cannot_hold_are_changed_there() {
        for (n, want) in [
            ("a:b?.txt", "a_b_.txt"),
            ("..\\x", ".._x"),
            ("end.", "end_"),
            ("nul", "_nul"),
            ("COM1.txt", "_COM1.txt"),
            ("com10.txt", "com10.txt"),
            ("été.txt", "été.txt"),
        ] {
            assert_eq!(safe_name(n, true), want);
        }
        assert_eq!(safe_name("a:b", false), "a:b");
    }

    #[test]
    fn a_long_message_is_refused_before_it_is_read() {
        let mut b = (SMALL as u32 + 1).to_be_bytes().to_vec();
        b.extend([b' '; 10]);
        let e = read::<Answer>(&mut &b[..], SMALL).unwrap_err();
        assert!(e.to_string().contains("too long"), "{e}");
        // Cut off.
        let mut b = Vec::new();
        write(&mut b, &Answer::default()).unwrap();
        b.pop();
        assert!(read::<Answer>(&mut &b[..], SMALL).is_err());
    }

    #[test]
    fn a_file_comes_whole_and_the_next_one_after_a_bad_one() {
        let mut b = Vec::new();
        let big = vec![7u8; PIECE + 5];
        send_file(&mut b, &mut &big[..], big.len() as u64, || Ok(()), |_| ())
            .unwrap()
            .unwrap();
        // Shorter than was said.
        send_file(&mut b, &mut &b"abc"[..], 9, || Ok(()), |_| ())
            .unwrap()
            .unwrap_err();
        send_file(&mut b, &mut &b"last"[..], 4, || Ok(()), |_| ())
            .unwrap()
            .unwrap();
        let mut from = &b[..];
        let mut got = Vec::new();
        Body::new(&mut from, big.len() as u64)
            .read_to_end(&mut got)
            .unwrap();
        assert!(got == big);
        let mut body = Body::new(&mut from, 9);
        assert!(body.read_to_end(&mut Vec::new()).is_err());
        assert!(!body.lost);
        body.skip().unwrap();
        // Longer than was said: refused, and gone past.
        let mut body = Body::new(&mut from, 2);
        assert!(body.read_to_end(&mut Vec::new()).is_err());
        body.skip().unwrap();
        assert!(from.is_empty());
    }

    #[test]
    fn a_file_cut_off_is_an_error() {
        let mut b = Vec::new();
        send_file(&mut b, &mut &b"abcd"[..], 4, || Ok(()), |_| ())
            .unwrap()
            .unwrap();
        for n in 0..b.len() {
            let mut from = &b[..n];
            let mut body = Body::new(&mut from, 4);
            assert!(body.read_to_end(&mut Vec::new()).is_err(), "{n}");
            assert!(body.lost && body.skip().is_err());
        }
    }

    #[test]
    fn names_from_others_are_shown_plain() {
        assert_eq!(computer("Ann\u{202e}\n's Mac"), "Ann's Mac");
        assert_eq!(computer("\u{200b} "), "A computer without a name");
        assert_eq!(shown("abcdef", 4), "abc…");
    }
}
