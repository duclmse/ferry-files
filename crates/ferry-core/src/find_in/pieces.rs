//! What every file with a match must hold, to ask fsd's code index for: pieces of the text or
//! expression, folded as the index folds them. It only narrows: a file a search finds always
//! has every piece of `all_of` and every piece of one alternative of `any_of`. Where that
//! isn't certain, less is asked for and more files are read.

use fs_protocol::code::{PIECE, fold, folded, pieces};
use regex_syntax::hir::{Class, Hir, HirKind};
use std::collections::BTreeSet;

/// fsd's limits on a question.
const MOST_ALL: usize = 256;
const MOST_ANY: usize = 64;
const MOST_EACH: usize = 64;
const MOST_PIECES: usize = 1024;
/// How many strings a part may stand for and still be followed, and how long one may be.
const MOST_SET: usize = 16;
const MOST_LONG: usize = 512;
/// How many characters a class may have and still be looked into.
const MOST_CLASS: u32 = 64;

/// What's asked of the index: `IpcClient::code_files`' `all_of` and `any_of`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wanted {
    pub all_of: Vec<String>,
    pub any_of: Vec<Vec<String>>,
}

type Pieces = BTreeSet<String>;

/// What a match holds: all of `all`, and of each of `any` one alternative.
#[derive(Default)]
struct Need {
    all: Pieces,
    any: Vec<Vec<Pieces>>,
}

/// The pieces for the expression `pattern` (plain text escaped), as `Finder` compiles it. None
/// when there's nothing certain of three characters, so every file is to be read.
pub fn wanted(pattern: &str, match_case: bool) -> Option<Wanted> {
    let hir = regex_syntax::ParserBuilder::new()
        .case_insensitive(!match_case)
        .multi_line(true)
        .build()
        .parse(pattern)
        .ok()?;
    let need = need(&hir);
    let all_of: Vec<String> = need.all.iter().take(MOST_ALL).cloned().collect();
    // The protocol takes one group: the one that narrows most.
    let group = need.any.into_iter().max_by_key(|g| {
        let least = g.iter().map(Pieces::len).min().unwrap_or(0);
        (least, std::cmp::Reverse(g.len()))
    });
    let any_of: Vec<Vec<String>> = match group {
        // Every alternative stays; each may lose pieces.
        Some(g) if g.len() <= MOST_ANY => {
            let each = ((MOST_PIECES - all_of.len()) / g.len()).clamp(1, MOST_EACH);
            g.into_iter()
                .map(|a| a.into_iter().take(each).collect())
                .collect()
        }
        _ => Vec::new(),
    };
    (!all_of.is_empty() || !any_of.is_empty()).then_some(Wanted { all_of, any_of })
}

fn need(hir: &Hir) -> Need {
    let mut need = Need::default();
    let mut run = vec![String::new()];
    walk(hir, &mut run, &mut need);
    flush(&run, &mut need);
    need
}

/// Follows `hir`. `run` is what the text just before is one of; `need` gets what can't change
/// any more.
fn walk(hir: &Hir, run: &mut Vec<String>, need: &mut Need) {
    if let Some(set) = exact(hir) {
        match cross(run, &set) {
            Some(longer) => *run = longer,
            None => {
                flush(run, need);
                *run = set;
            }
        }
        return;
    }
    match hir.kind() {
        HirKind::Capture(c) => walk(&c.sub, run, need),
        HirKind::Concat(parts) => {
            for part in parts {
                walk(part, run, need);
            }
        }
        // There at least once.
        HirKind::Repetition(r) if r.min > 0 => match exact(&r.sub) {
            Some(set) => {
                // The first few follow what's before, and as many lead into what's after.
                let times = r.min.min(PIECE as u32);
                for _ in 0..times {
                    walk(&r.sub, run, need);
                }
                flush(run, need);
                *run = vec![String::new()];
                for _ in 0..times {
                    match cross(run, &set) {
                        Some(longer) => *run = longer,
                        None => *run = set.clone(),
                    }
                }
            }
            None => {
                flush(run, need);
                *run = vec![String::new()];
                walk(&r.sub, run, need);
                flush(run, need);
                *run = vec![String::new()];
            }
        },
        HirKind::Alternation(branches) => {
            flush(run, need);
            *run = vec![String::new()];
            if let Some(any) = either(branches) {
                need.any.push(any);
            }
        }
        _ => {
            flush(run, need);
            *run = vec![String::new()];
        }
    }
}

