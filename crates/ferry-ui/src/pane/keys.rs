//! The pane's key actions, and the keys bound to them.

use super::*;

actions!(
    pane,
    [
        ToggleView,
        ViewList,
        ViewThumbs,
        ViewColumns,
        ViewCode,
        Back,
        Forward,
        Up,
        Refresh,
        Open,
        SelectNext,
        SelectPrev,
        ExtendNext,
        ExtendPrev,
        SelectAll,
        Rename,
        NewFolder,
        NewTextFile,
        Delete,
        Copy,
        Cut,
        Paste,
        PasteInto,
        CopyToOther,
        MoveToOther,
        TogglePreview,
        ToggleMaximizePreview,
        SwitchPreviewFocus,
        Upload,
        Download,
        Find,
        AddFav,
        OpenInTab,
        EditText,
        ToggleHidden,
        DeleteForever,
        TypePath,
        ToggleTerminal,
        QuickLook,
        OpenInApp,
        CopyName,
        CopyPath,
        GetInfo,
        ClearSelection,
        SortByName,
        SortByKind,
        SortByDate,
        SortBySize,
        SortAscending,
        SortDescending,
        ReplaceNames,
        ArrowLeft,
        ArrowRight,
        PathUp,
        PathDown,
        PathComplete,
        ReadBook,
        CheckBook,
        ShowAsText,
        ShowAsBytes,
        OpenAsZip,
        OpenAsVideo,
        ConvertToZip,
        ArchiveAsZip,
        OpenLocation,
    ]
);

pub const CONTEXT: &str = "Pane";
/// Where the pane's keys that type a letter, go around or delete work: not in a text field
/// inside it.
pub const KEYS_CONTEXT: &str = "Pane && !TextField";
/// Where a key the editor, the terminal or a field would type with reaches the pane: none of them
/// has the keyboard. A PDF's or a find bar's own Shift+Return comes first, being bound inside.
pub const NOT_TYPING_CONTEXT: &str =
    "Pane && !TextField && !Editor && !Terminal && !PathField && !BookType";

pub fn bind_keys(cx: &mut App) {
    let c = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("enter", Open, c),
        KeyBinding::new("down", SelectNext, c),
        KeyBinding::new("up", SelectPrev, c),
        KeyBinding::new("shift-down", ExtendNext, c),
        KeyBinding::new("shift-up", ExtendPrev, c),
        KeyBinding::new("secondary-a", SelectAll, c),
        KeyBinding::new("f2", Rename, c),
        KeyBinding::new("secondary-shift-n", NewFolder, c),
        KeyBinding::new("secondary-c", Copy, c),
        KeyBinding::new("secondary-x", Cut, c),
        KeyBinding::new("secondary-v", Paste, c),
        KeyBinding::new("f5", CopyToOther, c),
        KeyBinding::new("f6", MoveToOther, c),
        KeyBinding::new("secondary-f", Find, c),
        KeyBinding::new("secondary-.", ToggleHidden, c),
        KeyBinding::new("secondary-l", TypePath, c),
        KeyBinding::new("secondary-p", TogglePreview, c),
        KeyBinding::new("secondary-m", ToggleMaximizePreview, c),
        // As a Mac reports them too (⇧⌘1 comes as ⌘!: `keys::mac_twin`).
        KeyBinding::new("secondary-shift-1", ViewList, c),
        KeyBinding::new("secondary-!", ViewList, c),
        KeyBinding::new("secondary-shift-2", ViewThumbs, c),
        KeyBinding::new("secondary-@", ViewThumbs, c),
        KeyBinding::new("secondary-shift-3", ViewColumns, c),
        KeyBinding::new("secondary-#", ViewColumns, c),
        KeyBinding::new("secondary-shift-4", ViewCode, c),
        KeyBinding::new("secondary-$", ViewCode, c),
        KeyBinding::new("ctrl-`", ToggleTerminal, c),
        KeyBinding::new("secondary-i", GetInfo, c),
        KeyBinding::new("escape", ClearSelection, c),
        KeyBinding::new("secondary-r", ReplaceNames, c),
        KeyBinding::new("left", ArrowLeft, c),
        KeyBinding::new("right", ArrowRight, c),
        KeyBinding::new("alt-secondary-f", ReplaceNames, c),
    ]);
    // Going around and deleting: not while a field has the keyboard, whose own keys (by words,
    // to the line's ends, deleting) are these with a modifier, and a key it doesn't take would
    // otherwise reach the pane.
    let files = Some(KEYS_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("alt-left", Back, files),
        KeyBinding::new("secondary-[", Back, files),
        KeyBinding::new("alt-right", Forward, files),
        KeyBinding::new("secondary-]", Forward, files),
        KeyBinding::new("alt-up", Up, files),
        KeyBinding::new("secondary-up", Up, files),
        KeyBinding::new("backspace", Up, files),
        KeyBinding::new("secondary-down", Open, files),
        KeyBinding::new("delete", Delete, files),
        KeyBinding::new("secondary-backspace", Delete, files),
        KeyBinding::new("shift-delete", DeleteForever, files),
        KeyBinding::new("shift-backspace", DeleteForever, files),
    ]);
    // In the path field, which has the keyboard while it's typed in.
    let f = Some("PathField");
    cx.bind_keys([
        KeyBinding::new("up", PathUp, f),
        KeyBinding::new("down", PathDown, f),
        KeyBinding::new("tab", PathComplete, f),
    ]);
    // Keys that type a letter: not while a field (the filter, Go to page) has the keyboard.
    let typing = Some(KEYS_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("space", TogglePreview, typing),
        KeyBinding::new("/", Find, typing),
        KeyBinding::new("shift-tab", SwitchPreviewFocus, typing),
    ]);
    cx.bind_keys([KeyBinding::new(
        "shift-enter",
        ToggleMaximizePreview,
        Some(NOT_TYPING_CONTEXT),
    )]);
}
