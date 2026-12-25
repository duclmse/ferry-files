//! Plain helpers: filtering names, sorting and counting, and finding the next item.

use super::*;

/// The entries whose names the filter lets through (`ferry_core::find::NameFilter`: text in
/// them, any case; a pattern with * and ?; or as the find options say). A pattern that doesn't
/// work filters nothing out, and says why.
pub(super) fn filtered(
    all: &[Entry],
    text: &str,
    o: ferry_core::find::FindOpts,
) -> (Vec<Entry>, Option<String>) {
    match ferry_core::find::NameFilter::new(text, o) {
        Ok(ferry_core::find::NameFilter::All) => (all.to_vec(), None),
        Ok(f) => (
            all.iter().filter(|e| f.fits(&e.name)).cloned().collect(),
            None,
        ),
        Err(e) => (all.to_vec(), Some(e)),
    }
}

/// Where `dir` is under `top`, as a search result shows it: "photos/2024", or "." for `top` itself.
pub(super) fn within(top: &str, dir: &str) -> String {
    // Under `top` only at a folder's edge: "/Users/meadow" isn't in "/Users/me".
    let rest = dir
        .strip_prefix(top)
        .filter(|r| r.is_empty() || r.starts_with('/') || top.ends_with('/'))
        .map(|r| r.trim_start_matches('/'))
        .unwrap_or(dir);
    if rest.is_empty() {
        ".".into()
    } else {
        rest.into()
    }
}

/// The item to go to for what's typed: the next name after `at` starting with it, the one at
/// `at` while more letters still fit it, or, for the same letter typed again, the next with it.
/// The background menu's Sort by part: what by, then which way, with a tick by the ones now.
pub(super) fn sort_items(
    now: Sort,
    tags: bool,
    item: &impl Fn(
        &'static str,
        Icon,
        &'static str,
        &'static str,
        bool,
        Box<dyn gpui::Action>,
        &mut Context<Pane>,
    ) -> gpui::AnyElement,
    cx: &mut Context<Pane>,
) -> Vec<gpui::AnyElement> {
    let tick = |on: bool| if on { Icon::Check } else { Icon::Blank };
    let keys: [(&'static str, SortKey, &'static str, Box<dyn gpui::Action>); 5] = [
        ("m-sort-name", SortKey::Name, "Name", Box::new(SortByName)),
        ("m-sort-kind", SortKey::Kind, "Kind", Box::new(SortByKind)),
        (
            "m-sort-date",
            SortKey::Date,
            "Date modified",
            Box::new(SortByDate),
        ),
        ("m-sort-size", SortKey::Size, "Size", Box::new(SortBySize)),
        ("m-sort-tags", SortKey::Tags, "Tags", Box::new(SortByTags)),
    ];
    let mut v: Vec<gpui::AnyElement> = keys
        .into_iter()
        .filter(|(_, k, ..)| tags || *k != SortKey::Tags)
        .map(|(id, k, label, act)| item(id, tick(now.key == k), label, "", true, act, cx))
        .collect();
    v.push(crate::widgets::separator(crate::theme::theme(cx)).into_any_element());
    v.push(item(
        "m-sort-up",
        tick(!now.down),
        "Ascending",
        "",
        true,
        Box::new(SortAscending),
        cx,
    ));
    v.push(item(
        "m-sort-down",
        tick(now.down),
        "Descending",
        "",
        true,
        Box::new(SortDescending),
        cx,
    ));
    v
}

/// A count with its thousands set apart: 12,345.
pub(crate) fn grouped(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Where the cursor goes `by` items on, among `len`: the first item when there's none yet, and
/// no further than either end.
pub(super) fn stepped(cursor: Option<usize>, by: isize, len: usize) -> Option<usize> {
    let last = len.checked_sub(1)?;
    Some(match cursor {
        None => 0,
        Some(i) => i.saturating_add_signed(by).min(last),
    })
}

/// Whether `e` is stepped to with ← and → beside a picture, or (`media`) beside a video or
/// sound.
pub fn steps_to(e: &Entry, media: bool) -> bool {
    !e.dir
        && if media {
            crate::player::plays(&e.name)
        } else {
            crate::preview::is_picture(&e.name)
        }
}

/// The index of the picture `by` pictures on from `from` in a folder (`pics`: whether each item
/// is a picture), or None past either end.
pub fn next_picture(pics: &[bool], from: Option<usize>, by: isize) -> Option<usize> {
    let pics: Vec<usize> = (0..pics.len()).filter(|&i| pics[i]).collect();
    let at = match from {
        Some(f) => match pics.binary_search(&f) {
            Ok(k) => k as isize + by,
            // Not on a picture: the next one that way.
            Err(k) => k as isize + if by > 0 { by - 1 } else { by },
        },
        None if by > 0 => by - 1,
        None => return None,
    };
    usize::try_from(at).ok().and_then(|k| pics.get(k).copied())
}

#[cfg(test)]
pub fn typed_match(names: &[&str], at: Option<usize>, typed: &str) -> Option<usize> {
    typed_match_by(names.len(), |i| names[i], at, typed)
}

/// `typed_match` for `n` names given by `name`, so a list of files needn't be copied into one.
pub fn typed_match_by<'a>(
    n: usize,
    name: impl Fn(usize) -> &'a str,
    at: Option<usize>,
    typed: &str,
) -> Option<usize> {
    let typed = typed.to_lowercase();
    let first = typed.chars().next()?;
    // Whether the name starts with `prefix` (lowercase), ignoring case, without a copy of it.
    let starts = |name: &str, prefix: &str| {
        let mut it = name.chars().flat_map(char::to_lowercase);
        prefix.chars().all(|p| it.next() == Some(p))
    };
    let find = |prefix: &str, from: usize| {
        (0..n)
            .map(|k| (from + k) % n)
            .find(|&i| starts(name(i), prefix))
    };
    let next = at.map_or(0, |i| i + 1);
    if typed.chars().count() == 1 {
        return find(&typed, next);
    }
    find(&typed, at.unwrap_or(0)).or_else(|| {
        typed
            .chars()
            .all(|c| c == first)
            .then(|| find(&first.to_string(), next))
            .flatten()
    })
}

/// The words for a folder in other messages: its name, or the device's for its top.
pub fn folder_name(label: &str, path: &str) -> SharedString {
    if path == "/" {
        label.to_string().into()
    } else {
        ferry_core::inside::shown_name(basename(path))
            .to_string()
            .into()
    }
}

/// How long a search took, as the status bar says it: "8 ms", "1.2 s", "2 min 5 s".
pub(crate) fn took_text(d: std::time::Duration) -> String {
    match d.as_millis() {
        0 => "under 1 ms".into(),
        ms @ 1..1000 => format!("{ms} ms"),
        ms @ 1000..60_000 => format!("{:.1} s", ms as f64 / 1000.),
        ms => format!("{} min {} s", ms / 60_000, ms % 60_000 / 1000),
    }
}
