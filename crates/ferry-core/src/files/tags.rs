//! Finder's tags: words, some with a colour, kept with the file itself, so they go where it goes.
//! On Linux, the tags KDE's and other file managers keep (`user.xdg.tags`), which have no colours.
//! Windows has nothing like them for every file, so there are none there.
//!
//! macOS keeps them twice: all of them in an extended attribute, and the last colour in the
//! file's older Finder details, which `NSURLLabelNumberKey` reads. Both are written here, as
//! macOS itself does (seen by comparing with what `NSURLTagNamesKey` writes).

use crate::platform;
use std::path::Path;

/// Whether files have tags on this system.
pub const THERE: bool = cfg!(unix);
/// Whether a tag has a colour.
pub const COLOURED: bool = cfg!(target_os = "macos");

/// A tag: its name, and its colour as macOS numbers them (0: none).
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Tag {
    pub name: String,
    pub colour: u8,
}

/// The colours, in Finder's order, with the names its tags start with.
pub const COLOURS: [(u8, &str); 7] = [
    (6, "Red"),
    (7, "Orange"),
    (5, "Yellow"),
    (2, "Green"),
    (4, "Blue"),
    (3, "Purple"),
    (1, "Gray"),
];

/// Finder's own seven tags.
pub fn usual() -> Vec<Tag> {
    let tag = |(colour, name): (u8, &str)| Tag {
        name: name.into(),
        colour,
    };
    COLOURS.map(tag).into()
}

/// A tag typed by its name: Finder's own colour when it's one of its names.
pub fn named(name: &str) -> Tag {
    let known = COLOURS.iter().find(|c| c.1.eq_ignore_ascii_case(name));
    match known {
        Some((colour, name)) if COLOURED => Tag {
            name: (*name).into(),
            colour: *colour,
        },
        _ => Tag {
            name: name.into(),
            colour: 0,
        },
    }
}

/// The tags of the computer's file or folder at `path` (an app path). None when they can't be
/// read, or there are none.
pub fn read(path: &str) -> Vec<Tag> {
    if !THERE || crate::inside::is_inside(path) {
        return vec![];
    }
    read_at(&platform::native(path))
}

/// Without the empty and the second of any two alike.
fn tidy(tags: &[Tag]) -> Vec<Tag> {
    let mut out: Vec<Tag> = vec![];
    for t in tags {
        let name = t.name.trim();
        if !name.is_empty() && !out.iter().any(|o| o.name == name) {
            out.push(Tag {
                name: name.into(),
                colour: t.colour.min(7),
            });
        }
    }
    out
}

#[cfg(target_os = "macos")]
const ATTRIBUTE: &str = "com.apple.metadata:_kMDItemUserTags";
#[cfg(target_os = "macos")]
const FINDER_INFO: &str = "com.apple.FinderInfo";

#[cfg(target_os = "macos")]
fn read_at(path: &Path) -> Vec<Tag> {
    match xattr::get(path, ATTRIBUTE) {
        Ok(Some(data)) => parse(&data),
        Ok(None) => {
            // A colour given by an old program, which macOS shows as its tag.
            let info = xattr::get(path, FINDER_INFO).ok().flatten();
            let colour = info.and_then(|i| i.get(9).map(|b| (b >> 1) & 7));
            let usual = usual().into_iter();
            usual.filter(|t| Some(t.colour) == colour).collect()
        }
        Err(_) => vec![],
    }
}

/// A property list of "name\ncolour", the colour left out by some programs.
#[cfg(any(target_os = "macos", test))]
fn parse(data: &[u8]) -> Vec<Tag> {
    let Ok(plist::Value::Array(all)) = plist::Value::from_reader(std::io::Cursor::new(data)) else {
        return vec![];
    };
    let tag = |v: &plist::Value| {
        let s = v.as_string()?;
        let (name, colour) = s.split_once('\n').unwrap_or((s, "0"));
        Some(Tag {
            name: name.into(),
            colour: colour.trim().parse().unwrap_or(0),
        })
    };
    tidy(&all.iter().filter_map(tag).collect::<Vec<_>>())
}

#[cfg(any(target_os = "macos", test))]
fn as_plist(tags: &[Tag]) -> std::io::Result<Vec<u8>> {
    let all = tags.iter().map(|t| format!("{}\n{}", t.name, t.colour));
    let all = plist::Value::Array(all.map(plist::Value::String).collect());
    let mut out = vec![];
    all.to_writer_binary(&mut out)
        .map_err(std::io::Error::other)?;
    Ok(out)
}

/// Finder's 32 bytes with the colour `colour`; None when there's nothing left to keep.
#[cfg(any(target_os = "macos", test))]
fn with_colour(info: Option<Vec<u8>>, colour: u8) -> Option<Vec<u8>> {
    let mut info = info.unwrap_or_default();
    info.resize(32, 0);
    info[9] = info[9] & !0x0e | colour << 1;
    info.iter().any(|b| *b != 0).then_some(info)
}

#[cfg(target_os = "macos")]
fn write_at(path: &Path, tags: &[Tag]) -> std::io::Result<()> {
    if tags.is_empty() {
        remove(path, ATTRIBUTE)?;
    } else {
        xattr::set(path, ATTRIBUTE, &as_plist(tags)?)?;
    }
    let had = xattr::get(path, FINDER_INFO)?;
    let last = tags.iter().rev().map(|t| t.colour).find(|c| *c != 0);
    match with_colour(had.clone(), last.unwrap_or(0)) {
        now if now == had => Ok(()),
        Some(now) => xattr::set(path, FINDER_INFO, &now),
        None => remove(path, FINDER_INFO),
    }
}

