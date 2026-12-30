//! How a text file's characters are kept as bytes: told from the bytes, read as text, and
//! written back as they were.

use encoding_rs as rs;

/// The encodings text files are read and saved in. A byte order mark isn't part of it: it's read
/// as the text's first character, U+FEFF, and written as one.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Encoding {
    #[default]
    Utf8,
    Utf16Le,
    Utf16Be,
    /// Windows-1252: Latin-1, with letters where Latin-1 has control codes nobody uses.
    Latin1,
    /// One of the older encodings in `OLDER`.
    Older(&'static rs::Encoding),
}

use Encoding::*;

/// The older encodings a file can be read in, and what they're called. ISO-2022-JP isn't here:
/// its bytes mean different things after an escape code, so a piece can't be read by itself.
static OLDER: [(&rs::Encoding, &str); 25] = [
    (&rs::WINDOWS_1250_INIT, "Central European (Windows-1250)"),
    (&rs::ISO_8859_2_INIT, "Central European (ISO-8859-2)"),
    (&rs::WINDOWS_1251_INIT, "Cyrillic (Windows-1251)"),
    (&rs::KOI8_R_INIT, "Cyrillic (KOI8-R)"),
    (&rs::KOI8_U_INIT, "Cyrillic (KOI8-U)"),
    (&rs::ISO_8859_5_INIT, "Cyrillic (ISO-8859-5)"),
    (&rs::IBM866_INIT, "Cyrillic (IBM866)"),
    (&rs::WINDOWS_1253_INIT, "Greek (Windows-1253)"),
    (&rs::ISO_8859_7_INIT, "Greek (ISO-8859-7)"),
    (&rs::WINDOWS_1254_INIT, "Turkish (Windows-1254)"),
    (&rs::WINDOWS_1255_INIT, "Hebrew (Windows-1255)"),
    (&rs::ISO_8859_8_INIT, "Hebrew (ISO-8859-8)"),
    (&rs::WINDOWS_1256_INIT, "Arabic (Windows-1256)"),
    (&rs::ISO_8859_6_INIT, "Arabic (ISO-8859-6)"),
    (&rs::WINDOWS_1257_INIT, "Baltic (Windows-1257)"),
    (&rs::ISO_8859_4_INIT, "Baltic (ISO-8859-4)"),
    (&rs::ISO_8859_13_INIT, "Baltic (ISO-8859-13)"),
    (&rs::WINDOWS_1258_INIT, "Vietnamese (Windows-1258)"),
    (&rs::WINDOWS_874_INIT, "Thai (Windows-874)"),
    (&rs::SHIFT_JIS_INIT, "Japanese (Shift_JIS)"),
    (&rs::EUC_JP_INIT, "Japanese (EUC-JP)"),
    (&rs::GBK_INIT, "Chinese (GBK)"),
    (&rs::GB18030_INIT, "Chinese (GB18030)"),
    (&rs::BIG5_INIT, "Chinese (Big5)"),
    (&rs::EUC_KR_INIT, "Korean (EUC-KR)"),
];

/// `data` in an older encoding as text; None when some of it isn't in that encoding, or is a
/// control code. `more`: a last character cut in two is left out.
fn older(e: &'static rs::Encoding, data: &[u8], more: bool) -> Option<String> {
    let mut d = e.new_decoder_without_bom_handling();
    let mut s = String::with_capacity(d.max_utf8_buffer_length_without_replacement(data.len())?);
    let (done, _) = d.decode_to_string_without_replacement(data, &mut s, !more);
    let odd = |c: char| c.is_control() && !(c < '\u{7F}' && is_text_code(c as u16));
    (done == rs::DecoderResult::InputEmpty && !s.chars().any(odd)).then_some(s)
}

