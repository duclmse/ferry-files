//! The keyboard shortcuts that can be changed in Settings > Keyboard: each command, where it works,
//! and its key. The changes are kept in `Prefs::keys` (by command), and `bind_all` binds every
//! module's keys again with them: the command's own key is turned off where it worked, and the new
//! one bound there instead. A command can have more keys besides (`Prefs::more_keys`), bound there
//! too.

use gpui::{App, KeyBinding, KeyBindingContextPredicate, NoAction};
use std::rc::Rc;

/// A command that can be given another key: its id (as kept), what it does, the action's name,
/// the key context it works in, its key (the same on every system; `secondary` is ⌘ on the
/// Mac and Ctrl elsewhere), and the other keys it has as it comes, each with the context it's
/// bound in.
pub struct Command {
    pub id: &'static str,
    pub what: &'static str,
    pub action: &'static str,
    pub context: &'static str,
    pub key: &'static str,
    pub extra: &'static [(&'static str, &'static str)],
}

const fn c(
    id: &'static str,
    what: &'static str,
    action: &'static str,
    context: &'static str,
    key: &'static str,
) -> Command {
    Command {
        id,
        what,
        action,
        context,
        key,
        extra: &[],
    }
}

/// [`c`] for a command with more keys as it comes: `extra`, each key with its context.
const fn ce(
    id: &'static str,
    what: &'static str,
    action: &'static str,
    context: &'static str,
    key: &'static str,
    extra: &'static [(&'static str, &'static str)],
) -> Command {
    Command {
        id,
        what,
        action,
        context,
        key,
        extra,
    }
}

impl Command {
    /// The keys it has as it comes: its key, then the others.
    pub fn defaults(&self) -> Vec<String> {
        std::iter::once(self.key)
            .chain(self.extra.iter().map(|(k, _)| *k))
            .filter(|k| !k.is_empty())
            .map(String::from)
            .collect()
    }
}

/// Where the keys that type a letter work in a pane (`pane::KEYS_CONTEXT`).
const TYPING: &str = "Pane && !TextField";

/// Anywhere in the window but where keys type: a key bound there types instead.
pub const NOT_TYPING: &str =
    "Ferry && !TextField && !Editor && !Terminal && !PathField && !BookType";

