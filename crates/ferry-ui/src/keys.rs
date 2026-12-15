//! The keyboard shortcuts that can be changed in Settings > Keyboard: each command, where it works,
//! and its key. The changes are kept in `Prefs::keys` (by command), and `bind_all` binds every
//! module's keys again with them: the command's own key is turned off where it worked, and the new
//! one bound there instead. A command can have more keys besides (`Prefs::more_keys`), bound there
//! too.

use gpui::{App, KeyBinding, KeyBindingContextPredicate, NoAction};
use std::collections::BTreeMap;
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
        "Delete (on the computer: to the Trash)",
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
    c(
        "view_list",
        "Show as a list",
        "pane::ViewList",
        "Pane",
        "secondary-1",
    ),
    c(
        "view_thumbs",
        "Show as thumbnails",
        "pane::ViewThumbs",
        "Pane",
        "secondary-2",
    ),
    c(
        "view_columns",
        "Show as columns",
        "pane::ViewColumns",
        "Pane",
        "secondary-3",
    ),
    c(
        "view_code",
        "Show as code (the Editor)",
        "pane::ViewCode",
        "Pane",
        "secondary-4",
    ),
    c(
        "terminal",
        "Show or hide the terminal",
        "pane::ToggleTerminal",
        "Pane",
        "ctrl-`",
    ),
    c(
        "replace",
        "Replace in names",
        "pane::ReplaceNames",
        "Pane",
        "secondary-r",
    ),
    c(
        "replace_names",
        "Find and replace in names",
        "pane::ReplaceNames",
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
        "split",
        "One pane or two",
        "ferry::Split",
        "Ferry",
        "secondary-\\",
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
        "secondary-shift-1",
    ),
    c(
        "developer",
        "Developer",
        "ferry::OpenDeveloper",
        "Ferry",
        "secondary-shift-2",
    ),
    c(
        "save",
        "Save (the editor)",
        "editor::Save",
        "Editor || EditorFind",
        "secondary-s",
    ),
];

/// Binds every key: each module's, then the changes in `changed` (command id → key).
pub fn bind_all(
    changed: &BTreeMap<String, String>,
    more: &BTreeMap<String, Vec<String>>,
    cx: &mut App,
) {
    cx.clear_key_bindings();
    cx.bind_keys([KeyBinding::new("secondary-q", crate::Quit, None)]);
    crate::pane::bind_keys(cx);
    crate::palette::bind_keys(cx);
    crate::app::bind_keys(cx);
    crate::text_field::bind_keys(cx);
    crate::editor::bind_keys(cx);
    crate::pdf::bind_keys(cx);
    crate::preview::bind_keys(cx);
    crate::diff_view::bind_keys(cx);
    crate::epub_peek::bind_keys(cx);
    crate::books::bind_keys(cx);
    crate::terminal::bind_keys(cx);
    crate::player::bind_keys(cx);
    let mut extra = vec![];
    for cmd in COMMANDS {
        let key = changed.get(cmd.id);
        let others = more.get(cmd.id).map_or(&[][..], |v| v.as_slice());
        if key.is_none() && others.is_empty() {
            continue;
        }
        let Ok(predicate) = KeyBindingContextPredicate::parse(cmd.context) else {
            continue;
        };
        let predicate: Rc<KeyBindingContextPredicate> = predicate.into();
        if key.is_some() {
            // The command's own keys do nothing where each was bound now.
            if let Ok(off) = load(cmd.key, Box::new(NoAction), &predicate) {
                extra.extend(off);
            }
            for (k, ctx) in cmd.extra {
                let Ok(p) = KeyBindingContextPredicate::parse(ctx) else {
                    continue;
                };
                if let Ok(off) = load(k, Box::new(NoAction), &Rc::new(p)) {
                    extra.extend(off);
                }
            }
        }
        // Bound after that, so its own key put back as another of its keys works again.
        for k in key.into_iter().chain(others).filter(|k| !k.is_empty()) {
            if let Ok(action) = cx.build_action(cmd.action, None) {
                if let Ok(on) = load(k, action, &predicate) {
                    extra.extend(on);
                }
            }
        }
    }
    cx.bind_keys(extra);
}

/// `key`, and its [`mac_twin`] when it has one, bound to `action` where `predicate` holds.
fn load(
    key: &str,
    action: Box<dyn gpui::Action>,
    predicate: &Rc<KeyBindingContextPredicate>,
) -> Result<Vec<KeyBinding>, gpui::InvalidKeystrokeError> {
    let one = |k: &str, a: Box<dyn gpui::Action>| {
        KeyBinding::load(
            k,
            a,
            Some(predicate.clone()),
            false,
            None,
            &gpui::DummyKeyboardMapper,
        )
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

    #[test]
    fn every_command_has_its_own_id() {
        let mut ids: Vec<&str> = COMMANDS.iter().map(|c| c.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), COMMANDS.len());
    }

    #[test]
    fn every_command_binds() {
        for c in COMMANDS {
            let p: Rc<KeyBindingContextPredicate> =
                KeyBindingContextPredicate::parse(c.context).unwrap().into();
            assert!(load(c.key, Box::new(NoAction), &p).is_ok(), "{}", c.id);
        }
    }
}
