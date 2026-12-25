//! The Find duplicates panel: files with the same content under one or two folders (on any
//! devices), or pictures that look the same (resized, recompressed, converted, lightly edited),
//! in groups, to pick the extra copies and delete them (backed up first). The searches are
//! ferry-core's (`dupes`, `similar`).

use crate::icons::Icon;
use crate::scrollbar::{Scrollbars, WheelOnAxis};
use crate::theme::theme;
use crate::widgets::Named as _;
use crate::widgets::{check_box, icon, icon_button, word_button};
use ferry_core::device::{basename, dirname};
use ferry_core::dupes::{self, Dupe, Dupes};
use ferry_core::similar::{self, Model, Picture};
use ferry_core::state::AppState;
use ferry_core::undo::Undo;
use gpui::{App, Context, EventEmitter, SharedString, Window, div, prelude::*, px, uniform_list};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

gpui::actions!(dupes, [DeleteChosen, DeleteChosenForever]);

/// Where the panel's own keys work: anywhere in it but a field.
pub const KEYS_CONTEXT: &str = "Duplicates && !TextField";

/// The preview's keys, as a folder has them (Settings > Keyboard): they show or hide the file
/// last clicked's preview.
pub fn bind_preview_keys(keys: &[String], cx: &mut App) {
    let bindings: Vec<_> = keys
        .iter()
        .filter(|k| !k.is_empty())
        .filter_map(|k| {
            let pred = gpui::KeyBindingContextPredicate::parse(KEYS_CONTEXT).ok()?;
            gpui::KeyBinding::load(
                k,
                Box::new(crate::pane::keys::TogglePreview),
                Some(std::rc::Rc::new(pred)),
                false,
                None,
                cx,
            )
            .ok()
        })
        .collect();
    cx.bind_keys(bindings);
}

/// Delete and Delete permanently, the keys a folder's are.
pub fn bind_keys(cx: &mut App) {
    let c = Some(KEYS_CONTEXT);
    cx.bind_keys([
        crate::keys::key("delete", DeleteChosen, c, cx),
        crate::keys::key("secondary-backspace", DeleteChosen, c, cx),
        crate::keys::key("shift-delete", DeleteChosenForever, c, cx),
        crate::keys::key("shift-backspace", DeleteChosenForever, c, cx),
    ]);
}

/// Smallest file looked at: label and bytes.
const MIN_SIZES: [(&str, u64); 5] = [
    ("Any size", 1),
    ("100 KB and up", 100_000),
    ("1 MB and up", 1_000_000),
    ("10 MB and up", 10_000_000),
    ("100 MB and up", 100_000_000),
];

/// How close two pictures' hashes must be, by the bits they may differ in: label and bits.
/// Loose and Looser take in other screens of one app or pages of one document
/// (`similar::DETAIL_PER_BIT`).
const CLOSENESS: [(&str, u32); 4] = [
    ("Strict", 2),
    ("Close", similar::DEFAULT_CLOSENESS),
    ("Loose", 8),
    ("Looser", similar::MAX_CLOSENESS),
];

/// How alike the AI model must see two pictures that aren't copies by their hashes, by label;
/// `likeness` gives each one's level for a model (cosine of their DINOv2 vectors,
/// `similar::regroup_with`). Off, or without the model downloaded, the hashes alone group them.
/// Same photo takes the pairs from its likeness that are one photo (`similar::confirm_same`).
const LIKENESS: [&str; 5] = ["Off", "Close", "Alike", "Loose", "Same photo"];
/// The index of Same photo in LIKENESS.
const SAME_PHOTO: usize = 4;
/// The index of Alike, the default with the model.
const ALIKE: usize = 2;

/// What CLOSENESS[i] groups, for its button's tooltip.
fn closeness_tip(i: usize) -> String {
    let bits = CLOSENESS[i].1;
    format!(
        "Pictures whose fingerprints differ in up to {bits} of 64 bits, and their fine detail in \
         up to {} of 256",
        bits * similar::DETAIL_PER_BIT
    )
}

/// What LIKENESS[i] adds for the model `model` (`have`: it's downloaded), for its tooltip.
fn likeness_tip(i: usize, model: Model, have: bool) -> String {
    match likeness(i, model) {
        None => "Group by the pictures' hashes alone".to_string(),
        Some(_) if i == SAME_PHOTO && have => "Also pictures that are one photo: a crop, mirror, \
             colour change or smaller copy, checked pixel for pixel. A small crop or a caption \
             over it isn't caught"
            .to_string(),
        Some(l) if have => format!(
            "Also pictures {} sees {:.0}% alike: crops, colour changes, retouches",
            model.name(),
            l * 100.0
        ),
        Some(_) => "Needs the AI model: download it in Settings > Media".to_string(),
    }
}

/// LIKENESS[l]'s level for the model `m`; None for Off.
fn likeness(l: usize, m: Model) -> Option<f32> {
    let k = similar::likeness(m);
    [
        None,
        Some(k.close),
        Some(k.alike),
        Some(k.loose),
        Some(k.same_from),
    ][l]
}

/// The AI model chosen in Settings > Media.
fn chosen_model(cx: &App) -> Model {
    Model::from_key(&crate::settings::prefs_ref(cx).ai_model)
}

/// What the panel looks for.
#[derive(Clone, Copy, PartialEq)]
pub enum Look {
    /// Files with the same bytes.
    Same,
    /// Pictures that look the same.
    Pictures,
}

/// A similar pictures search's result, kept for regrouping at another closeness.
#[derive(Clone)]
struct Pictures {
    all: Vec<Picture>,
    /// Which folders searched are on the computer, by `Picture::at` (before mapping to all).
    pc: Vec<bool>,
    /// The folders searched, as indexes into all the panel's.
    index: Vec<usize>,
    /// The pairs the AI model saw alike, from its `Likeness::min`.
    looks: Vec<similar::Look>,
    /// The model they're from: the levels are its.
    model: Model,
    /// The AI's pairs checked for one photo (`similar::confirm_same`), smaller index first, and
    /// whether they are.
    checked: HashMap<(usize, usize), bool>,
    /// Pictures listed, read or not.
    files: u32,
    unread: u32,
    read: u32,
}

pub enum DupesEvent {
    Close,
    /// Show this file, on `src`, in the active pane.
    Show {
        src: String,
        path: String,
    },
    /// Show this file, on `src`, in its folder in a new tab.
    ShowInTab {
        src: String,
        path: String,
    },
    /// Files in `dir` on `src` went: panes showing it list it again.
    Changed {
        src: String,
        dir: String,
    },
    /// Deleting can be undone: what it was, and how.
    Did(String, Undo),
}

/// A folder to look in: (device id, folder, the device's name).
pub type Place = (String, String, String);

/// A row of the results: a group's heading, or one of its files.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Row {
    Head(usize),
    File(usize, usize),
    /// A group of similar pictures, as a row of tiles.
    Group(usize),
}

/// A similar picture's tile: its width, and its picture's height.
const TILE_W: f32 = 148.;
const PICTURE_H: f32 = 116.;
/// A group's row: its heading, the tiles with two lines under each, and a gap.
const GROUP_H: f32 = 28. + PICTURE_H + 44. + 12.;

/// A thumbnail asked for: (folder index, path, size, mtime).
type ThumbAsk = (usize, String, u64, i64);

/// Groups found before a search ends, handed from it to the panel (`DupesView::tick`).
enum SoFar {
    Same(Dupes),
    /// The pictures, their groups, and the closeness (index into CLOSENESS) they're grouped at.
    Pictures(Pictures, Vec<Vec<usize>>, usize),
}

/// What changed since the search before (`DupesView::before`, `same_before`).
#[derive(Clone)]
struct Since {
    changes: similar::Changes,
    /// The groups before that are no group now.
    gone: Vec<Vec<Dupe>>,
}

/// Which groups are listed, once there's a search before to compare with.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Listed {
    All,
    /// Those new or changed since.
    Changed,
    /// The groups before that are no group now (`Since::gone`); none can be chosen.
    Gone,
}

/// The choices above the results that are dropdowns.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Choice {
    Keep,
    Look,
    MinSize,
    Closeness,
    Likeness,
}

/// The order groups are listed in.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Order {
    /// As the search found them: the most space to free first.
    Found,
    /// By the path of each group's first file, A to Z.
    Path,
}

/// How many groups a page lists; 100 is the default.
const PAGE_SIZES: [usize; 4] = [50, 100, 200, 500];

/// Where a search leaves its groups so far: the panel shows the last one left.
type SoFarSlot = Arc<Mutex<Option<SoFar>>>;

/// Fewer pictures than this are grouped again on the UI thread, at once; more, off it.
const QUICK: usize = 2000;

pub struct DupesView {
    st: Arc<AppState>,
    /// Has the keyboard for Delete and Delete permanently.
    focus: gpui::FocusHandle,
    folders: Vec<Place>,
    use_folder: Vec<bool>,
    hidden: bool,
    min: usize,
    /// Set while searching; stops it.
    stop: Option<Arc<AtomicBool>>,
    progress: Arc<Mutex<String>>,
    asked: u32,
    found: Option<Dupes>,
    rows: Vec<Row>,
    /// Picked to delete: (folder index, path).
    chosen: HashSet<(usize, String)>,
    note: Option<(String, bool)>,
    /// Hands the note to the window's notifications as it's drawn (`told.rs`).
    teller: crate::told::Teller,
    deleting: bool,
    look: Look,
    /// Index into CLOSENESS.
    closeness: usize,
    /// Index into LIKENESS.
    likeness: usize,
    pictures: Option<Arc<Pictures>>,
    /// The search's groups so far, for `tick` to show.
    so_far: SoFarSlot,
    /// Moves on with each regrouping, so only the last one's groups are shown.
    regrouping: u32,
    /// Grouping again off the UI thread.
    grouping: bool,
    /// See QUICK (tests lower it).
    quick: usize,
    /// Which picture groups the AI model added to (`ai_found`), by group.
    by_ai: Vec<bool>,
    /// Each picture's size in pixels, by (folder index, path).
    pixels: HashMap<(usize, String), (u32, u32)>,
    /// When the last search started, for how long it took.
    started: Option<std::time::Instant>,
    took: Option<Duration>,
    /// The result shown is the one kept from these folders' last search (`similar::last`), found
    /// then. Nothing is deleted from it: its files may have changed since.
    saved: Option<i64>,
    /// When the pictures shown were found, to keep them with.
    when: Option<i64>,
    /// The result kept from these folders' search before this one, and when it was found: the
    /// groups shown are compared with its.
    before: Option<(i64, Arc<Pictures>)>,
    /// The same for Duplicates: its result kept before this search, by panel folder.
    same_before: Option<(i64, Arc<Dupes>)>,
    /// The folders (panel indexes) and smallest size Duplicates' result shown is of, to keep it.
    same_key: Option<(Vec<usize>, u64)>,
    /// How each group shown stands to the groups before.
    changes: Option<Since>,
    /// Where results are kept (`similar::cache_file`; tests set another).
    cache: std::path::PathBuf,
    listed: Listed,
    /// The order groups are listed in, and the page of them shown (from 0) at PAGE_SIZES[page_size]
    /// groups a page.
    order: Order,
    page: usize,
    page_size: usize,
    /// How many groups are listed over all the pages.
    listed_count: usize,
    /// The file previewed beside the groups (folder index, path), and its preview.
    peek: Option<((usize, String), gpui::Entity<crate::preview::Preview>)>,
    /// A file's menu: where it was asked for, and the file (group, place in it).
    menu: Option<(gpui::Point<gpui::Pixels>, usize, usize)>,
    /// Which file of each group Keep keeps.
    keep_by: KeepBy,
    /// The file last clicked (folder index, path): the preview's keys preview it.
    cursor: Option<(usize, String)>,
    /// The file last clicked or checked without shift: a shift-click chooses from it.
    anchor: Option<(usize, String)>,
    /// A choice's dropdown open: where it was asked for, and which.
    drop: Option<(gpui::Point<gpui::Pixels>, Choice)>,
    /// A group's menu: where it was asked for, and the group.
    group_menu: Option<(gpui::Point<gpui::Pixels>, usize)>,
    /// The pictures' thumbnails by (folder index, path), None for one that couldn't be made.
    thumbs: HashMap<(usize, String), Option<Arc<gpui::RenderImage>>>,
    /// Asked for as their rows came into view, not yet started.
    thumb_queue: Vec<ThumbAsk>,
    thumb_active: usize,
    /// Moves on when the results change, so a thumbnail for the ones before is dropped.
    thumb_round: u32,
}

impl EventEmitter<DupesEvent> for DupesView {}

impl gpui::Focusable for DupesView {
    fn focus_handle(&self, _: &App) -> gpui::FocusHandle {
        self.focus.clone()
    }
}

impl Pictures {
    /// Drops the pictures `gone` (folder index, path), and the AI's pairs with them; the others'
    /// indexes move down to match.
    fn forget(&mut self, gone: &[(usize, String)]) {
        let gone: HashSet<&(usize, String)> = gone.iter().collect();
        let mut moved = Vec::with_capacity(self.all.len());
        let mut kept = 0;
        for x in &self.all {
            let out = gone.contains(&(self.index[x.at], x.path.clone()));
            moved.push((!out).then_some(kept));
            kept += !out as usize;
        }
        let index = &self.index;
        self.all
            .retain(|x| !gone.contains(&(index[x.at], x.path.clone())));
        let to = |i: u32| moved[i as usize].map(|n| n as u32);
        self.looks = self
            .looks
            .iter()
            .filter_map(|&(a, b, s)| Some((to(a)?, to(b)?, s)))
            .collect();
        self.checked = self
            .checked
            .iter()
            .filter_map(|(&(a, b), &yes)| Some(((moved[a]?, moved[b]?), yes)))
            .collect();
    }
}

/// When a search was: "5 min ago", "on 2026-12-01 10:00".
fn found_at(when: i64) -> String {
    let a = crate::folder::ago(when);
    if a == "just now" || a.ends_with(" ago") {
        a
    } else {
        format!("on {a}")
    }
}

/// What changed since the search at `when`, in words.
fn since(c: &similar::Changes, when: i64) -> String {
    let (new, changed) = (
        c.count(similar::Change::New),
        c.count(similar::Change::Changed),
    );
    let gone = c.gone.len();
    let at = found_at(when);
    if new + changed + gone == 0 {
        return format!(" The same groups as the search {at}.");
    }
    let groups = |n: usize| format!("{n} group{}", if n == 1 { "" } else { "s" });
    let mut parts = vec![];
    if new > 0 {
        parts.push(format!("{} new", groups(new)));
    }
    if changed > 0 {
        parts.push(format!("{} changed", groups(changed)));
    }
    if gone > 0 {
        parts.push(format!("{} gone", groups(gone)));
    }
    format!(" Since the search {at}: {}.", parts.join(", "))
}

/// What the result of the folders `index` (into `folders`) is kept by (`similar::last::key`).
fn last_key(index: &[usize], folders: &[Place], hidden: bool) -> String {
    similar::last::key(
        index
            .iter()
            .map(|&i| (folders[i].0.as_str(), folders[i].1.as_str())),
        hidden,
    )
}

/// `p` as it's kept, found at `when`.
fn to_last(p: &Pictures, folders: &[Place], when: i64) -> similar::last::Last {
    let mut checked: Vec<(u32, u32, bool)> = p
        .checked
        .iter()
        .map(|(&(a, b), &yes)| (a as u32, b as u32, yes))
        .collect();
    checked.sort_unstable();
    similar::last::Last {
        when,
        folders: p
            .index
            .iter()
            .zip(&p.pc)
            .map(|(&i, &pc)| (folders[i].0.clone(), folders[i].1.clone(), pc))
            .collect(),
        pictures: p.all.clone(),
        looks: p.looks.clone(),
        model: (!p.looks.is_empty()).then_some(p.model),
        checked,
        files: p.files,
        unread: p.unread,
    }
}

/// A kept result as the panel's pictures, its folders found among the panel's.
fn from_last(l: similar::last::Last, folders: &[Place]) -> Option<Pictures> {
    let index = l
        .folders
        .iter()
        .map(|(src, dir, _)| folders.iter().position(|f| &f.0 == src && &f.1 == dir))
        .collect::<Option<Vec<usize>>>()?;
    Some(Pictures {
        all: l.pictures,
        pc: l.folders.iter().map(|f| f.2).collect(),
        index,
        looks: l.looks,
        model: l.model.unwrap_or_default(),
        checked: l
            .checked
            .into_iter()
            .map(|(a, b, yes)| ((a as usize, b as usize), yes))
            .collect(),
        files: l.files,
        unread: l.unread,
        read: 0,
    })
}

