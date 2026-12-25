//! A PDF's pages put in another order, turned, left out, taken into a file of their own, or joined
//! with those of other PDFs. All of them write one new PDF of the pages picked (`arrange`), so what
//! was on a page left out is no longer in the file.
//!
//! What points at pages is kept right: a link, name or heading to a page left out goes (a heading
//! moves to the next page of its part that's still there), and so do its form fields and tags for
//! screen readers. PDFs joined lose those tags, as each file numbers its own.

use super::file::{DAMAGED, Dict, Obj, Objects, PdfFile, Ref, Res, catalog, encrypted};
use super::outline::{self, Item, Places, Saved, Temp, Was, name_tree};
use super::write::{Files, Job, Watch, write};
use crate::{Device, device};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{BufReader, Read, Seek};
use std::path::Path;
use std::sync::Arc;

/// A page of the PDF being made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pick {
    /// The PDF it's from, among those being joined; 0 for just one.
    pub file: usize,
    /// From 0.
    pub page: usize,
    /// Quarter turns to the right, added to the page's own.
    pub turn: u8,
}

/// Puts the pages at `picked`, together and in order, before what's now at `to`. Where they are
/// after; None when they're there already.
pub fn put(pages: &mut Vec<Pick>, picked: &BTreeSet<usize>, to: usize) -> Option<BTreeSet<usize>> {
    let was = pages.clone();
    let to = to.min(pages.len());
    let first = to - picked.range(..to).count();
    let (mut moved, mut rest) = (vec![], vec![]);
    for (i, p) in pages.drain(..).enumerate() {
        match picked.contains(&i) {
            true => moved.push(p),
            false => rest.push(p),
        }
    }
    let now = first..first + moved.len();
    rest.splice(first..first, moved);
    *pages = rest;
    (*pages != was).then(|| now.collect())
}

#[derive(Clone, Copy, PartialEq)]
enum Kind<'a> {
    /// The same PDF, changed.
    Save,
    /// Some of its pages as a PDF of their own.
    Extract,
    /// Several PDFs, by name.
    Merge(&'a [String]),
}

struct Leaf {
    at: Ref,
    /// With what it took from the lists it's in.
    dict: Dict,
}

struct Part {
    catalog: Dict,
    leaves: Vec<Leaf>,
    places: Places,
    /// The new number (from 1) of each page kept, by its old one.
    kept: HashMap<usize, usize>,
    /// Whether the names it gives places stay: only the first PDF's do, as two may use one name.
    names: bool,
}

/// What a page takes from the list it's in when it doesn't say.
const INHERITED: [&str; 4] = ["Resources", "MediaBox", "CropBox", "Rotate"];

/// The new PDF's objects and how to write them, and its headings.
type Arranged<R> = (Files<R>, Job, Vec<Item>);

