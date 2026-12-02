//! A text file a piece at a time, for the preview: each piece ends on a whole line where it can,
//! so the next starts on a fresh one and colours (`highlight`) carry over cleanly.

/// Bytes the preview reads at a time: enough to fill it, quick even over MTP.
pub const PIECE: u64 = 64 * 1024;
/// How much of a file the text preview reads, at most, as it's scrolled.
pub const TEXT_CAP: u64 = 8 * 1024 * 1024;

/// The text in `data`, read from `start`, and where the next piece starts. When the file goes on
/// (`more`), the piece ends after its last full line; a piece that's all one line ends before a
/// character cut in two. Bytes that aren't UTF-8 show as �.
pub fn piece(mut data: Vec<u8>, start: u64, more: bool) -> (String, Option<u64>) {
    if more {
        match data.iter().rposition(|&b| b == b'\n') {
            Some(i) => data.truncate(i + 1),
            None => {
                if let Err(e) = std::str::from_utf8(&data) {
                    if e.error_len().is_none() {
                        data.truncate(e.valid_up_to());
                    }
                }
            }
        }
    }
    let next = more.then(|| start + data.len() as u64);
    (String::from_utf8_lossy(&data).into_owned(), next)
}

#[cfg(test)]
mod tests {
    use super::piece;

    #[test]
    fn pieces_end_on_whole_lines_and_characters() {
        assert_eq!(piece(vec![b'a', 0xC3], 10, true), ("a".into(), Some(11)));
        assert_eq!(piece(vec![b'a', 0xC3, 0xA9], 0, false), ("aé".into(), None));
        assert_eq!(
            piece(vec![b'a', 0xFF, b'b'], 0, true),
            ("a\u{FFFD}b".into(), Some(3))
        );
        assert_eq!(
            piece(b"one\ntwo\nthr".to_vec(), 5, true),
            ("one\ntwo\n".into(), Some(13))
        );
        assert_eq!(piece(b"one\ntwo\nthr".to_vec(), 5, false).1, None);
    }
}
