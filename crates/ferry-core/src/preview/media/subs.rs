//! Subtitles for the video player: finding the files beside a video with a name like it, and
//! turning SubRip (.srt), MicroDVD and SubViewer (.sub) files into WebVTT, whose cues the player
//! draws (`cues`). VobSub's .sub holds pictures, not text, and isn't shown.

/// The extensions of subtitle files.
pub const EXTS: &[&str] = &["srt", "sub", "vtt"];

/// Subtitle files bigger than this aren't read.
pub const MAX: u64 = 8 * 1024 * 1024;

/// The frame rate a MicroDVD file is taken to have when it doesn't say.
const FPS: f64 = 23.976;

/// Whether `name` is a subtitle file.
pub fn is_subtitle(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| EXTS.iter().any(|e| ext.eq_ignore_ascii_case(e)))
}

/// Whether `name` is a subtitle file for the video `video`: the video's name without its
/// extension, then the extension or more after a separator ("Movie.srt", "Movie.en.srt",
/// "Movie_en.srt"), ignoring case.
pub fn goes_with(video: &str, name: &str) -> bool {
    if !is_subtitle(name) {
        return false;
    }
    let stem = video
        .rsplit_once('.')
        .map_or(video, |(s, _)| s)
        .to_lowercase();
    let name = name.to_lowercase();
    name.strip_prefix(&stem)
        .and_then(|rest| rest.chars().next())
        .is_some_and(|c| matches!(c, '.' | '_' | '-' | ' '))
}

/// The subtitle files in the folder of the video at `path` with a name like it (`goes_with`), as
/// name and path, by name.
pub fn beside(dev: &crate::device::Device, path: &str) -> Result<Vec<(String, String)>, String> {
    let (dir, video) = match path.rsplit_once('/') {
        Some(("", v)) => ("/", v),
        Some((d, v)) => (d, v),
        None => return Ok(vec![]),
    };
    let mut found: Vec<(String, String)> = dev
        .listdir(dir)
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|e| !e.dir && e.size <= MAX && goes_with(video, &e.name))
        .map(|e| (e.name, e.path))
        .collect();
    found.sort_by(|a, b| crate::device::name_order(&a.0, &b.0));
    Ok(found)
}

/// The subtitle file at `path` (.srt, .sub or .vtt) as WebVTT.
pub fn read(dev: &crate::device::Device, path: &str) -> Result<String, String> {
    let st = dev
        .stat(path)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("No such file: {path}"))?;
    if st.dir || st.size > MAX {
        return Err(format!("{path} isn't a subtitle file."));
    }
    let data = dev
        .read_range(path, 0, st.size)
        .map_err(|e| e.to_string())?;
    to_vtt(&data, path)
}

/// One subtitle: shown from `start` to `end` (seconds), its lines without their tags.
#[derive(Debug, Clone, PartialEq)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// The cues of a WebVTT file (as `to_vtt` gives), for a player that draws them itself.
pub fn cues(vtt: &str) -> Vec<Cue> {
    fn time(s: &str) -> Option<f64> {
        let s = s.trim().replace(',', ".");
        let mut t = 0.0;
        for p in s.split(':') {
            t = t * 60.0 + p.parse::<f64>().ok()?;
        }
        Some(t)
    }
    fn untag(line: &str) -> String {
        let mut out = String::with_capacity(line.len());
        let mut in_tag = false;
        for c in line.chars() {
            match c {
                '<' => in_tag = true,
                '>' if in_tag => in_tag = false,
                _ if !in_tag => out.push(c),
                _ => {}
            }
        }
        out.replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&nbsp;", "\u{a0}")
    }
    let mut out = vec![];
    let mut lines = vtt.lines();
    while let Some(line) = lines.next() {
        let Some((a, b)) = line.split_once("-->") else {
            continue;
        };
        // After the end time come the cue's settings ("line:0").
        let b = b.split_whitespace().next().unwrap_or("");
        let (Some(start), Some(end)) = (time(a), time(b)) else {
            continue;
        };
        let mut text = vec![];
        for l in lines.by_ref() {
            if l.trim().is_empty() {
                break;
            }
            text.push(untag(l));
        }
        out.push(Cue {
            start,
            end,
            text: text.join("\n"),
        });
    }
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    out
}