/// How the `groups` of `now` stand to those `before` makes at the same closeness and likeness;
/// pictures are told apart by folder and path.
fn changes_of(
    before: &Pictures,
    now: &Pictures,
    groups: &[Vec<usize>],
    c: usize,
    l: usize,
) -> Since {
    let named = |p: &Pictures, gs: &[Vec<usize>]| -> Vec<Vec<(usize, String)>> {
        gs.iter()
            .map(|g| {
                g.iter()
                    .map(|&i| (p.index[p.all[i].at], p.all[i].path.clone()))
                    .collect()
            })
            .collect()
    };
    let old = groups_of(before, c, l);
    let changes = similar::changes(&named(before, &old), &named(now, groups));
    let gone: Vec<Vec<usize>> = changes.gone.iter().map(|&i| old[i].clone()).collect();
    Since {
        gone: picture_groups(before, &gone, true).groups,
        changes,
    }
}

/// How Duplicates' groups `now` stand to those `before`, by folder and path.
fn same_changes(before: &Dupes, now: &Dupes) -> Since {
    let named = |d: &Dupes| -> Vec<Vec<(usize, String)>> {
        d.groups
            .iter()
            .map(|g| g.iter().map(|x| (x.at, x.path.clone())).collect())
            .collect()
    };
    let changes = similar::changes(&named(before), &named(now));
    Since {
        gone: changes
            .gone
            .iter()
            .map(|&i| before.groups[i].clone())
            .collect(),
        changes,
    }
}

/// Duplicates' result `d` (by panel folder) as it's kept: its folders `index`, found at `when`.
fn to_kept(d: &Dupes, index: &[usize], folders: &[Place], when: i64) -> dupes::Kept {
    let mut d = d.clone();
    for g in &mut d.groups {
        for x in g.iter_mut() {
            x.at = index.iter().position(|&i| i == x.at).unwrap_or(0);
        }
    }
    dupes::Kept {
        when,
        folders: index
            .iter()
            .map(|&i| (folders[i].0.clone(), folders[i].1.clone()))
            .collect(),
        dupes: d,
    }
}

/// A kept Duplicates result by the panel's folders.
fn from_kept(k: dupes::Kept, folders: &[Place]) -> Option<Dupes> {
    let index = k
        .folders
        .iter()
        .map(|(src, dir)| folders.iter().position(|f| &f.0 == src && &f.1 == dir))
        .collect::<Option<Vec<usize>>>()?;
    let mut d = k.dupes;
    for g in &mut d.groups {
        for x in g.iter_mut() {
            x.at = index[x.at];
        }
    }
    Some(d)
}

/// The pairs `before` checked for one photo, for the same files in `now` (the same size and
/// modified time), so they aren't checked again.
fn carry_checked(before: &Pictures, now: &mut Pictures) {
    if before.checked.is_empty() {
        return;
    }
    let key = |p: &Pictures, x: &Picture| (p.index[x.at], x.path.clone(), x.size, x.mtime);
    let at: HashMap<_, usize> = now
        .all
        .iter()
        .enumerate()
        .map(|(i, x)| (key(now, x), i))
        .collect();
    let moved: Vec<Option<usize>> = before
        .all
        .iter()
        .map(|x| at.get(&key(before, x)).copied())
        .collect();
    for (&(a, b), &yes) in &before.checked {
        if let (Some(&Some(x)), Some(&Some(y))) = (moved.get(a), moved.get(b)) {
            now.checked.entry((x.min(y), x.max(y))).or_insert(yes);
        }
    }
}

/// The groups of a search's pictures at closeness `c` and likeness `l` (indexes into CLOSENESS
/// and LIKENESS).
fn groups_of(p: &Pictures, c: usize, l: usize) -> Vec<Vec<usize>> {
    let bits = CLOSENESS[c].1;
    if l == SAME_PHOTO {
        let same: Vec<(usize, usize)> =
            similar::ai_pairs(&p.all, bits, &p.looks, similar::likeness(p.model).same_from)
                .into_iter()
                .filter(|k| p.checked.get(k) == Some(&true))
                .collect();
        return similar::regroup_pairs(&p.pc, &p.all, bits, &same);
    }
    similar::regroup_with(&p.pc, &p.all, bits, &p.looks, likeness(l, p.model))
}

/// The AI's pairs Same photo would join at closeness `c` that aren't checked yet.
fn unchecked(p: &Pictures, c: usize) -> Vec<(usize, usize)> {
    similar::ai_pairs(
        &p.all,
        CLOSENESS[c].1,
        &p.looks,
        similar::likeness(p.model).same_from,
    )
    .into_iter()
    .filter(|k| !p.checked.contains_key(k))
    .collect()
}

/// Which file of each group Keep keeps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum KeepBy {
    /// Similar pictures: the most pixels (they come first: `similar::regroup`); the same files:
    /// one on the computer, else the oldest.
    Best,
    /// The fewest bytes, else as Best.
    Smallest,
    /// The most bytes, else as Best.
    Biggest,
}

/// KeepBy's ways, as Keep's menu lists them.
const KEEP_BY: [(KeepBy, &str); 3] = [
    (KeepBy::Best, "Best quality"),
    (KeepBy::Smallest, "Smallest"),
    (KeepBy::Biggest, "Biggest"),
];

/// The copy to keep in a group, by `by`.
fn keeper(g: &[Dupe], folders: &[Place], look: Look, by: KeepBy) -> usize {
    let best = |i: usize| -> (bool, i64, usize) {
        if look == Look::Pictures {
            (false, 0, i)
        } else {
            (folders[g[i].at].0 != "pc", g[i].mtime, i)
        }
    };
    let n = 0..g.len();
    match by {
        KeepBy::Best => n.min_by_key(|&i| best(i)),
        KeepBy::Smallest => n.min_by_key(|&i| (g[i].size, best(i))),
        KeepBy::Biggest => n.min_by_key(|&i| (std::cmp::Reverse(g[i].size), best(i))),
    }
    .unwrap_or(0)
}

impl DupesView {
    pub fn new(
        st: Arc<AppState>,
        folders: Vec<Place>,
        hidden: bool,
        look: Look,
        cx: &mut Context<Self>,
    ) -> Self {
        // Closed, its thumbnails leave the window's atlas (deferred: the window may be in the
        // middle of an update, which `drop_image` can't reach).
        cx.on_release(|this: &mut DupesView, cx| {
            let imgs: Vec<_> = this.thumbs.drain().filter_map(|(_, i)| i).collect();
            cx.defer(move |cx| {
                for i in imgs {
                    cx.drop_image(i, None);
                }
            });
        })
        .detach();
        DupesView {
            st,
            focus: cx.focus_handle(),
            use_folder: vec![true; folders.len()],
            folders,
            hidden,
            min: 0,
            stop: None,
            progress: Arc::new(Mutex::new(String::new())),
            asked: 0,
            found: None,
            rows: vec![],
            chosen: HashSet::new(),
            note: None,
            teller: Default::default(),
            deleting: false,
            look,
            closeness: 1,
            likeness: if similar::have_model(chosen_model(cx)) {
                ALIKE
            } else {
                0
            },
            pictures: None,
            so_far: Default::default(),
            regrouping: 0,
            grouping: false,
            quick: QUICK,
            by_ai: vec![],
            pixels: HashMap::new(),
            started: None,
            took: None,
            saved: None,
            when: None,
            before: None,
            same_before: None,
            same_key: None,
            changes: None,
            listed: Listed::All,
            order: Order::Found,
            page: 0,
            page_size: 1,
            listed_count: 0,
            cache: similar::cache_file(),
            peek: None,
            thumbs: HashMap::new(),
            thumb_queue: vec![],
            thumb_active: 0,
            thumb_round: 0,
            menu: None,
            group_menu: None,
            drop: None,
            cursor: None,
            anchor: None,
            keep_by: KeepBy::Best,
        }
    }

    /// Lets every thumbnail go, for results that changed.
    fn let_thumbs_go(&mut self, cx: &mut Context<Self>) {
        self.thumb_round += 1;
        self.thumb_queue.clear();
        let imgs: Vec<_> = self.thumbs.drain().filter_map(|(_, i)| i).collect();
        if !imgs.is_empty() {
            cx.defer(move |cx| {
                for i in imgs {
                    cx.drop_image(i, None);
                }
            });
        }
    }

    /// Asks for `f`'s thumbnail, once, as its row is drawn.
    fn want_thumb(&mut self, f: &Dupe, cx: &mut Context<Self>) {
        let key = (f.at, f.path.clone());
        if self.thumbs.contains_key(&key)
            || self
                .thumb_queue
                .iter()
                .any(|q| q.0 == f.at && q.1 == f.path)
        {
            return;
        }
        if self.folders[f.at].0 != "pc" && !crate::settings::prefs_ref(cx).phone_thumbs {
            self.thumbs.insert(key, None);
            return;
        }
        self.thumb_queue
            .push((f.at, f.path.clone(), f.size, f.mtime));
    }

    /// Starts the thumbnails asked for, four at a time, the last asked first (the rows in view):
    /// the cached one or one made from the file, as the panes' tiles get theirs, a phone's one
    /// at a time (`AppState::thumb_lock`).
    fn pump_thumbs(&mut self, cx: &mut Context<Self>) {
        while self.thumb_active < 4 {
            let Some((at, path, size, mtime)) = self.thumb_queue.pop() else {
                break;
            };
            let Ok(dev) = self.st.source(Some(&self.folders[at].0)) else {
                self.thumbs.insert((at, path), None);
                continue;
            };
            self.thumb_active += 1;
            let (st, round, svg) = (self.st.clone(), self.thumb_round, cx.svg_renderer());
            let phone = self.folders[at].0 != "pc";
            cx.spawn(async move |this, cx| {
                let p = path.clone();
                let made = cx
                    .background_executor()
                    .spawn(async move {
                        use ferry_core::preview::thumbs;
                        let key = dev.key();
                        let t = match thumbs::cached(&key, &p, size, mtime) {
                            Some(t) => t,
                            None => {
                                let _one = phone.then(|| st.thumb_lock.lock());
                                thumbs::make(&key, &dev, &p, size, mtime)
                                    .unwrap_or(thumbs::Thumb::None)
                            }
                        };
                        match t {
                            thumbs::Thumb::Image(bytes, mime) => {
                                let format = if mime == "image/png" {
                                    gpui::ImageFormat::Png
                                } else {
                                    gpui::ImageFormat::Jpeg
                                };
                                gpui::Image::from_bytes(format, bytes)
                                    .to_image_data(svg)
                                    .ok()
                            }
                            thumbs::Thumb::None => None,
                        }
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.thumb_active = this.thumb_active.saturating_sub(1);
                    if this.thumb_round == round {
                        this.thumbs.insert((at, path), made);
                        cx.notify();
                    } else if let Some(img) = made {
                        cx.defer(move |cx| cx.drop_image(img, None));
                    }
                    this.pump_thumbs(cx);
                });
            })
            .detach();
        }
    }

    fn set_look(&mut self, look: Look, cx: &mut Context<Self>) {
        if self.look == look {
            return;
        }
        self.stop(cx);
        self.stop = None;
        self.asked += 1;
        self.look = look;
        self.let_thumbs_go(cx);
        self.found = None;
        self.pictures = None;
        self.forget_last();
        self.pixels.clear();
        self.rows.clear();
        self.chosen.clear();
        self.note = None;
        self.show_last(cx);
        cx.notify();
    }

