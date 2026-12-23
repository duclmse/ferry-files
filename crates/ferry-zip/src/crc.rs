//! CRC-32, which zip files check their entries with.

const TABLE: [u32; 256] = {
    let mut t = [0u32; 256];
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
        t[n] = c;
        n += 1;
    }
    t
};

/// `c` moved on by the byte `x`, with no inversion before or after, as ZipCrypto uses it. A
/// whole entry's checksum is crc32fast's.
pub(crate) fn step(c: u32, x: u8) -> u32 {
    TABLE[((c ^ x as u32) & 0xff) as usize] ^ (c >> 8)
}

/// The CRC-32 of `b`.
pub fn crc32(b: &[u8]) -> u32 {
    crc32fast::hash(b)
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
            let mut c = crc32fast::Hasher::new();
            all.chunks(cut).for_each(|b| c.update(b));
            assert_eq!(c.finalize(), super::crc32(&all), "{cut}");
        }
    }
}
