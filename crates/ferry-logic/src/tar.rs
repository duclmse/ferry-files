//! A tar archive's entries, read from its stream a step at a time: each step says how many
//! bytes come next for it and how many to skip before them (an entry's data), so a reader only
//! hands over headers. ustar, old (V7) headers, GNU's long names and sizes in base 256, and
//! pax's extended headers (path, size, mtime) are read.

/// A file or folder in the archive.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Without a trailing slash.
    pub name: String,
    pub size: u64,
    /// Seconds since 1970, 0 when not given.
    pub mtime: i64,
    pub dir: bool,
    /// Where its data starts in the (unpacked) stream.
    pub offset: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The first header isn't a tar header.
    NotTar,
    /// A header in the middle isn't one.
    Damaged,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Error::NotTar => "Not a valid TAR archive",
            Error::Damaged => "This TAR archive is damaged",
        })
    }
}

/// What the scanner wants next: skip `skip` bytes, then hand over `want`; none when done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Want {
    pub skip: u64,
    pub want: usize,
}

/// What a header carries over to the entry after it (GNU's long name, pax's records).
#[derive(Debug, Default)]
struct Carry {
    name: Option<String>,
    size: Option<u64>,
    mtime: Option<i64>,
}

#[derive(Debug)]
enum Expect {
    Header,
    /// A GNU long name ('L'), or pax records for the next entry ('x'), `size` bytes of them.
    Long {
        pax: bool,
        size: u64,
    },
}

/// Reads entries from the stream: start with `first()`, then hand `step` what it wants.
#[derive(Debug)]
pub struct Scan {
    /// Where the bytes asked for next start in the stream.
    pos: u64,
    expect: Expect,
    carry: Carry,
    empties: u8,
    started: bool,
    done: bool,
}

impl Default for Scan {
    fn default() -> Scan {
        Scan::new()
    }
}

/// Header blocks and records within them are 512 bytes.
const BLOCK: u64 = 512;

fn padded(n: u64) -> u64 {
    n.div_ceil(BLOCK) * BLOCK
}