pub const COMMANDS: &[Command] = &[
    ce(
        "open",
        "Open",
        "pane::Open",
        "Pane",
        "enter",
        &[("secondary-down", "Pane")],
    ),
    c("rename", "Rename", "pane::Rename", "Pane", "f2"),
    c(
        "new_folder",
        "New folder",
        "pane::NewFolder",
        "Pane",
        "secondary-shift-n",
    ),
    ce(
        "delete",
        "Delete (to the Trash)",
        "pane::Delete",
        "Pane",
        "delete",
        &[("secondary-backspace", "Pane")],
    ),
    ce(
        "forever",
        "Delete permanently",
        "pane::DeleteForever",
        "Pane",
        "shift-delete",
        &[("shift-backspace", "Pane")],
    ),
    c("copy", "Copy", "pane::Copy", "Pane", "secondary-c"),
    c("cut", "Cut", "pane::Cut", "Pane", "secondary-x"),
    c("paste", "Paste", "pane::Paste", "Pane", "secondary-v"),
    c(
        "to_other",
        "Copy to the other pane",
        "pane::CopyToOther",
        "Pane",
        "f5",
    ),
    c(
        "move_other",
        "Move to the other pane",
        "pane::MoveToOther",
        "Pane",
        "f6",
    ),
    c(
        "all",
        "Pick everything",
        "pane::SelectAll",
        "Pane",
        "secondary-a",
    ),
    ce(
        "find",
        "Filter this folder; Enter searches the subfolders",
        "pane::Find",
        "Pane",
        "secondary-f",
        &[("/", TYPING)],
    ),
    c(
        "path",
        "Type a path",
        "pane::TypePath",
        "Pane",
        "secondary-l",
    ),
    c(
        "hidden",
        "Show or hide hidden files",
        "pane::ToggleHidden",
        "Pane",
        "secondary-.",
    ),
    ce(
        "preview",
        "Show or hide the preview",
        "pane::TogglePreview",
        "Pane",
        "secondary-p",
        &[("space", TYPING)],
    ),
    ce(
        "preview_max",
        "Maximize or restore the preview",
        "pane::ToggleMaximizePreview",
        "Pane",
        "secondary-m",
        &[("shift-enter", crate::pane::keys::NOT_TYPING_CONTEXT)],
    ),
    c(
        "preview_focus",
        "Switch the keyboard between the files and the preview",
        "pane::SwitchPreviewFocus",
        TYPING,
        "shift-tab",
    ),
    c(
        "view_list",
        "Show as a list",
        "pane::ViewList",
        "Pane",
        "secondary-shift-1",
    ),
    c(
        "view_thumbs",
        "Show as thumbnails",
        "pane::ViewThumbs",
        "Pane",
        "secondary-shift-2",
    ),
    c(
        "view_columns",
        "Show as columns",
        "pane::ViewColumns",
        "Pane",
        "secondary-shift-3",
    ),
    c(
        "view_code",
        "Show as code (the Editor)",
        "pane::ViewCode",
        "Pane",
        "secondary-shift-4",
    ),
    ce(
        "terminal",
        "Terminal under the files, or back to them",
        "pane::ToggleTerminal",
        "Pane",
        "ctrl-`",
        &[("ctrl-`", "Terminal")],
    ),
    c(
        "replace",
        "Replace in names",
        "pane::ReplaceNames",
        "Pane",
        "secondary-r",
    ),
    // Once ⌥⌘F for replacing in names, which "replace" above has. No key of its own now: it's
    // listed for who gave it one (`retired`).
    c(
        "replace_names",
        "Find and replace in names",
        "pane::ReplaceNames",
        "Pane",
        "",
    ),
    c(
        "find_in",
        "Find in folder",
        "ferry::FindInFolder",
        "Pane",
        "alt-secondary-f",
    ),
    c(
        "info",
        crate::pane::PROPERTIES,
        "pane::GetInfo",
        "Pane",
        "secondary-i",
    ),
    c(
        "media_play",
        "Play or pause the video or sound",
        "player::PlayPause",
        "Player",
        "k",
    ),
    c(
        "media_back",
        "Back 5 seconds in the video or sound",
        "player::Back",
        "Player",
        "j",
    ),
    c(
        "media_forward",
        "Forward 10 seconds in the video or sound",
        "player::Forward",
        "Player",
        "l",
    ),
    c(
        "media_mute",
        "Sound on or off for the video or sound",
        "player::Mute",
        "Player",
        "m",
    ),
    ce(
        "up",
        "Go up a folder",
        "pane::Up",
        "Pane",
        "secondary-up",
        &[("alt-up", "Pane"), ("backspace", "Pane")],
    ),
    ce(
        "back",
        "Back",
        "pane::Back",
        "Pane",
        "secondary-[",
        &[("alt-left", "Pane")],
    ),
    ce(
        "forward",
        "Forward",
        "pane::Forward",
        "Pane",
        "secondary-]",
        &[("alt-right", "Pane")],
    ),
    c("undo", "Undo", "ferry::UndoLast", "Ferry", "secondary-z"),
    c(
        "redo",
        "Redo",
        "ferry::RedoLast",
        "Ferry",
        "secondary-shift-z",
    ),
    c(
        "palette",
        "Command palette",
        "ferry::OpenPalette",
        "Ferry",
        "secondary-shift-p",
    ),
    c(
        "quick_open",
        "Open a file in the folder by name",
        "ferry::QuickOpen",
        "Ferry",
        "secondary-o",
    ),
    c(
        "palette_tab",
        "Open what the palette found in a new tab",
        "palette::PalOpenTab",
        "Palette",
        "secondary-enter",
    ),
    c(
        "help",
        "Keyboard shortcuts",
        "ferry::ShowShortcuts",
        NOT_TYPING,
        "?",
    ),
    c(
        "settings",
        "Settings",
        "ferry::OpenSettings",
        "Ferry",
        "secondary-,",
    ),
    c(
        "other_pane",
        "The other pane",
        "ferry::OtherPane",
        "Ferry",
        "tab",
    ),
    c(
        "next_control",
        "Go to the next button (then Tab goes on, Space presses it, Esc goes back)",
        "reach::NextControl",
        "Ferry",
        "secondary-f6",
    ),
    c(
        "prev_control",
        "Go to the button before",
        "reach::PrevControl",
        "Ferry",
        "secondary-shift-f6",
    ),
    c(
        "split",
        "One pane or two",
        "ferry::Split",
        "Ferry",
        "secondary-\\",
    ),
    c(
        "split-right",
        "Split right",
        "ferry::SplitRight",
        "Ferry",
        "secondary-d",
    ),
    c(
        "split-down",
        "Split down",
        "ferry::SplitDown",
        "Ferry",
        "secondary-shift-d",
    ),
    c(
        "maximise-pane",
        "Maximise pane, or show all",
        "ferry::MaximisePane",
        "Ferry",
        "secondary-shift-enter",
    ),
    c(
        "pane-left",
        "The pane on the left",
        "ferry::FocusLeft",
        "Ferry",
        "alt-secondary-left",
    ),
    c(
        "pane-right",
        "The pane on the right",
        "ferry::FocusRight",
        "Ferry",
        "alt-secondary-right",
    ),
    c(
        "pane-up",
        "The pane above",
        "ferry::FocusUp",
        "Ferry",
        "alt-secondary-up",
    ),
    c(
        "pane-down",
        "The pane below",
        "ferry::FocusDown",
        "Ferry",
        "alt-secondary-down",
    ),
    c(
        "new_tab",
        "New tab",
        "ferry::NewTab",
        "Ferry",
        "secondary-t",
    ),
    c(
        "close_tab",
        "Close tab",
        "ferry::CloseTab",
        "Ferry",
        "secondary-w",
    ),
    c(
        "reopen_tab",
        "Reopen closed tab",
        "ferry::ReopenTab",
        "Ferry",
        "secondary-shift-t",
    ),
    c(
        "reopen_doc",
        "Reopen closed file tab in the Editor",
        "ferry::ReopenDoc",
        "Ferry",
        "alt-secondary-shift-t",
    ),
    ce(
        "next_tab",
        "Next tab",
        "ferry::NextTab",
        "Ferry",
        "secondary-shift-]",
        &[("ctrl-tab", "Ferry")],
    ),
    ce(
        "prev_tab",
        "Previous tab",
        "ferry::PrevTab",
        "Ferry",
        "secondary-shift-[",
        &[("ctrl-shift-tab", "Ferry")],
    ),
    c(
        "sidebar",
        "File browser",
        "ferry::ToggleSidebar",
        "Ferry",
        "secondary-1",
    ),
    c(
        "developer",
        "Developer",
        "ferry::OpenDeveloper",
        "Ferry",
        "secondary-2",
    ),
    c(
        "save",
        "Save (the editor)",
        "editor::Save",
        "Editor || EditorFind",
        "secondary-s",
    ),
    c(
        "format",
        "Format: lay out the code selected, or all of it (the editor)",
        "editor::Format",
        "Editor || EditorFind",
        "alt-secondary-l",
    ),
    c(
        "minify",
        "Minify the code selected, or all of it (the editor)",
        "editor::Minify",
        "Editor || EditorFind",
        "alt-secondary-m",
    ),
    c(
        "next_change",
        "Next change since the last commit (the editor)",
        "editor::NextChange",
        "Editor || EditorFind",
        "f7",
    ),
    c(
        "prev_change",
        "Previous change since the last commit (the editor)",
        "editor::PrevChange",
        "Editor || EditorFind",
        "shift-f7",
    ),
    ce(
        "run_sql",
        "Run the SQL selected, or the statement at the cursor",
        "db::RunSql",
        crate::db::KEYS_CONTEXT,
        "ctrl-enter",
        crate::db::RUN_KEYS,
    ),
    ce(
        "run_requests",
        "Send the requests selected, or the one the cursor is in (request files)",
        "requests::RunRequests",
        crate::file_editor::requests::KEYS_CONTEXT,
        "ctrl-enter",
        crate::file_editor::requests::RUN_KEYS,
    ),
    ce(
        "dupes_delete",
        "Find duplicates: Delete the files chosen",
        "dupes::DeleteChosen",
        crate::dupes::KEYS_CONTEXT,
        "delete",
        &[("secondary-backspace", crate::dupes::KEYS_CONTEXT)],
    ),
    ce(
        "dupes_forever",
        "Find duplicates: Delete the files chosen permanently",
        "dupes::DeleteChosenForever",
        crate::dupes::KEYS_CONTEXT,
        "shift-delete",
        &[("shift-backspace", crate::dupes::KEYS_CONTEXT)],
    ),
    ce(
        "browse_back",
        "Browse dialog: Back",
        "browse::Back",
        crate::browse::KEYS_CONTEXT,
        "secondary-[",
        &[("secondary-left", crate::browse::KEYS_CONTEXT)],
    ),
    ce(
        "browse_forward",
        "Browse dialog: Forward",
        "browse::Forward",
        crate::browse::KEYS_CONTEXT,
        "secondary-]",
        &[("secondary-right", crate::browse::KEYS_CONTEXT)],
    ),
    ce(
        "browse_up",
        "Browse dialog: The folder it's in",
        "browse::Up",
        crate::browse::KEYS_CONTEXT,
        "secondary-up",
        &[("backspace", crate::browse::KEYS_CONTEXT)],
    ),
    c(
        "browse_into",
        "Browse dialog: Go into the folder picked",
        "browse::Into",
        crate::browse::KEYS_CONTEXT,
        "secondary-down",
    ),
    c(
        "browse_new_folder",
        "Browse dialog: New folder",
        "browse::NewFolder",
        crate::browse::KEYS_CONTEXT,
        "secondary-shift-n",
    ),
    c(
        "browse_hidden",
        "Browse dialog: Show or hide hidden files",
        "browse::ToggleHidden",
        crate::browse::KEYS_CONTEXT,
        "secondary-shift-.",
    ),
    c(
        "browse_type_path",
        "Browse dialog: Type a path",
        "browse::TypePath",
        crate::browse::KEYS_CONTEXT,
        "secondary-l",
    ),
    c(
        "browse_rename",
        "Browse dialog: Rename",
        "browse::Rename",
        crate::browse::KEYS_CONTEXT,
        "f2",
    ),
    ce(
        "browse_trash",
        "Browse dialog: Move to the Trash",
        "browse::Trash",
        crate::browse::KEYS_CONTEXT,
        "secondary-backspace",
        &[("secondary-delete", crate::browse::KEYS_CONTEXT)],
    ),
    c(
        "browse_put_back",
        "Browse dialog: Put back what went to the Trash",
        "browse::PutBack",
        crate::browse::KEYS_CONTEXT,
        "secondary-z",
    ),
];

