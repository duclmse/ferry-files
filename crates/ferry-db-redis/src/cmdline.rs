//! Commands as typed: split as redis-cli splits them, written back for showing, and which ones
//! only read.

/// The words of one command, as redis-cli reads them: "…" takes \n, \r, \t, \b, \a, \\, \" and
/// \xHH; '…' takes \' only; a line break outside quotes ends the command.
pub fn split(line: &str) -> Result<Vec<Vec<u8>>, String> {
    let mut commands: Vec<Vec<Vec<u8>>> = vec![Vec::new()];
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'\n' || c == b'\r' {
            if commands.last().is_some_and(|c| !c.is_empty()) {
                commands.push(Vec::new());
            }
            i += 1;
            continue;
        }
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let mut word = Vec::new();
        match c {
            b'"' => {
                i += 1;
                loop {
                    let Some(&x) = b.get(i) else {
                        return Err("A \" isn't closed.".into());
                    };
                    match x {
                        b'"' => break,
                        b'\\' => {
                            let e = b.get(i + 1).copied().ok_or("A \" isn't closed.")?;
                            let hex = |d: Option<&u8>| (*d? as char).to_digit(16);
                            match e {
                                b'n' => word.push(b'\n'),
                                b'r' => word.push(b'\r'),
                                b't' => word.push(b'\t'),
                                b'b' => word.push(8),
                                b'a' => word.push(7),
                                b'x' => match (hex(b.get(i + 2)), hex(b.get(i + 3))) {
                                    (Some(h), Some(l)) => {
                                        word.push((h * 16 + l) as u8);
                                        i += 2;
                                    }
                                    _ => word.push(b'x'),
                                },
                                e => word.push(e),
                            }
                            i += 2;
                        }
                        x => {
                            word.push(x);
                            i += 1;
                        }
                    }
                }
                i += 1;
            }
            b'\'' => {
                i += 1;
                loop {
                    let Some(&x) = b.get(i) else {
                        return Err("A ' isn't closed.".into());
                    };
                    match x {
                        b'\'' => break,
                        b'\\' if b.get(i + 1) == Some(&b'\'') => {
                            word.push(b'\'');
                            i += 2;
                        }
                        x => {
                            word.push(x);
                            i += 1;
                        }
                    }
                }
                i += 1;
            }
            _ => {
                while i < b.len() && !b[i].is_ascii_whitespace() {
                    word.push(b[i]);
                    i += 1;
                }
            }
        }
        if (c == b'"' || c == b'\'') && b.get(i).is_some_and(|x| !x.is_ascii_whitespace()) {
            return Err("Put a space after a closing quote.".into());
        }
        if let Some(cmd) = commands.last_mut() {
            cmd.push(word);
        }
    }
    commands.retain(|c| !c.is_empty());
    match commands.len() {
        0 => Err("There's no command to run.".into()),
        1 => Ok(commands.remove(0)),
        _ => Err("Run one command at a time.".into()),
    }
}

/// A word as redis-cli would take it back: bare when it can be, else in double quotes.
pub fn shown(w: &[u8]) -> String {
    let bare = !w.is_empty()
        && w.iter()
            .all(|&c| c.is_ascii_graphic() && c != b'"' && c != b'\'' && c != b'\\');
    if bare {
        return String::from_utf8_lossy(w).into_owned();
    }
    let mut out = String::from("\"");
    let text = String::from_utf8_lossy(w);
    if text.as_bytes() == w {
        for ch in text.chars() {
            match ch {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if c.is_control() => out.push_str(&format!("\\x{:02x}", c as u32)),
                c => out.push(c),
            }
        }
    } else {
        for &c in w {
            match c {
                b'"' => out.push_str("\\\""),
                b'\\' => out.push_str("\\\\"),
                c if c.is_ascii_graphic() || c == b' ' => out.push(c as char),
                c => out.push_str(&format!("\\x{c:02x}")),
            }
        }
    }
    out.push('"');
    out
}

/// A command written as it's typed.
pub fn line(words: &[Vec<u8>]) -> String {
    words.iter().map(|w| shown(w)).collect::<Vec<_>>().join(" ")
}

/// Commands that only read, by name; and for those with subcommands, the ones that only read.
const READS: &[&str] = &[
    "GET",
    "MGET",
    "STRLEN",
    "GETRANGE",
    "SUBSTR",
    "LCS",
    "EXISTS",
    "TYPE",
    "TTL",
    "PTTL",
    "EXPIRETIME",
    "PEXPIRETIME",
    "KEYS",
    "SCAN",
    "RANDOMKEY",
    "DBSIZE",
    "DUMP",
    "TOUCH",
    "HGET",
    "HMGET",
    "HGETALL",
    "HKEYS",
    "HVALS",
    "HLEN",
    "HEXISTS",
    "HSTRLEN",
    "HSCAN",
    "HRANDFIELD",
    "HTTL",
    "HPTTL",
    "HEXPIRETIME",
    "HPEXPIRETIME",
    "LRANGE",
    "LLEN",
    "LINDEX",
    "LPOS",
    "SMEMBERS",
    "SISMEMBER",
    "SMISMEMBER",
    "SCARD",
    "SSCAN",
    "SRANDMEMBER",
    "SINTER",
    "SUNION",
    "SDIFF",
    "SINTERCARD",
    "ZRANGE",
    "ZRANGEBYSCORE",
    "ZREVRANGE",
    "ZREVRANGEBYSCORE",
    "ZRANGEBYLEX",
    "ZREVRANGEBYLEX",
    "ZSCORE",
    "ZMSCORE",
    "ZRANK",
    "ZREVRANK",
    "ZCARD",
    "ZCOUNT",
    "ZLEXCOUNT",
    "ZSCAN",
    "ZRANDMEMBER",
    "ZINTER",
    "ZUNION",
    "ZDIFF",
    "ZINTERCARD",
    "XRANGE",
    "XREVRANGE",
    "XLEN",
    "XREAD",
    "XPENDING",
    "GETBIT",
    "BITCOUNT",
    "BITPOS",
    "BITFIELD_RO",
    "PFCOUNT",
    "GEOPOS",
    "GEODIST",
    "GEOHASH",
    "GEORADIUS_RO",
    "GEORADIUSBYMEMBER_RO",
    "GEOSEARCH",
    "SORT_RO",
    "EVAL_RO",
    "EVALSHA_RO",
    "FCALL_RO",
    "PING",
    "ECHO",
    "INFO",
    "TIME",
    "LASTSAVE",
    "ROLE",
    "SELECT",
];