/// The text of the cues showing at `t` seconds, a line each.
pub fn at(cues: &[Cue], t: f64) -> String {
    let n = cues.partition_point(|c| c.start <= t);
    cues[..n]
        .iter()
        .filter(|c| t < c.end)
        .map(|c| c.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The text of a subtitle file: UTF-8 (with or without a BOM), UTF-16 with a BOM, or else
/// Windows-1252, which older files often are.
pub fn decode(data: &[u8]) -> String {
    if let Some(rest) = data.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    let utf16 = |rest: &[u8], le: bool| {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| {
                if le {
                    u16::from_le_bytes([c[0], c[1]])
                } else {
                    u16::from_be_bytes([c[0], c[1]])
                }
            })
            .collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(rest) = data.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(rest, true);
    }
    if let Some(rest) = data.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(rest, false);
    }
    match std::str::from_utf8(data) {
        Ok(s) => s.to_string(),
        Err(_) => data.iter().map(|&b| cp1252(b)).collect(),
    }
}

/// A Windows-1252 byte as a character.
fn cp1252(b: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8D}', 'Ž',
        '\u{8F}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9D}',
        'ž', 'Ÿ',
    ];
    match b {
        0x80..=0x9F => HIGH[(b - 0x80) as usize],
        _ => b as char,
    }
}

/// The subtitle file `name` (its bytes `data`) as WebVTT.
pub fn to_vtt(data: &[u8], name: &str) -> Result<String, String> {
    if data.starts_with(&[0, 0, 1, 0xBA]) {
        return Err("This .sub file holds pictures (VobSub), which can't be shown.".into());
    }
    let text = decode(data).replace("\r\n", "\n").replace('\r', "\n");
    let text = text.trim_start_matches('\u{FEFF}');
    if text.starts_with("WEBVTT") {
        return Ok(text.to_string());
    }
    let cues = if text.trim_start().starts_with('{') {
        microdvd(text)
    } else if name.to_lowercase().ends_with(".sub") && !text.contains("-->") {
        subviewer(text)
    } else {
        srt(text)
    };
    if cues.is_empty() {
        return Err("No subtitles found in this file.".into());
    }
    Ok(vtt(&cues))
}

/// Cues written as WebVTT.
fn vtt(cues: &[Raw]) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for (start, end, text) in cues {
        out.push_str(&format!(
            "{} --> {}\n{}\n\n",
            stamp(*start),
            stamp(*end),
            text.trim_end()
        ));
    }
    out
}

/// Cues whose text is an ASS dialogue's, as ffmpeg's decoders give every text subtitle
/// ("{\i1}" for italics, "\N" between lines), written as WebVTT.
pub fn ass_to_vtt(cues: &[(u64, u64, String)]) -> String {
    let cues: Vec<Raw> = cues
        .iter()
        .map(|(a, b, text)| (*a, *b, ass_lines(text)))
        .filter(|c| !c.2.trim().is_empty())
        .collect();
    vtt(&cues)
}

/// An ASS dialogue's text as VTT lines: italics, bold and underline kept as tags, other codes
/// ("{\an8}", "{\pos(…)}") taken out.
fn ass_lines(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let Some(j) = rest[i..].find('}') else {
            rest = &rest[i..];
            break;
        };
        for code in rest[i + 1..i + j].split('\\') {
            let tag = match code {
                "i1" => "<i>",
                "i0" => "</i>",
                "b1" => "<b>",
                "b0" => "</b>",
                "u1" => "<u>",
                "u0" => "</u>",
                _ => continue,
            };
            out.push_str(tag);
        }
        rest = &rest[i + j + 1..];
    }
    out.push_str(rest);
    out.replace("\\h", "\u{a0}")
        .split("\\N")
        .flat_map(|l| l.split("\\n"))
        .map(clean)
        .collect::<Vec<_>>()
        .join("\n")
}

/// A cue: start and end in milliseconds, and its text (lines with tags VTT knows).
type Raw = (u64, u64, String);

/// Milliseconds as "00:01:02.345".
fn stamp(ms: u64) -> String {
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

/// "01:02:03,456" (or "." before the fraction, a short fraction, or no hours) in milliseconds.
fn time(s: &str) -> Option<u64> {
    let s = s.trim();
    let (hms, frac) = match s.rfind([',', '.']) {
        Some(i) => (&s[..i], &s[i + 1..]),
        None => (s, ""),
    };
    let parts: Vec<u64> = hms
        .split(':')
        .map(|p| p.trim().parse().ok())
        .collect::<Option<_>>()?;
    let secs = match parts[..] {
        [h, m, s] => h * 3600 + m * 60 + s,
        [m, s] => m * 60 + s,
        _ => return None,
    };
    let frac: String = frac
        .chars()
        .take_while(char::is_ascii_digit)
        .take(3)
        .collect();
    let ms = if frac.is_empty() {
        0
    } else {
        frac.parse::<u64>().ok()? * 10u64.pow(3 - frac.len() as u32)
    };
    Some(secs * 1000 + ms)
}

/// SubRip: numbered blocks of "start --> end" and lines of text.
fn srt(text: &str) -> Vec<Raw> {
    let mut cues = vec![];
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let Some((a, b)) = line.split_once("-->") else {
            continue;
        };
        // Text after the end time (positions) is left out.
        let b = b.split_whitespace().next().unwrap_or("");
        let (Some(start), Some(end)) = (time(a), time(b)) else {
            continue;
        };
        let mut body = vec![];
        while let Some(l) = lines.peek() {
            if l.trim().is_empty() {
                break;
            }
            body.push(clean(l));
            lines.next();
        }
        cues.push((start, end, body.join("\n")));
    }
    cues
}

