//! Colours for log files: times, levels (ERROR, WARN, INFO, DEBUG), quoted text, `key=` names,
//! numbers and web addresses. Each line is coloured on its own, so a piece needs nothing from the
//! one before it.

use super::{Colours, Kind, COLOUR_MAX, LONG_LINE};

/// Whether a file of this name is a log, coloured as one without being asked: `app.log`,
/// `app.log.1`, `app.log.gz` read as text.
pub fn is_log(name: &str) -> bool {
    let file = name.rsplit('/').next().unwrap_or(name).to_ascii_lowercase();
    file.ends_with(".log") || file.contains(".log.")
}

/// Colours `text`, the piece of a log from byte `start`, line by line.
pub fn colour_log(start: u64, text: &str) -> Colours {
    let mut runs: Vec<(u8, u32)> = Vec::new();
    let mut at = 0usize;
    let mut stopped = false;
    for line in text.split_inclusive('\n') {
        if start + at as u64 >= COLOUR_MAX {
            stopped = true;
            break;
        }
        if line.len() > LONG_LINE {
            push(&mut runs, Kind::Plain, line.len());
        } else {
            colour_line(line, &mut runs);
        }
        at += line.len();
    }
    if stopped {
        push(&mut runs, Kind::Plain, text.len() - at);
    }
    let plain = runs.iter().all(|(k, _)| *k == Kind::Plain as u8);
    Colours {
        runs: (!plain).then_some(runs),
        stopped,
    }
}