/// Which older encoding `data`, not UTF-8, is most likely in, by its letters.
fn guess_older(data: &[u8], more: bool) -> Option<Encoding> {
    if !data.iter().all(|&b| is_text_code(b.into()) && b != 0x7F) {
        return None;
    }
    let known = |b: &u8| !matches!(b, 0x81 | 0x8D | 0x8F | 0x90 | 0x9D);
    let latin1 = data.iter().all(known).then_some(Latin1);
    // A few accents, each alone among plain letters, fit a dozen encodings, and chardetng then
    // takes "naïve" for Baltic: Latin-1 is likeliest.
    let high = data.iter().filter(|b| !b.is_ascii()).count();
    let alone = !data
        .windows(2)
        .any(|w| !w[0].is_ascii() && !w[1].is_ascii());
    if high < 6 && alone && latin1.is_some() {
        return latin1;
    }
    let mut d = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
    d.feed(data, !more);
    let e = d.guess(None, chardetng::Utf8Detection::Deny);
    if OLDER.iter().any(|(o, _)| *o == e) && older(e, data, more).is_some() {
        return Some(Older(e));
    }
    latin1
}

/// Windows-1252's characters 0x80 to 0x9F. The five it leaves out stand for themselves, so every
/// byte is written back as it was read.
const HIGH: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8D}', 'Ž', '\u{8F}',
    '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9D}', 'ž', 'Ÿ',
];

/// A Windows-1252 byte as a character.
pub fn latin1(b: u8) -> char {
    match b {
        0x80..=0x9F => HIGH[(b - 0x80) as usize],
        _ => b as char,
    }
}

fn units(data: &[u8], le: bool) -> impl Iterator<Item = u16> + '_ {
    data.as_chunks::<2>().0.iter().map(move |c| {
        if le {
            u16::from_le_bytes(*c)
        } else {
            u16::from_be_bytes(*c)
        }
    })
}

/// Control codes text has: tab, line ends, form feed, DOS's end of file and terminal colours.
fn is_text_code(c: u16) -> bool {
    c >= 0x20 || matches!(c, 0x09 | 0x0A | 0x0C | 0x0D | 0x1A | 0x1B)
}

/// `data` as UTF-16; None when it isn't text in it.
fn utf16(data: &[u8], le: bool, more: bool) -> Option<String> {
    if (!more && !data.len().is_multiple_of(2)) || !units(data, le).all(is_text_code) {
        return None;
    }
    let whole = &data[..Encoding::utf16(le).whole_characters(data)];
    let data = if more { whole } else { data };
    char::decode_utf16(units(data, le))
        .collect::<Result<_, _>>()
        .ok()
}

/// Which UTF-16 `data` without a byte order mark is, if either. The wrong one often reads as
/// letters too (Chinese ones), so what tells is spaces, line ends and plain letters, which there
/// come out as characters hardly used.
fn unmarked_utf16(data: &[u8], more: bool) -> Option<Encoding> {
    let score = |le: bool| {
        let s = utf16(data, le, more)?;
        let (mut all, mut plain, mut spaces, mut words) = (0, 0, 0, 0);
        for c in s.chars() {
            all += 1;
            plain += usize::from(c < '\u{100}');
            spaces += usize::from(matches!(
                c,
                ' ' | '\n' | '\r' | '\t' | '\u{3000}'..='\u{3002}'
            ));
            // Punctuation: general, Chinese and Japanese, and full width.
            words += usize::from(
                c.is_alphanumeric()
                    || c.is_whitespace()
                    || c.is_ascii()
                    // Two halves that fit, as an emoji's.
                    || c > '\u{FFFF}'
                    || matches!(c, '\u{2010}'..='\u{205E}' | '\u{3000}'..='\u{303F}' | '\u{FF00}'..='\u{FFEF}'),
            );
            if matches!(c, '\u{E000}'..='\u{F8FF}' | '\u{FFFE}' | '\u{FFFF}') {
                return None;
            }
        }
        let text = plain * 2 >= all || (spaces > 0 && words * 5 >= all * 4);
        text.then_some(plain + spaces)
    };
    match (score(true), score(false)) {
        (Some(l), Some(b)) => Some(Encoding::utf16(l >= b)),
        (l, b) => l.or(b).map(|_| Encoding::utf16(l.is_some())),
    }
}

