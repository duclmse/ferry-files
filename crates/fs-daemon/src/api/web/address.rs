//! Which web addresses fsd may download from, and the name a download gets. fsd sits inside a
//! network that whoever asks may not be able to reach, so an address counts by the numbers it
//! leads to, never by how it's written.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};

use url::{Host, Url};

/// The one answer for an address that isn't on the public internet and for a name nobody knows:
/// telling them apart would tell what's inside the network.
pub const REFUSED: &str = "that address wasn't found on the public internet, and this computer \
                           downloads from nowhere else";

/// Redirects followed for one download.
pub const REDIRECTS: usize = 5;

/// The longest name given to a file, in bytes: what's added to it while it's written must fit in
/// the 255 most file systems take.
const NAME_MAX: usize = 200;

/// `text` as a web address fsd may ask for, by its form alone: where it leads is `public`'s.
pub fn parse(text: &str) -> Result<Url, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("the web address is empty".into());
    }
    checked(Url::parse(text).map_err(|e| format!("that isn't a web address: {e}"))?)
}

/// Where a redirect from `from` to `location` leads.
pub fn redirected(from: &Url, location: &str) -> Result<Url, String> {
    let to = checked(
        from.join(location)
            .map_err(|_| "the server sends this on to something that isn't an address")?,
    )?;
    if from.scheme() == "https" && to.scheme() != "https" {
        return Err("the server sends this on from https to http, which isn't safe".into());
    }
    Ok(to)
}

fn checked(mut url: Url) -> Result<Url, String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err("only http and https addresses can be downloaded".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("a web address with a user name or password in it isn't taken".into());
    }
    match url.host() {
        None => return Err("the web address names no server".into()),
        // Refused here as well as when it's connected to, so the answer comes at once.
        Some(Host::Ipv4(ip)) if !public(ip.into()) => return Err(REFUSED.into()),
        Some(Host::Ipv6(ip)) if !public(ip.into()) => return Err(REFUSED.into()),
        Some(_) => {}
    }
    url.set_fragment(None);
    Ok(url)
}

/// Whether `ip` is on the public internet: not this computer, its network, or a range set aside.
pub fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => public_v4(ip),
        IpAddr::V6(ip) => public_v6(ip),
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let n = u32::from(ip);
    let within = |net: [u8; 4], bits: u32| (n ^ u32::from_be_bytes(net)) >> (32 - bits) == 0;
    let refused = [
        ([0, 0, 0, 0], 8),
        ([10, 0, 0, 0], 8),
        ([100, 64, 0, 0], 10),
        ([127, 0, 0, 0], 8),
        ([169, 254, 0, 0], 16),
        ([172, 16, 0, 0], 12),
        ([192, 0, 0, 0], 24),
        ([192, 0, 2, 0], 24),
        ([192, 88, 99, 0], 24),
        ([192, 168, 0, 0], 16),
        ([198, 18, 0, 0], 15),
        ([198, 51, 100, 0], 24),
        ([203, 0, 113, 0], 24),
        // Multicast, then reserved and broadcast.
        ([224, 0, 0, 0], 4),
        ([240, 0, 0, 0], 4),
        // Azure's own service on each of its machines, which looks public.
        ([168, 63, 129, 16], 32),
    ];
    !refused.iter().any(|(net, bits)| within(*net, *bits))
}

fn public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    let v4 = || Ipv4Addr::from(((s[6] as u32) << 16) | s[7] as u32);
    // An IPv4 address written as IPv6, and one reached through NAT64, as a network with IPv6
    // alone reaches every IPv4 server.
    if s[..6] == [0, 0, 0, 0, 0, 0xffff] || s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        return public_v4(v4());
    }
    // Only 2000::/3 is given out: loopback, link-local, private and multicast are outside it.
    s[0] & 0xe000 == 0x2000
        // 2001::/23 (Teredo and other protocols), 2001:db8::/32 and 3fff::/20 (examples), and
        // 2002::/16 (6to4, which holds an IPv4 address).
        && !(s[0] == 0x2001 && s[1] < 0x200)
        && !(s[0] == 0x2001 && s[1] == 0xdb8)
        && !(s[0] == 0x3fff && s[1] < 0x1000)
        && s[0] != 0x2002
}

/// Whether `to` is this computer, or beside it on an IPv6 network, by an address that's public:
/// a server's own, or a home's, whose router keeps others out but not fsd.
pub fn near(to: SocketAddr) -> bool {
    let any: SocketAddr = match to {
        SocketAddr::V4(_) => (Ipv4Addr::UNSPECIFIED, 0).into(),
        SocketAddr::V6(_) => (Ipv6Addr::UNSPECIFIED, 0).into(),
    };
    // Connecting a UDP socket sends nothing: it only picks the address of ours that would be used.
    let ours = UdpSocket::bind(any)
        .and_then(|s| s.connect(to).and_then(|()| s.local_addr()))
        .map(|a| a.ip());
    ours.is_ok_and(|ours| same_network(ours, to.ip()))
}