/// The PDF of the pages `picks` names, in that order, from `files`.
fn arrange<R: Read + Seek>(files: Vec<PdfFile<R>>, picks: &[Pick], kind: Kind) -> Res<Arranged<R>> {
    let mut f = Files::default();
    let mut parts = vec![];
    let (mut version, mut trailer, mut root) = (0, Dict::default(), (0, 0));
    for (i, file) in files.into_iter().enumerate() {
        let named = |e: String| match kind {
            Kind::Merge(names) => format!("{}: {e}", names[i]),
            _ => e,
        };
        let (from, v) = f.add_file(file)?;
        let (at, catalog) = open_part(&mut f, &from).map_err(named)?;
        let (leaves, lists) = leaves(&mut f, &catalog).map_err(named)?;
        f.gone.extend(lists);
        let at_pages: Vec<Ref> = leaves.iter().map(|l| l.at).collect();
        parts.push(Part {
            places: Places::new(&catalog, &at_pages),
            catalog,
            leaves,
            kept: HashMap::new(),
            names: i == 0,
        });
        version = version.max(v);
        if i == 0 {
            (trailer, root) = (from, at);
        }
    }
    if picks.is_empty() {
        return Err("A PDF needs at least one page.".into());
    }
    for (k, p) in picks.iter().enumerate() {
        let part = parts.get_mut(p.file).ok_or(DAMAGED)?;
        if p.page >= part.leaves.len() || part.kept.insert(p.page + 1, k + 1).is_some() {
            return Err("This PDF's pages aren't those shown. Open it again.".into());
        }
    }
    let joined = parts.len() > 1;
    let whole = !joined && picks.len() == parts[0].leaves.len();

    // Pages left out, and the notes, links and fields only they have.
    let mut on_kept = HashSet::new();
    let mut on_gone = HashSet::new();
    for part in &parts {
        for (i, l) in part.leaves.iter().enumerate() {
            let kept = part.kept.contains_key(&(i + 1));
            for a in f.array(&l.dict, "Annots")? {
                if let Obj::Ref(r) = a {
                    if kept { &mut on_kept } else { &mut on_gone }.insert(r);
                }
            }
        }
    }
    for part in &parts {
        for (i, l) in part.leaves.iter().enumerate() {
            if !part.kept.contains_key(&(i + 1)) {
                f.gone.insert(l.at);
            }
        }
    }
    f.gone.extend(on_gone.difference(&on_kept));

    let mut cat = parts[0].catalog.clone();
    let list = f.new_ref();
    for p in picks {
        let part = &mut parts[p.file];
        let (at, mut d) = (part.leaves[p.page].at, part.leaves[p.page].dict.clone());
        d.set("Parent", Obj::Ref(list));
        if p.turn % 4 != 0 {
            let was = match f.value(&d, "Rotate")? {
                Obj::Int(n) => n,
                _ => 0,
            };
            d.set(
                "Rotate",
                Obj::Int((was % 360 + 90 * (p.turn % 4) as i64).rem_euclid(360)),
            );
        }
        if !whole {
            // Its part of an article that may go on where a page was left out.
            d.remove("B");
        }
        if joined {
            d.remove("StructParents");
        }
        relink_notes(&mut f, part, &mut d)?;
        f.changed.insert(at, Obj::Dict(d));
    }
    let kids = (picks.iter())
        .map(|p| Obj::Ref(parts[p.file].leaves[p.page].at))
        .collect();
    let mut d = Dict::default();
    d.set("Type", Obj::name("Pages"));
    d.set("Count", Obj::Int(picks.len() as i64));
    d.set("Kids", Obj::Arr(kids));
    f.changed.insert(list, Obj::Dict(d));

    // Read before the catalog says otherwise.
    let headings = headings(&mut f, &mut parts, kind)?;
    let labels = match joined {
        true => None,
        false => labels(&mut f, &cat, picks)?,
    };
    cat.set("Pages", Obj::Ref(list));
    cat.put("PageLabels", labels);
    let open = match f.value(&cat, "OpenAction")? {
        Obj::Arr(a) => Some(("Dest", Obj::Arr(a))),
        Obj::Dict(d) => Some(("A", Obj::Dict(d))),
        _ => None,
    };
    if let Some((key, to)) = open {
        let mut d = Dict::default();
        d.set(key, to);
        match relinked(&mut f, &mut parts[0], &d)? {
            Link::Same => {}
            Link::Now(d) => cat.put("OpenAction", d.get(key).cloned()),
            Link::Gone => cat.remove("OpenAction"),
        }
    }
    places(&mut f, &mut parts, &mut cat, kind)?;
    form(&mut f, &parts, &mut cat)?;
    if joined {
        layers(&mut f, &parts, &mut cat)?;
        // What they say of the first PDF alone.
        for k in ["Metadata", "PieceInfo", "StructTreeRoot", "MarkInfo"] {
            cat.remove(k);
        }
    } else if !whole {
        tags(&mut f, &mut cat)?;
    }
    if !whole {
        cat.remove("Threads");
        cat.remove("Collection");
    }
    if kind == Kind::Extract {
        cat.remove("AF");
    }

    f.changed.insert(root, Obj::Dict(cat.clone()));
    let pages = outline::pages(&mut f, &cat)?;
    let changed = outline::tree(&mut f, root, &mut cat, &pages, &headings)?;
    f.changed.extend(changed);

    let mut own = Dict::default();
    own.set("Root", Obj::Ref(root));
    if !joined {
        own.put("Info", trailer.get("Info").cloned());
    }
    if kind == Kind::Save {
        own.put("ID", trailer.get("ID").cloned());
    }
    let job = Job {
        trailer: own,
        version,
        tight: false,
    };
    Ok((f, job, headings))
}

/// The catalog of a PDF whose pages can be changed.
fn open_part(f: &mut impl Objects, trailer: &Dict) -> Res<(Ref, Dict)> {
    if encrypted(trailer) {
        return Err(
            "This PDF is encrypted, so Ferry can't change its pages. Remove its password \
             first, from its right-click menu."
                .into(),
        );
    }
    let (root, catalog) = catalog(f, trailer)?;
    if outline::signed(f, &catalog)? {
        return Err(
            "This PDF is digitally signed, and any change would break the signature. Change a \
             copy without one instead."
                .into(),
        );
    }
    let form = f.dict(&catalog, "AcroForm")?;
    if f.value(&form, "XFA")? != Obj::Null {
        return Err(
            "This PDF is an XFA form, whose pages other programs lay out themselves, so Ferry \
             can't change them."
                .into(),
        );
    }
    Ok((root, catalog))
}