impl Encoding {
    fn utf16(le: bool) -> Self {
        if le { Utf16Le } else { Utf16Be }
    }

    pub fn label(self) -> &'static str {
        match self {
            Utf8 => "UTF-8",
            Utf16Le => "UTF-16 LE",
            Utf16Be => "UTF-16 BE",
            Latin1 => "Latin-1 (Windows-1252)",
            Older(e) => OLDER
                .iter()
                .find(|(o, _)| *o == e)
                .map_or(e.name(), |(_, label)| label),
        }
    }

    /// Every encoding a file can be read in, to pick from.
    pub fn all() -> impl Iterator<Item = Self> {
        [Utf8, Utf16Le, Utf16Be, Latin1]
            .into_iter()
            .chain(OLDER.iter().map(|(e, _)| Older(e)))
    }

    /// What `data`, a file's bytes or its first ones (`more`: it goes on), is text in; None when
    /// it isn't text. Which of the older encodings it is, is a guess by its letters: a short
    /// text can be taken for another.
    pub fn guess(data: &[u8], more: bool) -> Option<Self> {
        for (mark, le) in [([0xFF, 0xFE], true), ([0xFE, 0xFF], false)] {
            if let Some(rest) = data.strip_prefix(&mark) {
                return utf16(rest, le, more).map(|_| Self::utf16(le));
            }
        }
        if data.contains(&0) {
            return unmarked_utf16(data, more);
        }
        match std::str::from_utf8(data) {
            Ok(_) => return Some(Utf8),
            // The last character is cut in two.
            Err(e) if more && e.error_len().is_none() => return Some(Utf8),
            Err(_) => {}
        }
        guess_older(data, more)
    }

    /// A file's text as it's searched: as `guess` takes its bytes to be; None when it isn't
    /// text. Find in folder and fsd's code index read with this, so both see the same.
    pub fn read(data: Vec<u8>) -> Option<(String, Self)> {
        match Self::guess(&data, false)? {
            Utf8 => Some((String::from_utf8(data).ok()?, Utf8)),
            _ => Self::decode(data),
        }
    }

    /// A whole file's text and its encoding; None when it isn't text, or couldn't be written
    /// back the same.
    pub fn decode(data: Vec<u8>) -> Option<(String, Self)> {
        match Self::guess(&data, false) {
            // None: UTF-8 with zero bytes or the like in it.
            Some(Utf8) | None => Some((String::from_utf8(data).ok()?, Utf8)),
            // An older encoding can have two codes for a character: Latin-1 keeps every byte.
            Some(e) => [e, Latin1]
                .into_iter()
                .find_map(|e| Some((e.decode_as(&data)?, e))),
        }
    }

    /// A whole file's text read in this encoding; None when it couldn't be written back the same.
    pub fn decode_as(self, data: &[u8]) -> Option<String> {
        let text = self.lossy(data);
        (self.encode(&text).as_deref() == Ok(data)).then_some(text)
    }

    /// `data` as text; what isn't in this encoding shows as �.
    pub fn lossy(self, data: &[u8]) -> String {
        match self {
            Utf8 => String::from_utf8_lossy(data).into_owned(),
            Utf16Le | Utf16Be => char::decode_utf16(units(data, self == Utf16Le))
                .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect(),
            Latin1 => data.iter().map(|&b| latin1(b)).collect(),
            Older(e) => e.decode_without_bom_handling(data).0.into_owned(),
        }
    }

    /// `text` as bytes, or the first character this encoding doesn't have, by its byte in `text`.
    pub fn encode(self, text: &str) -> Result<Vec<u8>, usize> {
        Ok(match self {
            Utf8 => text.as_bytes().to_vec(),
            Utf16Le => text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
            Utf16Be => text.encode_utf16().flat_map(u16::to_be_bytes).collect(),
            Latin1 => {
                let byte = |(at, c): (usize, char)| match c {
                    '\0'..='\x7F' | '\u{A0}'..='\u{FF}' => Ok(c as u8),
                    _ => HIGH
                        .iter()
                        .position(|&h| h == c)
                        .map(|i| i as u8 + 0x80)
                        .ok_or(at),
                };
                text.char_indices().map(byte).collect::<Result<_, _>>()?
            }
            Older(e) => {
                let mut enc = e.new_encoder();
                let most = enc.max_buffer_length_from_utf8_without_replacement(text.len());
                let mut data = Vec::with_capacity(most.unwrap_or(0));
                match enc.encode_from_utf8_to_vec_without_replacement(text, &mut data, true) {
                    (rs::EncoderResult::InputEmpty, _) => data,
                    (rs::EncoderResult::Unmappable(c), read) => return Err(read - c.len_utf8()),
                    // Only a text too long for its size to be counted.
                    (rs::EncoderResult::OutputFull, read) => return Err(read),
                }
            }
        })
    }

    /// How many of `data`'s bytes, from a character's start, end with a line; None without one.
    pub fn whole_lines(self, data: &[u8]) -> Option<usize> {
        match self {
            // No older encoding has a line end's byte inside a character.
            Utf8 | Latin1 | Older(_) => data.iter().rposition(|&b| b == b'\n').map(|i| i + 1),
            Utf16Le | Utf16Be => {
                let end = if self == Utf16Le { [10, 0] } else { [0, 10] };
                let at = data.as_chunks::<2>().0.iter().rposition(|c| *c == end)?;
                Some((at + 1) * 2)
            }
        }
    }

    /// How many of `data`'s bytes there are before a last character cut in two.
    pub fn whole_characters(self, data: &[u8]) -> usize {
        match self {
            Latin1 => data.len(),
            // The longest start that reads whole; a character is 4 bytes at most.
            Older(e) => (data.len().saturating_sub(3)..=data.len())
                .rev()
                .find(|&n| {
                    e.decode_without_bom_handling_and_without_replacement(&data[..n])
                        .is_some()
                })
                .unwrap_or(data.len()),
            Utf8 => match std::str::from_utf8(data) {
                Err(e) if e.error_len().is_none() => e.valid_up_to(),
                _ => data.len(),
            },
            Utf16Le | Utf16Be => {
                let even = data.len() / 2 * 2;
                let last = units(&data[..even], self == Utf16Le).last();
                match last {
                    Some(0xD800..=0xDBFF) => even - 2,
                    _ => even,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_encoding_is_told_and_written_back_the_same() {
        let text = "Größe\r\nnaïve 5 €\n";
        for (e, mark) in [
            (Utf8, ""),
            (Utf8, "\u{feff}"),
            (Utf16Le, "\u{feff}"),
            (Utf16Be, "\u{feff}"),
            (Utf16Le, ""),
            (Utf16Be, ""),
            (Latin1, ""),
        ] {
            let text = format!("{mark}{text}");
            let data = e.encode(&text).unwrap();
            assert_eq!(Encoding::decode(data), Some((text, e)));
        }
        // Not plain letters.
        let data = Utf16Be.encode("\u{feff}漢字😀").unwrap();
        assert_eq!(Encoding::decode(data).unwrap().1, Utf16Be);
        assert_eq!(Encoding::decode(vec![]), Some((String::new(), Utf8)));
    }

    #[test]
    fn every_latin1_byte_is_written_back() {
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(Latin1.encode(&Latin1.lossy(&all)), Ok(all));
        assert_eq!(Latin1.encode("é漢"), Err(2));
        assert_eq!(Latin1.encode("\u{80}"), Err(0));
    }

    #[test]
    fn older_encodings_are_told_by_their_letters() {
        for (label, text) in [
            (
                "windows-1251",
                "Привет, это обычный текст на русском языке.\n",
            ),
            ("koi8-r", "Привет, это обычный текст на русском языке.\n"),
            (
                "windows-1253",
                "Αυτό είναι ένα απλό κείμενο στα ελληνικά.\n",
            ),
            ("windows-1250", "Příliš žluťoučký kůň úpěl ďábelské ódy.\n"),
            ("shift_jis", "これは日本語の文章です。漢字とカタカナ。\n"),
            ("euc-jp", "これは日本語の文章です。漢字とカタカナ。\n"),
            ("gbk", "这是一个简体中文的文本文件，用来测试。\n"),
            ("big5", "這是一個繁體中文的文字檔案，用來測試。\n"),
            ("euc-kr", "이것은 한국어로 쓴 텍스트 파일입니다.\n"),
        ] {
            let e = Older(rs::Encoding::for_label(label.as_bytes()).unwrap());
            let data = e.encode(text).unwrap();
            let got = Encoding::decode(data.clone());
            assert_eq!(got.as_ref().map(|(s, _)| &s[..]), Some(text), "{label}");
            assert!(e.label().contains('('), "{label}");
            // A piece that ends inside a character ends before it, and is still text.
            for cut in 1..4 {
                let head = &data[..data.len() - cut];
                assert!(Encoding::guess(head, true).is_some(), "{label} {cut}");
                let whole = &head[..e.whole_characters(head)];
                assert!(text.starts_with(&e.lossy(whole)), "{label} {cut}");
            }
        }
        // Western texts, short ones too, stay Latin-1.
        for text in [
            "café",
            "Größe",
            "naïve",
            "señor",
            "5 €",
            "Müller\n",
            "// © 2004 Jörg",
            "Ça va très bien, à bientôt.",
        ] {
            let data = Latin1.encode(text).unwrap();
            assert_eq!(Encoding::decode(data), Some((text.into(), Latin1)));
        }
        let jis = Older(rs::SHIFT_JIS);
        assert_eq!(jis.encode("日é"), Err(3));
        // Two codes for one character: it would be written back as the other.
        assert_eq!(jis.decode_as(b"\x87\x90"), None);
        assert_eq!(Utf8.decode_as(b"\xE9"), None);
        assert_eq!(Encoding::all().count(), 4 + OLDER.len());
    }

    #[test]
    fn utf16_without_a_mark_is_told_in_any_script() {
        for text in [
            "Привет, это обычный текст.\r\n",
            "这是一个简体中文的文本文件，用来测试。\r\n",
            "これは日本語の文章です。\n漢字とカタカナ。\n",
            "이것은 한국어 파일입니다.\n",
            "นี่คือข้อความภาษาไทย\nที่นี่\n",
            "यह हिन्दी में लिखा गया है।\n",
            "漢字😀\n",
        ] {
            for e in [Utf16Le, Utf16Be] {
                let data = e.encode(text).unwrap();
                assert_eq!(Encoding::decode(data), Some((text.into(), e)));
            }
        }
    }

    #[test]
    fn what_isnt_text_is_none() {
        for data in [
            &b"\x7fELF\x02\x01\x01\0\0\0"[..],
            b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR",
            b"\xFF\xFE\0\0a\0\0\0",
            b"\xFF\xFEa",
            b"\xFF\xFE\0\xD8a\0",
            b"a\xFF\x01",
            b"\0\0\0\0",
        ] {
            assert_eq!(Encoding::guess(data, false), None, "{data:?}");
        }
    }

    #[test]
    fn a_files_start_may_end_inside_a_character() {
        assert_eq!(Encoding::guess(b"a\xC3", true), Some(Utf8));
        assert_eq!(Encoding::guess(b"caf\xC3", false), Some(Latin1));
        // Half an emoji, then half of that.
        let data = Utf16Le.encode("\u{feff}ab😀").unwrap();
        for cut in 1..4 {
            let head = &data[..data.len() - cut];
            assert_eq!(Encoding::guess(head, true), Some(Utf16Le), "{cut}");
        }
    }
}
