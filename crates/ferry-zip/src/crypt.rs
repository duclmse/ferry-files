//! Entries locked with a password: the old ZipCrypto (PKWARE's "traditional" encryption, easily
//! broken but still what many tools write) and WinZip's AES, which says itself whether what was
//! read is what was written.

use crate::crc::step;
use crate::{Entry, Error, damaged};
use std::io::Read;

/// WinZip's AES, as an entry's extra field 0x9901 describes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Aes {
    /// 1, 2 or 3: a key of 128, 192 or 256 bits.
    pub(crate) strength: u8,
    /// AE-2 leaves the CRC-32 out (it would tell something of a small file).
    pub(crate) no_crc: bool,
}

/// What undoes an entry's encryption as its bytes are read.
pub(crate) enum Lock {
    None,
    ZipCrypto(Keys),
    #[cfg(feature = "aes")]
    Aes(Box<aes::Opener>),
}

impl Lock {
    /// Reads what comes before the entry's data from `src`, checking the password, and how many
    /// bytes of the entry aren't its data (those before it and after it).
    pub(crate) fn open(
        e: &Entry,
        password: Option<&[u8]>,
        src: &mut impl Read,
    ) -> Result<(Lock, u64), Error> {
        if !e.encrypted() {
            return Ok((Lock::None, 0));
        }
        let password = password.ok_or(Error::Encrypted)?;
        // PKWARE's strong encryption, which is another one and not published in full.
        if e.flags & 0x40 != 0 {
            return Err(Error::Cipher);
        }
        match e.aes {
            #[cfg(feature = "aes")]
            Some(a) => {
                let (o, around) = aes::Opener::new(a, password, e.packed, src)?;
                Ok((Lock::Aes(Box::new(o)), around))
            }
            #[cfg(not(feature = "aes"))]
            Some(_) => Err(Error::Cipher),
            None => {
                if e.packed < HEADER as u64 {
                    return Err(damaged("a locked entry is cut short"));
                }
                Ok((
                    Lock::ZipCrypto(Keys::open(e, password, src)?),
                    HEADER as u64,
                ))
            }
        }
    }

    pub(crate) fn undo(&mut self, b: &mut [u8]) {
        match self {
            Lock::None => {}
            Lock::ZipCrypto(k) => b.iter_mut().for_each(|x| *x = k.undo(*x)),
            #[cfg(feature = "aes")]
            Lock::Aes(o) => o.undo(b),
        }
    }

    /// Reads what comes after the entry's data, and checks the data read with it.
    pub(crate) fn finish(&mut self, src: &mut impl Read) -> Result<(), Error> {
        match self {
            #[cfg(feature = "aes")]
            Lock::Aes(o) => o.finish(src),
            _ => {
                let _ = src;
                Ok(())
            }
        }
    }

    /// Whether a wrong password can get past `open` often enough (one in 256) that data that
    /// doesn't unpack is more likely that than damaged.
    pub(crate) fn weak(&self) -> bool {
        matches!(self, Lock::ZipCrypto(_))
    }
}

/// Random bytes before a ZipCrypto entry's data; the last one checks the password.
const HEADER: usize = 12;

/// ZipCrypto's three keys.
pub(crate) struct Keys(u32, u32, u32);

impl Keys {
    fn new(password: &[u8]) -> Keys {
        let mut k = Keys(0x1234_5678, 0x2345_6789, 0x3456_7890);
        password.iter().for_each(|&b| k.update(b));
        k
    }

    fn open(e: &Entry, password: &[u8], src: &mut impl Read) -> Result<Keys, Error> {
        let mut k = Keys::new(password);
        let mut head = [0; HEADER];
        src.read_exact(&mut head)?;
        let last = head.map(|b| k.undo(b))[HEADER - 1];
        // A zip written with no going back (bit 3) didn't know the checksum yet: its time then.
        let want = if e.flags & 8 != 0 {
            (e.time >> 8) as u8
        } else {
            (e.crc >> 24) as u8
        };
        if last != want {
            return Err(Error::WrongPassword);
        }
        Ok(k)
    }

    fn update(&mut self, plain: u8) {
        self.0 = step(self.0, plain);
        self.1 = self
            .1
            .wrapping_add(self.0 & 0xff)
            .wrapping_mul(134_775_813)
            .wrapping_add(1);
        self.2 = step(self.2, (self.1 >> 24) as u8);
    }