/// `keystrokes` bound to `action` where `context` holds, as `KeyBinding::new` binds them, but
/// with `secondary-` read as ⌘ on the Mac and Ctrl elsewhere: GPUI 0.3 reads it only with the
/// app at hand. A key or context that doesn't parse is a mistake in Ferry's own bindings.
pub fn key<A: gpui::Action>(
    keystrokes: &str,
    action: A,
    context: Option<&str>,
    cx: &App,
) -> KeyBinding {
    let predicate = context.map(|c| Rc::new(KeyBindingContextPredicate::parse(c).unwrap()));
    KeyBinding::load(keystrokes, Box::new(action), predicate, false, None, cx).unwrap()
}

/// Binds every key: each module's, then the changes Settings > Keyboard made in `p`: a command's
/// key (`keys`), the more given it (`more_keys`) and where they work (`key_context`).
pub fn bind_all(p: &crate::settings::Prefs, cx: &mut App) {
    cx.clear_key_bindings();
    cx.bind_keys([crate::keys::key("secondary-q", crate::Quit, None, cx)]);
    crate::pane::bind_keys(cx);
    crate::palette::bind_keys(cx);
    crate::app::bind_keys(cx);
    crate::reach::bind_keys(cx);
    crate::text_field::bind_keys(cx);
    crate::editor::bind_keys(cx);
    crate::pdf::bind_keys(cx);
    crate::preview::bind_keys(cx);
    crate::diff_view::bind_keys(cx);
    crate::epub_peek::bind_keys(cx);
    crate::books::bind_keys(cx);
    crate::terminal::bind_keys(cx);
    crate::player::bind_keys(cx);
    crate::browse::bind_keys(cx);
    crate::db::bind_keys(cx);
    crate::file_editor::requests::bind_keys(cx);
    crate::dupes::bind_keys(cx);
    crate::find_in::bind_keys(cx);
    crate::dupes::bind_preview_keys(&keys_of(p, "preview"), cx);
    let mut extra = vec![];
    for (cmd, keys) in changes(p) {
        // Its own keys do nothing where each was bound now.
        for (k, ctx) in std::iter::once((cmd.key, cmd.context)).chain(cmd.extra.iter().copied()) {
            if k.is_empty() {
                continue;
            }
            let Ok(pred) = KeyBindingContextPredicate::parse(ctx) else {
                continue;
            };
            if let Ok(off) = load(k, Box::new(NoAction), &Rc::new(pred), cx) {
                extra.extend(off);
            }
        }
        // Bound after that, so its own key put back as one of its keys works again.
        for (k, ctx) in keys {
            let Ok(pred) = KeyBindingContextPredicate::parse(&ctx) else {
                continue;
            };
            let pred = Rc::new(pred);
            if let Ok(action) = cx.build_action(cmd.action, None)
                && let Ok(on) = load(&k, action, &pred, cx)
            {
                extra.extend(on);
            }
        }
    }
    cx.bind_keys(extra);
}