/// MicroDVD: "{start}{end}text" in frames, with "|" between lines. A first line of
/// "{1}{1}23.976" gives the frame rate.
fn microdvd(text: &str) -> Vec<Raw> {
    let mut fps = FPS;
    let mut cues = vec![];
    for (i, line) in text.lines().enumerate() {
        let Some((a, rest)) = frames(line) else {
            continue;
        };
        let Some((b, body)) = frames(rest) else {
            continue;
        };
        if i == 0
            && a <= 1
            && b <= 1
            && let Some(f) = body
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|f| *f > 1.0 && *f < 200.0)
        {
            fps = f;
            continue;
        }
        let ms = |f: u64| (f as f64 * 1000.0 / fps).round() as u64;
        let body: Vec<String> = body.split('|').map(|l| clean(&strip_braces(l))).collect();
        cues.push((ms(a), ms(b), body.join("\n")));
    }
    cues
}

/// "{123}" at the start of `s`: the number, and what follows.
fn frames(s: &str) -> Option<(u64, &str)> {
    let rest = s.trim_start().strip_prefix('{')?;
    let (n, rest) = rest.split_once('}')?;
    Some((n.trim().parse().ok()?, rest))
}

/// SubViewer: a line "00:00:01.00,00:00:03.00", then the text, with "[br]" between lines.
fn subviewer(text: &str) -> Vec<Raw> {
    let mut cues = vec![];
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let Some((a, b)) = line.split_once(',') else {
            continue;
        };
        let (Some(start), Some(end)) = (time(a), time(b)) else {
            continue;
        };
        if !a.contains(':') || !b.contains(':') {
            continue;
        }
        let mut body = vec![];
        for l in lines.by_ref() {
            if l.trim().is_empty() {
                break;
            }
            body.extend(l.split("[br]").flat_map(|p| p.split('|')).map(clean));
        }
        cues.push((start, end, body.join("\n")));
    }
    cues
}