fn text(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

/// A number in octal text, or (GNU) big-endian base 256 when the first byte's high bit is set.
fn number(b: &[u8]) -> u64 {
    if b.first().is_some_and(|&c| c & 0x80 != 0) {
        return b[1..]
            .iter()
            .fold((b[0] & 0x7f) as u64, |n, &c| (n << 8) | c as u64);
    }
    let s = text(b);
    u64::from_str_radix(s.trim(), 8).unwrap_or(0)
}

fn is_header(h: &[u8]) -> bool {
    if h.get(257..262) == Some(b"ustar") {
        return true;
    }
    // Old headers have no magic: the checksum, with its own field counted as spaces.
    let stored = number(&h[148..156]);
    let sum: u64 = h
        .iter()
        .enumerate()
        .map(|(i, &c)| {
            if (148..156).contains(&i) {
                32
            } else {
                c as u64
            }
        })
        .sum();
    stored != 0 && (sum == stored || sum == stored | 0x8000)
}

impl Scan {
    pub fn new() -> Scan {
        Scan {
            pos: 0,
            expect: Expect::Header,
            carry: Carry::default(),
            empties: 0,
            started: false,
            done: false,
        }
    }

    /// What to hand over first: the first header.
    pub fn first(&self) -> Want {
        Want {
            skip: 0,
            want: BLOCK as usize,
        }
    }

    /// Takes what was asked for (fewer bytes where the stream ended): an entry if it completed
    /// one, and what's wanted next, none at the end.
    pub fn step(&mut self, b: &[u8]) -> Result<(Option<Entry>, Option<Want>), Error> {
        if self.done {
            return Ok((None, None));
        }
        let header = Want {
            skip: 0,
            want: BLOCK as usize,
        };
        match std::mem::replace(&mut self.expect, Expect::Header) {
            Expect::Long { pax, size } => {
                self.pos += b.len() as u64;
                let data = &b[..(size as usize).min(b.len())];
                if pax {
                    self.pax(data);
                } else {
                    self.carry.name = Some(text(data));
                }
                Ok((None, Some(header)))
            }
            Expect::Header => {
                if b.len() < BLOCK as usize {
                    self.done = true;
                    return if self.started {
                        Ok((None, None))
                    } else {
                        Err(Error::NotTar)
                    };
                }
                self.pos += BLOCK;
                if b.iter().all(|&c| c == 0) {
                    self.empties += 1;
                    if self.empties >= 2 || !self.started {
                        self.done = true;
                        return if self.started {
                            Ok((None, None))
                        } else {
                            Err(Error::NotTar)
                        };
                    }
                    return Ok((None, Some(header)));
                }
                self.empties = 0;
                if !is_header(b) {
                    self.done = true;
                    return Err(if self.started {
                        Error::Damaged
                    } else {
                        Error::NotTar
                    });
                }
                self.started = true;
                let kind = b[156];
                let mut size = number(&b[124..136]);
                match kind {
                    b'L' | b'x' => {
                        self.expect = Expect::Long {
                            pax: kind == b'x',
                            size,
                        };
                        return Ok((
                            None,
                            Some(Want {
                                skip: 0,
                                want: padded(size) as usize,
                            }),
                        ));
                    }
                    // Global pax records and GNU long link names: nothing shown uses them.
                    b'g' | b'K' => {
                        self.pos += padded(size);
                        return Ok((
                            None,
                            Some(Want {
                                skip: padded(size),
                                want: BLOCK as usize,
                            }),
                        ));
                    }
                    _ => {}
                }
                let carry = std::mem::take(&mut self.carry);
                size = carry.size.unwrap_or(size);
                let name = carry.name.unwrap_or_else(|| {
                    let (n, prefix) = (text(&b[..100]), text(&b[345..500]));
                    if prefix.is_empty() {
                        n
                    } else {
                        format!("{prefix}/{n}")
                    }
                });
                let dir = kind == b'5' || name.ends_with('/');
                // Links, devices and folders have no data, whatever their size says.
                let data = if matches!(kind, b'0' | 0 | b'7') && !dir {
                    size
                } else {
                    0
                };
                let offset = self.pos;
                self.pos += padded(data);
                let next = Some(Want {
                    skip: padded(data),
                    want: BLOCK as usize,
                });
                let name = name.trim_end_matches('/').to_string();
                if name.is_empty() || name == "." {
                    return Ok((None, next));
                }
                let entry = Entry {
                    name: name.strip_prefix("./").map(String::from).unwrap_or(name),
                    size: if dir { 0 } else { size },
                    mtime: carry.mtime.unwrap_or(number(&b[136..148]) as i64),
                    dir,
                    offset,
                };
                Ok((Some(entry), next))
            }
        }
    }

    /// pax records: "length key=value\n", each.
    fn pax(&mut self, mut data: &[u8]) {
        while let Some(sp) = data.iter().position(|&c| c == b' ') {
            let Some(len) = std::str::from_utf8(&data[..sp])
                .ok()
                .and_then(|s| s.parse::<usize>().ok())
            else {
                return;
            };
            if len <= sp || len > data.len() {
                return;
            }
            let rec = String::from_utf8_lossy(&data[sp + 1..len]);
            let rec = rec.strip_suffix('\n').unwrap_or(&rec);
            if let Some((k, v)) = rec.split_once('=') {
                match k {
                    "path" => self.carry.name = Some(v.to_string()),
                    "size" => self.carry.size = v.parse().ok(),
                    "mtime" => self.carry.mtime = v.split('.').next().and_then(|s| s.parse().ok()),
                    _ => {}
                }
            }
            data = &data[len..];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(name: &str, kind: u8, size: u64) -> Vec<u8> {
        let mut h = vec![0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        h[124..135].copy_from_slice(format!("{size:011o}").as_bytes());
        h[136..147].copy_from_slice(format!("{:011o}", 1_700_000_000).as_bytes());
        h[156] = kind;
        h[257..263].copy_from_slice(b"ustar\0");
        h[148..156].copy_from_slice(b"        ");
        let sum: u32 = h.iter().map(|&c| c as u32).sum();
        h[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
        h
    }

    fn with_data(mut h: Vec<u8>, data: &[u8]) -> Vec<u8> {
        h.extend_from_slice(data);
        h.resize(512 + padded(data.len() as u64) as usize, 0);
        h
    }

    /// Runs a scan over `tar` as a reader would: skipping, then handing over what's wanted.
    fn scan(tar: &[u8]) -> Result<Vec<Entry>, Error> {
        let mut s = Scan::new();
        let mut want = Some(s.first());
        let mut at = 0usize;
        let mut out = vec![];
        while let Some(w) = want {
            at = (at + w.skip as usize).min(tar.len());
            let end = (at + w.want).min(tar.len());
            let (e, next) = s.step(&tar[at..end])?;
            at = end;
            out.extend(e);
            want = next;
        }
        Ok(out)
    }

    #[test]
    fn reads_names_sizes_and_where_data_is() {
        let pax = "29 path=a/very/long/name.txt\n";
        let mut tar = vec![];
        tar.extend(header("dir/", b'5', 0));
        tar.extend(with_data(header("dir/a.txt", b'0', 5), b"hello"));
        tar.extend(with_data(header("././@LongLink", b'L', 9), b"long/name"));
        tar.extend(with_data(header("short", b'0', 3), b"abc"));
        tar.extend(with_data(
            header("PaxHeader", b'x', pax.len() as u64),
            pax.as_bytes(),
        ));
        tar.extend(with_data(header("cut", b'0', 2), b"xy"));
        tar.extend([0u8; 1024]);
        let e = scan(&tar).unwrap();
        let names: Vec<_> = e.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            ["dir", "dir/a.txt", "long/name", "a/very/long/name.txt"]
        );
        assert!(e[0].dir);
        assert_eq!(e[1].size, 5);
        assert_eq!(&tar[e[1].offset as usize..][..5], b"hello");
        assert_eq!(&tar[e[2].offset as usize..][..3], b"abc");
        assert_eq!(&tar[e[3].offset as usize..][..2], b"xy");
        assert_eq!(e[1].mtime, 1_700_000_000);
    }

    #[test]
    fn says_what_isnt_a_tar() {
        assert_eq!(scan(b"hello"), Err(Error::NotTar));
        assert_eq!(scan(&[7u8; 1024]), Err(Error::NotTar));
        // An archive cut short ends where it ends.
        let tar = with_data(header("a", b'0', 3), b"abc");
        assert_eq!(scan(&tar).unwrap().len(), 1);
    }

    #[test]
    fn reads_gnus_base_256_sizes() {
        assert_eq!(number(&[0x80, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0]), 65_536);
        assert_eq!(number(b"0000017\0"), 15);
    }
}