/// The commands `p` changes, each with all of its keys and where each works: its own (or the
/// one given it) and the more given it, where it says (`key_context`), else its keys' own places
/// (a key given it, or more, where its own key works).
fn changes(p: &crate::settings::Prefs) -> Vec<(&'static Command, Vec<(String, String)>)> {
    let mut out = vec![];
    for cmd in COMMANDS {
        let key = p.keys.get(cmd.id).filter(|k| !k.is_empty());
        let given = p.keys.contains_key(cmd.id);
        let more = p.more_keys.get(cmd.id).map_or(&[][..], |v| v.as_slice());
        let ctx = p
            .key_context
            .get(cmd.id)
            .filter(|w| KeyBindingContextPredicate::parse(w).is_ok())
            .cloned();
        if !given && more.is_empty() && ctx.is_none() {
            continue;
        }
        let place = |own: &str| ctx.clone().unwrap_or_else(|| own.to_string());
        let mut keys: Vec<(String, String)> = if given {
            key.map(|k| (k.clone(), place(cmd.context)))
                .into_iter()
                .collect()
        } else {
            std::iter::once((cmd.key, cmd.context))
                .chain(cmd.extra.iter().copied())
                .filter(|(k, _)| !k.is_empty())
                .map(|(k, ctx)| (k.to_string(), place(ctx)))
                .collect()
        };
        keys.extend(
            more.iter()
                .filter(|k| !k.is_empty())
                .map(|k| (k.clone(), place(cmd.context))),
        );
        out.push((cmd, keys));
    }
    out
}

/// Command `id`'s keys as `p` has them: those Settings > Keyboard gave it, else its own.
pub fn keys_of(p: &crate::settings::Prefs, id: &str) -> Vec<String> {
    let Some(cmd) = COMMANDS.iter().find(|c| c.id == id) else {
        return vec![];
    };
    match changes(p).into_iter().find(|(c, _)| c.id == id) {
        Some((_, keys)) => keys.into_iter().map(|(k, _)| k).collect(),
        None => cmd.defaults(),
    }
}