/// The pages in order, and the lists they're in.
fn leaves<R: Read + Seek>(f: &mut Files<R>, catalog: &Dict) -> Res<(Vec<Leaf>, Vec<Ref>)> {
    let (mut out, mut lists) = (vec![], vec![]);
    let mut seen = HashSet::new();
    let first = catalog.get("Pages").cloned().unwrap_or(Obj::Null);
    let mut todo = vec![(first, Dict::default())];
    while let Some((o, mut from)) = todo.pop() {
        let Obj::Ref(mut at) = o else {
            return Err(DAMAGED.into());
        };
        let Obj::Dict(mut d) = f.object(at)? else {
            return Err(DAMAGED.into());
        };
        let again = !seen.insert(at);
        if let Obj::Arr(kids) = f.value(&d, "Kids")? {
            // The same pages twice in it would go round for ever.
            if again {
                return Err(DAMAGED.into());
            }
            for k in INHERITED {
                if f.value(&d, k)? != Obj::Null {
                    from.put(k, d.get(k).cloned());
                }
            }
            lists.push(at);
            todo.extend(kids.into_iter().rev().map(|k| (k, from.clone())));
            continue;
        }
        for k in INHERITED {
            if f.value(&d, k)? == Obj::Null {
                d.put(k, from.get(k).cloned());
            }
        }
        // A page there twice becomes two, to be moved and turned each on its own.
        if again {
            at = f.new_ref();
        }
        out.push(Leaf { at, dict: d });
    }
    Ok((out, lists))
}

enum Link {
    Same,
    Now(Dict),
    /// It goes to a page left out.
    Gone,
}

/// `d` (a link, a heading) with where it goes still right.
fn relinked(f: &mut impl Objects, part: &mut Part, d: &Dict) -> Res<Link> {
    let mut go = |f: &mut _, to: &Obj| -> Res<Option<Option<Obj>>> {
        let Some((page, at)) = part.places.find(f, to)? else {
            return Ok(Some(None));
        };
        if !part.kept.contains_key(&page) {
            return Ok(None);
        }
        // A place that names its page itself stays right; one that counts to it doesn't.
        Ok(Some(match Objects::resolve(f, to)? {
            Obj::Arr(a) if matches!(a.first(), Some(Obj::Ref(_))) => None,
            Obj::Name(_) | Obj::Str(_) if part.names => None,
            _ => Some(at),
        }))
    };
    if f.value(d, "Dest")? != Obj::Null {
        let to = d.get("Dest").cloned().unwrap_or(Obj::Null);
        return Ok(match go(f, &to)? {
            None => Link::Gone,
            Some(None) => Link::Same,
            Some(Some(at)) => {
                let mut d = d.clone();
                d.set("Dest", at);
                Link::Now(d)
            }
        });
    }
    let mut a = f.dict(d, "A")?;
    if !f.value(&a, "S")?.is_name("GoTo") {
        return Ok(Link::Same);
    }
    let to = a.get("D").cloned().unwrap_or(Obj::Null);
    Ok(match go(f, &to)? {
        None => Link::Gone,
        Some(None) => Link::Same,
        Some(Some(at)) => {
            a.set("D", at);
            let mut d = d.clone();
            d.set("A", Obj::Dict(a));
            Link::Now(d)
        }
    })
}

/// Keeps the links on `page` right, and takes off those to pages left out.
fn relink_notes<R: Read + Seek>(f: &mut Files<R>, part: &mut Part, page: &mut Dict) -> Res<()> {
    let notes = f.array(page, "Annots")?;
    let (mut now, mut changed) = (vec![], false);
    for a in notes {
        let Obj::Dict(d) = f.resolve(&a)? else {
            now.push(a);
            continue;
        };
        let d = match relinked(f, part, &d)? {
            Link::Same => {
                now.push(a);
                continue;
            }
            Link::Now(d) => d,
            Link::Gone if f.value(&d, "Subtype")?.is_name("Link") => {
                if let Obj::Ref(r) = a {
                    f.gone.insert(r);
                }
                changed = true;
                continue;
            }
            // A button, say: it stays, and does nothing.
            Link::Gone => {
                let mut d = d;
                d.remove("Dest");
                d.remove("A");
                d
            }
        };
        match a {
            Obj::Ref(r) => {
                f.changed.insert(r, Obj::Dict(d));
                now.push(a);
            }
            _ => {
                now.push(Obj::Dict(d));
                changed = true;
            }
        }
    }
    if changed {
        page.put("Annots", (!now.is_empty()).then_some(Obj::Arr(now)));
    }
    Ok(())
}

