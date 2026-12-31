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
        SendNearby,
        DownloadFromWeb,
        TogglePreview,
        ToggleMaximizePreview,
        SwitchPreviewFocus,
        Upload,
        Download,
        Find,
        AddFav,
        OpenInTab,
        OpenInPane,
        ComparePane,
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
        SortByTags,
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
        OpenAsArchive,
        OpenAsZip,
        OpenAsVideo,
        ConvertToZip,
        MergeArchive,
        ConvertToFsid,
        ReducePdf,
        ConvertPictures,
        UnlockPdf,
        MergePdfs,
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
        crate::keys::key("enter", Open, c, cx),
        crate::keys::key("down", SelectNext, c, cx),
        crate::keys::key("up", SelectPrev, c, cx),
        crate::keys::key("shift-down", ExtendNext, c, cx),
        crate::keys::key("shift-up", ExtendPrev, c, cx),
        crate::keys::key("secondary-a", SelectAll, c, cx),
        crate::keys::key("f2", Rename, c, cx),
        crate::keys::key("secondary-shift-n", NewFolder, c, cx),
        crate::keys::key("secondary-c", Copy, c, cx),
        crate::keys::key("secondary-x", Cut, c, cx),
        crate::keys::key("secondary-v", Paste, c, cx),
        crate::keys::key("f5", CopyToOther, c, cx),
        crate::keys::key("f6", MoveToOther, c, cx),
        crate::keys::key("secondary-f", Find, c, cx),
        crate::keys::key("secondary-.", ToggleHidden, c, cx),
        crate::keys::key("secondary-l", TypePath, c, cx),
        crate::keys::key("secondary-p", TogglePreview, c, cx),
        crate::keys::key("secondary-m", ToggleMaximizePreview, c, cx),
        // As a Mac reports them too (⇧⌘1 comes as ⌘!: `keys::mac_twin`).
        crate::keys::key("secondary-shift-1", ViewList, c, cx),
        crate::keys::key("secondary-!", ViewList, c, cx),
        crate::keys::key("secondary-shift-2", ViewThumbs, c, cx),
        crate::keys::key("secondary-@", ViewThumbs, c, cx),
        crate::keys::key("secondary-shift-3", ViewColumns, c, cx),
        crate::keys::key("secondary-#", ViewColumns, c, cx),
        crate::keys::key("secondary-shift-4", ViewCode, c, cx),
        crate::keys::key("secondary-$", ViewCode, c, cx),
        crate::keys::key("ctrl-`", ToggleTerminal, c, cx),
        crate::keys::key("ctrl-`", ToggleTerminal, Some("Terminal"), cx),
        crate::keys::key("secondary-i", GetInfo, c, cx),
        crate::keys::key("escape", ClearSelection, c, cx),
        crate::keys::key("secondary-r", ReplaceNames, c, cx),
        crate::keys::key("left", ArrowLeft, c, cx),
        crate::keys::key("right", ArrowRight, c, cx),
        crate::keys::key("alt-secondary-f", crate::app::FindInFolder, c, cx),
    ]);
    // Going around and deleting: not while a field has the keyboard, whose own keys (by words,
    // to the line's ends, deleting) are these with a modifier, and a key it doesn't take would
    // otherwise reach the pane.
    let files = Some(KEYS_CONTEXT);
    cx.bind_keys([
        crate::keys::key("alt-left", Back, files, cx),
        crate::keys::key("secondary-[", Back, files, cx),
        crate::keys::key("alt-right", Forward, files, cx),
        crate::keys::key("secondary-]", Forward, files, cx),
        crate::keys::key("alt-up", Up, files, cx),
        crate::keys::key("secondary-up", Up, files, cx),
        crate::keys::key("backspace", Up, files, cx),
        crate::keys::key("secondary-down", Open, files, cx),
        crate::keys::key("delete", Delete, files, cx),
        crate::keys::key("secondary-backspace", Delete, files, cx),
        crate::keys::key("shift-delete", DeleteForever, files, cx),
        crate::keys::key("shift-backspace", DeleteForever, files, cx),
    ]);
    // In the path field, which has the keyboard while it's typed in.
    let f = Some("PathField");
    cx.bind_keys([
        crate::keys::key("up", PathUp, f, cx),
        crate::keys::key("down", PathDown, f, cx),
        crate::keys::key("tab", PathComplete, f, cx),
    ]);
    // Keys that type a letter: not while a field (the filter, Go to page) has the keyboard.
    let typing = Some(KEYS_CONTEXT);
    cx.bind_keys([
        crate::keys::key("space", TogglePreview, typing, cx),
        crate::keys::key("/", Find, typing, cx),
        crate::keys::key("shift-tab", SwitchPreviewFocus, typing, cx),
    ]);
    cx.bind_keys([crate::keys::key(
        "shift-enter",
        ToggleMaximizePreview,
        Some(NOT_TYPING_CONTEXT),
        cx,
    )]);
}