/// Whether command `c` is no longer listed in Settings: it has no key of its own, and `p` gives
/// it none.
pub fn retired(p: &crate::settings::Prefs, c: &Command) -> bool {
    c.defaults().is_empty() && keys_of(p, c.id).is_empty()
}

/// Where command `c`'s keys work, as `p` has it: the context given it (`key_context`), else
/// its own.
pub fn context_of(p: &crate::settings::Prefs, c: &Command) -> String {
    p.key_context
        .get(c.id)
        .cloned()
        .unwrap_or_else(|| own_context(c))
}

/// Where command `c`'s keys work as it comes: its key's context, and any other its more keys
/// come with, each once, joined by `||`.
pub fn own_context(c: &Command) -> String {
    let mut all = vec![c.context];
    for (_, ctx) in c.extra {
        if !all.contains(ctx) {
            all.push(ctx);
        }
    }
    all.join(" || ")
}

/// Whether `ctx` is a key context expression GPUI reads: what's wrong with it, if not.
pub fn check_context(ctx: &str) -> Result<(), String> {
    KeyBindingContextPredicate::parse(ctx)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// `key`, and its [`mac_twin`] when it has one, bound to `action` where `predicate` holds.
fn load(
    key: &str,
    action: Box<dyn gpui::Action>,
    predicate: &Rc<KeyBindingContextPredicate>,
    cx: &App,
) -> Result<Vec<KeyBinding>, gpui::InvalidKeystrokeError> {
    let one = |k: &str, a: Box<dyn gpui::Action>| {
        KeyBinding::load(k, a, Some(predicate.clone()), false, None, cx)
    };
    let mut out = vec![];
    if let Some(twin) = mac_twin(key) {
        out.push(one(&twin, action.boxed_clone())?);
    }
    out.push(one(key, action)?);
    Ok(out)
}

/// Shift and the key it changes, on a US keyboard, for those that aren't letters.
const SHIFTED: &[(char, char)] = &[
    ('1', '!'),
    ('2', '@'),
    ('3', '#'),
    ('4', '$'),
    ('5', '%'),
    ('6', '^'),
    ('7', '&'),
    ('8', '*'),
    ('9', '('),
    ('0', ')'),
    ('-', '_'),
    ('=', '+'),
    ('[', '{'),
    (']', '}'),
    ('\\', '|'),
    (';', ':'),
    ('\'', '"'),
    (',', '<'),
    ('.', '>'),
    ('/', '?'),
    ('`', '~'),
];

/// A Mac reports Shift with a key that isn't a letter as the character the two type, without
/// Shift (⇧⌘1 comes as ⌘!), so a binding with it never matches as written: the same keys as
/// the Mac reports them ("secondary-shift-1" as "secondary-!"), there.
pub fn mac_twin(key: &str) -> Option<String> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    twin_of(key)
}

fn twin_of(key: &str) -> Option<String> {
    let (mods, last) = key.rsplit_once('-')?;
    let mut c = last.chars();
    let (Some(k), None) = (c.next(), c.next()) else {
        return None;
    };
    let shifted = SHIFTED.iter().find(|(plain, _)| *plain == k)?.1;
    let mods: Vec<&str> = mods.split('-').filter(|m| *m != "shift").collect();
    if mods.len() == key.split('-').count() - 1 {
        return None;
    }
    Some(match mods.as_slice() {
        [] => shifted.to_string(),
        m => format!("{}-{shifted}", m.join("-")),
    })
}

/// A key as the Mac reports it with Shift folded in ("secondary-!") written as it's pressed
/// ("secondary-shift-1"), so it's kept and shown as people know it.
fn untwin(key: &str) -> String {
    let (mods, last) = key.rsplit_once('-').unwrap_or(("", key));
    let mut c = last.chars();
    let (Some(k), None) = (c.next(), c.next()) else {
        return key.to_string();
    };
    match SHIFTED.iter().find(|(_, shifted)| *shifted == k) {
        Some((plain, _)) if mods.is_empty() => format!("shift-{plain}"),
        Some((plain, _)) => format!("{mods}-shift-{plain}"),
        None => key.to_string(),
    }
}