fn same_network(ours: IpAddr, to: IpAddr) -> bool {
    match (ours, to) {
        (IpAddr::V6(a), IpAddr::V6(b)) => a.segments()[..4] == b.segments()[..4],
        (a, b) => a == b,
    }
}

/// The name for a download: the server's suggestion (its `Content-Disposition`), else the last
/// part of the address, cleaned.
pub fn file_name(disposition: Option<&str>, url: &Url) -> String {
    disposition
        .and_then(suggested)
        .and_then(|n| clean(&n))
        .or_else(|| {
            let last = url.path_segments()?.next_back()?;
            clean(&String::from_utf8_lossy(&percent_decode(last)))
        })
        .unwrap_or_else(|| "download".into())
}

/// What a `Content-Disposition` names, as it came: `filename*` before `filename`.
fn suggested(header: &str) -> Option<String> {
    let mut plain = None;
    for (key, value) in parameters(header) {
        match key.as_str() {
            "filename*" => {
                let mut parts = value.splitn(3, '\'');
                let (charset, _, name) = (parts.next()?, parts.next(), parts.next());
                if let Some(name) = name
                    && charset.eq_ignore_ascii_case("utf-8")
                    && let Ok(name) = String::from_utf8(percent_decode(name))
                {
                    return Some(name);
                }
            }
            "filename" => plain = plain.or(Some(value)),
            _ => {}
        }
    }
    plain
}

/// The `key=value` parts after the first `;`, quoted values unquoted: a `;` may be inside quotes.
fn parameters(header: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = match header.split_once(';') {
        Some((_, rest)) => rest,
        None => return out,
    };
    while let Some((key, after)) = rest.split_once('=') {
        // A part without a value ends at its own `;`.
        let key = key.rsplit(';').next().unwrap_or(key);
        let after = after.trim_start();
        let mut value = String::new();
        if let Some(quoted) = after.strip_prefix('"') {
            let mut chars = quoted.char_indices();
            let mut end = quoted.len();
            while let Some((i, c)) = chars.next() {
                match c {
                    '"' => {
                        end = i + 1;
                        break;
                    }
                    '\\' => value.extend(chars.next().map(|(_, c)| c)),
                    c => value.push(c),
                }
            }
            rest = &quoted[end..];
        } else {
            let end = after.find(';').unwrap_or(after.len());
            value.push_str(after[..end].trim());
            rest = &after[end..];
        }
        out.push((key.trim().to_ascii_lowercase(), value));
    }
    out
}