    /// What it looks for, as its tab is named.
    pub fn title(&self) -> &'static str {
        match self.look {
            Look::Same => "Duplicates",
            Look::Pictures => "Similar pictures",
        }
    }

    pub fn look(&self) -> Look {
        self.look
    }

    /// Lets go of what came from a kept result, for another search or look.
    fn forget_last(&mut self) {
        self.saved = None;
        self.when = None;
        self.before = None;
        self.same_before = None;
        self.same_key = None;
        self.changes = None;
        self.listed = Listed::All;
        self.page = 0;
    }

    /// When the search compared with was.
    fn before_when(&self) -> Option<i64> {
        self.before
            .as_ref()
            .map(|b| b.0)
            .or(self.same_before.as_ref().map(|b| b.0))
    }

    /// What changed since the search before, and the rows again to match.
    fn set_since(&mut self, s: Option<Since>) {
        self.changes = s;
        self.rows_again();
    }

    fn set_listed(&mut self, l: Listed, cx: &mut Context<Self>) {
        self.listed = l;
        self.page = 0;
        self.rows_again();
        cx.notify();
    }

    /// The groups the rows index: the results, or at `Listed::Gone` the groups gone.
    fn listed_groups(&self) -> Option<&[Vec<Dupe>]> {
        match (&self.changes, self.listed) {
            (Some(c), Listed::Gone) => Some(&c.gone),
            _ => self.found.as_ref().map(|d| d.groups.as_slice()),
        }
    }

    /// The folders picked, as indexes into all the panel's.
    fn picked(&self) -> Vec<usize> {
        (0..self.folders.len())
            .filter(|&i| self.use_folder[i])
            .collect()
    }

    /// Whether a kept result may be shown: nothing newer is shown.
    fn may_show_last(&self) -> bool {
        self.stop.is_none() && (self.found.is_none() || self.saved.is_some())
    }

    /// Shows the result kept from the last search of the folders picked, if there's one, until
    /// they're searched again.
    pub fn show_last(&mut self, cx: &mut Context<Self>) {
        if !self.may_show_last() {
            return;
        }
        if self.look == Look::Same {
            self.show_last_same(cx);
            return;
        }
        let cache = self.cache.clone();
        let key = last_key(&self.picked(), &self.folders, self.hidden);
        let (asked, folders) = (self.asked, self.folders.clone());
        let (c, l) = (self.closeness, self.likeness);
        cx.spawn(async move |this, cx| {
            let k = key.clone();
            let got = cx
                .background_executor()
                .spawn(async move {
                    let last = similar::last::load(&cache, &k)?;
                    let when = last.when;
                    let p = from_last(last, &folders)?;
                    let groups = groups_of(&p, c, l);
                    Some((when, p, groups))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let same = last_key(&this.picked(), &this.folders, this.hidden) == key;
                if this.asked != asked || !this.may_show_last() || !same {
                    return;
                }
                this.let_thumbs_go(cx);
                this.took = None;
                match got {
                    Some((when, p, groups)) => {
                        this.take_pictures(p, &groups, true);
                        this.saved = Some(when);
                        this.when = Some(when);
                        if (this.closeness, this.likeness) != (c, l) {
                            this.regroup_only(cx);
                        }
                    }
                    None if this.saved.is_some() => {
                        this.forget_last();
                        this.found = None;
                        this.pictures = None;
                        this.pixels.clear();
                        this.rows.clear();
                        this.chosen.clear();
                    }
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Duplicates' `show_last`.
    fn show_last_same(&mut self, cx: &mut Context<Self>) {
        let cache = self.cache.clone();
        let (index, min) = (self.picked(), MIN_SIZES[self.min].1);
        let (asked, folders, hidden) = (self.asked, self.folders.clone(), self.hidden);
        let want = (index.clone(), min);
        cx.spawn(async move |this, cx| {
            let got = cx
                .background_executor()
                .spawn(async move {
                    let k = dupes::kept(
                        &cache,
                        index
                            .iter()
                            .map(|&i| (folders[i].0.as_str(), folders[i].1.as_str())),
                        hidden,
                        min,
                    )?;
                    Some((k.when, from_kept(k, &folders)?))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let same = (this.picked(), MIN_SIZES[this.min].1) == want;
                if this.asked != asked || !this.may_show_last() || !same || this.look != Look::Same
                {
                    return;
                }
                this.took = None;
                match got {
                    Some((when, d)) => {
                        this.found = Some(d);
                        this.saved = Some(when);
                        this.when = Some(when);
                        this.same_key = Some(want);
                    }
                    None if this.saved.is_some() => {
                        this.forget_last();
                        this.found = None;
                    }
                    None => {}
                }
                this.keep_chosen_found();
                this.rows_again();
                cx.notify();
            });
        })
        .detach();
    }

    /// Keeps the pictures shown as their folders' last result (`similar::last`), off the UI
    /// thread. Only a whole search's.
    fn save_last(&self, cx: &mut Context<Self>) {
        let cache = self.cache.clone();
        let Some(when) = self.when else { return };
        let Some(found) = self.found.as_ref().filter(|d| d.complete) else {
            return;
        };
        if self.look == Look::Same {
            let Some((index, min)) = self.same_key.clone() else {
                return;
            };
            let k = to_kept(found, &index, &self.folders, when);
            let hidden = self.hidden;
            cx.background_executor()
                .spawn(async move {
                    // Only a cache, as pictures' are.
                    let _ = dupes::keep(&cache, hidden, min, &k);
                })
                .detach();
            return;
        }
        let Some(p) = self.pictures.clone() else {
            return;
        };
        let (folders, hidden) = (self.folders.clone(), self.hidden);
        cx.background_executor()
            .spawn(async move {
                let key = last_key(&p.index, &folders, hidden);
                // Only a cache: one that couldn't be kept means the next search compares with
                // nothing.
                let _ = similar::last::save(&cache, &key, &to_last(&p, &folders, when));
            })
            .detach();
    }

    /// The groups again at closeness `i`, from the hashes found: nothing is read. What's chosen
    /// stays chosen where it's still in a group.
    fn set_closeness(&mut self, i: usize, cx: &mut Context<Self>) {
        self.closeness = i;
        self.regroup(cx);
    }

    /// The groups again at likeness `i`, from the pairs the AI model found. A search without
    /// it is needed to have them, when the last one didn't look with it.
    fn set_likeness(&mut self, i: usize, cx: &mut Context<Self>) {
        let had = self.likeness != 0;
        self.likeness = i;
        let looked = self.pictures.as_ref().is_some_and(|p| !p.looks.is_empty());
        if i != 0 && !had && !looked && self.pictures.is_some() {
            self.search(cx);
            return;
        }
        self.regroup(cx);
    }

    /// The groups again, at the closeness and likeness picked; at Same photo, then checks the
    /// pairs it hasn't yet.
    fn regroup(&mut self, cx: &mut Context<Self>) {
        self.regroup_only(cx);
        self.confirm(cx);
    }

    /// The groups again from the pictures found, many off the UI thread (`QUICK`).
    fn regroup_only(&mut self, cx: &mut Context<Self>) {
        self.regrouping += 1;
        self.grouping = false;
        let Some(p) = self.pictures.clone() else {
            cx.notify();
            return;
        };
        let (c, l) = (self.closeness, self.likeness);
        let before = self.before.as_ref().map(|(_, b)| b.clone());
        let many = p.all.len() + before.as_ref().map_or(0, |b| b.all.len());
        if many < self.quick {
            let groups = groups_of(&p, c, l);
            self.show_groups(&p, &groups);
            self.set_since(before.map(|b| changes_of(&b, &p, &groups, c, l)));
            cx.notify();
            return;
        }
        let round = self.regrouping;
        self.grouping = true;
        cx.spawn(async move |this, cx| {
            let q = p.clone();
            let (groups, changes) = cx
                .background_executor()
                .spawn(async move {
                    let groups = groups_of(&q, c, l);
                    let changes = before.map(|b| changes_of(&b, &q, &groups, c, l));
                    (groups, changes)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.regrouping != round {
                    return;
                }
                this.grouping = false;
                if this.pictures.as_ref().is_some_and(|x| Arc::ptr_eq(x, &p)) {
                    this.show_groups(&p, &groups);
                    this.set_since(changes);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `groups` of `p` as the results, keeping what's chosen that's still in one.
    fn show_groups(&mut self, p: &Pictures, groups: &[Vec<usize>]) {
        let complete = self.found.as_ref().is_none_or(|d| d.complete);
        self.found = Some(picture_groups(p, groups, complete));
        self.by_ai = ai_found(p, groups, CLOSENESS[self.closeness].1);
        self.keep_chosen_found();
        self.rows_again();
    }

    /// Unpicks what's no longer in a group.
    fn keep_chosen_found(&mut self) {
        let kept: HashSet<(usize, String)> = self
            .found
            .iter()
            .flat_map(|d| d.groups.iter().flatten())
            .map(|x| (x.at, x.path.clone()))
            .collect();
        self.chosen.retain(|k| kept.contains(k));
    }

    /// At Same photo, checks the AI's pairs not checked yet for one photo, off the UI thread, and
    /// groups again with those that are. Stopped, it keeps what it found; Same photo picked
    /// again goes on.
    fn confirm(&mut self, cx: &mut Context<Self>) {
        if self.likeness != SAME_PHOTO || self.stop.is_some() {
            return;
        }
        let Some(p) = &self.pictures else { return };
        let todo = unchecked(p, self.closeness);
        if todo.is_empty() {
            return;
        }
        let mut devs = vec![];
        for &i in &p.index {
            match self.st.source(Some(&self.folders[i].0)) {
                Ok(d) => devs.push((d, self.folders[i].1.clone())),
                Err(e) => {
                    self.note = Some((e, true));
                    cx.notify();
                    return;
                }
            }
        }
        let (all, model) = (p.all.clone(), p.model);
        let asked = self.asked;
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Some(stop.clone());
        if let Ok(mut p) = self.progress.lock() {
            *p = "Checking for the same photo…".into();
        }
        let progress = self.progress.clone();
        cx.spawn(async move |this, cx| {
            let pairs = todo.clone();
            let done = cx
                .background_executor()
                .spawn(async move {
                    similar::confirm_same(&devs, &all, &pairs, model, &stop, |text| {
                        if let Ok(mut p) = progress.lock() {
                            *p = text;
                        }
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                this.stop = None;
                match done {
                    Ok((same, whole)) => {
                        let same: HashSet<(usize, usize)> = same.into_iter().collect();
                        if let Some(p) = this.pictures.as_mut().map(Arc::make_mut) {
                            for k in todo {
                                let yes = same.contains(&k);
                                if whole || yes {
                                    p.checked.insert(k, yes);
                                }
                            }
                        }
                        this.save_last(cx);
                        if whole {
                            // The closeness may have changed meanwhile: its pairs too.
                            this.regroup(cx);
                        } else {
                            this.regroup_only(cx);
                        }
                    }
                    Err(e) => {
                        this.note = Some((e, true));
                        this.regroup_only(cx);
                    }
                }
            });
        })
        .detach();
        self.tick(cx);
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let index: Vec<usize> = (0..self.folders.len())
            .filter(|&i| self.use_folder[i])
            .collect();
        if index.is_empty() {
            self.note = Some(("Pick a folder to look in.".into(), true));
            cx.notify();
            return;
        }
        let mut devs = vec![];
        for &i in &index {
            match self.st.source(Some(&self.folders[i].0)) {
                Ok(d) => devs.push((d, self.folders[i].1.clone())),
                Err(e) => {
                    self.note = Some((e, true));
                    cx.notify();
                    return;
                }
            }
        }
        // A check for the same photo may still run.
        self.stop(cx);
        self.asked += 1;
        let asked = self.asked;
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Some(stop.clone());
        self.found = None;
        self.rows.clear();
        self.chosen.clear();
        self.note = None;
        if let Ok(mut p) = self.progress.lock() {
            *p = "Looking…".into();
        }
        let (hidden, min) = (self.hidden, MIN_SIZES[self.min].1);
        let progress = self.progress.clone();
        self.started = Some(std::time::Instant::now());
        self.took = None;
        self.so_far = Default::default();
        self.pictures = None;
        self.forget_last();
        self.pixels.clear();
        self.let_thumbs_go(cx);
        cx.notify();
        if self.look == Look::Pictures {
            self.search_pictures(devs, index, asked, stop, cx);
            return;
        }
        let slot = self.so_far.clone();
        let cache = self.cache.clone();
        self.same_key = Some((index.clone(), min));
        let folders = self.folders.clone();
        cx.spawn(async move |this, cx| {
            let (done, before, since, when) = cx
                .background_executor()
                .spawn(async move {
                    let searched: Vec<(&str, &str)> = index
                        .iter()
                        .map(|&i| (folders[i].0.as_str(), folders[i].1.as_str()))
                        .collect();
                    let before = dupes::kept(&cache, searched, hidden, min)
                        .and_then(|k| Some((k.when, from_kept(k, &folders)?)));
                    // Results index the folders searched; map them back to all of them.
                    let all_folders = |mut d: Dupes| {
                        for g in &mut d.groups {
                            for f in g.iter_mut() {
                                f.at = index[f.at];
                            }
                        }
                        d
                    };
                    let d = dupes::find_dupes(
                        &devs,
                        hidden,
                        min,
                        &stop,
                        |text| {
                            if let Ok(mut p) = progress.lock() {
                                *p = text;
                            }
                        },
                        |d| {
                            if let Ok(mut s) = slot.lock() {
                                *s = Some(SoFar::Same(all_folders(d)));
                            }
                        },
                    );
                    let d = all_folders(d);
                    let when = chrono::Utc::now().timestamp();
                    if d.complete {
                        // Only a cache: see `save_last`.
                        let _ =
                            dupes::keep(&cache, hidden, min, &to_kept(&d, &index, &folders, when));
                    }
                    let since = before.as_ref().map(|(_, b)| same_changes(b, &d));
                    (d, before.map(|(w, b)| (w, Arc::new(b))), since, when)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                this.stop = None;
                this.so_far = Default::default();
                this.took = this.started.map(|s| s.elapsed());
                this.found = Some(done);
                this.when = Some(when);
                this.same_before = before;
                this.keep_chosen_found();
                this.set_since(since);
                cx.notify();
            });
        })
        .detach();
        self.tick(cx);
    }

    fn search_pictures(
        &mut self,
        devs: Vec<(Arc<ferry_core::device::Device>, String)>,
        index: Vec<usize>,
        asked: u32,
        stop: Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        let (hidden, closeness) = (self.hidden, CLOSENESS[self.closeness].1);
        let model = chosen_model(cx);
        let (ai, c, l) = (
            (self.likeness != 0).then_some(model),
            self.closeness,
            self.likeness,
        );
        let progress = self.progress.clone();
        let slot = self.so_far.clone();
        let key = last_key(&index, &self.folders, self.hidden);
        let folders = self.folders.clone();
        let cache = self.cache.clone();
        cx.spawn(async move |this, cx| {
            let pc: Vec<bool> = devs.iter().map(|(d, _)| d.kind() == "pc").collect();
            let (p, groups, complete, problem, before, changes, when) = cx
                .background_executor()
                .spawn(async move {
                    let before = similar::last::load(&cache, &key)
                        .and_then(|l| Some((l.when, from_last(l, &folders)?)));
                    let pictures = |s: &mut similar::Similar| Pictures {
                        all: std::mem::take(&mut s.pictures),
                        pc: pc.clone(),
                        index: index.clone(),
                        looks: std::mem::take(&mut s.looks),
                        model: s.ai_looked.unwrap_or(model),
                        checked: HashMap::new(),
                        files: s.files,
                        unread: s.unread,
                        read: s.read,
                    };
                    let mut done = similar::find_similar(
                        &devs,
                        hidden,
                        closeness,
                        ai,
                        &stop,
                        |text| {
                            if let Ok(mut p) = progress.lock() {
                                *p = text;
                            }
                        },
                        |mut s| {
                            let p = pictures(&mut s);
                            if let Ok(mut slot) = slot.lock() {
                                *slot = Some(SoFar::Pictures(p, s.groups, c));
                            }
                        },
                    );
                    let mut p = pictures(&mut done);
                    if let Some((_, b)) = &before {
                        carry_checked(b, &mut p);
                    }
                    let groups = if done.ai_looked.is_some() {
                        groups_of(&p, c, l)
                    } else {
                        done.groups
                    };
                    let changes = before
                        .as_ref()
                        .map(|(_, b)| changes_of(b, &p, &groups, c, l));
                    let when = chrono::Utc::now().timestamp();
                    if done.complete {
                        // Only a cache: see `save_last`.
                        let _ = similar::last::save(&cache, &key, &to_last(&p, &folders, when));
                    }
                    let before = before.map(|(w, b)| (w, Arc::new(b)));
                    (
                        p,
                        groups,
                        done.complete,
                        done.ai_problem,
                        before,
                        changes,
                        when,
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                this.stop = None;
                this.so_far = Default::default();
                this.took = this.started.map(|s| s.elapsed());
                if let Some(e) = problem {
                    this.note = Some((e, true));
                }
                // The closeness or likeness picked while it looked: its groups.
                let again = (this.closeness, this.likeness) != (c, l);
                this.take_pictures(p, &groups, complete);
                this.when = Some(when);
                this.before = before;
                this.set_since(changes);
                if again {
                    this.regroup(cx);
                } else {
                    this.confirm(cx);
                }
                cx.notify();
            });
        })
        .detach();
        self.tick(cx);
    }

    /// A similar pictures search's result, grouped as `groups`.
    fn take_pictures(&mut self, p: Pictures, groups: &[Vec<usize>], complete: bool) {
        self.regrouping += 1;
        self.grouping = false;
        self.pixels = p
            .all
            .iter()
            .map(|x| ((p.index[x.at], x.path.clone()), (x.w, x.h)))
            .collect();
        self.found = Some(picture_groups(&p, groups, complete));
        self.by_ai = ai_found(&p, groups, CLOSENESS[self.closeness].1);
        self.changes = None;
        self.pictures = Some(Arc::new(p));
        self.keep_chosen_found();
        self.rows_again();
    }

    /// The groups a search found so far, while it goes on. Thumbnails and what's chosen stay;
    /// picture groups keep the places they had where they can, so the rows don't jump about.
    fn show_so_far(&mut self, s: SoFar, cx: &mut Context<Self>) {
        match s {
            SoFar::Same(d) => {
                self.found = Some(d);
                self.keep_chosen_found();
                self.rows_again();
            }
            SoFar::Pictures(p, groups, c) => {
                let groups = in_place(self.found.as_ref(), &p, groups);
                self.take_pictures(p, &groups, false);
                // Another closeness picked since the search started: grouped again at that.
                if c != self.closeness {
                    self.regroup_only(cx);
                }
            }
        }
        cx.notify();
    }

    /// Shows how far along it is while it looks.
    fn tick(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let more = this
                    .update(cx, |this, cx| {
                        let s = this.so_far.lock().ok().and_then(|mut s| s.take());
                        if let (Some(s), Some(_)) = (s, &this.stop) {
                            this.show_so_far(s, cx);
                        }
                        cx.notify();
                        this.stop.is_some()
                    })
                    .unwrap_or(false);
                if !more {
                    break;
                }
            }
        })
        .detach();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = &self.stop {
            s.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    /// A group's heading's words for how it stands to the search before.
    fn change_words(&self, gi: usize) -> &'static str {
        let Some(c) = &self.changes else { return "" };
        if self.listed == Listed::Gone {
            return " · no longer a group";
        }
        match c.changes.groups.get(gi) {
            Some(similar::Change::New) => " · new since the last search",
            Some(similar::Change::Changed) => " · changed since the last search",
            _ => "",
        }
    }

    fn rows_again(&mut self) {
        self.rows.clear();
        let listed = |gi: usize| match (&self.changes, self.listed) {
            (Some(c), Listed::Changed) => c
                .changes
                .groups
                .get(gi)
                .is_some_and(|&x| x != similar::Change::Same),
            _ => true,
        };
        let mut rows = vec![];
        let (mut count, mut page) = (0, self.page);
        if let Some(gs) = self.listed_groups() {
            let mut shown: Vec<usize> = (0..gs.len()).filter(|&gi| listed(gi)).collect();
            if self.order == Order::Path {
                // A group's first path, A to Z, the folder looked in before it.
                let first = |gi: usize| {
                    gs[gi]
                        .iter()
                        .map(|x| (x.path.to_lowercase(), x.at))
                        .min()
                        .unwrap_or_default()
                };
                shown.sort_by_cached_key(|&gi| first(gi));
            }
            let size = PAGE_SIZES[self.page_size];
            count = shown.len();
            page = page.min(count.saturating_sub(1) / size);
            for gi in shown.into_iter().skip(page * size).take(size) {
                let g = &gs[gi];
                if self.look == Look::Pictures {
                    rows.push(Row::Group(gi));
                    continue;
                }
                rows.push(Row::Head(gi));
                rows.extend((0..g.len()).map(|fi| Row::File(gi, fi)));
            }
        }
        self.rows = rows;
        (self.listed_count, self.page) = (count, page);
    }

    fn set_order(&mut self, o: Order, cx: &mut Context<Self>) {
        self.order = o;
        self.page = 0;
        self.rows_again();
        cx.notify();
    }

    fn set_page_size(&mut self, i: usize, cx: &mut Context<Self>) {
        // The first group on this page stays on the page shown.
        let first = self.page * PAGE_SIZES[self.page_size];
        self.page_size = i;
        self.page = first / PAGE_SIZES[i];
        self.rows_again();
        cx.notify();
    }

    fn go_to_page(&mut self, page: usize, cx: &mut Context<Self>) {
        self.page = page;
        self.rows_again();
        cx.notify();
    }

    /// Under the groups: the order, which page is shown, and how many groups a page lists.
    fn pages(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let t = theme(cx);
        let count = self.listed_count;
        if count == 0 || self.rows.is_empty() {
            return None;
        }
        let size = PAGE_SIZES[self.page_size];
        let last = (count - 1) / size;
        let (from, to) = (self.page * size + 1, ((self.page + 1) * size).min(count));
        let page = self.page;
        Some(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .border_t_1()
                .border_color(t.line)
                .text_xs()
                .child(div().text_color(t.muted).child("Order"))
                .children([(Order::Found, "Most to free"), (Order::Path, "Path")].map(
                    |(o, label)| {
                        chip(("dupes-order", o as usize), label, self.order == o, cx)
                            .on_click(cx.listener(move |this, _, _, cx| this.set_order(o, cx)))
                    },
                ))
                .child(div().flex_1())
                .child(icon_button(
                    "dupes-page-back",
                    Icon::Left,
                    "Page before",
                    page > 0,
                    t,
                    cx.listener(move |this, _, _, cx| this.go_to_page(page.saturating_sub(1), cx)),
                ))
                .child(div().text_color(t.muted).child(format!(
                    "Groups {from}–{to} of {count}, page {} of {}",
                    page + 1,
                    last + 1
                )))
                .child(icon_button(
                    "dupes-page-on",
                    Icon::Right,
                    "Page after",
                    page < last,
                    t,
                    cx.listener(move |this, _, _, cx| this.go_to_page((page + 1).min(last), cx)),
                ))
                .child(div().flex_1())
                .child(div().text_color(t.muted).child("A page"))
                .children(PAGE_SIZES.iter().enumerate().map(|(i, n)| {
                    chip(
                        ("dupes-page-size", i),
                        &n.to_string(),
                        self.page_size == i,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.set_page_size(i, cx)))
                })),
        )
    }

    /// The groups on the page shown, as indexes into the groups listed.
    fn page_groups(&self) -> Vec<usize> {
        let mut gs: Vec<usize> = self
            .rows
            .iter()
            .map(|r| match *r {
                Row::Group(gi) | Row::Head(gi) | Row::File(gi, _) => gi,
            })
            .collect();
        gs.dedup();
        gs
    }

    /// The files chosen in the groups on the page shown: what Delete deletes.
    fn chosen_on_page(&self) -> HashSet<(usize, String)> {
        let Some(gs) = self.listed_groups() else {
            return HashSet::new();
        };
        self.page_groups()
            .into_iter()
            .filter_map(|gi| gs.get(gi))
            .flatten()
            .map(|x| (x.at, x.path.clone()))
            .filter(|k| self.chosen.contains(k))
            .collect()
    }

    /// Keep, on the page shown: in each of its groups, all but the one to keep chosen.
    fn keep_one(&mut self, cx: &mut Context<Self>) {
        if self.listed == Listed::Gone {
            return;
        }
        for gi in self.page_groups() {
            self.choose_in_group(gi, false, cx);
        }
        cx.notify();
    }

    /// A click on a file: with the preview open, it previews it; else it picks it, or a
    /// double-click previews it (the first click picked it).
    fn click_file(
        &mut self,
        key: (usize, String),
        gi: usize,
        fi: usize,
        clicks: usize,
        cx: &mut Context<Self>,
    ) {
        self.cursor = Some(key.clone());
        self.anchor = Some(key.clone());
        if self.peek.is_some() {
            self.peek_at(gi, fi, cx);
            return;
        }
        self.flip(key, cx);
        if clicks >= 2 {
            self.peek_at(gi, fi, cx)
        }
    }

    /// A file's check box: a click on it picks the file, the preview open or not.
    fn check(&self, key: (usize, String), on: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        div()
            .id(SharedString::from(format!(
                "dupe-check-{}-{}",
                key.0, key.1
            )))
            .check_named(ferry_core::device::basename(&key.1).to_string(), on)
            .flex_none()
            .child(check_box(on, theme(cx)))
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                cx.stop_propagation();
                if ev.modifiers().shift {
                    this.choose_to(key.clone(), cx);
                } else {
                    this.anchor = Some(key.clone());
                    this.flip(key.clone(), cx)
                }
            }))
            .into_any_element()
    }

    /// The files on the page shown, in the order they're listed.
    fn page_files(&self) -> Vec<(usize, String)> {
        let Some(gs) = self.listed_groups() else {
            return vec![];
        };
        self.page_groups()
            .into_iter()
            .filter_map(|gi| gs.get(gi))
            .flatten()
            .map(|x| (x.at, x.path.clone()))
            .collect()
    }

    /// A shift-click on a file: every file from the one clicked before to this one is chosen,
    /// across groups. With nothing clicked before on the page, it's picked alone as a click
    /// picks it.
    fn choose_to(&mut self, key: (usize, String), cx: &mut Context<Self>) {
        if self.listed == Listed::Gone {
            return;
        }
        let files = self.page_files();
        let at = |k: &(usize, String)| files.iter().position(|f| f == k);
        let from = self.anchor.as_ref().and_then(at);
        self.cursor = Some(key.clone());
        match (from, at(&key)) {
            (Some(a), Some(b)) => {
                let (a, b) = (a.min(b), a.max(b));
                self.chosen.extend(files[a..=b].iter().cloned());
                cx.notify();
            }
            _ => {
                self.anchor = Some(key.clone());
                self.flip(key, cx);
            }
        }
    }

    fn flip(&mut self, key: (usize, String), cx: &mut Context<Self>) {
        // The groups gone are only to look at: deleting goes by the groups found now.
        if self.listed == Listed::Gone {
            return;
        }
        if !self.chosen.remove(&key) {
            self.chosen.insert(key);
        }
        cx.notify();
    }

    /// The bytes the files `picked` (folder index, path) take.
    fn bytes_of(&self, picked: &[(usize, String)]) -> u64 {
        self.found.as_ref().map_or(0, |d| {
            d.groups
                .iter()
                .flatten()
                .filter(|x| picked.contains(&(x.at, x.path.clone())))
                .map(|x| x.size)
                .sum()
        })
    }

    /// A group with every copy picked would lose the file.
    fn all_of_one(&self, picked: &HashSet<(usize, String)>) -> bool {
        self.found.as_ref().is_some_and(|d| {
            d.groups
                .iter()
                .any(|g| g.iter().all(|x| picked.contains(&(x.at, x.path.clone()))))
        })
    }

    /// Asks, then deletes the files chosen, or file `only`: backed up first, or with `forever`
    /// permanently, with no backup (on the computer and phones only).
    fn delete(&mut self, forever: bool, only: Option<(usize, String)>, cx: &mut Context<Self>) {
        let picked: HashSet<(usize, String)> = match only {
            Some(one) => HashSet::from([one]),
            None => self.chosen_on_page(),
        };
        if picked.is_empty() {
            return;
        }
        if self.stop.is_some() {
            self.note = Some(("Wait for the search to finish, then delete.".into(), true));
            cx.notify();
            return;
        }
        if let Some(when) = self.saved {
            self.note = Some((
                format!(
                    "These groups were found {}. Search again before deleting: the files may have changed since.",
                    found_at(when)
                ),
                true,
            ));
            cx.notify();
            return;
        }
        if self.all_of_one(&picked) {
            self.note = Some(("Keep at least one copy in each group.".into(), true));
            cx.notify();
            return;
        }
        if forever {
            // A server keeps no file deleted permanently: Delete backs it up instead.
            let server = picked.iter().find_map(|(at, _)| {
                let (src, _, label) = &self.folders[*at];
                let phone = self
                    .st
                    .source(Some(src))
                    .is_ok_and(|d| ferry_core::device::is_phone(d.kind()));
                (src != "pc" && !phone).then(|| label.clone())
            });
            if let Some(label) = server {
                self.note = Some((
                    format!(
                        "{label}'s files can't be deleted permanently: Delete keeps a backup of them."
                    ),
                    true,
                ));
                cx.notify();
                return;
            }
        }
        let mut picked: Vec<(usize, String)> = picked.into_iter().collect();
        picked.sort();
        let n = picked.len();
        let bytes = self.bytes_of(&picked);
        let title = match (picked.as_slice(), forever) {
            ([(_, p)], false) => format!("Delete “{}”?", basename(p)),
            ([(_, p)], true) => format!("Delete “{}” permanently?", basename(p)),
            (_, false) => format!("Delete {n} files?"),
            (_, true) => format!("Delete {n} files permanently?"),
        };
        let size = crate::folder::human_size(bytes);
        let body = if forever {
            format!("{size} in all. No backup is kept: this can't be undone.")
        } else {
            format!("{size} in all. Each is backed up first.")
        };
        let me = cx.entity().downgrade();
        let ask = crate::ask::Ask::new(
            title,
            body,
            if forever {
                "Delete permanently"
            } else {
                "Delete"
            },
            move |_, cx| {
                let _ = me.update(cx, |this, cx| this.delete_now(picked.clone(), forever, cx));
            },
        )
        .icon(Icon::Trash);
        if forever { ask.danger() } else { ask }.show(cx);
    }

    /// The folder each searched folder gets for the groups moved into folders.
    fn to_check(&self) -> &'static str {
        match self.look {
            Look::Same => "Duplicates to check",
            Look::Pictures => "Similar pictures to check",
        }
    }

    /// Asks, then moves each group found, or only group `only`, into a folder of its own
    /// (`sort_now`).
    fn sort_into_folders(&mut self, only: Option<usize>, cx: &mut Context<Self>) {
        if let Some(when) = self.saved {
            self.note = Some((
                format!(
                    "These groups were found {}. Search again before moving: the files may have changed since.",
                    found_at(when)
                ),
                true,
            ));
            cx.notify();
            return;
        }
        let Some(all) = self.found.as_ref().map(|d| &d.groups) else {
            return;
        };
        let groups: Vec<Vec<Dupe>> = match only {
            Some(gi) => all.get(gi).into_iter().cloned().collect(),
            None => all.clone(),
        };
        let (g, n) = (groups.len(), groups.iter().map(Vec::len).sum::<usize>());
        if g == 0 {
            return;
        }
        let title = if g == 1 {
            format!("Move the {n} files of this group into a folder?")
        } else {
            format!("Move {n} files into {g} folders?")
        };
        let me = cx.entity().downgrade();
        crate::ask::Ask::new(
            title,
            format!(
                "Each group goes into a folder of its own (Group 001, Group 002…) inside a folder named {} in the folder it was found in. Undo puts them back.",
                self.to_check()
            ),
            "Move",
            move |_, cx| {
                let _ = me.update(cx, |this, cx| this.sort_now(groups.clone(), cx));
            },
        )
        .icon(Icon::Folder)
        .show(cx);
    }

    fn sort_now(&mut self, groups: Vec<Vec<Dupe>>, cx: &mut Context<Self>) {
        if self.deleting {
            return;
        }
        self.deleting = true;
        let folders: Vec<(String, String)> = self
            .folders
            .iter()
            .map(|f| (f.0.clone(), f.1.clone()))
            .collect();
        let (st, name) = (self.st.clone(), self.to_check());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move {
                    let stop = AtomicBool::new(false);
                    dupes::sort_into_folders(&st, &groups, &folders, name, &stop)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.deleting = false;
                for u in &r.undo {
                    let n = r.moved.len();
                    cx.emit(DupesEvent::Did(
                        format!("Moved {n} files into folders to check"),
                        u.clone(),
                    ));
                    for (src, dir) in u.folders() {
                        cx.emit(DupesEvent::Changed { src, dir });
                    }
                }
                let gone: Vec<(usize, String)> =
                    r.moved.iter().map(|(at, p, _)| (*at, p.clone())).collect();
                this.forget_files(&gone, cx);
                let words = format!(
                    "Moved {} file{} into folders named {} where they were found: search there to compare them again.",
                    gone.len(),
                    if gone.len() == 1 { "" } else { "s" },
                    this.to_check()
                );
                this.note = Some(match r.skipped.first() {
                    None => (words, false),
                    Some((file, why)) => (
                        format!("{words} {} weren't moved; the first, {file}: {why}", r.skipped.len()),
                        true,
                    ),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn delete_now(&mut self, picked: Vec<(usize, String)>, forever: bool, cx: &mut Context<Self>) {
        if self.deleting {
            return;
        }
        self.deleting = true;
        let folders = self.folders.clone();
        let st = self.st.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (gone, undo, error) = cx
                .background_executor()
                .spawn(async move {
                    let mut gone: Vec<(usize, String)> = vec![];
                    let mut undo: HashMap<String, Vec<(String, bool, Option<String>)>> =
                        HashMap::new();
                    let mut error = None;
                    // The rules that run before a delete see each device's files at once.
                    let mut by_src: Vec<(String, Vec<String>)> = vec![];
                    for (at, path) in &picked {
                        let src = &folders[*at].0;
                        match by_src.iter_mut().find(|(s, _)| s == src) {
                            Some((_, ps)) => ps.push(path.clone()),
                            None => by_src.push((src.clone(), vec![path.clone()])),
                        }
                    }
                    for (src, paths) in &by_src {
                        let refused = st
                            .source(Some(src))
                            .and_then(|d| ferry_core::scripts::rules::before_delete(&d, paths));
                        if let Err(e) = refused {
                            return (gone, undo, Some(e));
                        }
                    }
                    for (at, path) in picked {
                        let src = &folders[at].0;
                        let done = st.source(Some(src)).and_then(|d| {
                            if forever {
                                d.remove_forever(&path).map(|()| None)
                            } else {
                                d.remove(&path)
                            }
                            .map_err(|e| e.to_string())
                        });
                        match done {
                            Ok(backup) => {
                                undo.entry(src.clone()).or_default().push((
                                    path.clone(),
                                    false,
                                    backup,
                                ));
                                gone.push((at, path));
                            }
                            Err(e) => {
                                error = Some(format!("{}: {e}", basename(&path)));
                                break;
                            }
                        }
                    }
                    (gone, undo, error)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.deleting = false;
                for (src, items) in undo {
                    let mut dirs: Vec<String> = items.iter().map(|x| dirname(&x.0)).collect();
                    dirs.sort();
                    dirs.dedup();
                    for dir in dirs {
                        cx.emit(DupesEvent::Changed {
                            src: src.clone(),
                            dir,
                        });
                    }
                    // Nothing to put back.
                    if forever {
                        continue;
                    }
                    let what = match (items.len(), this.look) {
                        (1, _) => basename(&items[0].0).to_string(),
                        (n, Look::Same) => format!("{n} duplicates"),
                        (n, Look::Pictures) => format!("{n} similar pictures"),
                    };
                    let place = this
                        .folders
                        .iter()
                        .find(|f| f.0 == src)
                        .map_or(String::new(), |f| f.2.clone());
                    cx.emit(DupesEvent::Did(
                        format!("Deleted {what} from {place}"),
                        Undo::Delete {
                            src: src.clone(),
                            items,
                        },
                    ));
                }
                this.forget_files(&gone, cx);
                let files = format!(
                    "{} file{}",
                    gone.len(),
                    if gone.len() == 1 { "" } else { "s" }
                );
                let words = if forever {
                    format!("Deleted {files} permanently.")
                } else {
                    format!(
                        "Deleted {files}. They're in Backups on {}.",
                        ferry_core::platform::COMPUTER
                    )
                };
                this.note = Some(match error {
                    None => (words, false),
                    Some(e) => (format!("{words} Then: {e}"), true),
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// Takes files deleted or moved away out of the results, and groups left with one file.
    fn forget_files(&mut self, gone: &[(usize, String)], cx: &mut Context<Self>) {
        if let Some(d) = &mut self.found {
            for g in &mut d.groups {
                g.retain(|x| !gone.contains(&(x.at, x.path.clone())));
            }
            // What's known of each group stays with it.
            let kept: Vec<bool> = d.groups.iter().map(|g| g.len() > 1).collect();
            let mut k = kept.iter();
            self.by_ai.retain(|_| *k.next().unwrap_or(&true));
            if let Some(c) = &mut self.changes {
                let mut k = kept.iter();
                c.changes.groups.retain(|_| *k.next().unwrap_or(&true));
                for g in &mut c.gone {
                    g.retain(|x| !gone.contains(&(x.at, x.path.clone())));
                }
            }
            d.groups.retain(|g| g.len() > 1);
        }
        if let Some(p) = self.pictures.as_mut().map(Arc::make_mut) {
            p.forget(gone);
        }
        // Deleted here, they're no change the next search should report.
        if let Some((_, b)) = &mut self.before {
            Arc::make_mut(b).forget(gone);
        }
        if let Some((_, b)) = &mut self.same_before {
            for g in &mut Arc::make_mut(b).groups {
                g.retain(|x| !gone.contains(&(x.at, x.path.clone())));
            }
        }
        self.save_last(cx);
        self.chosen.retain(|x| !gone.contains(x));
        self.rows_again();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.stop(cx);
        cx.emit(DupesEvent::Close);
    }

    /// Where the file previewed is among the groups listed: (group, place in it).
    fn peek_place(&self) -> Option<(usize, usize)> {
        let (key, _) = self.peek.as_ref()?;
        self.listed_groups()?
            .iter()
            .enumerate()
            .find_map(|(gi, g)| {
                g.iter()
                    .position(|f| f.at == key.0 && f.path == key.1)
                    .map(|fi| (gi, fi))
            })
    }

    /// The device and path of file `fi` of group `gi`.
    fn file_at(&self, gi: usize, fi: usize) -> Option<(String, String)> {
        let f = self.listed_groups()?.get(gi)?.get(fi)?;
        Some((self.folders[f.at].0.clone(), f.path.clone()))
    }

    /// Shows file `fi` of group `gi` in its folder, in a new tab.
    fn show_in_tab(&mut self, gi: usize, fi: usize, cx: &mut Context<Self>) {
        if let Some((src, path)) = self.file_at(gi, fi) {
            cx.emit(DupesEvent::ShowInTab { src, path });
        }
    }

    /// A file's menu: its folder, here or in a new tab, then its preview.
    fn file_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (at, gi, fi) = self.menu?;
        let (src, path) = self.file_at(gi, fi)?;
        let t = theme(cx);
        // A file chosen deletes with the others chosen, as a folder's selection does; another,
        // alone. The groups gone are only to look at.
        let key = self
            .listed_groups()
            .and_then(|gs| gs.get(gi)?.get(fi))
            .map(|f| (f.at, f.path.clone()))?;
        let on_page = self.chosen_on_page();
        let with_chosen = on_page.contains(&key) && on_page.len() > 1;
        let can_delete = self.listed != Listed::Gone && self.stop.is_none() && !self.deleting;
        let only = (!with_chosen).then_some(key);
        let only2 = only.clone();
        let n = on_page.len();
        let (del, del_forever) = if with_chosen {
            (
                format!("Delete {n} chosen…"),
                format!("Delete {n} chosen permanently…"),
            )
        } else {
            ("Delete…".to_string(), "Delete permanently…".to_string())
        };
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.menu = None;
            cx.notify();
        };
        let m = crate::widgets::menu_box(t)
            .child(crate::widgets::menu_item(
                "dupe-menu-peek",
                Icon::Eye,
                "Preview",
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    this.peek_at(gi, fi, cx)
                }),
            ))
            .child(crate::widgets::separator(t))
            .child(crate::widgets::menu_item(
                "dupe-menu-show",
                Icon::Folder,
                "Show in its folder",
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    cx.emit(DupesEvent::Show {
                        src: src.clone(),
                        path: path.clone(),
                    })
                }),
            ))
            .child(crate::widgets::menu_item(
                "dupe-menu-tab",
                Icon::NewTab,
                "Open its folder in a new tab",
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    this.show_in_tab(gi, fi, cx)
                }),
            ))
            .child(crate::widgets::separator(t))
            .child(crate::widgets::menu_item(
                "dupe-menu-delete",
                Icon::Trash,
                del,
                crate::pane::keys("⌘⌫", "Delete"),
                can_delete,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    this.delete(false, only.clone(), cx)
                }),
            ))
            .child(crate::widgets::menu_item(
                "dupe-menu-forever",
                Icon::Trash,
                del_forever,
                crate::pane::keys("⇧⌫", "Shift+Delete"),
                can_delete,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    this.delete(true, only2.clone(), cx)
                }),
            ));
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    m.id("dupe-menu")
                        .role(gpui::Role::Menu)
                        .occlude()
                        .on_mouse_down_out(cx.listener(move |this, _, _, cx| close(this, cx))),
                ),
            )
            .with_priority(1),
        )
    }

    /// Chooses every file of group `gi` but the one it would keep (`keeper`), or, with `none`,
    /// none of them.
    fn choose_in_group(&mut self, gi: usize, none: bool, cx: &mut Context<Self>) {
        let Some(g) = self.found.as_ref().and_then(|d| d.groups.get(gi)) else {
            return;
        };
        let k = keeper(g, &self.folders, self.look, self.keep_by);
        for (i, x) in g.iter().enumerate() {
            let key = (x.at, x.path.clone());
            if none || i == k {
                self.chosen.remove(&key);
            } else {
                self.chosen.insert(key);
            }
        }
        cx.notify();
    }

    /// The button left of a group's line, for its menu (`group_menu`). The groups gone are only
    /// to look at: none.
    fn group_button(&self, gi: usize, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if self.listed == Listed::Gone || self.stop.is_some() {
            return None;
        }
        Some(
            icon_button(
                ("dupe-group-menu", gi),
                Icon::Menu,
                "This group",
                true,
                theme(cx),
                cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.group_menu = Some((ev.position(), gi));
                    cx.notify();
                }),
            )
            .into_any_element(),
        )
    }

    fn group_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (at, gi) = self.group_menu?;
        let t = theme(cx);
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.group_menu = None;
            cx.notify();
        };
        let m = crate::widgets::menu_box(t)
            .child(crate::widgets::menu_item(
                "dupe-group-keep",
                Icon::Check,
                "Keep one, choose the rest",
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    this.choose_in_group(gi, false, cx)
                }),
            ))
            .child(crate::widgets::menu_item(
                "dupe-group-clear",
                Icon::Clear,
                "Choose none",
                "",
                true,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    this.choose_in_group(gi, true, cx)
                }),
            ))
            .child(crate::widgets::separator(t))
            .child(crate::widgets::menu_item(
                "dupe-group-move",
                Icon::Folder,
                "Move into a folder…",
                "",
                !self.deleting,
                t,
                cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    this.sort_into_folders(Some(gi), cx)
                }),
            ));
        Some(
            gpui::deferred(
                gpui::anchored().position(at).snap_to_window().child(
                    m.id("dupe-group-menu")
                        .role(gpui::Role::Menu)
                        .occlude()
                        .on_mouse_down_out(cx.listener(move |this, _, _, cx| close(this, cx))),
                ),
            )
            .with_priority(1),
        )
    }

    /// Previews file `fi` of group `gi` beside the groups; ← and → step through its group.
    fn peek_at(&mut self, gi: usize, fi: usize, cx: &mut Context<Self>) {
        let Some(g) = self.listed_groups().and_then(|gs| gs.get(gi)).cloned() else {
            return;
        };
        let Some(f) = g.get(fi) else {
            return;
        };
        let src = &self.folders[f.at].0;
        let dev = match self.st.source(Some(src)) {
            Ok(d) => d,
            Err(e) => {
                self.note = Some((e, true));
                cx.notify();
                return;
            }
        };
        let entry = |f: &Dupe| ferry_core::device::Entry {
            name: f.name.clone(),
            path: f.path.clone(),
            size: f.size,
            mtime: f.mtime,
            ..Default::default()
        };
        // Read ahead: its neighbours in the group, on the same device.
        let near: Vec<_> = [fi.checked_sub(1), Some(fi + 1)]
            .into_iter()
            .flatten()
            .filter_map(|j| g.get(j))
            .filter(|x| self.folders[x.at].0 == *src)
            .map(entry)
            .collect();
        let pv = match &self.peek {
            Some((_, pv)) => pv.clone(),
            None => {
                let pv = cx.new(crate::preview::Preview::new);
                cx.subscribe(&pv, |this, _, ev: &crate::preview::PreviewEvent, cx| {
                    use crate::preview::PreviewEvent as Ev;
                    let Some((gi, fi)) = this.peek_place() else {
                        return;
                    };
                    match ev {
                        Ev::Step(by) => {
                            if let Some(to) = fi.checked_add_signed(*by) {
                                this.peek_at(gi, to, cx)
                            }
                        }
                        Ev::GoTo(place) => {
                            if let Some(to) = place.checked_sub(1) {
                                this.peek_at(gi, to, cx)
                            }
                        }
                        _ => {}
                    }
                })
                .detach();
                pv
            }
        };
        let (key, e, place) = (dev.key(), entry(f), (fi + 1, g.len()));
        pv.update(cx, |p, cx| {
            p.show(key, dev, Some(e), cx);
            p.set_near(near, Some(place), (0, vec![]), cx);
        });
        self.peek = Some(((f.at, f.path.clone()), pv));
        cx.notify();
    }

    /// The preview's keys: close it, else preview the file last clicked (or the first listed).
    fn toggle_peek(&mut self, cx: &mut Context<Self>) {
        if self.peek.is_some() {
            self.close_peek(cx);
            return;
        }
        let Some(gs) = self.listed_groups() else {
            return;
        };
        let at = self.cursor.as_ref().and_then(|key| {
            gs.iter().enumerate().find_map(|(gi, g)| {
                let fi = g.iter().position(|x| x.at == key.0 && x.path == key.1)?;
                Some((gi, fi))
            })
        });
        let first = self.rows.first().map(|r| match *r {
            Row::Group(gi) | Row::Head(gi) => (gi, 0),
            Row::File(gi, fi) => (gi, fi),
        });
        if let Some((gi, fi)) = at.or(first) {
            self.peek_at(gi, fi, cx);
        }
    }

    fn close_peek(&mut self, cx: &mut Context<Self>) {
        self.peek = None;
        cx.notify();
    }

    /// The preview beside the groups, with what it shows and its place in its group.
    fn peek_side(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let ((at, path), pv) = self.peek.as_ref()?;
        let t = theme(cx);
        let place = match self.peek_place() {
            Some((gi, fi)) => {
                let n = self.listed_groups().map_or(0, |gs| gs[gi].len());
                format!("{} of {n} in its group", fi + 1)
            }
            None => "No longer in a group".into(),
        };
        let shown = ferry_core::platform::shown_on(&self.folders[*at].0, path);
        Some(
            div()
                .w(gpui::relative(0.45))
                .flex_none()
                .h_full()
                .flex()
                .flex_col()
                .border_l_1()
                .border_color(t.line)
                .child(
                    div()
                        .h(px(32.))
                        .px_2()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .border_b_1()
                        .border_color(t.line)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .child(SharedString::from(shown)),
                        )
                        .child(div().text_xs().text_color(t.muted).child(place))
                        .child(icon_button(
                            "dupes-peek-close",
                            Icon::Close,
                            "Close the preview",
                            true,
                            t,
                            cx.listener(|this, _, _, cx| this.close_peek(cx)),
                        )),
                )
                .child(div().flex_1().min_h_0().child(pv.clone()))
                .into_any_element(),
        )
    }

    /// A group of similar pictures: a heading, then a tile for each, the keeper first.
    fn group_row(
        &self,
        i: usize,
        gi: usize,
        g: &[Dupe],
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = theme(cx);
        let k = keeper(g, &self.folders, self.look, self.keep_by);
        let freed: u64 = g
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != k)
            .map(|(_, x)| x.size)
            .sum();
        let several = self.folders.len() > 1;
        div()
            .id(("dupe-row", i))
            .w_full()
            .h(px(GROUP_H))
            .px_3()
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .h(px(28.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .text_color(t.muted)
                    .children(self.group_button(gi, cx))
                    .child(format!(
                        "{} pictures alike{}; {} could be freed{}",
                        g.len(),
                        if self.by_ai.get(gi).copied().unwrap_or(false) {
                            ", with crops or edits the AI found"
                        } else {
                            ""
                        },
                        crate::folder::human_size(freed),
                        self.change_words(gi)
                    )),
            )
            .child(
                div()
                    .id(("dupe-tiles", gi))
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .pb_2()
                    .overflow_x_scroll()
                    // The wheel scrolls the list; a sideways scroll, Shift and the wheel, or the bar
                    // under the tiles scrolls them.
                    .wheel_on_axis()
                    .children(g.iter().enumerate().map(|(fi, f)| {
                        let key = (f.at, f.path.clone());
                        let on = self.chosen.contains(&key);
                        let (_, _, label) = &self.folders[f.at];
                        let size = match self.pixels.get(&key) {
                            Some(&(w, h)) if w > 0 => {
                                format!("{w}×{h} · {}", crate::folder::human_size(f.size))
                            }
                            _ => crate::folder::human_size(f.size),
                        };
                        let picture = match self.thumbs.get(&key) {
                            Some(Some(img)) => {
                                let s = img.size(0);
                                let (w, h) = (s.width.0.max(1) as f32, s.height.0.max(1) as f32);
                                let z = ((TILE_W - 8.) / w).min((PICTURE_H - 8.) / h);
                                gpui::img(gpui::ImageSource::Render(img.clone()))
                                    .w(px((w * z).round()))
                                    .h(px((h * z).round()))
                                    .into_any_element()
                            }
                            Some(None) => gpui::svg()
                                .path(Icon::File.path())
                                .size(px(40.))
                                .text_color(t.muted)
                                .into_any_element(),
                            None => div().into_any_element(),
                        };
                        div()
                            .id(SharedString::from(format!("dupe-tile-{}-{}", f.at, f.path)))
                            .named(
                                gpui::Role::ListBoxOption,
                                ferry_core::device::basename(&f.path).to_string(),
                            )
                            .aria_selected(on)
                            .w(px(TILE_W))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .rounded(crate::theme::size::r6())
                            .border_1()
                            .border_color(if on { t.accent } else { t.line })
                            .when(on, |d| d.bg(t.selected))
                            .when(!on, |d| d.hover(|s| s.bg(t.hover)))
                            .cursor_pointer()
                            .child(
                                div()
                                    .relative()
                                    .h(px(PICTURE_H))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(picture)
                                    .child(div().absolute().top_1().left_1().child(self.check(
                                        key.clone(),
                                        on,
                                        cx,
                                    )))
                                    .when(fi == k && !on, |d| {
                                        d.child(
                                            div()
                                                .absolute()
                                                .top_1()
                                                .right_1()
                                                .px_1()
                                                .rounded(crate::theme::size::r6())
                                                .bg(t.accent)
                                                .text_xs()
                                                .text_color(t.bg)
                                                .child("Keep"),
                                        )
                                    }),
                            )
                            .child(
                                div().px_1().flex().flex_row().items_center().gap_1().child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .text_xs()
                                                .truncate()
                                                .child(SharedString::from(f.name.clone())),
                                        )
                                        .child(
                                            div().text_xs().truncate().text_color(t.muted).child(
                                                if several {
                                                    format!("{size} · {label}")
                                                } else {
                                                    size
                                                },
                                            ),
                                        ),
                                ),
                            )
                            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                                if ev.modifiers().shift {
                                    this.choose_to(key.clone(), cx);
                                } else {
                                    this.click_file(key.clone(), gi, fi, ev.click_count(), cx)
                                }
                            }))
                            .on_mouse_down(
                                gpui::MouseButton::Right,
                                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.menu = Some((ev.position, gi, fi));
                                    cx.notify();
                                }),
                            )
                    }))
                    .scrollbars(),
            )
            .into_any_element()
    }

    fn bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let searching = self.stop.is_some();
        let chosen = chosen_model(cx);
        let have = similar::AI_BUILT && similar::have_model(chosen);
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(t.line)
            .children(
                self.folders
                    .iter()
                    .enumerate()
                    .map(|(i, (src, dir, label))| {
                        let on = self.use_folder[i];
                        div()
                            .id(("dupe-folder", i))
                            .check_named(
                                format!("{} on {label}", ferry_core::platform::shown_on(src, dir)),
                                on,
                            )
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .child(check_box(on, t))
                            .child(format!(
                                "{} on {label}",
                                ferry_core::platform::shown_on(src, dir)
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.use_folder[i] = !this.use_folder[i];
                                this.show_last(cx);
                                cx.notify();
                            }))
                    }),
            )
            .child(div().w_full())
            .when(self.look == Look::Same, |d| {
                d.child(self.drop_button(Choice::MinSize, None, cx))
            })
            .when(self.look == Look::Pictures, |d| {
                let close = closeness_tip(self.closeness);
                d.child(self.drop_button(Choice::Closeness, Some(close), cx))
                    .when(similar::AI_BUILT, |d| {
                        let model = self.pictures.as_ref().map_or(chosen, |p| p.model);
                        let tip = likeness_tip(self.likeness, model, have);
                        d.child(self.drop_button(Choice::Likeness, Some(tip), cx))
                    })
            })
            .child(if searching {
                word_button(
                    "dupes-stop",
                    Some(Icon::Stop),
                    "Stop",
                    false,
                    t,
                    cx.listener(|this, _, _, cx| this.stop(cx)),
                )
                .into_any_element()
            } else {
                word_button(
                    "dupes-find",
                    Some(Icon::Search),
                    "Find",
                    true,
                    t,
                    cx.listener(|this, _, _, cx| this.search(cx)),
                )
                .into_any_element()
            })
    }

    /// Choice `c`'s options, the one chosen, and the words before it on its button.
    fn options(&self, c: Choice, cx: &App) -> (Vec<SharedString>, usize, &'static str) {
        match c {
            Choice::Keep => (
                KEEP_BY.iter().map(|(_, l)| (*l).into()).collect(),
                KEEP_BY
                    .iter()
                    .position(|k| k.0 == self.keep_by)
                    .unwrap_or(0),
                "Keep: ",
            ),
            Choice::Look => (
                vec!["Same content".into(), "Similar pictures".into()],
                (self.look == Look::Pictures) as usize,
                "",
            ),
            Choice::MinSize => (
                MIN_SIZES.iter().map(|(l, _)| (*l).into()).collect(),
                self.min,
                "Size: ",
            ),
            Choice::Closeness => (
                CLOSENESS
                    .iter()
                    .map(|(l, bits)| format!("{l} (up to {bits} bits apart)").into())
                    .collect(),
                self.closeness,
                "Closeness: ",
            ),
            Choice::Likeness => {
                let model = self.pictures.as_ref().map_or(chosen_model(cx), |p| p.model);
                let options = LIKENESS
                    .iter()
                    .enumerate()
                    .map(|(i, l)| match likeness(i, model) {
                        Some(x) if i != SAME_PHOTO => {
                            format!("{l} ({:.0}% alike)", x * 100.).into()
                        }
                        Some(_) => format!("{l} (checked pixel for pixel)").into(),
                        None => (*l).into(),
                    })
                    .collect();
                (options, self.likeness, "AI: ")
            }
        }
    }

    fn pick(&mut self, c: Choice, i: usize, cx: &mut Context<Self>) {
        match c {
            Choice::Look => {
                let look = if i == 0 { Look::Same } else { Look::Pictures };
                self.set_look(look, cx)
            }
            Choice::MinSize => {
                self.min = i;
                self.show_last(cx);
                cx.notify();
            }
            Choice::Closeness => self.set_closeness(i, cx),
            Choice::Likeness => self.set_likeness(i, cx),
            // Picked, it keeps that way at once.
            Choice::Keep => {
                self.keep_by = KEEP_BY[i].0;
                self.keep_one(cx)
            }
        }
    }

    /// A choice's button: what's chosen, and ⌄; a click opens its dropdown.
    fn drop_button(
        &self,
        c: Choice,
        tip: Option<String>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let t = theme(cx);
        let (options, now, before) = self.options(c, cx);
        // The option's name alone, without what's in brackets.
        let name = options[now]
            .split(" (")
            .next()
            .unwrap_or_default()
            .to_string();
        div()
            .id(("dupes-drop", c as usize))
            .named(gpui::Role::Button, format!("{before}{name}"))
            .reached()
            .flex_none()
            .px_2()
            .h(px(24.))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .rounded(crate::theme::size::r6())
            .border_1()
            .border_color(t.line_strong)
            .hover(|s| s.bg(t.hover))
            .cursor_pointer()
            .child(div().text_color(t.muted).child(before))
            .child(name)
            .child(icon(Icon::Down, t.muted))
            .when_some(tip, |d, tip| {
                d.tooltip(move |_, cx| crate::widgets::Tip::view(tip.clone().into(), cx))
            })
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                this.drop = Some((ev.position(), c));
                cx.notify();
            }))
            .into_any_element()
    }

    /// The dropdown open, if one is.
    fn dropdown(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (at, c) = self.drop?;
        let (options, now, _) = self.options(c, cx);
        let (me, me2) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(crate::widgets::dropdown(
            "dupes-dropdown",
            at,
            options,
            now,
            theme(cx),
            1,
            move |i, _, cx| {
                let _ = me.update(cx, |this, cx| this.pick(c, i, cx));
            },
            move |_, cx| {
                let _ = me2.update(cx, |this, cx| {
                    this.drop = None;
                    cx.notify();
                });
            },
        ))
    }

    fn summary(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let t = theme(cx);
        let searching = self.stop.is_some();
        let d = self.found.as_ref()?;
        // All but the one each group would keep.
        let extra: u64 = d
            .groups
            .iter()
            .map(|g| {
                let k = keeper(g, &self.folders, self.look, self.keep_by);
                g.iter()
                    .enumerate()
                    .filter(|(i, _)| *i != k)
                    .map(|(_, x)| x.size)
                    .sum::<u64>()
            })
            .sum();
        let n = |n: u32| n.to_string();
        let mut words = match (self.look, d.groups.is_empty()) {
            (Look::Same, true) => format!("No duplicates among {} files.", n(d.files)),
            (Look::Same, false) => format!(
                "{} groups of the same files among {} looked at; the extra copies take {}.",
                d.groups.len(),
                n(d.files),
                crate::folder::human_size(extra)
            ),
            (Look::Pictures, true) => {
                format!("No similar pictures among {}.", n(d.files))
            }
            (Look::Pictures, false) => format!(
                "{} pictures, {} groups; {} could be freed.",
                n(d.files),
                d.groups.len(),
                crate::folder::human_size(extra)
            ),
        };
        if let Some(p) = self.pictures.as_ref().filter(|p| p.unread > 0) {
            words += &format!(" {} couldn't be read.", n(p.unread));
        }
        if let Some(when) = self.saved {
            words += &format!(
                " Found {}: search again to bring it up to date and see what changed.",
                found_at(when)
            );
        }
        if let (Some(when), Some(c)) = (self.before_when(), &self.changes) {
            words += &since(&c.changes, when);
        }
        if searching {
            words += " Found so far: more may come, and groups may still change.";
        } else if !d.complete {
            words += " The search stopped early, so there may be more.";
        }
        if d.from_index {
            words += " The files came from Ferry Service's index.";
        }
        if let Some(took) = self.took {
            let read = self
                .pictures
                .as_ref()
                .map(|p| format!(", {} read now", n(p.read)))
                .unwrap_or_default();
            words += &format!(" ({:.1} s{read})", took.as_secs_f64());
        }
        let n = self.chosen_on_page().len();
        Some(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(t.line)
                .child(div().flex_1().text_color(t.muted).child(words))
                .when_some(self.changes.as_ref().filter(|_| !searching), |b, c| {
                    let changed = c.changes.groups.len() - c.changes.count(similar::Change::Same);
                    let options = [
                        (Listed::All, "All groups".to_string()),
                        (Listed::Changed, format!("New or changed ({changed})")),
                        (Listed::Gone, format!("No longer groups ({})", c.gone.len())),
                    ];
                    b.children(options.into_iter().map(|(l, label)| {
                        chip(("dupes-listed", l as usize), &label, self.listed == l, cx)
                            .on_click(cx.listener(move |this, _, _, cx| this.set_listed(l, cx)))
                    }))
                })
                .when(!d.groups.is_empty() && !searching, |b| {
                    let way = KEEP_BY
                        .iter()
                        .find(|k| k.0 == self.keep_by)
                        .map_or("", |k| k.1)
                        .to_lowercase();
                    b.child(crate::widgets::word_split_button(
                        "dupes-keep",
                        Icon::Check,
                        "Keep",
                        format!(
                            "Keep the {way} file in each group on this page, and choose the others"
                        ),
                        "Which file to keep",
                        t,
                        cx.listener(|this, _, _, cx| this.keep_one(cx)),
                        cx.listener(|this, ev: &gpui::ClickEvent, _, cx| {
                            this.drop = Some((ev.position(), Choice::Keep));
                            cx.notify();
                        }),
                    ))
                    .child(word_button(
                        "dupes-clear",
                        Some(Icon::Clear),
                        "Choose none",
                        false,
                        t,
                        cx.listener(|this, _, _, cx| {
                            this.chosen.clear();
                            cx.notify();
                        }),
                    ))
                })
                .when(!d.groups.is_empty() && !searching, |b| {
                    b.child(word_button(
                        "dupes-sort",
                        Some(Icon::Folder),
                        "Move to folders…",
                        false,
                        t,
                        cx.listener(|this, _, _, cx| {
                            if !this.deleting {
                                this.sort_into_folders(None, cx)
                            }
                        }),
                    ))
                })
                .when(n > 0 && !searching, |b| {
                    let label = if self.deleting {
                        "Deleting…".to_string()
                    } else {
                        format!("Delete {n}…")
                    };
                    b.child(crate::widgets::danger_word_button(
                        "dupes-delete",
                        Some(Icon::Trash),
                        label,
                        t,
                        cx.listener(|this, _, _, cx| {
                            if !this.deleting {
                                this.delete(false, None, cx)
                            }
                        }),
                    ))
                }),
        )
    }
}