const READ_SUBCOMMANDS: &[(&str, &[&str])] = &[
    (
        "OBJECT",
        &["ENCODING", "FREQ", "IDLETIME", "REFCOUNT", "HELP"],
    ),
    ("MEMORY", &["USAGE", "STATS", "DOCTOR", "HELP"]),
    ("XINFO", &["STREAM", "GROUPS", "CONSUMERS", "HELP"]),
    ("CLIENT", &["ID", "INFO", "GETNAME"]),
    ("CONFIG", &["GET"]),
    (
        "COMMAND",
        &["COUNT", "INFO", "DOCS", "LIST", "GETKEYS", "HELP"],
    ),
    ("SLOWLOG", &["GET", "LEN"]),
    ("MODULE", &["LIST"]),
];

/// Commands that would leave the connection in a state the driver can't read from, or end it.
const NEVER: &[&str] = &[
    "SUBSCRIBE",
    "PSUBSCRIBE",
    "SSUBSCRIBE",
    "MONITOR",
    "SYNC",
    "PSYNC",
    "QUIT",
    "RESET",
    "HELLO",
];

fn upper(w: &[u8]) -> String {
    String::from_utf8_lossy(w).to_ascii_uppercase()
}

/// Whether the command may run; `allow` is whether the connection may change data.
pub fn check(words: &[Vec<u8>], allow: bool) -> Result<(), String> {
    let name = upper(words.first().map(Vec::as_slice).unwrap_or_default());
    let sub = words.get(1).map(|w| upper(w));
    if NEVER.contains(&name.as_str()) || (name == "CLIENT" && sub.as_deref() == Some("REPLY")) {
        return Err(format!(
            "{name} isn't run here: the browser reads one reply to each command."
        ));
    }
    if allow {
        return Ok(());
    }
    if READS.contains(&name.as_str()) {
        return Ok(());
    }
    if let Some((_, subs)) = READ_SUBCOMMANDS.iter().find(|(n, _)| *n == name) {
        match &sub {
            None if name == "COMMAND" => return Ok(()),
            Some(s) if subs.contains(&s.as_str()) => return Ok(()),
            _ => {}
        }
    }
    let what = match sub {
        Some(s) if READ_SUBCOMMANDS.iter().any(|(n, _)| *n == name) => format!("{name} {s}"),
        _ => name,
    };
    Err(format!(
        "This connection is read-only, so {what} isn't run. Connect with changes allowed to run it."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &str) -> Vec<String> {
        split(s)
            .unwrap()
            .into_iter()
            .map(|w| String::from_utf8(w).unwrap())
            .collect()
    }

    #[test]
    fn commands_split_as_redis_cli_splits_them() {
        assert_eq!(words("  SET a  b "), ["SET", "a", "b"]);
        assert_eq!(
            words(r#"set "a b" "c\"d\n\x41""#),
            ["set", "a b", "c\"d\nA"]
        );
        assert_eq!(words(r"set 'it\'s' 'a\nb'"), ["set", "it's", "a\\nb"]);
        assert_eq!(words("get \"\""), ["get", ""]);
        assert_eq!(words("\n\nget a\n"), ["get", "a"]);
        assert!(split("get \"a").is_err());
        assert!(split("get \"a\"b").is_err());
        assert!(split("get a\nget b").is_err());
        assert!(split("   ").is_err());
    }

    #[test]
    fn words_are_shown_so_they_split_back() {
        for w in [
            &b"plain"[..],
            b"a b",
            b"q\"uote",
            b"line\nbreak",
            b"\x00\xff",
            b"",
            b"\xc3\xa9",
        ] {
            let back = split(&format!("x {}", shown(w))).unwrap();
            assert_eq!(back[1], w, "{}", shown(w));
        }
        assert_eq!(line(&[b"SET".to_vec(), b"a b".to_vec()]), "SET \"a b\"");
    }

    #[test]
    fn a_read_only_connection_runs_reads_only() {
        let ok = |s: &str| check(&split(s).unwrap(), false);
        assert!(ok("get a").is_ok());
        assert!(ok("hgetall h").is_ok());
        assert!(ok("object encoding k").is_ok());
        assert!(ok("command").is_ok());
        assert!(ok("select 2").is_ok());
        assert!(ok("set a b").is_err());
        assert!(ok("flushall").is_err());
        assert!(ok("config set x y").unwrap_err().contains("CONFIG SET"));
        assert!(ok("eval 'return 1' 0").is_err());
        assert!(check(&split("set a b").unwrap(), true).is_ok());
        assert!(check(&split("subscribe c").unwrap(), true).is_err());
        assert!(check(&split("client reply off").unwrap(), true).is_err());
    }
}
