//! CRC-32, which zip files check their entries with.

/// `TABLES[0]` is the usual table; `TABLES[k]` is a byte's effect `k` bytes later, so eight bytes
/// are taken in at once.
const TABLES: [[u32; 256]; 8] = {
    let mut t = [[0u32; 256]; 8];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        t[0][n] = c;
        n += 1;
    }
    let mut k = 1;
    while k < 8 {
        let mut n = 0;
        while n < 256 {
            let c = t[k - 1][n];
            t[k][n] = t[0][(c & 0xff) as usize] ^ (c >> 8);
            n += 1;
        }
        k += 1;
    }
    t
};

/// `c` moved on by the byte `x`, with no inversion before or after (as ZipCrypto uses it).
pub(crate) fn step(c: u32, x: u8) -> u32 {
    TABLES[0][((c ^ x as u32) & 0xff) as usize] ^ (c >> 8)
}

/// A checksum taken a piece at a time.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Crc(u32);

impl Crc {
    pub(crate) fn new() -> Crc {
        Crc(!0)
    }

    pub(crate) fn update(&mut self, b: &[u8]) {
        let mut c = self.0;
        let (eights, rest) = b.as_chunks::<8>();
        for e in eights {
            let v = u64::from_le_bytes(*e) ^ c as u64;
            c = 0;
            for (k, t) in TABLES.iter().rev().enumerate() {
                c ^= t[(v >> (8 * k)) as usize & 0xff];
            }
        }
        self.0 = rest.iter().fold(c, |c, &x| step(c, x));
    }

    pub(crate) fn sum(self) -> u32 {
        !self.0
    }
}

/// The CRC-32 of `b`.
pub fn crc32(b: &[u8]) -> u32 {
    let mut c = Crc::new();
    c.update(b);
    c.sum()
}

#[cfg(test)]
mod tests {
    #[test]
    fn is_crc_32() {
        // The check value every CRC-32 is known by.
        assert_eq!(super::crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(super::crc32(b""), 0);
        // Pieces of any length sum as the whole.
        let all: Vec<u8> = (0..1000u32).map(|i| (i * 7 % 251) as u8).collect();
        for cut in [1, 7, 8, 9, 500] {
            let mut c = super::Crc::new();
            all.chunks(cut).for_each(|b| c.update(b));
            assert_eq!(c.sum(), super::crc32(&all), "{cut}");
        }
    }
}