/// The new PDF's headings. One whose page was left out goes to the first page kept of its part of
/// the PDF, else to where the first heading under it goes; with neither, it goes too. Those of PDFs
/// joined are under a heading for each.
fn headings<R: Read + Seek>(f: &mut Files<R>, parts: &mut [Part], kind: Kind) -> Res<Vec<Item>> {
    let mut out: Vec<Item> = vec![];
    for (i, part) in parts.iter_mut().enumerate() {
        let catalog = part.catalog.clone();
        let old = outline::headings(f, &catalog, &mut part.places)?;
        let mut under = 0;
        if let Kind::Merge(names) = kind
            && let Some(&first) = part.kept.values().min()
        {
            out.push(Item {
                title: stem(&names[i]).to_string(),
                level: 1,
                page: Some(first),
                link: None,
                was: None,
            });
            under = 1;
        }
        // The page each goes to now, found from the last: one may need those under it.
        let mut to: Vec<Option<usize>> = vec![None; old.len()];
        for k in (0..old.len()).rev() {
            let Some(p) = old[k].page else { continue };
            to[k] = part.kept.get(&p).copied().or_else(|| {
                let end = outline::end(&old, k);
                let until = (old[end..].iter().find_map(|h| h.page)).unwrap_or(part.leaves.len());
                (p..until.max(p + 1))
                    .find_map(|p| part.kept.get(&p).copied())
                    .or_else(|| to[k + 1..end].iter().find_map(|t| *t))
            });
        }
        for (mut h, to) in old.into_iter().zip(to) {
            if h.page.is_some() && to.is_none() {
                continue;
            }
            if let Some(w) = h.was.take() {
                let (mut dict, mut page) = (w.dict.clone(), to);
                match relinked(f, part, &dict)? {
                    Link::Same => {}
                    Link::Now(d) => {
                        f.changed.insert(w.at, Obj::Dict(d.clone()));
                        dict = d;
                    }
                    // `tree` writes where it goes then.
                    Link::Gone => page = None,
                }
                h.was = Some(Arc::new(Was {
                    at: w.at,
                    dict,
                    title: w.title.clone(),
                    page,
                }));
            }
            h.page = to;
            // No deeper than right under the one before it, which may have been under one gone.
            let most = out.last().map_or(1, |h| h.level + 1);
            h.level = (h.level + under).min(most).min(super::LEVELS_MAX);
            out.push(h);
        }
    }
    if out.len() > super::HEADINGS_MAX {
        return Err("These PDFs' contents lists are too big to join.".into());
    }
    Ok(out)
}

/// The numbers the PDF gives its pages ("iv", "A-2"), each staying with its page.
fn labels(f: &mut impl Objects, cat: &Dict, picks: &[Pick]) -> Res<Option<Obj>> {
    let mut from: Vec<(i64, Dict)> = vec![];
    let mut todo: Vec<Obj> = cat.get("PageLabels").cloned().into_iter().collect();
    let mut seen = HashSet::new();
    while let Some(o) = todo.pop() {
        if let Obj::Ref(r) = o
            && !seen.insert(r)
        {
            continue;
        }
        let Obj::Dict(node) = f.resolve(&o)? else {
            continue;
        };
        todo.extend(f.array(&node, "Kids")?);
        for p in f.array(&node, "Nums")?.as_chunks::<2>().0 {
            if let (Obj::Int(n), Obj::Dict(d)) = (f.resolve(&p[0])?, f.resolve(&p[1])?) {
                from.push((n, d));
            }
        }
    }
    if from.is_empty() {
        return Ok(None);
    }
    from.sort_by_key(|(n, _)| *n);
    let mut nums = vec![];
    let mut last: Option<(Dict, i64)> = None;
    for (k, p) in picks.iter().enumerate() {
        let page = p.page as i64;
        let (mut style, number) = match from.partition_point(|(n, _)| *n <= page) {
            0 => {
                let mut d = Dict::default();
                d.set("S", Obj::name("D"));
                (d, page + 1)
            }
            i => {
                let (start, d) = &from[i - 1];
                let first = match f.value(d, "St")? {
                    Obj::Int(n) => n,
                    _ => 1,
                };
                (d.clone(), first.saturating_add(page - start))
            }
        };
        style.remove("St");
        let now = (style, number);
        if last
            .as_ref()
            .is_none_or(|(s, n)| (s, n.saturating_add(1)) != (&now.0, number))
        {
            let mut d = now.0.clone();
            if number != 1 {
                d.set("St", Obj::Int(number));
            }
            nums.extend([Obj::Int(k as i64), Obj::Dict(d)]);
        }
        last = Some(now);
    }
    let mut d = Dict::default();
    d.set("Nums", Obj::Arr(nums));
    Ok(Some(Obj::Dict(d)))
}

/// A name tree of one list.
fn named(mut pairs: Vec<(Vec<u8>, Obj)>) -> Obj {
    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    pairs.dedup_by(|b, a| a.0 == b.0);
    let list = pairs.into_iter().flat_map(|(k, v)| [Obj::Str(k), v]);
    let mut d = Dict::default();
    d.set("Names", Obj::Arr(list.collect()));
    Obj::Dict(d)
}

