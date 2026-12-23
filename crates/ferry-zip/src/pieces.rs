//! A file read in parts fetched as they're needed.

use std::io::{self, Read, Seek, SeekFrom};

/// A part of a file wanted and not yet there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Need {
    pub start: u64,
    pub len: u64,
}

/// A file of `len` bytes of which only some parts are known (fetched so far), to read as a
/// `Read + Seek`. A read of a part not there fails, and the part is kept in `need`: a reader
/// that goes on past a failed read (a picture left out) adds what it lacks too, so one pass
/// can name all it lacks, for the page to fetch at once.
#[derive(Debug, Default)]
pub struct Pieces {
    len: u64,
    pos: u64,
    /// Known parts by where they start, none overlapping or touching another.
    parts: Vec<(u64, Vec<u8>)>,
    /// What failed reads wanted (and `want` lacked), in the order asked.
    need: Vec<Need>,
}

impl Pieces {
    pub fn new(len: u64) -> Pieces {
        Pieces {
            len,
            ..Pieces::default()
        }
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Adds what's at `start`, joining it to the parts it overlaps or touches. Bytes are copied
    /// once: a part it extends is grown in place.
    pub fn put(&mut self, start: u64, bytes: &[u8]) {
        let end = (start.saturating_add(bytes.len() as u64)).min(self.len);
        if end <= start {
            return;
        }
        let bytes = &bytes[..(end - start) as usize];
        // The parts it touches: from the first ending at or after `start` to the last starting
        // at or before `end`.
        let first = self
            .parts
            .partition_point(|(s, b)| s + (b.len() as u64) < start);
        let last = self.parts.partition_point(|(s, _)| *s <= end);
        if first == last {
            self.parts.insert(first, (start, bytes.to_vec()));
            return;
        }
        if self.get(start, end).is_some() {
            return;
        }
        let from = start.min(self.parts[first].0);
        let (ls, lb) = &self.parts[last - 1];
        let to = end.max(ls + lb.len() as u64);
        let mut joined = if self.parts[first].0 == from {
            std::mem::take(&mut self.parts[first].1)
        } else {
            Vec::new()
        };
        joined.resize((to - from) as usize, 0);
        // The first part, if taken, is empty now and copies nothing.
        for (s, b) in self.parts[first..last]
            .iter()
            .map(|(s, b)| (*s, b.as_slice()))
            .chain([(start, bytes)])
        {
            joined[(s - from) as usize..][..b.len()].copy_from_slice(b);
        }
        self.parts.splice(first..last, [(from, joined)]);
    }

    /// The known part covering `start` to `end`.
    fn get(&self, start: u64, end: u64) -> Option<&[u8]> {
        let k = self
            .parts
            .partition_point(|(s, _)| *s <= start)
            .checked_sub(1)?;
        let (s, b) = &self.parts[k];
        let e = s + b.len() as u64;
        (end <= e).then(|| &b[(start - s) as usize..(end - s) as usize])
    }

    /// Notes the parts of `start` to `start + len` not there yet as needed; whether all of it is.
    pub fn want(&mut self, start: u64, len: u64) -> bool {
        let end = start.saturating_add(len).min(self.len);
        let had = self.need.len();
        let mut at = start;
        let mut k = self
            .parts
            .partition_point(|(s, b)| s + (b.len() as u64) <= start);
        while at < end {
            let (s, e) = match self.parts.get(k) {
                Some((s, b)) => (*s, s + b.len() as u64),
                None => (end, end),
            };
            if s > at {
                let to = s.min(end);
                self.need.push(Need {
                    start: at,
                    len: to - at,
                });
            }
            at = at.max(e);
            k += 1;
        }
        self.need.len() == had
    }

    /// What's needed, sorted, overlaps joined and gaps of less than `gap` bytes filled (one
    /// fetch costs more than a few bytes more), and forgotten here.
    pub fn take_needs(&mut self, gap: u64) -> Vec<Need> {
        let mut need = std::mem::take(&mut self.need);
        need.sort_by_key(|n| n.start);
        let mut out: Vec<Need> = Vec::with_capacity(need.len());
        for n in need {
            match out.last_mut() {
                Some(p) if n.start <= p.start + p.len + gap => {
                    p.len = p.len.max(n.start + n.len - p.start);
                }
                _ => out.push(n),
            }
        }
        out
    }
}

impl Read for Pieces {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let end = (self.pos + buf.len() as u64).min(self.len);
        if end <= self.pos {
            return Ok(0);
        }
        match self.get(self.pos, end) {
            Some(b) => {
                let n = b.len();
                buf[..n].copy_from_slice(b);
                self.pos = end;
                Ok(n)
            }
            None => {
                self.want(self.pos, end - self.pos);
                Err(io::Error::new(io::ErrorKind::WouldBlock, "not fetched yet"))
            }
        }
    }
}

impl Seek for Pieces {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let p = match to {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::End(d) => self.len.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        self.pos =
            p.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "before the start"))?;
        Ok(self.pos)
    }
}

/// `Pieces` shared with whoever fetches the parts, so it can be read through a reader that
/// owns it (`Zip::open`, `Book::open_from`) and filled between tries.
#[derive(Debug, Clone, Default)]
pub struct Shared(pub std::rc::Rc<std::cell::RefCell<Pieces>>);

impl Read for Shared {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.borrow_mut().read(buf)
    }
}

impl Seek for Shared {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.0.borrow_mut().seek(to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_join_what_they_get() {
        let mut p = Pieces::new(10);
        p.put(6, b"6789");
        p.put(0, b"012");
        assert_eq!(p.parts.len(), 2);
        p.put(2, b"2345");
        assert_eq!(p.parts.len(), 1);
        assert_eq!(p.get(0, 10), Some(&b"0123456789"[..]));
        p.put(3, b"xx");
        assert_eq!(p.get(0, 10), Some(&b"0123456789"[..]), "what's there stays");
    }

    #[test]
    fn pieces_join_parts_on_either_side_and_past_them() {
        let mut p = Pieces::new(20);
        p.put(2, b"23");
        p.put(6, b"67");
        p.put(10, b"ab");
        // From before the first to past the second, touching neither end exactly.
        p.put(1, b"1xxxxxx8");
        assert_eq!(p.parts.len(), 2);
        assert_eq!(p.get(1, 9), Some(&b"1xxxxxx8"[..]));
        p.put(9, b"9");
        assert_eq!(p.parts.len(), 1);
        assert_eq!(p.get(1, 12), Some(&b"1xxxxxx89ab"[..]));
        p.put(18, b"tail past the end");
        assert_eq!(p.get(18, 20), Some(&b"ta"[..]));
    }

    #[test]
    fn pieces_name_every_gap_and_join_them() {
        let mut p = Pieces::new(100);
        p.put(10, &[0; 10]);
        p.put(30, &[0; 10]);
        assert!(p.want(12, 5));
        assert!(!p.want(0, 50));
        assert!(!p.want(95, 50));
        assert_eq!(
            p.take_needs(0),
            [
                Need { start: 0, len: 10 },
                Need { start: 20, len: 10 },
                Need { start: 40, len: 10 },
                Need { start: 95, len: 5 },
            ]
        );
        assert!(p.take_needs(0).is_empty(), "taken");
        p.want(0, 10);
        p.want(20, 10);
        p.want(95, 5);
        assert_eq!(
            p.take_needs(10),
            [Need { start: 0, len: 30 }, Need { start: 95, len: 5 }]
        );
    }
}
