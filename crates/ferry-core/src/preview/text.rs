//! A text file a piece at a time, for the preview: each piece ends on a whole line where it can,
//! so the next starts on a fresh one and colours (`highlight`) carry over cleanly.

use crate::encoding::Encoding;

/// Bytes the preview reads at a time: enough to fill it, quick even over MTP.
pub const PIECE: u64 = 64 * 1024;
/// How much of a file the text preview reads, at most, as it's scrolled.
pub const TEXT_CAP: u64 = 8 * 1024 * 1024;

/// The text in `data`, read from `start`, and where the next piece starts. When the file goes on
/// (`more`), the piece ends after its last full line; a piece that's all one line ends before a
/// character cut in two. Bytes that aren't in `encoding` show as �.
pub fn piece(
    mut data: Vec<u8>,
    start: u64,
    more: bool,
    encoding: Encoding,
) -> (String, Option<u64>) {
    if more {
        let whole = encoding
            .whole_lines(&data)
            .unwrap_or_else(|| encoding.whole_characters(&data));
        data.truncate(whole);
    }
    let next = more.then(|| start + data.len() as u64);
    (encoding.lossy(&data), next)
}

/// How much of a file is read to tell whether it's text.
const HEAD: u64 = 8 * 1024;

/// Whether the file at `path`, of `size` bytes, starts as text the editor can take
/// (`Encoding::guess`). Slow: on a background thread.
pub fn is_text(dev: &crate::device::Device, path: &str, size: u64) -> crate::device::Result<bool> {
    let head = dev.read_range(path, 0, HEAD.min(size))?;
    Ok(Encoding::guess(&head, size > HEAD).is_some())
}

#[cfg(test)]
mod tests {
    use super::{Encoding::*, HEAD, is_text, piece};

    #[test]
    fn only_a_files_start_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let dev = crate::device::Device::new(Box::new(crate::local::Local));
        let says = |name: &str, data: &[u8]| {
            let f = dir.path().join(name);
            std::fs::write(&f, data).unwrap();
            let path = crate::platform::app_path(&f);
            is_text(&dev, &path, data.len() as u64).unwrap()
        };
        // Its first bytes end partway through a character.
        let mut data = format!("a{}", "é".repeat(HEAD as usize)).into_bytes();
        assert!(says("LICENSE", &data));
        data.push(0);
        assert!(says("odd at its end", &data));
        data[0] = 0;
        assert!(!says("binary", &data));
        assert!(says("empty", b""));
    }

    #[test]
    fn pieces_end_on_whole_lines_and_characters() {
        assert_eq!(
            piece(vec![b'a', 0xC3], 10, true, Utf8),
            ("a".into(), Some(11))
        );
        assert_eq!(
            piece(vec![b'a', 0xC3, 0xA9], 0, false, Utf8),
            ("aé".into(), None)
        );
        assert_eq!(
            piece(vec![b'a', 0xFF, b'b'], 0, true, Utf8),
            ("a\u{FFFD}b".into(), Some(3))
        );
        assert_eq!(
            piece(b"one\ntwo\nthr".to_vec(), 5, true, Utf8),
            ("one\ntwo\n".into(), Some(13))
        );
        assert_eq!(piece(b"one\ntwo\nthr".to_vec(), 5, false, Utf8).1, None);

        let two = Utf16Le.encode("a\nb😀").unwrap();
        assert_eq!(
            piece(two.clone(), 0, true, Utf16Le),
            ("a\n".into(), Some(4))
        );
        assert_eq!(
            piece(two[4..8].to_vec(), 4, true, Utf16Le),
            ("b".into(), Some(6))
        );
        assert_eq!(piece(vec![0xE9], 0, false, Latin1).0, "é");
    }
}