    fn undo(&mut self, x: u8) -> u8 {
        let t = (self.2 | 2) & 0xffff;
        let plain = x ^ (t.wrapping_mul(t ^ 1) >> 8) as u8;
        self.update(plain);
        plain
    }
}

/// WinZip's AES: a salt and two bytes that check the password, the data (AES in counter mode,
/// the counter from 1 and little-endian), and ten bytes of its HMAC-SHA1.
/// <https://www.winzip.com/en/support/aes-encryption/>
#[cfg(feature = "aes")]
mod aes {
    use super::{Aes, Error, Read, damaged};
    use ::aes::cipher::{Block, BlockCipherEncrypt, KeyInit};
    use ::aes::{Aes128, Aes192, Aes256};
    use hmac::{Hmac, Mac};
    use sha1::Sha1;

    const CODE: usize = 10;
    const ROUNDS: u32 = 1000;
    const BLOCK: usize = 16;
    /// Counter blocks made in one call: processors with AES instructions do several at a time.
    const BATCH: usize = 32;

    enum Cipher {
        A128(Aes128),
        A192(Aes192),
        A256(Aes256),
    }

    pub(crate) struct Opener {
        cipher: Cipher,
        counter: u128,
        /// The bytes to undo the data with, and how many of them are used up.
        stream: [Block<Aes128>; BATCH],
        used: usize,
        /// None once checked.
        mac: Option<Hmac<Sha1>>,
    }

    impl Opener {
        pub(super) fn new(
            a: Aes,
            password: &[u8],
            packed: u64,
            src: &mut impl Read,
        ) -> Result<(Opener, u64), Error> {
            let key_len = match a.strength {
                1 => 16,
                2 => 24,
                3 => 32,
                _ => return Err(Error::Cipher),
            };
            let around = key_len / 2 + 2 + CODE;
            if packed < around as u64 {
                return Err(damaged("a locked entry is cut short"));
            }
            let mut head = [0; 16 + 2];
            let head = &mut head[..key_len / 2 + 2];
            src.read_exact(head)?;
            let (salt, check) = head.split_at(key_len / 2);
            let mut keys = [0; 32 * 2 + 2];
            let keys = &mut keys[..key_len * 2 + 2];
            pbkdf2::pbkdf2_hmac::<Sha1>(password, salt, ROUNDS, keys);
            let (key, rest) = keys.split_at(key_len);
            let (mac_key, own_check) = rest.split_at(key_len);
            if check != own_check {
                return Err(Error::WrongPassword);
            }
            let bad = |_| Error::Cipher;
            let cipher = match a.strength {
                1 => Cipher::A128(Aes128::new_from_slice(key).map_err(bad)?),
                2 => Cipher::A192(Aes192::new_from_slice(key).map_err(bad)?),
                _ => Cipher::A256(Aes256::new_from_slice(key).map_err(bad)?),
            };
            let mac = <Hmac<Sha1> as KeyInit>::new_from_slice(mac_key).map_err(bad)?;
            let o = Opener {
                cipher,
                counter: 1,
                stream: Default::default(),
                used: BATCH * BLOCK,
                mac: Some(mac),
            };
            Ok((o, around as u64))
        }

        pub(super) fn undo(&mut self, mut b: &mut [u8]) {
            if let Some(m) = &mut self.mac {
                m.update(b);
            }
            while !b.is_empty() {
                if self.used == BATCH * BLOCK {
                    for s in &mut self.stream {
                        s.copy_from_slice(&self.counter.to_le_bytes());
                        self.counter += 1;
                    }
                    match &self.cipher {
                        Cipher::A128(c) => c.encrypt_blocks(&mut self.stream),
                        Cipher::A192(c) => c.encrypt_blocks(&mut self.stream),
                        Cipher::A256(c) => c.encrypt_blocks(&mut self.stream),
                    }
                    self.used = 0;
                }
                let block = &self.stream[self.used / BLOCK][self.used % BLOCK..];
                let n = block.len().min(b.len());
                let (now, rest) = b.split_at_mut(n);
                now.iter_mut().zip(block).for_each(|(x, k)| *x ^= k);
                self.used += n;
                b = rest;
            }
        }

        pub(super) fn finish(&mut self, src: &mut impl Read) -> Result<(), Error> {
            let mut code = [0; CODE];
            src.read_exact(&mut code)?;
            self.mac
                .take()
                .is_some_and(|m| m.verify_truncated_left(&code).is_ok())
                .then_some(())
                .ok_or_else(|| damaged("a locked entry's data doesn't match its code"))
        }
    }
}