/// The places the first PDF gives names to, those on pages left out gone, and the files attached to
/// each.
fn places<R: Read + Seek>(
    f: &mut Files<R>,
    parts: &mut [Part],
    cat: &mut Dict,
    kind: Kind,
) -> Res<()> {
    let first = &mut parts[0];
    // Those left, and whether any changed.
    let mut left = |f: &mut Files<R>, pairs: Vec<(Vec<u8>, Obj)>| -> Res<_> {
        let (mut out, mut changed) = (vec![], false);
        for (k, v) in pairs {
            let mut d = Dict::default();
            d.set("Dest", v.clone());
            match relinked(f, first, &d)? {
                Link::Same => out.push((k, v)),
                Link::Now(d) => {
                    out.push((k, d.get("Dest").cloned().unwrap_or(v)));
                    changed = true;
                }
                Link::Gone => changed = true,
            }
        }
        Ok((out, changed))
    };
    let mut names = f.dict(cat, "Names")?;
    let was = names.clone();
    let old = f.dict(cat, "Dests")?.0;
    if let (now, true) = left(f, old)? {
        cat.set("Dests", Obj::Dict(Dict(now)));
    }
    let pairs = name_tree(f, names.get("Dests"))?;
    if let (now, true) = left(f, pairs)? {
        let now = f.add(named(now));
        names.set("Dests", Obj::Ref(now));
    }
    match kind {
        Kind::Save => {}
        // The whole PDF's, not these pages'.
        Kind::Extract => names.remove("EmbeddedFiles"),
        Kind::Merge(_) => {
            let mut all: Vec<(Vec<u8>, Obj)> = vec![];
            let mut taken = HashSet::new();
            for p in parts.iter() {
                let of = f.dict(&p.catalog, "Names")?;
                for (k, v) in name_tree(f, of.get("EmbeddedFiles"))? {
                    let k = untaken(&mut taken, k);
                    all.push((k, v));
                }
            }
            if !all.is_empty() {
                let all = f.add(named(all));
                names.set("EmbeddedFiles", Obj::Ref(all));
            }
        }
    }
    if names != was {
        cat.put("Names", (!names.0.is_empty()).then_some(Obj::Dict(names)));
    }
    Ok(())
}

/// `name`, or with a number after it when it's taken.
fn untaken(taken: &mut HashSet<Vec<u8>>, name: Vec<u8>) -> Vec<u8> {
    // Two bytes a letter, when it says so.
    let wide = name.starts_with(&[0xFE, 0xFF]);
    let mut now = name.clone();
    let mut n = 2;
    while !taken.insert(now.clone()) {
        now = name.clone();
        for b in format!("_{n}").bytes() {
            if wide {
                now.push(0);
            }
            now.push(b);
        }
        n += 1;
    }
    now
}

/// The form of the pages kept: the fields on others gone, and those of PDFs joined in one.
fn form<R: Read + Seek>(f: &mut Files<R>, parts: &[Part], cat: &mut Dict) -> Res<()> {
    let mut form: Option<Dict> = None;
    let mut fields = vec![];
    let mut order = vec![];
    let mut taken = HashSet::new();
    for p in parts {
        let Obj::Dict(own) = f.value(&p.catalog, "AcroForm")? else {
            continue;
        };
        let mut seen = HashSet::new();
        for o in f.array(&own, "Fields")? {
            if !keep_field(f, &o, &mut seen, 0)? {
                continue;
            }
            let (Obj::Ref(at), Obj::Dict(was)) = (&o, f.resolve(&o)?) else {
                fields.push(o);
                continue;
            };
            let mut d = was.clone();
            if let Obj::Str(name) = f.value(&d, "T")? {
                // Two fields of one name would be filled in together.
                let new = match parts.len() {
                    1 => name.clone(),
                    _ => untaken(&mut taken, name.clone()),
                };
                if new != name {
                    d.set("T", Obj::Str(new));
                }
            }
            // How its form writes its fields, when the one it joins writes them another way.
            if let Some(first) = &form {
                for k in ["DA", "Q"] {
                    if d.get(k).is_none() && own.get(k) != first.get(k) {
                        d.put(k, own.get(k).cloned());
                    }
                }
            }
            if d != was {
                f.changed.insert(*at, Obj::Dict(d));
            }
            fields.push(o);
        }
        order.extend(f.array(&own, "CO")?);
        let Some(first) = &mut form else {
            form = Some(own);
            continue;
        };
        if f.value(&own, "NeedAppearances")? == Obj::Bool(true) {
            first.set("NeedAppearances", Obj::Bool(true));
        }
        // The fonts and the like its fields name.
        let mut all = f.dict(first, "DR")?;
        for (kind, _) in f.dict(&own, "DR")?.0 {
            let kind = String::from_utf8_lossy(&kind).into_owned();
            let more = f.dict(&own, "DR")?;
            let mut have = match f.value(&all, &kind)? {
                Obj::Null => Dict::default(),
                Obj::Dict(d) => d,
                _ => continue,
            };
            for (k, v) in f.dict(&more, &kind)?.0 {
                if !have.0.iter().any(|(had, _)| *had == k) {
                    have.0.push((k, v));
                }
            }
            if !have.0.is_empty() {
                all.set(&kind, Obj::Dict(have));
            }
        }
        if !all.0.is_empty() {
            first.set("DR", Obj::Dict(all));
        }
    }
    let Some(mut form) = form else {
        return Ok(());
    };
    order.retain(|o| !matches!(o, Obj::Ref(r) if f.gone.contains(r)));
    form.put("CO", (!order.is_empty()).then_some(Obj::Arr(order)));
    let some = !fields.is_empty();
    form.set("Fields", Obj::Arr(fields));
    cat.put("AcroForm", some.then_some(Obj::Dict(form)));
    Ok(())
}