/// A key as the system writes it: "secondary-shift-n" as ⇧⌘N on the Mac, Ctrl+Shift+N elsewhere.
pub fn shown(key: &str) -> String {
    if key.is_empty() {
        return "None".into();
    }
    let mac = cfg!(target_os = "macos");
    let parts: Vec<&str> = key.split('-').collect();
    let (mods, last) = match parts.split_last() {
        // "ctrl--" is Ctrl and the minus key.
        Some((&"", rest)) => (&rest[..rest.len().saturating_sub(1)], "-"),
        Some((last, rest)) => (rest, *last),
        None => return key.into(),
    };
    let name = match last {
        "enter" => "Enter".to_string(),
        "space" => "Space".to_string(),
        "delete" => "Delete".to_string(),
        "backspace" => "Backspace".to_string(),
        "tab" => "Tab".to_string(),
        "escape" => "Escape".to_string(),
        "up" => "↑".to_string(),
        "down" => "↓".to_string(),
        "left" => "←".to_string(),
        "right" => "→".to_string(),
        k => k.to_uppercase(),
    };
    let word = |m: &str| -> &'static str {
        match (m, mac) {
            ("secondary" | "cmd" | "platform", true) => "⌘",
            ("secondary", false) => "Ctrl",
            ("cmd" | "platform", false) => "Win",
            ("ctrl" | "control", true) => "⌃",
            ("ctrl" | "control", false) => "Ctrl",
            ("alt", true) => "⌥",
            ("alt", false) => "Alt",
            ("shift", true) => "⇧",
            ("shift", false) => "Shift",
            _ => "",
        }
    };
    if mac {
        // In the Mac's own order: ⌃⌥⇧⌘, whatever order they're bound in.
        let mut signs: Vec<&str> = mods.iter().map(|m| word(m)).collect();
        signs.sort_by_key(|w| ["⌃", "⌥", "⇧", "⌘"].iter().position(|o| o == w));
        let mut s: String = signs.concat();
        s.push_str(&name);
        s
    } else {
        let mut v: Vec<String> = mods.iter().map(|m| word(m).to_string()).collect();
        v.push(name);
        v.join("+")
    }
}

/// A keystroke as `KeyBinding` takes it, with ⌘ on the Mac (Ctrl elsewhere) as "secondary".
pub fn as_binding(k: &gpui::Keystroke) -> String {
    let m = &k.modifiers;
    let mut parts = vec![];
    let mac = cfg!(target_os = "macos");
    if (mac && m.platform) || (!mac && m.control) {
        parts.push("secondary");
    }
    if mac && m.control {
        parts.push("ctrl");
    }
    if !mac && m.platform {
        parts.push("cmd");
    }
    if m.alt {
        parts.push("alt");
    }
    if m.shift {
        parts.push("shift");
    }
    let mut s = parts.join("-");
    if !s.is_empty() {
        s.push('-');
    }
    s.push_str(&k.key);
    if mac && !m.shift {
        return untwin(&s);
    }
    s
}