/// Takes out MicroDVD's style codes ("{y:i}").
fn strip_braces(s: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in s.chars() {
        match c {
            '{' => depth += 1,
            '}' if depth > 0 => depth -= 1,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

/// A line of text for VTT: the tags it knows (<i>, <b>, <u>) kept, others (<font>) and ASS
/// codes ("{\an8}") taken out, and "&" and stray "<" written so they show.
fn clean(line: &str) -> String {
    let line = if line.contains("{\\") {
        strip_braces(line)
    } else {
        line.to_string()
    };
    let mut out = String::new();
    let mut rest = line.as_str();
    while let Some(i) = rest.find(['<', '&']) {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        if rest.starts_with('&') {
            out.push_str("&amp;");
            rest = &rest[1..];
            continue;
        }
        match rest.find('>') {
            Some(j) => {
                let tag = rest[1..j].trim().to_lowercase();
                if matches!(tag.as_str(), "i" | "b" | "u" | "/i" | "/b" | "/u") {
                    out.push_str(&format!("<{tag}>"));
                }
                rest = &rest[j + 1..];
            }
            None => {
                out.push_str("&lt;");
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// How many subtitle files are picked to show at first.
pub const SHOWN_MAX: usize = 2;

/// Languages by their two-letter code, with the other ways file names (and Settings) give them.
pub const LANGS: &[(&str, &[&str])] = &[
    ("en", &["eng", "english"]),
    ("vi", &["vie", "vietnamese"]),
    ("fr", &["fre", "fra", "french", "francais"]),
    ("de", &["ger", "deu", "german", "deutsch"]),
    ("es", &["spa", "spanish", "espanol"]),
    ("it", &["ita", "italian"]),
    ("pt", &["por", "portuguese"]),
    ("ru", &["rus", "russian"]),
    ("ja", &["jpn", "japanese", "jp"]),
    ("zh", &["chi", "zho", "chinese", "chs", "cht"]),
    ("ko", &["kor", "korean"]),
    ("ar", &["ara", "arabic"]),
    ("hi", &["hin", "hindi"]),
    ("th", &["tha", "thai"]),
    ("id", &["ind", "indonesian"]),
    ("nl", &["dut", "nld", "dutch"]),
    ("pl", &["pol", "polish"]),
    ("tr", &["tur", "turkish"]),
    ("sv", &["swe", "swedish"]),
    ("uk", &["ukr", "ukrainian"]),
];

/// A language as its two-letter code where it's known ("English", "eng", "en-US": "en"), else
/// as it's written, in lower case. None when it's not a language's (a year, a word).
pub fn lang_code(s: &str) -> Option<String> {
    let s = s.trim().to_lowercase();
    let base = s.split('-').next().unwrap_or("");
    if let Some((code, _)) = LANGS
        .iter()
        .find(|(c, other)| *c == base || other.contains(&base))
    {
        return Some(code.to_string());
    }
    (matches!(base.len(), 2 | 3) && base.chars().all(|c| c.is_ascii_alphabetic()))
        .then(|| base.to_string())
}

/// The language a subtitle file's name gives after the video's name: "Movie.en.srt",
/// "Movie_English.srt", "Movie.en.forced.srt".
pub fn track_lang(name: &str) -> Option<String> {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    let parts: Vec<&str> = stem.split(['.', '_', ' ']).collect();
    // The first part is the video's name.
    parts.iter().skip(1).rev().take(2).find_map(|p| {
        let code = lang_code(p)?;
        // A short word that isn't a known language counts only as the last part.
        (LANGS.iter().any(|(c, _)| *c == code) || Some(p) == parts.last()).then_some(code)
    })
}

/// The languages typed in Settings ("en, vi"), up to `SHOWN_MAX`.
pub fn pref_langs(s: &str) -> Vec<String> {
    s.split([',', ' ', ';'])
        .filter_map(lang_code)
        .take(SHOWN_MAX)
        .collect()
}

/// Which of the subtitle files `names` show at first: one in each of the languages `prefs`, in
/// that order; none of them there, the first file.
pub fn default_shown(names: &[String], prefs: &[String]) -> Vec<usize> {
    let langs: Vec<Option<String>> = names.iter().map(|n| track_lang(n)).collect();
    shown_first(&langs, prefs)
}

/// Which of the subtitles in the languages `langs` show at first: one in each of the
/// languages `prefs`, in that order; none of them there, the first.
pub fn shown_first(langs: &[Option<String>], prefs: &[String]) -> Vec<usize> {
    let mut out = vec![];
    for p in prefs {
        if let Some(i) =
            (0..langs.len()).find(|i| langs[*i].as_ref() == Some(p) && !out.contains(i))
        {
            out.push(i);
        }
    }
    if out.is_empty() && !langs.is_empty() {
        out.push(0);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn cues_are_read_and_found_by_time() {
        let vtt = "WEBVTT\n\n1\n00:00:01.000 --> 00:00:02.500 line:0\n<i>Hello</i> &amp; bye\nmore\n\n00:01:00,000 --> 00:01:01,000\nLater\n";
        let c = super::cues(vtt);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].start, 1.0);
        assert_eq!(c[0].end, 2.5);
        assert_eq!(c[0].text, "Hello & bye\nmore");
        assert_eq!(c[1].start, 60.0);
        assert_eq!(super::at(&c, 1.5), "Hello & bye\nmore");
        assert_eq!(super::at(&c, 3.0), "");
        assert_eq!(super::at(&c, 60.5), "Later");
    }

    /// ffmpeg's decoders give every text subtitle as an ASS dialogue's text: its styles become
    /// VTT's tags, its other codes go, and "\N" breaks the line.
    #[test]
    fn ass_dialogue_text_becomes_vtt() {
        let cues = [
            (
                1_000,
                2_500,
                "{\\an8}{\\i1}Hello{\\i0} & {\\b1\\fs20}bye{\\b0}\\Nmore".into(),
            ),
            (3_000, 4_000, "{\\pos(10,10)}".into()),
            (60_000, 61_000, "a\\hb < c".into()),
        ];
        let vtt = super::ass_to_vtt(&cues);
        assert_eq!(
            vtt,
            "WEBVTT\n\n00:00:01.000 --> 00:00:02.500\n<i>Hello</i> &amp; <b>bye</b>\nmore\n\n\
             00:01:00.000 --> 00:01:01.000\na\u{a0}b &lt; c\n\n"
        );
    }

    use super::*;

    #[test]
    fn finds_files_named_like_the_video() {
        assert!(goes_with("Movie.mp4", "Movie.srt"));
        assert!(goes_with("Movie.mp4", "movie.EN.srt"));
        assert!(goes_with("Movie.2020.mkv", "Movie.2020_en.sub"));
        assert!(goes_with("Movie.mp4", "Movie.vtt"));
        assert!(!goes_with("Movie.mp4", "Movie2.srt"));
        assert!(!goes_with("Movie.mp4", "Movie.txt"));
        assert!(!goes_with("Movie.mp4", "Other.srt"));
    }

    #[test]
    fn turns_srt_into_vtt() {
        let srt = "\u{FEFF}1\r\n00:00:01,500 --> 00:00:03,000 X1:0\r\n<i>Hello</i> & <font color=\"red\">you</font>\r\n{\\an8}Two\r\n\r\n2\r\n01:02:03,4 --> 01:02:04,000\r\na < b\r\n";
        let vtt = to_vtt(srt.as_bytes(), "a.srt").unwrap();
        assert_eq!(
            vtt,
            "WEBVTT\n\n00:00:01.500 --> 00:00:03.000\n<i>Hello</i> &amp; you\nTwo\n\n01:02:03.400 --> 01:02:04.000\na &lt; b\n\n"
        );
    }

    #[test]
    fn turns_microdvd_into_vtt() {
        let sub = "{1}{1}25\n{25}{50}{y:i}One|Two\n{100}{125}Three\n";
        assert_eq!(
            to_vtt(sub.as_bytes(), "a.sub").unwrap(),
            "WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nOne\nTwo\n\n00:00:04.000 --> 00:00:05.000\nThree\n\n"
        );
        // No frame rate given.
        assert!(
            to_vtt(b"{0}{24}Hi", "a.sub")
                .unwrap()
                .contains("00:00:00.000 --> 00:00:01.001\nHi")
        );
    }

    #[test]
    fn turns_subviewer_into_vtt() {
        let sub = "[INFORMATION]\n[TITLE]x\n[END INFORMATION]\n\n00:00:01.20,00:00:02.50\nOne[br]Two\n\n00:01:00.00,00:01:01.00\nThree\n";
        assert_eq!(
            to_vtt(sub.as_bytes(), "a.sub").unwrap(),
            "WEBVTT\n\n00:00:01.200 --> 00:00:02.500\nOne\nTwo\n\n00:01:00.000 --> 00:01:01.000\nThree\n\n"
        );
    }

    #[test]
    fn reads_other_encodings_and_says_what_it_cant_show() {
        assert_eq!(decode(b"caf\xe9 \x93x\x94"), "café “x”");
        assert_eq!(decode(&[0xFF, 0xFE, b'h', 0, b'i', 0]), "hi");
        assert_eq!(decode(&[0xFE, 0xFF, 0, b'h', 0, b'i']), "hi");
        assert!(
            to_vtt(&[0, 0, 1, 0xBA, 0x44], "a.sub")
                .unwrap_err()
                .contains("VobSub")
        );
        assert!(to_vtt(b"nothing here", "a.srt").is_err());
        assert_eq!(
            to_vtt(b"WEBVTT\n\n00:01.000 --> 00:02.000\nx\n", "a.vtt").unwrap(),
            "WEBVTT\n\n00:01.000 --> 00:02.000\nx\n"
        );
    }

    #[test]
    fn finds_languages_in_names() {
        assert_eq!(track_lang("Movie.en.srt").as_deref(), Some("en"));
        assert_eq!(track_lang("Movie_English.srt").as_deref(), Some("en"));
        assert_eq!(track_lang("Movie.vie.forced.srt").as_deref(), Some("vi"));
        assert_eq!(track_lang("Movie.pt-BR.srt").as_deref(), Some("pt"));
        assert_eq!(track_lang("Movie.srt"), None);
        assert_eq!(track_lang("Movie.2020.srt"), None);
        assert_eq!(pref_langs("English, vi, fr"), ["en", "vi"]);
    }

    #[test]
    fn shows_the_languages_picked_first() {
        let names: Vec<String> = ["Movie.en.srt", "Movie.fr.srt", "Movie.vi.srt"]
            .map(String::from)
            .to_vec();
        assert_eq!(default_shown(&names, &["vi".into(), "en".into()]), [2, 0]);
        assert_eq!(default_shown(&names, &["de".into(), "fr".into()]), [1]);
        assert_eq!(default_shown(&names, &["de".into()]), [0]);
        assert_eq!(default_shown(&names, &[]), [0]);
        assert!(default_shown(&[], &["en".into()]).is_empty());
    }
}