/// Whether a field is still on some page. One that isn't goes, and so does what it left out of one
/// that is.
fn keep_field<R: Read + Seek>(
    f: &mut Files<R>,
    o: &Obj,
    seen: &mut HashSet<Ref>,
    depth: usize,
) -> Res<bool> {
    let &Obj::Ref(at) = o else {
        return Ok(true);
    };
    if f.gone.contains(&at) {
        return Ok(false);
    }
    if depth > super::LEVELS_MAX || !seen.insert(at) {
        return Err(DAMAGED.into());
    }
    let Obj::Dict(mut d) = f.object(at)? else {
        return Ok(false);
    };
    let kids = f.array(&d, "Kids")?;
    let mut left = vec![];
    for k in &kids {
        if keep_field(f, k, seen, depth + 1)? {
            left.push(k.clone());
        }
    }
    if left.len() == kids.len() {
        return Ok(true);
    }
    if left.is_empty() {
        f.gone.insert(at);
        return Ok(false);
    }
    d.set("Kids", Obj::Arr(left));
    f.changed.insert(at, Obj::Dict(d));
    Ok(true)
}

/// The layers of the PDFs joined, those hidden still hidden.
fn layers<R: Read + Seek>(f: &mut Files<R>, parts: &[Part], cat: &mut Dict) -> Res<()> {
    let mut have = vec![];
    for p in parts {
        if let Obj::Dict(d) = f.value(&p.catalog, "OCProperties")? {
            have.push(d);
        }
    }
    if have.is_empty() || (have.len() == 1 && cat.get("OCProperties").is_some()) {
        return Ok(());
    }
    let mut all = vec![];
    let mut now = f.dict(&have[0], "D")?;
    let mut lists: [(&str, Vec<Obj>); 5] =
        ["OFF", "Order", "RBGroups", "Locked", "AS"].map(|k| (k, vec![]));
    for p in &have {
        let groups = f.array(p, "OCGs")?;
        let how = f.dict(p, "D")?;
        for (k, list) in &mut lists {
            if *k == "OFF" && f.value(&how, "BaseState")?.is_name("OFF") {
                let on = f.array(&how, "ON")?;
                list.extend(groups.iter().filter(|g| !on.contains(g)).cloned());
            } else {
                list.extend(f.array(&how, k)?);
            }
        }
        all.extend(groups);
    }
    now.remove("BaseState");
    now.remove("ON");
    for (k, list) in lists {
        now.put(k, (!list.is_empty()).then_some(Obj::Arr(list)));
    }
    let mut d = Dict::default();
    d.set("OCGs", Obj::Arr(all));
    d.set("D", Obj::Dict(now));
    cat.set("OCProperties", Obj::Dict(d));
    Ok(())
}

/// How deep the tags may go in each other: they're gone over by a function calling itself.
const TAGS_DEEP: usize = 100;

/// Takes out the tags (what a screen reader goes by) of what was on pages left out, which can say
/// what was written there. Ones too deep to go over are all taken out.
fn tags<R: Read + Seek>(f: &mut Files<R>, cat: &mut Dict) -> Res<()> {
    let Some(top) = cat.get("StructTreeRoot").cloned() else {
        return Ok(());
    };
    let mut deep = false;
    let left = tag(f, &top, 0, &mut deep)?;
    if deep || left.is_none() {
        cat.remove("StructTreeRoot");
        cat.remove("MarkInfo");
    } else {
        cat.put("StructTreeRoot", left);
    }
    Ok(())
}

/// The tag `o` with what's left in it; None when nothing is.
fn tag<R: Read + Seek>(
    f: &mut Files<R>,
    o: &Obj,
    depth: usize,
    deep: &mut bool,
) -> Res<Option<Obj>> {
    *deep |= depth > TAGS_DEEP;
    if *deep {
        return Ok(None);
    }
    let Obj::Dict(mut d) = f.resolve(o)? else {
        return Ok(None);
    };
    let gone = |f: &Files<R>, o: Option<&Obj>| matches!(o, Some(Obj::Ref(r)) if f.gone.contains(r));
    let here = gone(f, d.get("Pg"));
    let kids = match f.value(&d, "K")? {
        Obj::Null => vec![],
        Obj::Arr(a) => a,
        _ => d.get("K").cloned().into_iter().collect(),
    };
    let mut left = vec![];
    for k in &kids {
        let kept = match f.resolve(k)? {
            Obj::Int(_) => (!here).then(|| k.clone()),
            Obj::Dict(kid) => {
                let kind = f.value(&kid, "Type")?;
                let there = kid.get("Pg").map_or(here, |_| gone(f, kid.get("Pg")));
                if kind.is_name("MCR") {
                    (!there).then(|| k.clone())
                } else if kind.is_name("OBJR") {
                    (!there && !gone(f, kid.get("Obj"))).then(|| k.clone())
                } else {
                    tag(f, k, depth + 1, deep)?
                }
            }
            _ => None,
        };
        left.extend(kept);
    }
    if left.is_empty() && (here || !kids.is_empty()) {
        if let Obj::Ref(r) = o {
            f.gone.insert(*r);
        }
        return Ok(None);
    }
    if left == kids {
        return Ok(Some(o.clone()));
    }
    d.set("K", Obj::Arr(left));
    Ok(Some(match o {
        Obj::Ref(r) => {
            f.changed.insert(*r, Obj::Dict(d));
            o.clone()
        }
        _ => Obj::Dict(d),
    }))
}