impl Render for DupesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (id, place) = (cx.entity_id(), "Duplicates".to_string());
        self.teller.hand_on(id, &mut self.note, &place, cx);
        let t = theme(cx);
        let searching = self.stop.is_some();
        let progress = self.progress.lock().map(|p| p.clone()).unwrap_or_default();
        let n = self.rows.len();
        let peek_side = self.peek_side(cx);
        div()
            .track_focus(&self.focus)
            .key_context("Duplicates")
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                // Escape closes a dropdown or menu open.
                if ev.keystroke.key == "escape"
                    && (this.drop.is_some() || this.menu.is_some() || this.group_menu.is_some())
                {
                    (this.drop, this.menu, this.group_menu) = (None, None, None);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &crate::pane::keys::TogglePreview, _, cx| {
                this.toggle_peek(cx)
            }))
            .on_action(cx.listener(|this, _: &DeleteChosen, _, cx| {
                if !this.deleting && this.listed != Listed::Gone {
                    this.delete(false, None, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &DeleteChosenForever, _, cx| {
                if !this.deleting && this.listed != Listed::Gone {
                    this.delete(true, None, cx)
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(40.))
                    .border_b_1()
                    .border_color(t.line)
                    .child(icon(Icon::Copy, t.muted))
                    .child(div().text_base().child("Find duplicates"))
                    .child(self.drop_button(Choice::Look, None, cx))
                    .child(div().text_xs().text_color(t.muted).child(match self.look {
                        Look::Same => "Files with the same content, compared byte for byte.",
                        Look::Pictures => {
                            "Pictures that look the same: resized, recompressed, converted or lightly edited."
                        }
                    }))
                    .child(div().flex_1())
                    .child(icon_button(
                        "dupes-close",
                        Icon::Close,
                        "Close",
                        true,
                        t,
                        cx.listener(|this, _, _, cx| this.close(cx)),
                    )),
            )
            .child(self.bar(cx))
            .when(searching || self.grouping, |d| {
                let words = if searching { progress } else { "Grouping…".into() };
                d.child(div().px_3().py_1().text_color(t.muted).child(words))
            })
            .children(self.summary(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(if n == 0 {
                div()
                    .p_4()
                    .text_color(t.muted)
                    .child(match (self.found.is_none() && !searching, self.look) {
                        (true, Look::Same) => "Pick the folders and the smallest size, then Find.",
                        (true, Look::Pictures) => {
                            "Pick the folders and how close pictures must be, then Find. With the AI model, crops, mirrors and edits are found too."
                        }
                        _ => "",
                    })
                    .into_any_element()
            } else {
                uniform_list(
                    "dupes",
                    n,
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        let t = theme(cx);
                        if this.found.is_none() {
                            return vec![];
                        }
                        let out = range
                            .map(|i| match this.rows[i] {
                                Row::Group(gi) => {
                                    let Some(g) =
                                        this.listed_groups().and_then(|gs| gs.get(gi)).cloned()
                                    else {
                                        return div().into_any_element();
                                    };
                                    for f in &g {
                                        this.want_thumb(f, cx);
                                    }
                                    this.group_row(i, gi, &g, cx)
                                }
                                Row::Head(gi) => {
                                    let Some(g) = this.listed_groups().and_then(|gs| gs.get(gi))
                                    else {
                                        return div().into_any_element();
                                    };
                                    let words = format!(
                                        "{} copies, {} each{}",
                                        g.len(),
                                        crate::folder::human_size(g[0].size),
                                        this.change_words(gi)
                                    );
                                    div()
                                        .id(("dupe-row", i))
                                        .w_full()
                                        .h(px(28.))
                                        .px_3()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_1()
                                        .text_xs()
                                        .text_color(t.muted)
                                        .children(this.group_button(gi, cx))
                                        .child(words)
                                        .into_any_element()
                                }
                                Row::File(gi, fi) => {
                                    let Some(f) = this
                                        .listed_groups()
                                        .and_then(|gs| gs.get(gi))
                                        .and_then(|g| g.get(fi))
                                    else {
                                        return div().into_any_element();
                                    };
                                    let key = (f.at, f.path.clone());
                                    let on = this.chosen.contains(&key);
                                    let (src, top, label) = &this.folders[f.at];
                                    // Within the folder looked in, as the whole path is long.
                                    let shown = f
                                        .path
                                        .strip_prefix(top.trim_end_matches('/'))
                                        .and_then(|p| p.strip_prefix('/'))
                                        .unwrap_or(&f.path);
                                    let shown = ferry_core::platform::shown_on(src, shown);
                                    div()
                                        .id(("dupe-row", i))
.named(gpui::Role::ListBoxOption, shown.clone()).aria_selected(on)
                                        .w_full()
                                        .h(px(28.))
                                        .px_3()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_2()
                                        .border_b_1()
                                        .border_color(t.line)
                                        .when(on, |d| d.bg(t.selected))
                                        .when(!on, |d| d.hover(|s| s.bg(t.hover)))
                                        .child(this.check(key.clone(), on, cx))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .child(SharedString::from(shown)),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(t.muted)
                                                .child(label.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(t.muted)
                                                .child(crate::folder::date(f.mtime)),
                                        )
                                        .on_click(cx.listener(
                                            move |this, ev: &gpui::ClickEvent, _, cx| {
                                                if ev.modifiers().shift {
                                                    this.choose_to(key.clone(), cx);
                                                } else {
                                                    this.click_file(
                                                        key.clone(),
                                                        gi,
                                                        fi,
                                                        ev.click_count(),
                                                        cx,
                                                    )
                                                }
                                            },
                                        ))
                                        .on_mouse_down(
                                            gpui::MouseButton::Right,
                                            cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.menu = Some((ev.position, gi, fi));
                cx.notify();
            }),
                                        )
                                        .into_any_element()
                                }
                            })
                            .collect::<Vec<_>>();
                        this.pump_thumbs(cx);
                        out
                    }),
                )
                .flex_1()
                .scrollbars()
                .into_any_element()
            })
            .children(self.pages(cx)))
            .children(peek_side))
            .children(self.file_menu(cx))
            .children(self.group_menu(cx))
            .children(self.dropdown(cx))
    }
}