/// Whether a keystroke is only modifiers, which aren't a key on their own.
pub fn only_modifiers(k: &gpui::Keystroke) -> bool {
    matches!(
        k.key.as_str(),
        "shift" | "control" | "ctrl" | "alt" | "platform" | "cmd" | "function" | "fn" | ""
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn question_mark_types_wherever_there_is_typing() {
        let keymap = gpui::Keymap::new(vec![gpui::KeyBinding::new(
            "?",
            crate::app::ShowShortcuts,
            Some(super::NOT_TYPING),
        )]);
        let key = [gpui::Keystroke::parse("?").unwrap()];
        let at = |path: &[&str]| {
            let stack: Vec<gpui::KeyContext> = path
                .iter()
                .map(|c| gpui::KeyContext::parse(c).unwrap())
                .collect();
            !keymap.bindings_for_input(&key, &stack).0.is_empty()
        };
        assert!(at(&["Ferry", "Pane"]), "the file list shows the shortcuts");
        assert!(at(&["Ferry", "Settings"]));
        for typing in ["TextField", "Editor", "Terminal", "PathField", "BookType"] {
            assert!(!at(&["Ferry", "Pane", typing]), "{typing} gets the ?");
        }
    }

    #[test]
    fn shift_return_maximizes_the_preview_where_nothing_else_takes_it() {
        let keymap = gpui::Keymap::new(vec![
            gpui::KeyBinding::new(
                "shift-enter",
                crate::pane::keys::ToggleMaximizePreview,
                Some(crate::pane::keys::NOT_TYPING_CONTEXT),
            ),
            gpui::KeyBinding::new("shift-enter", crate::pdf::FindPrevious, Some("PdfView")),
        ]);
        let key = [gpui::Keystroke::parse("shift-enter").unwrap()];
        let first = |path: &[&str]| {
            let stack: Vec<gpui::KeyContext> = path
                .iter()
                .map(|c| gpui::KeyContext::parse(c).unwrap())
                .collect();
            keymap
                .bindings_for_input(&key, &stack)
                .0
                .first()
                .map(|b| b.action().name())
        };
        assert_eq!(
            first(&["Ferry", "Pane"]),
            Some("pane::ToggleMaximizePreview")
        );
        assert_eq!(
            first(&["Ferry", "Pane", "PdfView"]),
            Some("pdf::FindPrevious")
        );
        for typing in ["TextField", "Editor", "Terminal", "PathField", "BookType"] {
            assert_eq!(first(&["Ferry", "Pane", typing]), None, "{typing} gets it");
        }
    }

    #[test]
    fn shifted_keys_have_the_twin_a_mac_reports() {
        use super::{twin_of, untwin};
        assert_eq!(twin_of("secondary-shift-1").as_deref(), Some("secondary-!"));
        assert_eq!(twin_of("secondary-shift-]").as_deref(), Some("secondary-}"));
        assert_eq!(twin_of("shift-/").as_deref(), Some("?"));
        assert_eq!(twin_of("secondary-1"), None);
        assert_eq!(twin_of("secondary-shift-t"), None);
        assert_eq!(twin_of("ctrl-shift-tab"), None);
        assert_eq!(untwin("secondary-!"), "secondary-shift-1");
        assert_eq!(untwin("alt-secondary-{"), "alt-secondary-shift-[");
        assert_eq!(untwin("?"), "shift-/");
        assert_eq!(untwin("secondary-t"), "secondary-t");
    }

    use super::*;

    #[test]
    fn keys_are_written_as_the_system_does() {
        if cfg!(target_os = "macos") {
            assert_eq!(shown("secondary-shift-n"), "⇧⌘N");
            assert_eq!(shown("alt-secondary-f"), "⌥⌘F");
        } else {
            assert_eq!(shown("secondary-shift-n"), "Ctrl+Shift+N");
            assert_eq!(shown("alt-up"), "Alt+↑");
        }
        assert_eq!(shown("f2"), "F2");
        assert_eq!(shown(""), "None");
    }

    #[gpui::test]
    fn a_context_given_moves_all_of_a_commands_keys(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut p = crate::settings::Prefs::default();
            p.key_context
                .insert("browse_back".into(), "Browse && Wide".into());
            bind_all(&p, cx);
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            let os = if cfg!(target_os = "macos") {
                gpui::OperatingSystem::Mac
            } else if cfg!(windows) {
                gpui::OperatingSystem::Windows
            } else {
                gpui::OperatingSystem::Linux
            };
            let at = |key: &str, path: &[&str]| -> Option<String> {
                let key = [gpui::Keystroke::parse_with_os(key, os).unwrap()];
                let stack: Vec<gpui::KeyContext> = path
                    .iter()
                    .map(|c| gpui::KeyContext::parse(c).unwrap())
                    .collect();
                let found = keymap.bindings_for_input(&key, &stack).0;
                found.first().map(|b| b.action().name().to_string())
            };
            // Names in a context are looked for in the innermost one, as GPUI does.
            let wide = ["Ferry", "Browse Wide"];
            assert_eq!(at("secondary-[", &wide).as_deref(), Some("browse::Back"));
            // Its other key, which came with its own context, moved too.
            assert_eq!(at("secondary-left", &wide).as_deref(), Some("browse::Back"));
            assert_ne!(
                at("secondary-[", &["Ferry", "Browse"]).as_deref(),
                Some("browse::Back"),
                "still where it was"
            );
            // The others are where they come.
            assert_eq!(
                at("secondary-]", &["Ferry", "Browse"]).as_deref(),
                Some("browse::Forward")
            );
            assert_eq!(
                at("f2", &["Ferry", "Browse"]).as_deref(),
                Some("browse::Rename")
            );
            assert_eq!(
                at("f2", &["Ferry", "Pane"]).as_deref(),
                Some("pane::Rename")
            );
        });
    }

    #[test]
    fn a_context_is_checked_and_shown() {
        let back = COMMANDS.iter().find(|c| c.id == "browse_back").unwrap();
        assert_eq!(own_context(back), crate::browse::KEYS_CONTEXT);
        let find = COMMANDS.iter().find(|c| c.id == "find").unwrap();
        assert_eq!(own_context(find), format!("Pane || {TYPING}"));
        assert!(check_context("Pane && !TextField").is_ok());
        assert!(check_context("Pane &&").is_err());
    }

    #[test]
    fn every_command_has_its_own_id() {
        let mut ids: Vec<&str> = COMMANDS.iter().map(|c| c.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), COMMANDS.len());
    }

    #[gpui::test]
    fn every_key_reaches_its_command_as_typed(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            bind_all(&crate::settings::Prefs::default(), cx);
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            let mut wrong = vec![];
            for c in COMMANDS {
                for (key, ctx) in std::iter::once((c.key, c.context))
                    .chain(c.extra.iter().copied())
                    .filter(|(k, _)| !k.is_empty())
                {
                    // As the computer sends it: ⌘ or Ctrl spelled out, not left to GPUI's
                    // `secondary`, and on a Mac with Shift folded into the key (⌘}).
                    let sent = mac_twin(key).unwrap_or_else(|| key.to_string());
                    let sent = sent.replace(
                        "secondary-",
                        if cfg!(target_os = "macos") {
                            "cmd-"
                        } else {
                            "ctrl-"
                        },
                    );
                    let os = cx.platform_info().os;
                    let typed: Vec<gpui::Keystroke> = sent
                        .split_whitespace()
                        .map(|k| gpui::Keystroke::parse_with_os(k, os).unwrap())
                        .collect();
                    let action = cx.build_action(c.action, None).unwrap();
                    let bound = keymap
                        .bindings_for_action(action.as_ref())
                        .any(|b| b.match_keystrokes(&typed) == Some(false));
                    if !bound {
                        wrong.push(format!("{} ({key} sent as {sent}): not bound", c.id));
                        continue;
                    }
                    // Where it works is one context: typed there, it's the command that runs.
                    if ctx.chars().all(|ch| ch.is_alphanumeric() || ch == '_') {
                        let stack = [
                            gpui::KeyContext::parse("Ferry").unwrap(),
                            gpui::KeyContext::parse(ctx).unwrap(),
                        ];
                        let found = keymap.bindings_for_input(&typed, &stack).0;
                        let first = found.first().map(|b| b.action().name());
                        if first != Some(c.action) {
                            wrong.push(format!("{} ({sent} in {ctx}): runs {first:?}", c.id));
                        }
                    }
                }
            }
            assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        });
    }

    #[gpui::test]
    fn alt_is_by_words_on_a_mac_and_as_cmd_elsewhere(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            bind_all(&crate::settings::Prefs::default(), cx);
            let keymap = cx.key_bindings();
            let keymap = keymap.borrow();
            let os = cx.platform_info().os;
            let runs = |key: &str, path: &[&str]| -> Option<&'static str> {
                let key = [gpui::Keystroke::parse_with_os(key, os).unwrap()];
                let stack: Vec<gpui::KeyContext> = path
                    .iter()
                    .map(|c| gpui::KeyContext::parse(c).unwrap())
                    .collect();
                let found = keymap.bindings_for_input(&key, &stack).0;
                found.first().map(|b| b.action().name())
            };
            // In a field in the file list, in the code editor and in a book being written.
            let field = ["Ferry", "Pane", "TextField"];
            let editor = ["Ferry", "Editor"];
            let book = ["Ferry", "BookType"];
            let mac = cfg!(target_os = "macos");
            let (left, right, back) = if mac {
                ("WordLeft", "WordRight", "DeleteWordLeft")
            } else {
                ("Home", "End", "DeleteToStart")
            };
            let field_is = |key, what: &str| {
                assert_eq!(
                    runs(key, &field),
                    Some(&*format!("text_field::{what}")),
                    "{key}"
                )
            };
            field_is("alt-left", left);
            field_is("alt-right", right);
            field_is("alt-backspace", back);
            field_is(
                "shift-alt-left",
                if mac { "SelectWordLeft" } else { "SelectHome" },
            );
            let editor_is = |key, what: &str| {
                assert_eq!(
                    runs(key, &editor),
                    Some(&*format!("editor::{what}")),
                    "{key}"
                )
            };
            editor_is("alt-left", left);
            editor_is("alt-right", right);
            editor_is(
                "alt-backspace",
                if mac {
                    "DeleteWordLeft"
                } else {
                    "DeleteLineLeft"
                },
            );
            editor_is(
                "shift-alt-right",
                if mac { "SelectWordRight" } else { "SelectEnd" },
            );
            let book_is = |key, what: &str| {
                assert_eq!(
                    runs(key, &book),
                    Some(&*format!("book_read::{what}")),
                    "{key}"
                )
            };
            book_is(
                "alt-left",
                if mac {
                    "CaretWordLeft"
                } else {
                    "CaretLineStart"
                },
            );
            book_is("alt-up", if mac { "CaretParagraphUp" } else { "CaretTop" });
            if !mac {
                editor_is("alt-down", "DocEnd");
                field_is("alt-delete", "DeleteToEnd");
                book_is("shift-alt-down", "SelectBottom");
            }
            // ⌘ on a Mac and Ctrl elsewhere keep what they did.
            if mac {
                editor_is("cmd-left", "Home");
                field_is("cmd-backspace", "DeleteToStart");
            } else {
                editor_is("ctrl-left", "WordLeft");
                field_is("ctrl-backspace", "DeleteWordLeft");
            }
        });
    }

    #[gpui::test]
    fn find_in_folder_has_replace_in_names_old_key_unless_given(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let old = COMMANDS.iter().find(|c| c.id == "replace_names").unwrap();
            let first = |cx: &mut App| {
                let keys = [gpui::Keystroke::parse(if cfg!(target_os = "macos") {
                    "cmd-alt-f"
                } else {
                    "ctrl-alt-f"
                })
                .unwrap()];
                let stack = ["Ferry", "Pane"].map(|c| gpui::KeyContext::parse(c).unwrap());
                let keymap = cx.key_bindings();
                let keymap = keymap.borrow();
                let found = keymap.bindings_for_input(&keys, &stack).0;
                found.first().map(|b| b.action().name())
            };
            let mut p = crate::settings::Prefs::default();
            bind_all(&p, cx);
            assert!(retired(&p, old));
            assert_eq!(first(cx), Some("ferry::FindInFolder"));
            // A key the user set for it stays, and so does its row in Settings.
            p.keys
                .insert("replace_names".into(), "alt-secondary-f".into());
            bind_all(&p, cx);
            assert!(!retired(&p, old));
            assert_eq!(first(cx), Some("pane::ReplaceNames"));
        });
    }

    #[gpui::test]
    fn every_command_binds(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            for c in COMMANDS {
                let p: Rc<KeyBindingContextPredicate> =
                    KeyBindingContextPredicate::parse(c.context).unwrap().into();
                if !c.key.is_empty() {
                    assert!(load(c.key, Box::new(NoAction), &p, cx).is_ok(), "{}", c.id);
                }
            }
        });
    }
}