/// "a" of "a.pdf".
pub fn stem(name: &str) -> &str {
    match name.char_indices().rev().nth(3) {
        Some((i, _)) if i > 0 && name[i..].eq_ignore_ascii_case(".pdf") => &name[..i],
        _ => name,
    }
}

/// Copies the PDF at `path` to `to`, telling how far it is from `part.0` to `part.1`. Its version.
pub(super) fn fetch(
    dev: &Device,
    path: &str,
    to: &Temp,
    size: u64,
    watch: Watch,
    part: (f64, f64),
) -> Res<String> {
    let mut read = 0;
    let mut far = |n: u64| {
        read += n;
        let f = (read as f64 / size.max(1) as f64).min(1.0);
        (watch.far)(part.0 + (part.1 - part.0) * f);
    };
    dev.read_to(path, &to.0, &mut far, watch.stop)
        .map_err(|e| e.to_string())
}

fn opened(p: &Path) -> Res<BufReader<std::fs::File>> {
    std::fs::File::open(p)
        .map(BufReader::new)
        .map_err(|e| format!("Couldn't read the PDF: {e}"))
}

/// A heading as PDFium reads it: its title, level and page.
type Shown = (String, usize, Option<usize>);

/// Each page's size and the headings of the PDF at `p`, as PDFium reads them.
pub(super) fn shown(p: &Path) -> Res<(Vec<[f32; 2]>, Vec<Shown>)> {
    let doc = super::pdfium::open_input(super::pdfium::Input::Reader(Box::new(opened(p)?)))?;
    Ok((super::pdfium::sizes(&doc), super::bookmarks(&doc)))
}

/// The PDF of `picks` from those at `from`, made in the temporary folder and read back.
fn made(from: &[Temp], picks: &[Pick], kind: Kind, watch: Watch) -> Res<Temp> {
    let files = (from.iter().enumerate())
        .map(|(i, t)| {
            PdfFile::open(opened(&t.0)?).map_err(|e| match kind {
                Kind::Merge(names) => format!("{}: {e}", names[i]),
                _ => e,
            })
        })
        .collect::<Res<Vec<_>>>()?;
    let (mut files, job, headings) = arrange(files, picks, kind)?;
    let to = Temp::new("pdf-pages");
    let failed = |e: std::io::Error| format!("Couldn't make the new PDF: {e}");
    let out = std::io::BufWriter::new(std::fs::File::create(&to.0).map_err(failed)?);
    write(&mut files, job, out, watch)?;
    drop(files);

    const WRONG: &str =
        "The new PDF didn't read back right, so it wasn't saved. Your PDF is as it was.";
    let again = outline::read(opened(&to.0)?)?;
    let said = |h: &Item| (h.title.clone(), h.level, h.page);
    if !again.iter().map(said).eq(headings.iter().map(said)) {
        return Err(WRONG.into());
    }
    if super::pdfium::pdfium().is_none() {
        return Ok(to);
    }
    let was = (from.iter())
        .map(|t| Ok(shown(&t.0)?.0))
        .collect::<Res<Vec<_>>>()?;
    let (sizes, bookmarks) = shown(&to.0)?;
    let right = sizes.len() == picks.len()
        && bookmarks.len() == headings.len()
        && picks.iter().zip(&sizes).all(|(p, now)| {
            let Some([w, h]) = was[p.file].get(p.page).copied() else {
                return false;
            };
            let [w, h] = if p.turn % 2 == 1 { [h, w] } else { [w, h] };
            (w - now[0]).abs() < 0.1 && (h - now[1]).abs() < 0.1
        });
    right.then_some(to).ok_or(WRONG.into())
}

/// The version of the PDF at `path`, for `save`; an error when its pages can't be changed.
pub fn open(dev: &Device, path: &str) -> Res<String> {
    let gone = || "This PDF isn't there any more.".to_string();
    let version = (dev.version(path).map_err(|e| e.to_string())?).ok_or_else(gone)?;
    let super::pdfium::Input::Reader(r) = super::pdfium::reader_of(dev, path)? else {
        return Err(gone());
    };
    let mut file = PdfFile::open(BufReader::new(r))?;
    let trailer = file.trailer.clone();
    open_part(&mut file, &trailer)?;
    Ok(version)
}