fn percent_decode(text: &str) -> Vec<u8> {
    let b = text.as_bytes();
    let hex = |i: usize| b.get(i).and_then(|c| (*c as char).to_digit(16));
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// `name` as every system takes it and as it reads: its last part alone, neither hidden nor a
/// device's name; None when nothing is left of it.
pub fn clean(name: &str) -> Option<String> {
    let last = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let name: String = last
        .chars()
        .filter(|c| !c.is_control() && !unseen(*c))
        .map(|c| if r#"<>:"|?*"#.contains(c) { '_' } else { c })
        .collect();
    let name = name
        .trim_start_matches(|c: char| c == '.' || c.is_whitespace())
        .trim_end_matches(|c: char| c == '.' || c.is_whitespace());
    if name.is_empty() {
        return None;
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let name = if device(stem) {
        format!("_{name}")
    } else {
        name.to_owned()
    };
    Some(shortened(&name))
}

/// Characters that show as nothing or turn the text around them, so that "exe.txt" may be read
/// where "txt.exe" is written.
fn unseen(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

/// Whether Windows takes `stem` for a device, whatever follows it.
fn device(stem: &str) -> bool {
    let up = stem.to_ascii_uppercase();
    if matches!(
        up.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    let numbered = up.strip_prefix("COM").or_else(|| up.strip_prefix("LPT"));
    let mut chars = numbered.unwrap_or_default().chars();
    matches!(
        (chars.next(), chars.next()),
        (Some('0'..='9' | '¹' | '²' | '³'), None)
    )
}

/// `name` in at most `NAME_MAX` bytes, its extension kept when it's a short one.
fn shortened(name: &str) -> String {
    if name.len() <= NAME_MAX {
        return name.to_owned();
    }
    let (stem, ext) = split_extension(name);
    let (stem, ext) = if ext.len() <= 20 {
        (stem, ext)
    } else {
        (name, "")
    };
    let mut end = NAME_MAX - ext.len();
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{ext}", &stem[..end])
}

/// "file" and ".zip"; "file" and ".tar.gz".
fn split_extension(name: &str) -> (&str, &str) {
    let at = match name.rfind('.') {
        Some(at) if at > 0 => at,
        _ => return (name, ""),
    };
    let at = match name[..at].strip_suffix(".tar") {
        Some(stem) if !stem.is_empty() => stem.len(),
        _ => at,
    };
    name.split_at(at)
}

/// `name` for the `n`th file wanting it: "file (2).zip".
pub fn numbered(name: &str, n: u32) -> String {
    if n < 2 {
        return name.to_owned();
    }
    let (stem, ext) = split_extension(name);
    format!("{stem} ({n}){ext}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(ip: &str) -> bool {
        public(ip.parse().unwrap())
    }

    #[test]
    fn addresses_inside_a_network_and_set_aside_are_refused() {
        for ip in [
            "0.0.0.0",
            "0.255.255.255",
            "10.0.0.0",
            "10.255.255.255",
            "100.64.0.0",
            "100.100.100.200",
            "100.127.255.255",
            "127.0.0.1",
            "127.255.255.254",
            "169.254.169.254",
            "172.16.0.0",
            "172.31.255.255",
            "192.0.0.1",
            "192.0.2.1",
            "192.88.99.1",
            "192.168.0.1",
            "192.168.255.255",
            "198.18.0.0",
            "198.19.255.255",
            "198.51.100.7",
            "203.0.113.7",
            "224.0.0.1",
            "239.255.255.250",
            "240.0.0.1",
            "255.255.255.255",
            "168.63.129.16",
            "::",
            "::1",
            "::127.0.0.1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::ffff:169.254.169.254",
            "64:ff9b::10.0.0.1",
            "64:ff9b::169.254.169.254",
            "64:ff9b:1::1",
            "100::1",
            "2001::1",
            "2001:1ff:ffff::1",
            "2001:db8::1",
            "2002:7f00:1::",
            "2002:808:808::1",
            "3fff:fff::1",
            "5f00::1",
            "fc00::1",
            "fd00:ec2::254",
            "fe80::1",
            "fec0::1",
            "ff02::1",
        ] {
            assert!(!ok(ip), "{ip} is let through");
        }
    }

    #[test]
    fn public_addresses_beside_the_refused_ones_are_let_through() {
        for ip in [
            "1.1.1.1",
            "9.255.255.255",
            "11.0.0.0",
            "100.63.255.255",
            "100.128.0.0",
            "126.255.255.255",
            "128.0.0.1",
            "169.253.255.255",
            "169.255.0.0",
            "172.15.255.255",
            "172.32.0.0",
            "192.0.1.1",
            "192.167.255.255",
            "192.169.0.0",
            "198.17.255.255",
            "198.20.0.0",
            "223.255.255.255",
            "168.63.129.17",
            "::ffff:1.1.1.1",
            "64:ff9b::1.1.1.1",
            "2001:200::1",
            "2001:4860:4860::8888",
            "2606:4700:4700::1111",
            "2a00:1450::1",
        ] {
            assert!(ok(ip), "{ip} is refused");
        }
    }

    #[test]
    fn an_address_counts_by_where_it_leads_not_how_its_written() {
        for url in [
            "http://127.0.0.1/",
            "http://127.0.0.1./",
            "http://2130706433/",
            "http://0x7f000001/",
            "http://0x7f.1/",
            "http://0177.0.0.1/",
            "http://127.1/",
            "http://0/",
            "http://[::1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://[::ffff:7f00:1]/",
            "http://①②⑦.0.0.1/",
            "http:\\\\192.168.1.1\\",
            "https://169.254.169.254/latest/meta-data/",
        ] {
            assert_eq!(parse(url), Err(REFUSED.to_string()), "{url}");
        }
    }

    #[test]
    fn only_web_addresses_without_a_login_are_taken() {
        for url in [
            "",
            "  ",
            "example.com/a.zip",
            "file:///etc/passwd",
            "ftp://example.com/a",
            "gopher://example.com/",
            "data:text/plain,hi",
            "http://",
            "http://ann@example.com/",
            "http://ann:secret@example.com/",
            "http://example.com:99999/",
        ] {
            let e = parse(url).expect_err(url);
            assert!(!e.contains("secret"), "{e}");
        }
        let u = parse(" HTTPS://Example.COM/a b.zip?key=1#part ").unwrap();
        assert_eq!(u.as_str(), "https://example.com/a%20b.zip?key=1");
    }

    #[test]
    fn redirects_are_checked_as_addresses_are() {
        let from = parse("https://example.com/dir/a?x=1").unwrap();
        let to = |l: &str| redirected(&from, l).map(|u| u.to_string());
        assert_eq!(to("b").unwrap(), "https://example.com/dir/b");
        assert_eq!(
            to("//cdn.example.com/b").unwrap(),
            "https://cdn.example.com/b"
        );
        assert!(
            to("http://example.com/b")
                .unwrap_err()
                .contains("https to http")
        );
        assert_eq!(to("https://10.0.0.1/").unwrap_err(), REFUSED);
        assert!(to("file:///etc/passwd").is_err());
        assert!(to("https://ann:pw@example.com/").is_err());
        let plain = parse("http://example.com/").unwrap();
        assert!(redirected(&plain, "https://example.com/").is_ok());
    }

    #[test]
    fn this_computer_and_its_ipv6_neighbours_are_near() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert!(same_network(ip("2a00:1:2:3::5"), ip("2a00:1:2:3:9::1")));
        assert!(!same_network(ip("2a00:1:2:3::5"), ip("2a00:1:2:4::5")));
        assert!(same_network(ip("8.8.8.8"), ip("8.8.8.8")));
        assert!(!same_network(ip("8.8.8.8"), ip("8.8.8.9")));
        assert!(near("127.0.0.1:80".parse().unwrap()));
    }

    #[test]
    fn names_are_cut_to_their_last_part_and_cleaned() {
        let c = |n: &str| clean(n);
        assert_eq!(c("../../x").as_deref(), Some("x"));
        assert_eq!(c("..\\..\\x.exe").as_deref(), Some("x.exe"));
        assert_eq!(c("/etc/passwd").as_deref(), Some("passwd"));
        assert_eq!(c(".bashrc").as_deref(), Some("bashrc"));
        assert_eq!(c(" . a.txt. ").as_deref(), Some("a.txt"));
        assert_eq!(c("a:b?.txt").as_deref(), Some("a_b_.txt"));
        assert_eq!(c("a\r\n\0b.txt").as_deref(), Some("ab.txt"));
        assert_eq!(c("a\u{202e}txt.exe").as_deref(), Some("atxt.exe"));
        assert_eq!(c("con.txt").as_deref(), Some("_con.txt"));
        assert_eq!(c("LPT1").as_deref(), Some("_LPT1"));
        assert_eq!(c("common.txt").as_deref(), Some("common.txt"));
        assert_eq!(c("com10.txt").as_deref(), Some("com10.txt"));
        for nothing in ["", "..", ".", "a/", "\0", " . "] {
            assert_eq!(c(nothing), None, "{nothing:?}");
        }
        let long = c(&format!("{}.zip", "é".repeat(300))).unwrap();
        assert!(long.len() <= NAME_MAX && long.ends_with("é.zip"), "{long}");
        let long = c(&format!("a.{}", "b".repeat(300))).unwrap();
        assert_eq!(long.len(), NAME_MAX);
    }

    #[test]
    fn a_download_is_named_by_its_server_or_its_address() {
        let u = parse("https://example.com/files/a%20b.zip?download=1").unwrap();
        let n = |h: &str| file_name(Some(h), &u);
        assert_eq!(file_name(None, &u), "a b.zip");
        assert_eq!(n("attachment"), "a b.zip");
        assert_eq!(n("attachment; filename=c.zip"), "c.zip");
        assert_eq!(
            n("attachment; filename=\"c;d \\\"e\\\".zip\""),
            "c;d _e_.zip"
        );
        assert_eq!(n("attachment; filename=\"../../x\""), "x");
        assert_eq!(
            n("attachment; filename=\"c.zip\"; filename*=UTF-8''%e2%82%ac.zip"),
            "€.zip"
        );
        assert_eq!(n("attachment; filename*=UTF-8''..%2F..%2Fx"), "x");
        assert_eq!(
            n("attachment; filename*=latin9''%ff; filename=c.zip"),
            "c.zip"
        );
        assert_eq!(n("attachment; filename=\"\""), "a b.zip");
        assert_eq!(n("attachment; filename=\"never closed"), "never closed");
        assert_eq!(n("attachment; filename=\"ends in \\"), "ends in");
        let bare = parse("https://example.com/").unwrap();
        assert_eq!(file_name(None, &bare), "download");
        let up = parse("https://example.com/%2e%2e%2f%2e%2e%2fx").unwrap();
        assert_eq!(file_name(None, &up), "x");
    }

    #[test]
    fn a_taken_name_gets_a_number_before_its_extension() {
        assert_eq!(numbered("a.zip", 1), "a.zip");
        assert_eq!(numbered("a.zip", 2), "a (2).zip");
        assert_eq!(numbered("a.tar.gz", 3), "a (3).tar.gz");
        assert_eq!(numbered("a", 2), "a (2)");
    }
}
