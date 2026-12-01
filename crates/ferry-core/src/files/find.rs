//! Finding files by name, by walking a folder (the books library, a device's search).

use crate::device::{Device, Entry};
use serde::Serialize;

#[derive(Serialize)]
pub struct Matches {
    pub entries: Vec<Entry>,
    /// False when the search stopped early (too many results, or too long).
    pub complete: bool,
}

/// Whether `name` fits `pattern`, where * stands for any run of characters and ? for one. Both
/// already lowercased.
pub fn glob(pattern: &[char], name: &[char]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some(('*', rest)) => (0..=name.len()).any(|i| glob(rest, &name[i..])),
        Some(('?', rest)) => !name.is_empty() && glob(rest, &name[1..]),
        Some((c, rest)) => name.first() == Some(c) && glob(rest, &name[1..]),
    }
}

/// What `find_in` looks for in names.
pub enum Query {
    /// Contained in the name, any case.
    Has(String),
    /// A pattern with * and ?, lowercased.
    Glob(Vec<char>),
}

impl Query {
    /// Plain text, or a pattern when it has * or ?.
    pub fn text(query: &str) -> Self {
        let q = query.trim().to_lowercase();
        if q.contains('*') || q.contains('?') {
            Query::Glob(q.chars().collect())
        } else {
            Query::Has(q)
        }
    }

    pub fn fits(&self, name: &str) -> bool {
        match self {
            Query::Has(q) => name.to_lowercase().contains(q),
            Query::Glob(p) => glob(p, &name.to_lowercase().chars().collect::<Vec<_>>()),
        }
    }
}

pub fn find_in(
    dev: &Device,
    dir: &str,
    query: &Query,
    hidden: bool,
    max: usize,
    time: std::time::Duration,
) -> Matches {
    let fits = |name: &str| query.fits(name);
    let start = std::time::Instant::now();
    let mut out = vec![];
    let mut queue = std::collections::VecDeque::from([dir.to_string()]);
    while let Some(d) = queue.pop_front() {
        if out.len() >= max || start.elapsed() > time {
            return Matches {
                entries: out,
                complete: false,
            };
        }
        let Ok(mut items) = dev.listdir(&d) else {
            continue;
        };
        items.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        for e in items {
            if !hidden && e.is_hidden() {
                continue;
            }
            if e.dir {
                queue.push_back(e.path.clone());
            }
            if out.len() < max && fits(&e.name) {
                out.push(e);
            }
        }
    }
    Matches {
        entries: out,
        complete: true,
    }
}