/// A choice among a few, as a rounded word.
fn chip(
    id: impl Into<gpui::ElementId>,
    label: &str,
    on: bool,
    cx: &mut Context<DupesView>,
) -> gpui::Stateful<gpui::Div> {
    let t = theme(cx);
    div()
        .id(id)
        .px_2()
        .h(px(24.))
        .flex()
        .items_center()
        .rounded(crate::theme::size::r6())
        .border_1()
        .border_color(if on { t.accent } else { t.line_strong })
        .when(on, |d| d.bg(t.selected))
        .cursor_pointer()
        .child(label.to_string())
}

/// `groups` of `p`'s pictures as the panel lists them, their folders mapped to all the panel's.
/// Whether each group has a picture the AI model added: one that's no copy of any other in its
/// group by their hashes (`similar::is_copy`).
fn ai_found(p: &Pictures, groups: &[Vec<usize>], closeness: u32) -> Vec<bool> {
    groups
        .iter()
        .map(|g| {
            g.iter().any(|&a| {
                !g.iter()
                    .any(|&b| a != b && similar::is_copy(&p.all, closeness, a, b))
            })
        })
        .collect()
}

/// `groups` of `p` in the order of the groups shown before (`was`) that hold one of their
/// pictures, the new ones after those in their own order: a search's groups so far, so the rows
/// in view stay where they were as more are found.
fn in_place(was: Option<&Dupes>, p: &Pictures, groups: Vec<Vec<usize>>) -> Vec<Vec<usize>> {
    let Some(was) = was else { return groups };
    let place: HashMap<(usize, &str), usize> = was
        .groups
        .iter()
        .enumerate()
        .flat_map(|(gi, g)| g.iter().map(move |x| ((x.at, x.path.as_str()), gi)))
        .collect();
    let mut keyed: Vec<(usize, Vec<usize>)> = groups
        .into_iter()
        .map(|g| {
            let k = g
                .iter()
                .filter_map(|&i| {
                    let x = &p.all[i];
                    place.get(&(p.index[x.at], x.path.as_str())).copied()
                })
                .min()
                .unwrap_or(usize::MAX);
            (k, g)
        })
        .collect();
    keyed.sort_by_key(|(k, _)| *k);
    keyed.into_iter().map(|(_, g)| g).collect()
}