/// What one of `branches` holds: an alternative for each, or None when one of them may be
/// matched with nothing certain.
fn either(branches: &[Hir]) -> Option<Vec<Pieces>> {
    let mut out = Vec::new();
    for branch in branches {
        let need = need(branch);
        if !need.all.is_empty() {
            out.push(need.all);
        } else {
            out.extend(need.any.into_iter().next()?);
        }
        if out.len() > MOST_ANY {
            return None;
        }
    }
    Some(out)
}

/// The text before is one of `run`: its pieces go into `need`.
fn flush(run: &[String], need: &mut Need) {
    let mut each: Vec<Pieces> = run.iter().map(|s| pieces(s)).collect();
    if each.len() == 1 {
        need.all.append(&mut each[0]);
    } else if let Some((first, rest)) = each.split_first()
        && each.iter().all(|p| !p.is_empty())
    {
        let common = first.iter().filter(|p| rest.iter().all(|r| r.contains(*p)));
        need.all.extend(common.cloned());
        need.any.push(each);
    }
}

fn cross(a: &[String], b: &[String]) -> Option<Vec<String>> {
    if a.len() * b.len() > MOST_SET {
        return None;
    }
    let mut out = BTreeSet::new();
    for x in a {
        for y in b {
            if x.len() + y.len() > MOST_LONG {
                return None;
            }
            out.insert(format!("{x}{y}"));
        }
    }
    Some(out.into_iter().collect())
}

/// Every text `hir` can match, folded, when they're few.
fn exact(hir: &Hir) -> Option<Vec<String>> {
    let nothing = || vec![String::new()];
    match hir.kind() {
        // An assertion (^, $, \b) takes no characters.
        HirKind::Empty | HirKind::Look(_) => Some(nothing()),
        HirKind::Literal(l) => Some(vec![folded(std::str::from_utf8(&l.0).ok()?)]),
        HirKind::Class(class) => members(class),
        HirKind::Capture(c) => exact(&c.sub),
        HirKind::Concat(parts) => parts
            .iter()
            .try_fold(nothing(), |all, part| cross(&all, &exact(part)?)),
        HirKind::Alternation(branches) => {
            let mut out = BTreeSet::new();
            for branch in branches {
                out.extend(exact(branch)?);
                if out.len() > MOST_SET {
                    return None;
                }
            }
            Some(out.into_iter().collect())
        }
        HirKind::Repetition(r) => match (r.min, r.max) {
            (_, Some(0)) => Some(nothing()),
            (0, Some(1)) => {
                let mut out: BTreeSet<String> = exact(&r.sub)?.into_iter().collect();
                out.insert(String::new());
                (out.len() <= MOST_SET).then(|| out.into_iter().collect())
            }
            (min, Some(max)) if min == max && min <= 8 => {
                let set = exact(&r.sub)?;
                (0..min).try_fold(nothing(), |all, _| cross(&all, &set))
            }
            _ => None,
        },
    }
}

/// The characters of a class, folded, when they're few: `[Kk]` and the Kelvin sign, as case is
/// ignored, are the one folded `k`.
fn members(class: &Class) -> Option<Vec<String>> {
    let ranges: Vec<(u32, u32)> = match class {
        Class::Unicode(c) => c
            .iter()
            .map(|r| (r.start() as u32, r.end() as u32))
            .collect(),
        // Bytes past ASCII aren't characters.
        Class::Bytes(c) if c.is_ascii() => c
            .iter()
            .map(|r| (u32::from(r.start()), u32::from(r.end())))
            .collect(),
        Class::Bytes(_) => return None,
    };
    if ranges.iter().map(|(a, b)| b - a + 1).sum::<u32>() > MOST_CLASS {
        return None;
    }
    let set: BTreeSet<char> = ranges
        .iter()
        .flat_map(|&(a, b)| a..=b)
        .filter_map(char::from_u32)
        .map(fold)
        .collect();
    // An empty class matches nothing, so anything may be said of it; say nothing.
    (!set.is_empty() && set.len() <= MOST_SET).then(|| set.into_iter().map(String::from).collect())
}

#[cfg(test)]
mod tests;