fn push(runs: &mut Vec<(u8, u32)>, kind: Kind, len: usize) {
    if len == 0 {
        return;
    }
    match runs.last_mut() {
        Some((k, n)) if *k == kind as u8 => *n += len as u32,
        _ => runs.push((kind as u8, len as u32)),
    }
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// One line's runs, covering all of it.
fn colour_line(line: &str, runs: &mut Vec<(u8, u32)>) {
    let b = line.as_bytes();
    let mut i = 0;
    let mut plain = 0;
    let mark = |runs: &mut Vec<(u8, u32)>, plain: &mut usize, from: usize, to: usize, k| {
        push(runs, Kind::Plain, from - *plain);
        push(runs, k, to - from);
        *plain = to;
    };
    while i < b.len() {
        let c = b[i];
        let after_word = i > 0 && is_word(b[i - 1]);
        if !after_word {
            if let Some(end) = time_at(b, i) {
                mark(runs, &mut plain, i, end, Kind::Time);
                i = end;
                continue;
            }
        }
        if c == b'"' {
            let end = b[i + 1..]
                .iter()
                .position(|&x| x == b'"' || x == b'\n')
                .map_or(b.len(), |p| i + 1 + p + usize::from(b[i + 1 + p] == b'"'));
            mark(runs, &mut plain, i, end, Kind::Str);
            i = end;
            continue;
        }
        if !is_word(c) || after_word {
            i += 1;
            continue;
        }
        let end = i + b[i..].iter().take_while(|&&x| is_word(x)).count();
        let word = &line[i..end];
        let before = i.checked_sub(1).map(|p| b[p]);
        let next = b.get(end).copied();
        if (word == "http" || word == "https") && line[end..].starts_with("://") {
            let stop = end
                + b[end..]
                    .iter()
                    .take_while(|x| !x.is_ascii_whitespace() && !b"\"'<>)]".contains(x))
                    .count();
            mark(runs, &mut plain, i, stop, Kind::Url);
            i = stop;
            continue;
        }
        if let Some(k) = level(word, before, next, i) {
            mark(runs, &mut plain, i, end, k);
        } else if next == Some(b'=') && !c.is_ascii_digit() {
            mark(runs, &mut plain, i, end, Kind::Attr);
        } else if c.is_ascii_digit()
            && word.bytes().all(|x| x.is_ascii_digit())
            && !matches!(before, Some(b'.' | b'-'))
            && next != Some(b'.')
        {
            mark(runs, &mut plain, i, end, Kind::Number);
        }
        i = end;
    }
    push(runs, Kind::Plain, b.len() - plain);
}

/// The level a word names, if it's one: in capitals anywhere; in other cases only where a level
/// is written (`[error]`, `warning:`, `level=info`); one letter (`E`, `W`) only near the start, as
/// Android's logs have it.
fn level(word: &str, before: Option<u8>, next: Option<u8>, at: usize) -> Option<Kind> {
    if word.len() == 1 {
        let alone = matches!(before, None | Some(b' '))
            && matches!(next, Some(b' ') | Some(b'/') | Some(b':'));
        return match word {
            "E" | "F" if alone && at < 40 => Some(Kind::LogError),
            "W" if alone && at < 40 => Some(Kind::LogWarn),
            "I" if alone && at < 40 => Some(Kind::LogInfo),
            "D" | "V" if alone && at < 40 => Some(Kind::LogDebug),
            _ => None,
        };
    }
    let upper = word.to_ascii_uppercase();
    let kind = match upper.as_str() {
        "ERROR" | "ERR" | "FATAL" | "CRITICAL" | "CRIT" | "PANIC" | "SEVERE" | "EMERG"
        | "ALERT" | "FAIL" | "FAILED" => Kind::LogError,
        "WARN" | "WARNING" => Kind::LogWarn,
        "INFO" | "NOTICE" => Kind::LogInfo,
        "DEBUG" | "TRACE" | "VERBOSE" | "FINE" | "FINER" | "FINEST" => Kind::LogDebug,
        _ => return None,
    };
    let placed = matches!(before, Some(b'[' | b'<' | b'=' | b'|' | b'('))
        || matches!(next, Some(b':' | b']' | b'>' | b'|' | b'[' | b')'));
    (word == upper || placed).then_some(kind)
}

/// `n` digits at `i`.
fn digits(b: &[u8], i: usize, n: usize) -> bool {
    b.len() >= i + n && b[i..i + n].iter().all(u8::is_ascii_digit)
}

/// The end of a time written at `i`: `2026-12-07`, `2026/12/07`, either with a time after it
/// (`T15:56:05.123Z`, ` 15:56:05,123 +0700`), `12-07 15:56:05` as Android writes it,
/// `Dec  7 15:56:05` as syslog does, or a time alone.
fn time_at(b: &[u8], i: usize) -> Option<usize> {
    let end = date_at(b, i).or_else(|| clock_at(b, i))?;
    (!b.get(end).copied().is_some_and(is_word)).then_some(end)
}

fn date_at(b: &[u8], i: usize) -> Option<usize> {
    let with_clock = |j: usize| match b.get(j) {
        Some(b'T' | b' ' | b'_') => clock_at(b, j + 1).unwrap_or(j),
        _ => j,
    };
    if digits(b, i, 4) && matches!(b.get(i + 4), Some(b'-' | b'/' | b'.')) {
        let sep = b[i + 4];
        if digits(b, i + 5, 2) && b.get(i + 7) == Some(&sep) && digits(b, i + 8, 2) {
            return Some(with_clock(i + 10));
        }
    }
    if digits(b, i, 2) && b.get(i + 2) == Some(&b'-') && digits(b, i + 3, 2) {
        if b.get(i + 5) == Some(&b' ') {
            if let Some(end) = clock_at(b, i + 6) {
                return Some(end);
            }
        }
    }
    const MONTHS: [&[u8]; 12] = [
        b"Jan", b"Feb", b"Mar", b"Apr", b"May", b"Jun", b"Jul", b"Aug", b"Sep", b"Oct", b"Nov",
        b"Dec",
    ];
    if b.len() >= i + 4 && MONTHS.contains(&&b[i..i + 3]) && b[i + 3] == b' ' {
        let mut j = i + 4;
        while b.get(j) == Some(&b' ') {
            j += 1;
        }
        let day = b[j..].iter().take_while(|x| x.is_ascii_digit()).count();
        if (1..=2).contains(&day) && b.get(j + day) == Some(&b' ') {
            return clock_at(b, j + day + 1);
        }
    }
    None
}

/// `15:56:05`, `5:56:05.123`, with a zone after it (`Z`, `+07:00`, ` +0700`).
fn clock_at(b: &[u8], i: usize) -> Option<usize> {
    let h = b[i.min(b.len())..]
        .iter()
        .take(3)
        .take_while(|x| x.is_ascii_digit())
        .count();
    if !(1..=2).contains(&h) {
        return None;
    }
    let mut j = i + h;
    if b.get(j) != Some(&b':') || !digits(b, j + 1, 2) {
        return None;
    }
    j += 3;
    // Seconds too: `2:30` alone is as often a version or a ratio.
    if b.get(j) != Some(&b':') || !digits(b, j + 1, 2) {
        return None;
    }
    j += 3;
    if matches!(b.get(j), Some(b'.' | b',')) && digits(b, j + 1, 1) {
        j += 1 + b[j + 1..].iter().take_while(|x| x.is_ascii_digit()).count();
    }
    match b.get(j) {
        Some(b'Z') => j += 1,
        Some(b'+' | b'-') if digits(b, j + 1, 2) => {
            j += 3;
            if b.get(j) == Some(&b':') && digits(b, j + 1, 2) {
                j += 3;
            } else if digits(b, j, 2) {
                j += 2;
            }
        }
        Some(b' ') if matches!(b.get(j + 1), Some(b'+' | b'-')) && digits(b, j + 2, 4) => {
            j += 6;
        }
        _ => {}
    }
    Some(j)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text of each coloured run, with its kind.
    fn marked(line: &str) -> Vec<(Kind, &str)> {
        let mut runs = vec![];
        colour_line(line, &mut runs);
        let mut at = 0;
        let mut out = vec![];
        for (k, n) in runs {
            let end = at + n as usize;
            if k != Kind::Plain as u8 {
                let kind = [
                    Kind::Str,
                    Kind::Number,
                    Kind::Attr,
                    Kind::Url,
                    Kind::LogError,
                    Kind::LogWarn,
                    Kind::LogInfo,
                    Kind::LogDebug,
                    Kind::Time,
                ]
                .into_iter()
                .find(|x| *x as u8 == k)
                .unwrap();
                out.push((kind, &line[at..end]));
            }
            at = end;
        }
        assert_eq!(at, line.len());
        out
    }

    #[test]
    fn times_and_levels() {
        assert_eq!(
            marked("2026-12-07T15:56:05.123Z ERROR ferry: couldn't read \"a b\" size=12\n"),
            [
                (Kind::Time, "2026-12-07T15:56:05.123Z"),
                (Kind::LogError, "ERROR"),
                (Kind::Str, "\"a b\""),
                (Kind::Attr, "size"),
                (Kind::Number, "12"),
            ]
        );
        assert_eq!(
            marked("[2026-12-07 15:56:05,001] [info] started at http://x.org/a, pid 42"),
            [
                (Kind::Time, "2026-12-07 15:56:05,001"),
                (Kind::LogInfo, "info"),
                (Kind::Url, "http://x.org/a,"),
                (Kind::Number, "42"),
            ]
        );
        assert_eq!(
            marked("Dec  7 15:56:05 mac kernel[0]: warning: low"),
            [
                (Kind::Time, "Dec  7 15:56:05"),
                (Kind::Number, "0"),
                (Kind::LogWarn, "warning"),
            ]
        );
        assert_eq!(
            marked("12-07 15:56:05.123  1234  1235 E Tag: boom"),
            [
                (Kind::Time, "12-07 15:56:05.123"),
                (Kind::Number, "1234"),
                (Kind::Number, "1235"),
                (Kind::LogError, "E"),
            ]
        );
    }

    #[test]
    fn words_that_only_look_like_levels() {
        // Lower case in prose isn't a level; inside a word, nor are capitals or times.
        assert_eq!(marked("an error happened in ERRORS v1.2.30"), []);
        assert_eq!(
            marked("level=debug"),
            [(Kind::Attr, "level"), (Kind::LogDebug, "debug")]
        );
    }

    #[test]
    fn logs_by_name() {
        assert!(is_log("/var/log/system.log"));
        assert!(is_log("app.log.1"));
        assert!(!is_log("catalog.txt"));
        assert!(colour_log(0, "just words\n").runs.is_none());
        let c = colour_log(0, "WARN x\nok\n");
        assert_eq!(c.runs, Some(vec![(Kind::LogWarn as u8, 4), (0, 6)]));
    }
}