fn picture_groups(p: &Pictures, groups: &[Vec<usize>], complete: bool) -> Dupes {
    Dupes {
        groups: groups
            .iter()
            .map(|g| {
                g.iter()
                    .map(|&i| {
                        let x = &p.all[i];
                        Dupe {
                            at: p.index[x.at],
                            path: x.path.clone(),
                            name: x.name.clone(),
                            size: x.size,
                            mtime: x.mtime,
                        }
                    })
                    .collect()
            })
            .collect(),
        files: p.files,
        complete,
        from_index: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture whose finer hash differs from others' as much as its hash does.
    fn pic(path: &str, side: u32, size: u64, hash: u64) -> Picture {
        Picture {
            at: 0,
            path: path.into(),
            name: basename(path).into(),
            size,
            mtime: 0,
            w: side,
            h: side,
            hash,
            detail: [hash, 0, 0, 0],
        }
    }

    /// A panel in Similar pictures mode with five pictures found: b is 1 bit from a, c is 4,
    /// d is far from all of them, and e has a's hash but none of its detail.
    fn panel(cx: &mut gpui::TestAppContext) -> gpui::Entity<DupesView> {
        let view = cx.new(|cx| {
            DupesView::new(
                Arc::new(AppState::default()),
                vec![("pc".into(), "/p".into(), "Mac".into())],
                false,
                Look::Pictures,
                cx,
            )
        });
        view.update(cx, |v, _| {
            let all = vec![
                pic("/p/a.jpg", 1000, 300, 0),
                pic("/p/b.jpg", 4000, 900, 0b1),
                pic("/p/c.png", 500, 100, 0b1111),
                pic("/p/d.jpg", 4000, 900, u64::MAX),
                Picture {
                    detail: [0, u64::MAX, u64::MAX, 0],
                    ..pic("/p/e.png", 4000, 900, 0)
                },
            ];
            let pc = vec![true];
            let groups = similar::regroup(&pc, &all, CLOSENESS[v.closeness].1);
            let p = Pictures {
                all,
                pc,
                index: vec![0],
                looks: vec![],
                model: Model::Small,
                checked: HashMap::new(),
                files: 5,
                unread: 0,
                read: 5,
            };
            v.take_pictures(p, &groups, true);
        });
        view
    }

    fn paths(v: &DupesView) -> Vec<Vec<String>> {
        v.found.as_ref().map_or(vec![], |d| {
            d.groups
                .iter()
                .map(|g| g.iter().map(|x| x.path.clone()).collect())
                .collect()
        })
    }

    #[gpui::test]
    fn closeness_regroups_without_searching(cx: &mut gpui::TestAppContext) {
        let view = panel(cx);
        view.update(cx, |v, cx| {
            // Close (4 bits): a, b and c, the most pixels first; d and e alone aren't listed.
            assert_eq!(paths(v), vec![vec!["/p/b.jpg", "/p/a.jpg", "/p/c.png"]]);
            assert_eq!(v.rows, vec![Row::Group(0)]);
            v.chosen.insert((0, "/p/c.png".into()));
            v.set_closeness(0, cx);
            // Strict (2 bits): c drops out, and stops being chosen.
            assert_eq!(paths(v), vec![vec!["/p/b.jpg", "/p/a.jpg"]]);
            assert!(v.chosen.is_empty());
            assert!(v.stop.is_none(), "nothing was searched");
            v.set_closeness(1, cx);
            assert_eq!(paths(v).len(), 1);
            // Even Looser leaves e out: its detail is 128 bits from a's.
            v.set_closeness(3, cx);
            assert_eq!(paths(v), vec![vec!["/p/b.jpg", "/p/a.jpg", "/p/c.png"]]);
        });
    }

    #[gpui::test]
    fn groups_are_compared_with_the_last_search(cx: &mut gpui::TestAppContext) {
        let view = panel(cx);
        view.update(cx, |v, cx| {
            let now = v.pictures.clone().unwrap();
            // Before, a and b were alike, and so were x and y, since deleted.
            let mut before = (*now).clone();
            before.all = vec![
                pic("/p/a.jpg", 1000, 300, 0),
                pic("/p/b.jpg", 4000, 900, 0b1),
                pic("/p/x.jpg", 10, 1, u64::MAX),
                pic("/p/y.jpg", 10, 1, u64::MAX),
            ];
            v.before = Some((0, Arc::new(before)));
            v.set_closeness(0, cx);
            // Strict: b and a, as before.
            let c = v.changes.clone().unwrap().changes;
            assert_eq!(c.groups, vec![similar::Change::Same]);
            assert_eq!(c.gone, vec![1]);
            let gone = &v.changes.as_ref().unwrap().gone;
            assert_eq!(gone[0].len(), 2);
            assert_eq!(
                since(&c, 1_000_000_000),
                format!(
                    " Since the search on {}: 1 group gone.",
                    crate::folder::date(1_000_000_000)
                )
            );
            // Close: c joins them.
            v.set_closeness(1, cx);
            let c = v.changes.clone().unwrap().changes;
            assert_eq!(c.groups, vec![similar::Change::Changed]);
            assert_eq!(c.count(similar::Change::New), 0);
        });
    }

    #[test]
    fn a_kept_result_finds_its_folders_in_the_panels() {
        let folders: Vec<Place> = vec![
            ("pc".into(), "/a".into(), "Mac".into()),
            ("phone".into(), "/DCIM".into(), "Phone".into()),
            ("pc".into(), "/b".into(), "Mac".into()),
        ];
        let p = Pictures {
            all: vec![
                Picture {
                    at: 1,
                    ..pic("/b/x.jpg", 10, 1, 1)
                },
                pic("/DCIM/y.jpg", 10, 1, 1),
            ],
            pc: vec![false, true],
            index: vec![1, 2],
            looks: vec![(0, 1, 0.9)],
            model: Model::Base,
            checked: [((0, 1), true)].into_iter().collect(),
            files: 2,
            unread: 0,
            read: 2,
        };
        let last = to_last(&p, &folders, 7);
        assert_eq!(
            last_key(&p.index, &folders, false),
            last_key(&[2, 1], &folders, false)
        );
        // Opened again with the folders in another order.
        let moved: Vec<Place> = vec![folders[2].clone(), folders[1].clone()];
        let q = from_last(last.clone(), &moved).unwrap();
        assert_eq!(q.index, vec![1, 0]);
        assert_eq!((q.pc.clone(), q.all.clone()), (p.pc.clone(), p.all.clone()));
        assert_eq!(
            (q.looks.clone(), q.model, q.checked.clone()),
            (p.looks, p.model, p.checked)
        );
        // A folder no longer offered: nothing to show.
        assert!(from_last(last, &moved[..1]).is_none());
    }

    #[gpui::test]
    fn a_kept_result_is_not_deleted_from(cx: &mut gpui::TestAppContext) {
        let view = panel(cx);
        view.update(cx, |v, cx| {
            v.saved = Some(0);
            v.chosen.insert((0, "/p/c.png".into()));
            v.delete(false, None, cx);
            assert!(!v.deleting);
            assert!(
                v.note
                    .as_ref()
                    .is_some_and(|n| n.0.contains("Search again"))
            );
        });
    }

    #[gpui::test]
    fn the_ai_pairs_regroup_without_searching(cx: &mut gpui::TestAppContext) {
        let view = panel(cx);
        view.update(cx, |v, cx| {
            v.likeness = 0;
            if let Some(p) = v.pictures.as_mut().map(Arc::make_mut) {
                // d is far from a by its hashes; the AI sees them 0.95 alike.
                p.looks = vec![(0, 3, 0.95)];
            }
            v.set_closeness(1, cx);
            assert_eq!(v.by_ai, vec![false]);
            v.set_likeness(2, cx);
            assert!(v.stop.is_none(), "nothing was searched");
            assert_eq!(
                paths(v),
                vec![vec!["/p/b.jpg", "/p/d.jpg", "/p/a.jpg", "/p/c.png"]]
            );
            assert_eq!(v.by_ai, vec![true]);
            // Close asks for 0.97: d is left out again.
            v.set_likeness(1, cx);
            assert_eq!(paths(v), vec![vec!["/p/b.jpg", "/p/a.jpg", "/p/c.png"]]);
            assert_eq!(v.by_ai, vec![false]);
        });
    }

    #[gpui::test]
    fn same_photo_joins_the_pairs_checked_to_be_one(cx: &mut gpui::TestAppContext) {
        let view = panel(cx);
        view.update(cx, |v, cx| {
            if let Some(p) = v.pictures.as_mut().map(Arc::make_mut) {
                // d is far from a by its hashes; the AI sees them 0.95 alike, but they aren't
                // one photo.
                p.looks = vec![(0, 3, 0.95)];
                p.checked.insert((0, 3), false);
            }
            v.set_likeness(SAME_PHOTO, cx);
            assert!(v.stop.is_none(), "nothing left to check");
            assert_eq!(paths(v), vec![vec!["/p/b.jpg", "/p/a.jpg", "/p/c.png"]]);
            if let Some(p) = v.pictures.as_mut().map(Arc::make_mut) {
                p.checked.insert((0, 3), true);
            }
            v.set_closeness(1, cx);
            assert!(v.stop.is_none());
            assert_eq!(
                paths(v),
                vec![vec!["/p/b.jpg", "/p/d.jpg", "/p/a.jpg", "/p/c.png"]]
            );
            assert_eq!(v.by_ai, vec![true]);
        });
    }

    #[gpui::test]
    fn the_groups_listed_can_be_those_changed_or_gone(cx: &mut gpui::TestAppContext) {
        let view = panel(cx);
        view.update(cx, |v, cx| {
            let mut before = (**v.pictures.as_ref().unwrap()).clone();
            // Before: d and e were a group (now neither is in one); a, b and c are new.
            before.all = vec![
                pic("/p/d.jpg", 4000, 900, u64::MAX),
                pic("/p/e.png", 4000, 900, u64::MAX),
            ];
            v.before = Some((1_000_000_000, Arc::new(before)));
            v.set_closeness(1, cx);
            assert_eq!(v.rows, vec![Row::Group(0)]);
            v.set_listed(Listed::Changed, cx);
            assert_eq!(v.rows, vec![Row::Group(0)], "a new group is listed");
            v.set_listed(Listed::Gone, cx);
            assert_eq!(v.rows, vec![Row::Group(0)]);
            let gone: Vec<&str> = v.listed_groups().unwrap()[0]
                .iter()
                .map(|x| x.path.as_str())
                .collect();
            assert_eq!(gone, ["/p/d.jpg", "/p/e.png"]);
            assert_eq!(v.change_words(0), " · no longer a group");
            // Only to look at.
            v.flip((0, "/p/d.jpg".into()), cx);
            assert!(v.chosen.is_empty());
            // Before had the groups of now: nothing changed is listed.
            let same = (**v.pictures.as_ref().unwrap()).clone();
            v.before = Some((1_000_000_000, Arc::new(same)));
            v.set_closeness(1, cx);
            v.set_listed(Listed::Changed, cx);
            assert!(v.rows.is_empty());
            v.set_listed(Listed::All, cx);
            assert_eq!(v.rows, vec![Row::Group(0)]);
        });
    }

    #[test]
    fn the_pairs_checked_carry_over_to_files_unchanged() {
        let p = |all: Vec<Picture>| Pictures {
            all,
            pc: vec![true],
            index: vec![0],
            looks: vec![],
            model: Model::Small,
            checked: HashMap::new(),
            files: 0,
            unread: 0,
            read: 0,
        };
        let mut before = p(vec![
            pic("/p/a.jpg", 10, 1, 0),
            pic("/p/b.jpg", 10, 1, 0),
            pic("/p/c.jpg", 10, 1, 0),
        ]);
        before.checked = [((0, 1), true), ((0, 2), false), ((1, 2), true)]
            .into_iter()
            .collect();
        // Now in another order, and c changed (another size).
        let mut now = p(vec![
            pic("/p/c.jpg", 10, 2, 0),
            pic("/p/b.jpg", 10, 1, 0),
            pic("/p/a.jpg", 10, 1, 0),
        ]);
        carry_checked(&before, &mut now);
        assert_eq!(now.checked, [((1, 2), true)].into_iter().collect());
    }

    #[test]
    fn duplicates_kept_find_their_folders_and_changes() {
        let folders: Vec<Place> = vec![
            ("pc".into(), "/a".into(), "Mac".into()),
            ("pc".into(), "/b".into(), "Mac".into()),
        ];
        let d = |at, path: &str| Dupe {
            at,
            path: path.into(),
            name: basename(path).into(),
            size: 5,
            mtime: 0,
        };
        let dupes = |groups| Dupes {
            groups,
            files: 4,
            complete: true,
            from_index: false,
        };
        // Only /b searched: kept with it as folder 0.
        let was = dupes(vec![
            vec![d(1, "/b/x"), d(1, "/b/y")],
            vec![d(1, "/b/p"), d(1, "/b/q")],
        ]);
        let k = to_kept(&was, &[1], &folders, 3);
        assert_eq!(k.folders, vec![("pc".to_string(), "/b".to_string())]);
        assert_eq!(k.dupes.groups[0][0].at, 0);
        assert_eq!(from_kept(k, &folders), Some(was.clone()));
        let now = dupes(vec![vec![d(1, "/b/x"), d(1, "/b/y"), d(1, "/b/z")]]);
        let c = same_changes(&was, &now);
        assert_eq!(c.changes.groups, vec![similar::Change::Changed]);
        assert_eq!(c.gone, vec![was.groups[1].clone()]);
    }

    #[gpui::test]
    fn the_last_result_of_the_folders_is_shown(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("similar.sqlite");
        let folders: Vec<Place> = vec![("pc".into(), "/p".into(), "Mac".into())];
        let k = dupes::Kept {
            when: 1_000_000_000,
            folders: vec![("pc".into(), "/p".into())],
            dupes: Dupes {
                groups: vec![vec![
                    Dupe {
                        at: 0,
                        path: "/p/x".into(),
                        name: "x".into(),
                        size: 5,
                        mtime: 0,
                    },
                    Dupe {
                        at: 0,
                        path: "/p/y".into(),
                        name: "y".into(),
                        size: 5,
                        mtime: 0,
                    },
                ]],
                files: 2,
                complete: true,
                from_index: false,
            },
        };
        dupes::keep(&cache, false, MIN_SIZES[0].1, &k).unwrap();
        let p = Pictures {
            all: vec![pic("/p/a.jpg", 10, 1, 0), pic("/p/b.jpg", 10, 1, 1)],
            pc: vec![true],
            index: vec![0],
            looks: vec![],
            model: Model::Small,
            checked: HashMap::new(),
            files: 2,
            unread: 0,
            read: 2,
        };
        let key = last_key(&[0], &folders, false);
        similar::last::save(&cache, &key, &to_last(&p, &folders, 1_000_000_000)).unwrap();
        let view = cx.new(|cx| {
            DupesView::new(
                Arc::new(AppState::default()),
                folders.clone(),
                false,
                Look::Same,
                cx,
            )
        });
        view.update(cx, |v, cx| {
            v.cache = cache.clone();
            v.show_last(cx);
        });
        cx.run_until_parked();
        view.update(cx, |v, cx| {
            assert_eq!(v.saved, Some(1_000_000_000));
            assert_eq!(paths(v), vec![vec!["/p/x", "/p/y"]]);
            v.set_look(Look::Pictures, cx);
        });
        cx.run_until_parked();
        view.update(cx, |v, cx| {
            assert_eq!(v.saved, Some(1_000_000_000));
            assert_eq!(paths(v), vec![vec!["/p/a.jpg", "/p/b.jpg"]]);
            // Not this folder: nothing kept, so nothing shown.
            v.use_folder[0] = false;
            v.show_last(cx);
        });
        cx.run_until_parked();
        view.update(cx, |v, _| {
            assert_eq!(v.saved, None);
            assert!(v.found.is_none());
        });
    }

    #[gpui::test]
    fn a_click_previews_while_the_preview_is_open(cx: &mut gpui::TestAppContext) {
        let view = panel(cx);
        view.update(cx, |v, cx| {
            let a = (0, "/p/a.jpg".to_string());
            // Closed: a click picks, a double-click previews.
            v.click_file(a.clone(), 0, 1, 1, cx);
            assert!(v.chosen.contains(&a) && v.peek.is_none());
            // The double-click's second click undoes the first's pick.
            v.click_file(a.clone(), 0, 1, 2, cx);
            assert_eq!(v.peek_place(), Some((0, 1)));
            assert!(v.chosen.is_empty());
            // Open: a click previews and picks nothing.
            v.click_file((0, "/p/c.png".into()), 0, 2, 1, cx);
            assert_eq!(v.peek_place(), Some((0, 2)));
            assert!(v.chosen.is_empty());
        });
    }

    #[gpui::test]
    fn a_shift_click_chooses_every_file_between(cx: &mut gpui::TestAppContext) {
        let view = panel(cx);
        view.update(cx, |v, cx| {
            let files = v.page_files();
            assert_eq!(files.len(), 3, "{files:?}");
            // Nothing clicked before: it's picked alone.
            v.choose_to(files[1].clone(), cx);
            assert_eq!(v.chosen, HashSet::from([files[1].clone()]));
            v.chosen.clear();
            v.click_file(files[1].clone(), 0, 0, 1, cx);
            v.choose_to(files[0].clone(), cx);
            let want: HashSet<_> = files[..=1].iter().cloned().collect();
            assert_eq!(v.chosen, want);
            // From the same file again, the other way: those chosen stay chosen.
            v.choose_to(files[files.len() - 1].clone(), cx);
            assert_eq!(v.chosen, files.iter().cloned().collect::<HashSet<_>>());
        });
    }

    #[gpui::test]
    fn the_preview_key_previews_the_file_last_clicked(cx: &mut gpui::TestAppContext) {
        let view = panel(cx);
        view.update(cx, |v, cx| {
            // Nothing clicked: the first file listed.
            v.toggle_peek(cx);
            assert_eq!(v.peek_place(), Some((0, 0)));
            v.toggle_peek(cx);
            assert!(v.peek.is_none());
            v.click_file((0, "/p/c.png".into()), 0, 2, 1, cx);
            v.toggle_peek(cx);
            assert_eq!(v.peek_place(), Some((0, 2)));
        });
    }

    #[gpui::test]
    fn the_preview_keys_follow_settings(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut p = crate::settings::Prefs::default();
            assert_eq!(
                crate::keys::keys_of(&p, "preview"),
                ["secondary-p", "space"]
            );
            p.keys.insert("preview".into(), "f3".into());
            assert_eq!(crate::keys::keys_of(&p, "preview"), ["f3"]);
            crate::keys::bind_all(&p, cx);
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            let stack = [gpui::KeyContext::parse("Duplicates").unwrap()];
            let typed = |k: &'static str| {
                let k = gpui::Keystroke::parse(k).unwrap();
                let found = keymap.bindings_for_input(&[k], &stack).0;
                found.first().map(|b| b.action().name().to_string())
            };
            assert_eq!(typed("f3").as_deref(), Some("pane::TogglePreview"));
            assert_eq!(typed("space"), None);
        });
    }

    #[gpui::test]
    fn a_picture_previewed_steps_through_its_group(cx: &mut gpui::TestAppContext) {
        let view = panel(cx);
        let pv = view.update(cx, |v, cx| {
            assert_eq!(paths(v), vec![vec!["/p/b.jpg", "/p/a.jpg", "/p/c.png"]]);
            v.peek_at(0, 0, cx);
            assert_eq!(v.peek_place(), Some((0, 0)));
            v.peek.as_ref().unwrap().1.clone()
        });
        let step = |by, cx: &mut gpui::TestAppContext| {
            pv.update(cx, |_, cx| cx.emit(crate::preview::PreviewEvent::Step(by)));
            view.update(cx, |v, _| v.peek_place())
        };
        assert_eq!(step(1, cx), Some((0, 1)));
        assert_eq!(step(1, cx), Some((0, 2)));
        // Past the last: it stays.
        assert_eq!(step(1, cx), Some((0, 2)));
        assert_eq!(step(-2, cx), Some((0, 0)));
        assert_eq!(step(-1, cx), Some((0, 0)));
        view.update(cx, |v, cx| {
            // Nothing was picked to delete.
            assert!(v.chosen.is_empty());
            v.close_peek(cx);
            assert!(v.peek.is_none());
        });
    }

    #[gpui::test]
    fn a_file_opens_in_its_folder_in_a_new_tab(cx: &mut gpui::TestAppContext) {
        let view = panel(cx);
        let asked = Arc::new(Mutex::new(vec![]));
        let heard = asked.clone();
        cx.update(|cx| {
            cx.subscribe(&view, move |_, ev: &DupesEvent, _| {
                if let DupesEvent::ShowInTab { src, path } = ev {
                    heard.lock().unwrap().push((src.clone(), path.clone()));
                }
            })
            .detach()
        });
        view.update(cx, |v, cx| v.show_in_tab(0, 2, cx));
        // Past the group's end: nothing.
        view.update(cx, |v, cx| v.show_in_tab(0, 9, cx));
        let src = view.update(cx, |v, _| v.folders[0].0.clone());
        assert_eq!(*asked.lock().unwrap(), vec![(src, "/p/c.png".to_string())]);
    }

    #[gpui::test]
    fn a_group_menu_chooses_all_but_its_keeper_or_none(cx: &mut gpui::TestAppContext) {
        let view = panel(cx);
        view.update(cx, |v, cx| {
            v.chosen.insert((0, "/elsewhere.jpg".into()));
            v.choose_in_group(0, false, cx);
            let mut chosen: Vec<_> = v.chosen.iter().map(|c| c.1.as_str()).collect();
            chosen.sort();
            // b.jpg, the first, is kept; what was chosen elsewhere stays chosen.
            assert_eq!(chosen, vec!["/elsewhere.jpg", "/p/a.jpg", "/p/c.png"]);
            v.choose_in_group(0, true, cx);
            assert_eq!(v.chosen.len(), 1);
            // No group there: nothing.
            v.choose_in_group(9, false, cx);
            assert_eq!(v.chosen.len(), 1);
        });
    }

    #[gpui::test]
    fn groups_are_listed_a_page_at_a_time_in_the_order_picked(cx: &mut gpui::TestAppContext) {
        let view = panel(cx);
        view.update(cx, |v, cx| {
            // 250 groups of two, found in the order Z… to A… of their paths.
            let one = |path: String| Dupe {
                at: 0,
                name: path.rsplit('/').next().unwrap().to_string(),
                path,
                size: 10,
                mtime: 0,
            };
            let groups = (0..250)
                .rev()
                .map(|i| {
                    vec![
                        one(format!("/p/{i:03}b.jpg")),
                        one(format!("/p/{i:03}a.jpg")),
                    ]
                })
                .collect();
            v.found = Some(Dupes {
                groups,
                files: 500,
                complete: true,
                from_index: false,
            });
            v.rows_again();
            let first = |v: &DupesView| match v.rows[0] {
                Row::Group(gi) => v.found.as_ref().unwrap().groups[gi][0].path.clone(),
                r => panic!("{r:?}"),
            };
            // 100 a page at first, as found.
            assert_eq!((v.rows.len(), v.listed_count), (100, 250));
            assert_eq!(first(v), "/p/249b.jpg");
            v.go_to_page(2, cx);
            assert_eq!(v.rows.len(), 50);
            assert_eq!(first(v), "/p/049b.jpg");
            // A page past the last shows the last.
            v.go_to_page(9, cx);
            assert_eq!(v.page, 2);
            // 200 a page keeps the group first shown on the page shown.
            v.go_to_page(1, cx);
            v.set_page_size(2, cx);
            assert_eq!((v.page, v.rows.len()), (0, 200));
            // By path, the first page starts at A.
            v.set_order(Order::Path, cx);
            assert_eq!(first(v), "/p/000b.jpg");
            v.set_page_size(0, cx);
            v.go_to_page(4, cx);
            assert_eq!((v.rows.len(), first(v).as_str()), (50, "/p/200b.jpg"));
        });
    }

    #[gpui::test]
    fn many_pictures_regroup_off_the_ui_thread(cx: &mut gpui::TestAppContext) {
        let view = panel(cx);
        view.update(cx, |v, cx| {
            v.quick = 0;
            v.set_closeness(0, cx);
            // Not yet: it's grouping.
            assert!(v.grouping);
            assert_eq!(paths(v), vec![vec!["/p/b.jpg", "/p/a.jpg", "/p/c.png"]]);
            // Picked again before that's done: only the last one's groups are shown.
            v.set_closeness(3, cx);
            v.set_closeness(0, cx);
        });
        cx.run_until_parked();
        view.update(cx, |v, _| {
            assert!(!v.grouping);
            assert_eq!(paths(v), vec![vec!["/p/b.jpg", "/p/a.jpg"]]);
        });
    }

    #[gpui::test]
    fn groups_so_far_keep_their_places_and_what_is_chosen(cx: &mut gpui::TestAppContext) {
        let view = panel(cx);
        view.update(cx, |v, cx| {
            v.stop = Some(Arc::new(AtomicBool::new(false)));
            v.chosen.insert((0, "/p/a.jpg".into()));
            // More found: f and g, a group of their own with more to free, and h, near d.
            let mut p = (**v.pictures.as_ref().unwrap()).clone();
            p.all.push(pic("/p/f.jpg", 5000, 9000, 0xF0F0_0000));
            p.all.push(pic("/p/g.jpg", 5000, 9000, 0xF0F0_0001));
            p.all.push(pic("/p/h.jpg", 4000, 900, u64::MAX - 1));
            let groups = similar::regroup(&p.pc, &p.all, CLOSENESS[1].1);
            assert_eq!(groups.len(), 3);
            v.show_so_far(SoFar::Pictures(p, groups, 1), cx);
            // The group shown before stays first; the new ones follow.
            assert_eq!(paths(v)[0], vec!["/p/b.jpg", "/p/a.jpg", "/p/c.png"]);
            assert_eq!(paths(v).len(), 3);
            assert!(v.chosen.contains(&(0, "/p/a.jpg".to_string())));
            assert!(!v.found.as_ref().unwrap().complete);
            // Nothing is deleted while it looks.
            v.delete(false, None, cx);
            assert!(v.note.as_ref().is_some_and(|n| n.0.starts_with("Wait")));
        });
    }

    #[test]
    fn forgetting_pictures_moves_the_ai_pairs_with_them() {
        let mut p = Pictures {
            all: vec![
                pic("/p/a", 1, 1, 0),
                pic("/p/b", 1, 1, 0),
                pic("/p/c", 1, 1, 0),
            ],
            pc: vec![true],
            index: vec![0],
            looks: vec![(0, 1, 0.9), (1, 2, 0.8), (0, 2, 0.7)],
            model: Model::Small,
            checked: HashMap::from([((0, 2), true), ((0, 1), false)]),
            files: 3,
            unread: 0,
            read: 3,
        };
        p.forget(&[(0, "/p/b".into())]);
        let names: Vec<&str> = p.all.iter().map(|x| x.path.as_str()).collect();
        assert_eq!(names, ["/p/a", "/p/c"]);
        assert_eq!(p.looks, vec![(0, 1, 0.7)]);
        assert_eq!(p.checked, HashMap::from([((0, 1), true)]));
    }

    #[gpui::test]
    fn a_delete_keeps_a_copy_and_a_server_keeps_its_backups(cx: &mut gpui::TestAppContext) {
        let view = panel(cx);
        view.update(cx, |v, cx| {
            let note = |v: &DupesView| v.note.as_ref().map(|n| n.0.clone()).unwrap_or_default();
            // a and c chosen: b, the last of the group, isn't deleted alone or with them.
            v.chosen.insert((0, "/p/a.jpg".into()));
            v.chosen.insert((0, "/p/c.png".into()));
            v.chosen.insert((0, "/p/b.jpg".into()));
            v.delete(false, None, cx);
            assert!(note(v).starts_with("Keep at least one"), "{}", note(v));
            // On a server, nothing is deleted permanently: its files are backed up.
            v.note = None;
            v.chosen.remove(&(0, "/p/b.jpg".to_string()));
            v.folders[0] = ("srv".into(), "/p".into(), "NAS".into());
            v.delete(true, Some((0, "/p/a.jpg".into())), cx);
            assert!(
                note(v).starts_with("NAS's files can't be deleted permanently"),
                "{}",
                note(v)
            );
        });
    }

    #[gpui::test]
    fn the_dropdowns_pick_what_they_list(cx: &mut gpui::TestAppContext) {
        let view = panel(cx);
        view.update(cx, |v, cx| {
            let (options, now, before) = v.options(Choice::Closeness, cx);
            assert_eq!(
                (options.len(), now, before),
                (CLOSENESS.len(), 1, "Closeness: ")
            );
            assert!(
                options[0].starts_with("Strict (up to 2 bits"),
                "{}",
                options[0]
            );
            v.pick(Choice::Closeness, 0, cx);
            assert_eq!(v.closeness, 0);
            v.pick(Choice::Likeness, 0, cx);
            assert_eq!(
                (v.likeness, v.options(Choice::Likeness, cx).0[0].as_ref()),
                (0, "Off")
            );
            v.pick(Choice::Look, 0, cx);
            assert!(v.look == Look::Same);
            v.pick(Choice::MinSize, 2, cx);
            assert_eq!(v.options(Choice::MinSize, cx).1, 2);
        });
    }

    #[gpui::test]
    fn keep_keeps_the_best_the_smallest_or_the_biggest(cx: &mut gpui::TestAppContext) {
        let view = panel(cx);
        view.update(cx, |v, cx| {
            let one = |path: &str, size: u64, mtime: i64| Dupe {
                at: 0,
                path: path.into(),
                name: basename(path).into(),
                size,
                mtime,
            };
            // The first has the most pixels; the oldest is the third.
            let g = vec![
                one("/p/a", 500, 9),
                one("/p/b", 900, 5),
                one("/p/c", 100, 1),
            ];
            let k = |look, by| keeper(&g, &v.folders, look, by);
            assert_eq!(k(Look::Pictures, KeepBy::Best), 0);
            assert_eq!(k(Look::Same, KeepBy::Best), 2);
            assert_eq!(k(Look::Pictures, KeepBy::Smallest), 2);
            assert_eq!(k(Look::Pictures, KeepBy::Biggest), 1);
            // Picked from Keep's menu, it chooses all but that one at once.
            v.pick(Choice::Keep, 2, cx);
            assert_eq!(v.keep_by, KeepBy::Biggest);
            let mut chosen: Vec<_> = v.chosen.iter().map(|x| x.1.as_str()).collect();
            chosen.sort();
            assert_eq!(chosen, vec!["/p/a.jpg", "/p/c.png"]);
        });
    }

    #[gpui::test]
    fn keep_and_delete_work_on_the_page_shown(cx: &mut gpui::TestAppContext) {
        let view = panel(cx);
        view.update(cx, |v, cx| {
            let one = |path: String| Dupe {
                at: 0,
                name: basename(&path).to_string(),
                path,
                size: 10,
                mtime: 0,
            };
            let groups = (0..150)
                .map(|i| vec![one(format!("/p/{i}a")), one(format!("/p/{i}b"))])
                .collect();
            v.found = Some(Dupes {
                groups,
                files: 300,
                complete: true,
                from_index: false,
            });
            v.rows_again();
            // One a page: 100 groups, one each chosen.
            v.keep_one(cx);
            assert_eq!(v.chosen.len(), 100);
            // On the next page, nothing is chosen to delete; Keep there adds its 50.
            v.go_to_page(1, cx);
            assert!(v.chosen_on_page().is_empty());
            v.keep_one(cx);
            assert_eq!((v.chosen.len(), v.chosen_on_page().len()), (150, 50));
            assert!(v.chosen_on_page().iter().all(|k| k.1.as_str() >= "/p/100"));
        });
    }

    #[gpui::test]
    fn keep_one_keeps_the_most_pixels(cx: &mut gpui::TestAppContext) {
        let view = panel(cx);
        view.update(cx, |v, cx| {
            v.keep_one(cx);
            let mut chosen: Vec<_> = v.chosen.iter().map(|x| x.1.clone()).collect();
            chosen.sort();
            assert_eq!(chosen, vec!["/p/a.jpg", "/p/c.png"]);
            assert!(!v.all_of_one(&v.chosen));
            let chosen: Vec<_> = v.chosen.iter().cloned().collect();
            assert_eq!(v.bytes_of(&chosen), 400);
        });
    }

    #[gpui::test]
    fn switching_mode_clears_the_results(cx: &mut gpui::TestAppContext) {
        let view = panel(cx);
        view.update(cx, |v, cx| {
            v.keep_one(cx);
            v.set_look(Look::Same, cx);
            assert!(v.found.is_none() && v.pictures.is_none());
            assert!(v.rows.is_empty() && v.chosen.is_empty());
            // Same content keeps the computer's oldest copy, not the biggest picture.
            let g = vec![
                Dupe {
                    at: 0,
                    path: "/p/new".into(),
                    name: "new".into(),
                    size: 1,
                    mtime: 20,
                },
                Dupe {
                    at: 0,
                    path: "/p/old".into(),
                    name: "old".into(),
                    size: 1,
                    mtime: 10,
                },
            ];
            assert_eq!(keeper(&g, &v.folders, Look::Same, KeepBy::Best), 1);
            assert_eq!(keeper(&g, &v.folders, Look::Pictures, KeepBy::Best), 0);
        });
    }
}