/// Makes the PDF at `path`, still the `version` its pages were read from, one of `picks`. The
/// device keeps a backup of the old one.
pub fn save(dev: &Device, path: &str, picks: &[Pick], version: &str, watch: Watch) -> Res<Saved> {
    let from = [Temp::new("pdf-from")];
    let size = dev.stat(path).ok().flatten().map_or(0, |e| e.size);
    if fetch(dev, path, &from[0], size, watch, (0.0, 0.3))? != version {
        return Err(
            "The PDF was changed elsewhere since you started changing its pages, so nothing was \
             saved. Discard your changes and make them again."
                .into(),
        );
    }
    let far = |f: f64| (watch.far)(0.3 + 0.7 * f);
    let made = made(&from, picks, Kind::Save, Watch { far: &far, ..watch })?;
    let r = dev
        .write_from(path, &made.0, Some(version), false)
        .map_err(|e| e.to_string())?;
    Ok(Saved {
        version: r.version,
        entry: dev.stat(path).ok().flatten(),
    })
}

/// Saves `picks` of the PDF at `path` as a PDF of their own beside it. Its path.
pub fn extract(dev: &Device, path: &str, picks: &[Pick], watch: Watch) -> Res<String> {
    let from = [Temp::new("pdf-from")];
    let size = dev.stat(path).ok().flatten().map_or(0, |e| e.size);
    fetch(dev, path, &from[0], size, watch, (0.0, 0.3))?;
    let far = |f: f64| (watch.far)(0.3 + 0.7 * f);
    let made = made(&from, picks, Kind::Extract, Watch { far: &far, ..watch })?;
    let name = format!(
        "{} ({}).pdf",
        stem(device::basename(path)),
        numbered(picks.iter().map(|p| p.page + 1))
    );
    crate::files::put_beside(dev, path, &name, &made.0)
}

/// "page 3", "pages 1, 3-5", or how many when that's long.
fn numbered(pages: impl Iterator<Item = usize>) -> String {
    let mut runs: Vec<(usize, usize)> = vec![];
    let mut n = 0;
    for p in pages {
        n += 1;
        match runs.last_mut() {
            Some((_, end)) if *end + 1 == p => *end = p,
            _ => runs.push((p, p)),
        }
    }
    let said: Vec<String> = (runs.iter())
        .map(|(a, b)| match a == b {
            true => a.to_string(),
            false => format!("{a}-{b}"),
        })
        .collect();
    let said = said.join(", ");
    match n {
        1 => format!("page {said}"),
        _ if said.len() > 40 => format!("{n} pages"),
        _ => format!("pages {said}"),
    }
}

/// The PDF `r` with its pages the other way round, written to `w`: what `save` does without a device,
/// for the fuzzing in `fuzz/`.
#[doc(hidden)]
pub fn reversed<R: Read + Seek, W: std::io::Write>(r: R, w: W, watch: Watch) -> Res<()> {
    let mut f = PdfFile::open(r)?;
    let trailer = f.trailer.clone();
    let (_, catalog) = open_part(&mut f, &trailer)?;
    let n = outline::pages(&mut f, &catalog)?.len();
    let picks: Vec<Pick> = (0..n)
        .rev()
        .map(|page| Pick {
            file: 0,
            page,
            turn: (page % 4) as u8,
        })
        .collect();
    let (mut files, job, _) = arrange(vec![f], &picks, Kind::Save)?;
    write(&mut files, job, w, watch).map(drop)
}

/// Joins the PDFs at `paths`, in that order, in a new one beside the first. Its path.
pub fn merge(dev: &Device, paths: &[String], watch: Watch) -> Res<String> {
    let first = paths.first().ok_or("Pick the PDFs to merge.")?;
    let sizes: Vec<u64> = (paths.iter())
        .map(|p| dev.stat(p).ok().flatten().map_or(0, |e| e.size))
        .collect();
    let total = sizes.iter().sum::<u64>().max(1) as f64;
    let (mut from, mut picks, mut done) = (vec![], vec![], 0.0);
    for (file, (path, size)) in paths.iter().zip(sizes).enumerate() {
        let t = Temp::new("pdf-from");
        let next = done + 0.3 * size as f64 / total;
        fetch(dev, path, &t, size, watch, (done, next))?;
        done = next;
        let named = |e: String| format!("{}: {e}", device::basename(path));
        let mut f = PdfFile::open(opened(&t.0)?).map_err(named)?;
        let trailer = f.trailer.clone();
        let (_, catalog) = open_part(&mut f, &trailer).map_err(named)?;
        let n = outline::pages(&mut f, &catalog).map_err(named)?.len();
        picks.extend((0..n).map(|page| Pick {
            file,
            page,
            turn: 0,
        }));
        from.push(t);
    }
    let names: Vec<String> = (paths.iter())
        .map(|p| device::basename(p).to_string())
        .collect();
    let far = |f: f64| (watch.far)(0.3 + 0.7 * f);
    let made = made(
        &from,
        &picks,
        Kind::Merge(&names),
        Watch { far: &far, ..watch },
    )?;
    let name = format!("{} (merged).pdf", stem(&names[0]));
    crate::files::put_beside(dev, first, &name, &made.0)
}

#[cfg(test)]
pub(super) mod tests;