#[cfg(unix)]
fn remove(path: &Path, name: &str) -> std::io::Result<()> {
    match xattr::get(path, name)? {
        Some(_) => xattr::remove(path, name),
        None => Ok(()),
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
const ATTRIBUTE: &str = "user.xdg.tags";

#[cfg(all(unix, not(target_os = "macos")))]
fn read_at(path: &Path) -> Vec<Tag> {
    let data = xattr::get(path, ATTRIBUTE).ok().flatten();
    let text = String::from_utf8_lossy(&data.unwrap_or_default()).into_owned();
    let tag = |name: &str| Tag {
        name: name.into(),
        colour: 0,
    };
    tidy(&text.split(',').map(tag).collect::<Vec<_>>())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn write_at(path: &Path, tags: &[Tag]) -> std::io::Result<()> {
    if tags.is_empty() {
        return remove(path, ATTRIBUTE);
    }
    if tags.iter().any(|t| t.name.contains(',')) {
        return Err(std::io::Error::other("a tag can't have a comma here"));
    }
    let names: Vec<&str> = tags.iter().map(|t| t.name.as_str()).collect();
    xattr::set(path, ATTRIBUTE, names.join(",").as_bytes())
}

#[cfg(not(unix))]
fn read_at(_: &Path) -> Vec<Tag> {
    vec![]
}

#[cfg(not(unix))]
fn write_at(_: &Path, _: &[Tag]) -> std::io::Result<()> {
    Err(std::io::Error::other("this system has no tags"))
}

/// Gives the file these tags and no others: `Device::set_tags` is the way to it.
pub(crate) fn write(path: &str, tags: &[Tag]) -> std::io::Result<()> {
    write_at(&platform::native(path), &tidy(tags))
}

/// How many files a search by tag gives at most.
pub const MOST: usize = 10_000;

/// The query for the files with the tag `name`, in Spotlight's own words.
#[cfg(any(target_os = "macos", test))]
fn query(name: &str) -> String {
    let mut q = String::from("kMDItemUserTags == \"");
    for c in name.chars() {
        // `*` stands for anything.
        if matches!(c, '"' | '\\' | '*') {
            q.push('\\');
        }
        q.push(c);
    }
    q + "\"c"
}

/// The computer's files and folders that have the tag `name`, as Spotlight knows them. It doesn't
/// look in what the user keeps out of it, nor on disks it doesn't index.
#[cfg(target_os = "macos")]
pub fn with(name: &str) -> Result<Vec<crate::device::Entry>, String> {
    let out = platform::command(Path::new("/usr/bin/mdfind"))
        .arg("-0")
        .arg(query(name))
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't ask Spotlight: {e}"))?;
    if !out.status.success() {
        return Err("Spotlight couldn't look for it.".into());
    }
    let paths = out.stdout.split(|b| *b == 0).filter(|p| !p.is_empty());
    let entry = |p: &[u8]| {
        let path = platform::app_path(Path::new(std::str::from_utf8(p).ok()?));
        let e = crate::device::Transport::stat(&crate::local::Local, &path);
        e.ok().flatten()
    };
    Ok(paths.take(MOST).filter_map(entry).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(name: &str, colour: u8) -> Tag {
        Tag {
            name: name.into(),
            colour,
        }
    }

    #[test]
    fn tags_are_read_as_macos_writes_them() {
        let tags = [tag("Red", 6), tag("Công việc", 0)];
        assert_eq!(parse(&as_plist(&tags).unwrap()), tags);
        // Without a colour, twice, and empty.
        let odd = plist::Value::Array(vec!["Work".into(), "Work\n3".into(), "\n2".into()]);
        let mut data = vec![];
        odd.to_writer_binary(&mut data).unwrap();
        assert_eq!(parse(&data), [tag("Work", 0)]);
        assert_eq!(parse(b"not a list"), []);
    }

    #[test]
    fn the_older_colour_leaves_the_rest_alone() {
        assert_eq!(with_colour(None, 0), None);
        let red = with_colour(None, 6).unwrap();
        assert_eq!((red.len(), red[9]), (32, 0x0c));
        assert_eq!(with_colour(Some(red), 0), None);
        let mut other = vec![0; 32];
        (other[0], other[9]) = (b'T', 0x41);
        let mut blue = other.clone();
        blue[9] = 0x49;
        assert_eq!(with_colour(Some(other.clone()), 4), Some(blue.clone()));
        assert_eq!(with_colour(Some(blue), 0), Some(other));
    }

    #[test]
    fn a_name_is_only_a_name_to_spotlight() {
        assert_eq!(query("Red"), "kMDItemUserTags == \"Red\"c");
        assert_eq!(query("a\"*\\"), "kMDItemUserTags == \"a\\\"\\*\\\\\"c");
    }

    #[cfg(unix)]
    #[test]
    fn tags_are_set_and_taken_off() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a.txt");
        std::fs::write(&file, "x").unwrap();
        let path = platform::app_path(&file);
        // Linux's own temporary folder may be on a disk without attributes.
        if xattr::set(&file, "user.ferry.test", b"1").is_err() {
            return;
        }
        let d = crate::Device::new(Box::new(crate::local::Local));
        assert_eq!(read(&path), []);
        let (red, work) = (named("red"), named("Work"));
        d.set_tags(&path, &[red.clone(), work.clone(), red.clone()])
            .unwrap();
        assert_eq!(read(&path), [red, work]);
        d.set_tags(&path, &[]).unwrap();
        assert_eq!(read(&path), []);
        let left: Vec<_> = xattr::list(&file).unwrap().collect();
        assert!(!left.iter().any(|n| n == ATTRIBUTE), "{left:?}");
        assert!(d.set_tags(&format!("{path}.no"), &[]).is_err());
        assert!(
            d.set_tags("/a.zip!/b", &[]).is_err(),
            "in an archive there's nowhere to keep one"
        );
    }
}
