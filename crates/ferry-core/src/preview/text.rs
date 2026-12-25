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
                if let Err(e) = std::str::from_utf8(&data)
                    && e.error_len().is_none()
                {
                    data.truncate(e.valid_up_to());
                }
            }
        }
    }
    let next = more.then(|| start + data.len() as u64);
    (String::from_utf8_lossy(&data).into_owned(), next)
}

/// How much of a file is looked at before the rest is read, to tell text from the rest.
const HEAD: u64 = 8 * 1024;

/// Whether the file at `path`, of `size` bytes, is text the editor can take: UTF-8, without the
/// zero bytes nearly every other kind of file starts with. Slow: on a background thread. Only a
/// file that starts as text is read whole.
pub fn is_text(dev: &crate::device::Device, path: &str, size: u64) -> crate::device::Result<bool> {
    let head = dev.read_range(path, 0, HEAD.min(size))?;
    if !starts_as_text(&head, size > HEAD) {
        return Ok(false);
    }
    Ok(size <= HEAD || std::str::from_utf8(&dev.read_range(path, 0, size)?).is_ok())
}

/// Whether `head`, a file's first bytes (`more`: it goes on), is text.
fn starts_as_text(head: &[u8], more: bool) -> bool {
    !head.contains(&0)
        && match std::str::from_utf8(head) {
            Ok(_) => true,
            // The last character is cut in two.
            Err(e) => more && e.error_len().is_none(),
        }
}

#[cfg(test)]
mod tests {
    use super::{HEAD, is_text, piece, starts_as_text};

    #[test]
    fn text_is_told_by_what_is_in_it() {
        assert!(starts_as_text(b"", false));
        assert!(starts_as_text("FROM rust\né".as_bytes(), false));
        assert!(starts_as_text(&[b'a', 0xC3], true));
        assert!(!starts_as_text(&[b'a', 0xC3], false));
        assert!(!starts_as_text(&[b'a', 0xFF, b'b'], true));
        assert!(!starts_as_text(b"\x7fELF\0", true));
    }

    #[test]
    fn a_long_file_is_text_only_when_all_of_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let dev = crate::device::Device::new(Box::new(crate::local::Local));
        let says = |name: &str, data: &[u8]| {
            let f = dir.path().join(name);
            std::fs::write(&f, data).unwrap();
            let path = crate::platform::app_path(&f);
            is_text(&dev, &path, data.len() as u64).unwrap()
        };
        let mut data = "é".repeat(HEAD as usize).into_bytes();
        assert!(says("LICENSE", &data));
        data.push(0xFF);
        assert!(!says("installer", &data));
        assert!(says("empty", b""));
    }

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
