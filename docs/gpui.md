# Working on Ferry (crates/ferry-ui)

`crates/ferry-ui` is Ferry, the app, drawn with [GPUI](https://gpui.rs), the GPU
UI framework Zed is built on. It sits on `crates/ferry-core`, so a file listed,
opened or copied goes through ferry-core's code, and its backups.

This guide is for working on that crate: how it's built and laid out, the
patterns it follows, the GPUI behaviour that isn't obvious, and how to add a
feature. The root `AGENTS.md` applies here too.

## What it has

The root `README.md` lists what the app does. A few things that aren't obvious
from it:

- **Tabs** are a folder's files, a database, a Search tab, one file alone, two
  files compared or Find duplicates (`TabKind`). All but the last come back at
  launch (`Reopen`) when they're first shown. A search opens in a new tab, a
  database in a pane beside the files (`Ferry::side_pane`), and what goes to a
  folder from outside a pane uses `Ferry::files_pane`: the files beside a
  database, else a new tab, which leaves a search, a book and a preview filling
  the pane as they are. A folder opened from a search's results takes the Search tab's
  place, and Back runs the search again (`Past`). Words searched for from the
  path bar make the tab a Search tab of that folder (`Pane::in_folder`); the
  filter box's searches don't. A script's list (`ferry.show`) is a Search tab
  too (`Pane::listed`). Results from any folder (`Pane::is_from_anywhere`) stay
  when the filter box narrows them, and a script gets them, never the folder
  under them (`Pane::script_items`). Closing a pane, tab, workspace or the
  window with unsaved edits stops at the pane that has them. A tab holds up to
  12 panes (`app/tab.rs`), and nothing makes one of
  100 px or less across or down (`Ferry::cramps`, `Node::cramps`): a split, a
  move or a drop with no room is refused and said, and a database opens in a new
  tab. A window made smaller may still leave one. A tab dragged onto a pane's
  edge puts its panes there. With more than one, each file browser's address bar
  and each database's bar starts with a grip (`pane_grip`) and ends with Close
  (`Pane::place`, set as the tab is drawn); a book and Find duplicates have no
  such bar, so get a line over them for the two (`Ferry::pane_head`). "The other
  pane" is never a database (`Tab::other`), whose folder isn't seen. The grip drags the pane
  (`DraggedPane`): to a side of another pane (`move_pane`, `Node::moved`), or to
  the tabs, to be one (`pane_to_strip`). A terminal is dragged by its grip or title. A tab
  may have no file browser at all, only a terminal.
- **Kinds of pane** (`app/kinds.rs`, `New`): files, a terminal, the editor on one
  file, a document, two files compared, a database. The split button's menus, a
  right-click on New tab and the button at the start of every pane's status bar
  (`kind_button`) offer the same ones through `Ferry::make`, which uses the files
  picked or asks for them. Changing a pane goes through `Ferry::stopped` first:
  unsaved edits, work going on (`Pane::held`) or a program running in a terminal
  (`terminal::busy`) refuse it. The file browser a pane was is kept in
  `Ferry::behind`, so changing back finds it as it was. A pane showing one file
  (`pane/one.rs`) is a pane whose `one` is set; its file is one of the Editor's
  `docs`, so saving and closing are the Editor's, and a second file opened there
  makes it the whole Editor. Ask `Pane::shows_files` before treating a pane as a
  folder.
- **Columns** start at a folder opened from elsewhere (`Pane::open_place`,
  `show_file`, a new tab); `Pane::go` is for going on from the files listed, and
  keeps the columns before. The folder shown is the column with the focus, and
  has a wash: a click in a column shows its folder (`Pane::column_click`, and
  its rows' clicks), and a folder opened with the keys gets its first item
  picked (`Pane::go_picking`).
- **Sizes** dragged (the sidebar, preview, terminal, a script's rows, a
  book's left column, the columns of a database's Structure, the Browse dialog
  and Rename several) are kept in settings (`Prefs::sizes`, `split.rs`).
- **Hover buttons**: a sidebar heading's and row's buttons show only under the
  pointer, drawn inside the row at its right end (`sidebar::row_buttons`): GPUI
  can't switch an element's display on hover, so they fade in over the name's
  end.
- **Copies not finished at a quit** (between the computer's folders) are offered
  at the next launch with Resume and Dismiss (`unfinished` in
  `ferry.settings.json`).
- **Keys** can be changed in Settings > Keyboard; + gives a command more keys
  (`more_keys`).
- **The text preview** reads a file a piece at a time as it's scrolled, up to 8
  MB.

Things to know:

- **A book's chapters read as text.** GPUI can't show HTML, so the reader shows
  each chapter's headings, paragraphs and pictures (`books::blocks`), without
  the book's styles (so does the EPUB preview). A paragraph's or heading's words
  can be typed in on that page (`books/typing.rs`, through `Book::edit_words`,
  which splices only the words changed into the XHTML); anything else (markup,
  splitting or joining paragraphs) is edited as the chapter's XHTML in the
  editor (Raw content). There is no visual chapter view. The Contents tab acts
  on the row picked with the buttons above the list (move, a level in or out,
  take out, rename) instead of a menu. Buttons over the list add an empty
  chapter after the one picked (`Book::add_chapter`), and add to the book's
  table of contents the chapters it lacks (`Book::add_chapters_to_toc`), making
  one, and its page `toc.xhtml`, when there's none. The page goes in the reading
  order, after the cover, so it's listed with the chapters. A right-click on the
  page sets a bookmark at that paragraph (`Book::add_bookmark_at`, which gives
  it an id).
- **The player decodes with ffmpeg** (frames and samples, see
  `ferry_core::preview::media::ffmpeg::decode`). It needs an ffmpeg (the app's own in
  `libs/ffmpeg`, or one on the PATH). Played faster, the sound is higher
  (rodio's speed). The preview plays a video or sound inline
  (`preview/media_view.rs`, paused at first, ‹ › for the folder's media,
  decoding stops when the selection moves); the seek bar shows the time and a
  frame (`ffmpeg::decode::still`, one run at a time, newest ask wins) and is
  dragged to scrub; badges fade after a second; in full screen the controls
  overlay the picture and hide when the pointer rests (GPUI 0.2.2 can't hide the
  pointer itself). Settings > Media "Turn the controls with the video" moves the
  controls to the edge the video's bottom went to (they aren't rotated). Pop-out
  is a `WindowKind::PopUp` (always on top on macOS), sized to the video, with
  the subtitles carried.
- **Databases open in a pane** beside the files, a second one under the first
  (in a new tab when this one is full): a SQLite file from the list, or a connection
  from the Databases button (SQLite, file indexes, the extension drivers that
  are on, as PostgreSQL, optionally through an SSH server), with tables, rows a
  page at a time, SQL, a table's structure, the diagram of tables and foreign
  keys, exports to Downloads (CSV, JSON, SQL), and, where changes are allowed,
  changing a cell, adding and deleting rows. A database's tree (tables, views,
  columns, SQL scripts) is in the Developer view, under its connection (or, for
  a file, its own row): `Ferry::dbs` lists the `DbView`s open in panes, and the
  sidebar draws each one's `DbView::side_tree`. A click on a kept connection
  only picks it; Connect in its menu shows the view already open for it, and
  connects again only when that session no longer answers.
- **Notices are in one panel, Notifications** (`app/notes.rs`), at the bottom
  right over the status bar: what a pane says (`Pane::tell`), the notes of the
  database view, books, Search, Duplicates, Backups and Settings (`told.rs`),
  and work going on, with its progress. Don't draw a message as a card of its
  own. The panel shows itself for 10 s when something is said (longer under the
  pointer) and while work goes on; a click on the device in the status bar opens
  or closes it. Its top, left and corner are dragged to resize it. Form messages
  stay beside their buttons.
  Don't say what is seen at once (hidden files shown, a copy put on the
  clipboard, nothing left to undo); say what fails, and what copies, moves,
  deletes and undoing did. Words that name a folder things went into carry it
  (`Pane::tell_of`, `Job::to`), and `notes::naming` draws it in the accent
  colour: a click goes there. A row's buttons are one under another at its right
  (`notes::stacked`).
- **Paths are shown** with `platform::shown` or `shown_on` (`shown_native` for a
  `Path`), which write `~` for the home folder. What's copied or handed to a
  program is whole (`platform::native`).
- **Lists are kept in `ferry.settings.json`** with the app's data (favourites,
  panes and tabs, workspaces, sync pairs, Wi-Fi addresses, settings), and
  servers in `connections.json`.
- **Saving fsd's results as `.efu`** is a button on the notification that says
  how many were found on the computer, not in the search line.
- **A script's shortcut** opens Run script and runs it there, rather than in the
  pane's notice, and needs ⌘, ⌃ or ⌥ (or is a function key), so typing in a
  field is never taken. It does nothing while Settings is open.
- **Screen readers** (VoiceOver, Narrator, Orca) are told the main window: the
  file list, sidebar, tabs, path bar, menus, dialogs and settings. The code
  editor, the readers (PDF, EPUB), books and databases aren't yet.
- **Buttons from the keyboard**: ⌘F6 (Ctrl+F6) goes to the first one, Tab and
  ⇧Tab go on, Space or Enter presses it and Esc goes back to the files
  (`reach.rs`). A press of the mouse ends it.

### Not done yet

To do, in about the order they matter:

- **Books**: the visual chapter editor (a book's pages are HTML, which GPUI
  can't show) and so adding an entry to the contents, which takes a place picked
  in it (`epub.rs`).

## Build, run, test

Run these in `crates/ferry-ui`, or at the root with `-p ferry-ui`:

```sh
cargo run --release [-- FOLDER]  # run it, on FOLDER if given (a debug build draws more slowly)
cargo test                       # its own tests
cargo clippy --all-targets       # keep it free of warnings
cargo fmt                        # rustfmt
cargo build --no-default-features  # without fsd: keep this building too
```

fsd (the palette's `:` search, Settings > Search's index, and one of the two
ways a changed folder is known to need listing again: the other is
`platform::follow_folders`, the system itself, for the folders shown) is the `fsd` feature, on by default here.

Changes to ferry-core are tested at the root: `cargo test -p ferry-core` (and
with `--features fsd`). A change there must keep this crate building.

`scripts/ferry.sh build [--debug] [--rebuild-fsd] [--fsd-features LIST] [--zip]`
(at the repo root; on Windows from Git Bash, or `scripts/ferry.ps1 build
[-Debug] [-RebuildFsd] [-FsdFeatures LIST] [-Zip]` from PowerShell) builds the
app and bundles it into the root's `target/<profile>/bundle/`: `Ferry.app` on
macOS, a `Ferry` folder elsewhere. It builds fsd into `libs/fsd` (when missing
or older than its crates) and carries it as `ferry-fsd`, fetches PDFium and
ffmpeg into `libs/` when missing (on macOS, ffmpeg's libraries are built from
source, a few minutes the first time), and on macOS bundles libmtp and libusb.

PDFium and ffmpeg: a debug build looks in `libs/pdfium` and `libs/ffmpeg` (its
`lib` and `bin`; `scripts/ferry.sh libs`, or `ferry.ps1` on Windows), a release
build in its bundle. ffmpeg on the PATH works too.

The icon (`assets/icon.svg`, a folder with a two-headed arrow; `icon.png` and
`icon.ico` are drawn from it with `rsvg-convert`) is put on the Dock at launch
on macOS, built into the exe on Windows (`build.rs`, with `winresource`;
mingw-w64's `windres` when cross-building), and found through the app id
`ferry-ui` on Linux, once the desktop file and icon are installed.
`app_icon::show` redraws it in the accent colour (with resvg) at launch and when
the accent changes: on the Dock; on Windows on the windows and their class
(title bar, taskbar, Alt+Tab; Explorer and pinned shortcuts keep the exe's
orange); under X11 as the windows' `_NET_WM_ICON`. Under Wayland, and in GNOME's
dock, it stays the desktop file's.

```sh
install -Dm644 assets/ferry-ui.desktop ~/.local/share/applications/ferry-ui.desktop
install -Dm644 assets/icon.png ~/.local/share/icons/hicolor/512x512/apps/ferry-ui.png
```

A folder, file or `file://` address given as the first argument, or on macOS
sent by another program, opens in a tab (`tabs::show_handed`). **Settings >
General** makes Ferry what opens folders (`settings/browser.rs`,
`ferry_core::platform::browser`): on macOS the global `NSFileViewer` and Launch
Services' handler for `public.folder`, on Windows a verb on `Directory` and
`Drive` in the user's registry, on Linux `xdg-mime`. What was there before is
kept and put back. Only the built app offers it, as the system must find it
again. On Windows and Linux each folder opened starts another Ferry.

On Windows, the window draws with DirectX. On macOS it uses Metal, and needs
Xcode's command-line tools with the Metal toolchain
(`xcodebuild -downloadComponent MetalToolchain`); without it, build with
`--features gpui_platform/runtime_shaders` and the shaders are compiled when the
app starts. On Linux it uses Vulkan under Wayland or X11, and needs their
development packages: Zed's Linux build instructions list them. Windows and
macOS have been tried.

`cargo build` warns that `proc-macro-error2`, a dependency of GPUI's, has code a
future Rust will reject. That's GPUI's to fix.

### In the workspace

ferry-ui is a member of the repo's workspace, so it shares the root's
`Cargo.lock`, `target/`, profiles and patches. It isn't in `default-members`: a
plain `cargo build` or `cargo test` at the root doesn't compile GPUI, nor need
its tools; `-p ferry-ui` or running cargo in this folder does, and so does
`--workspace`.

GPUI pins some dependencies to exact versions, and there is one lock for all, so
a new GPUI can hold back or move a version the fs crates use too: look at the
change to `Cargo.lock` before keeping it. If one ever holds fsd back, give this
crate its own `[workspace]` again (with the root's `[patch.crates-io]` and
`[profile.dev]`) and put it in the root's `exclude`.

A debug build optimises every crate but this one: the root `Cargo.toml` names
the workspace's crates the app runs (`[profile.dev.package.ferry-core]` and the
like). Add one there when the app gets another.

## How it's put together

| File                                                                       | What it does                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| -------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `main.rs`                                                                  | Starts the app: assets, keys (`keys::bind_all`), the window, one `AppState` (phones' sessions closed on quitting).                                                                                                                                                                                                                                                                                                                                       |
| `app.rs`, `app/`                                                           | The window (`Ferry`): its state, start and drawing in `app.rs`; the rest by subject in `app/` (`tabs`: the strip, `tab`: one tab's panes, `kinds`: what a pane is and changing it, `sidebar`, `activity`, `events`, `transfers`, `compare`, `devices`, `servers`, `panels`, `commands`, `workspaces`, `history`). `app/sidebar.rs` puts the sections together; each section is its own file in `app/sidebar/` (`places`, `saved`, `devices`, `servers`, and `tree` for the rows).                                                    |
| `app_icon.rs`                                                              | The app's icon on each system, in the accent colour (the Dock on macOS; the windows on Windows and X11; the app id on Linux).                                                                                                                                                                                                                                                                                                                            |
| `split.rs`                                                                 | Parts dragged to resize: the edge (`split::edge`, of a part on the left, right or bottom), a left column with its edge (`split::column`), a table's heading cell with its edge (`split::heading`), the listener that follows the pointer (`split::follow`, checking the edge's key, as every drag-move listener hears every drag of its type) and the sizes in `Prefs::sizes`, saved when let go.                                                                                                |
| `pane.rs`, `pane/`                                                         | A pane: its state and drawing in `pane.rs`; by subject in `pane/` (`load` (listing a folder), `nav`, `pathbar` (the path bar), `commands`, `menu`, `filter`, `compare`, `drag`, `shown`, `columns`, `keys`, `words`, `helpers`, `terminal`, `code` (the Editor view), `one` (one file, or two compared, without a folder), `view` with `view/bars` and `view/thumbs`; tests in `tests`).                                                                                                                      |
| `preview.rs`, `preview/`, `pdf.rs`, `pdf/`                                 | The preview beside a pane's list (`preview/`: `loading`, `text`, `pictures`, `fonts`, `tree`: archives and file indexes); the PDF reader (`pdf/`: `draw`, `view`, `select`, `find`, `side`, `outline`: editing the contents, `pages`: turning, moving, deleting and extracting pages).                                                                                                                                                                                                                            |
| `editor.rs`, `editor/`                                                     | The text editor, which knows nothing of where its text is kept: `Editor::new` (a view with a status bar: a book's chapter), `text_box` (a box in a form, in a language) and `log_box` (read only). Its owner keeps the text on `EditorEvent::Save`. `editor/` has `moves`, `edits`, `find`, `whole`, `mouse`, `text`, `draw`, `input` (the IME input handler) `layout` (Format and Minify, `ferry_core::code`), `runs` (the gutter's ▶ beside each request or SQL statement) and `changes` (the lines changed since the last commit, going from one to the next, and the status bar's blame). Columns are the characters seen (`text::cells`: a combining mark takes none, 中 and emoji two), and text is drawn in pieces at their columns, so a substitute font's widths move nothing after them. |
| `file_editor.rs`                                                           | A text file on a device, in a pane or as an SQL script: the editor with the file's version, Save, the choice after a conflict, its local history, and what git's last commit has of it (`file_editor/changes.rs`, looked at every few seconds).                                                                                                                                                                                                                                                                                                    |
| `player.rs`, `player/`, `books.rs`, `books/`, `db.rs`, `db/connect.rs`     | The player, in the preview and in a window of its own (`player/`: `playback`, `tracks` (subtitles), `input`, `resume`, `audio`, `controls`, `still`, `badge`, `shape` (the plain arithmetic), `follow` (through a rename or move)); shown in a pane in place of the files: a book (`books/`: `panels`, `save`, `info`, `find`, `text`, `reading`, `select`, `typing`, `prose`, and the Library panel, `library`), a database (and the connection panel). |
| `terminal.rs`                                                              | A terminal, a pane of its own (`vt100` screen, keys to bytes).                                                                                                                                                                                                                                                                                                                                                                                               |
| `backups.rs`, `dupes.rs`, `import.rs`, `scripts.rs`, `batch.rs`, `wifi.rs`, `nearby.rs` | Panels shown in place of the panes (Backups is a tab of Settings): Find duplicates, Import photos, Run script, Rename several, Connect over Wi-Fi, Nearby computers.                                                                                                                                                                                                                                                                                                       |
| `settings.rs`, `settings/`                                                 | Settings, the dialog (`Prefs`, a global kept in `ferry.settings.json`): General (look, accent colour), Files, Search (fsd), Keyboard, Formatters (`settings/formatters.rs`: the user's commands for Format), Backups (`BackupsView`) and History (what can be undone; `settings/records.rs`).                                                                                                                                                                                                                                   |
| `keys.rs`                                                                  | The commands whose keys can be changed, and binding every module's keys with the changes.                                                                                                                                                                                                                                                                                                                                                                |
| `search.rs`                                                                | Search (the activity bar), in the sidebar's place: anywhere on the computer with fsd; Open in a new tab puts the results in a pane's tab (`Pane::show_found`).                                                                                                                                                                                                                                                                                           |
| `palette.rs`, `palette/quick.rs`                                           | The command palette (⇧⌘P): actions, places, and fsd's search; in `palette/quick.rs`, quick open (⌘O), its files listed and searched off the UI thread (ferry-core's `walk` and `quick`).                                                                                                                                                                                                                                                                 |
| `find_in.rs`                                                               | Find in folder (⌥⌘F), in a dialog over the window (`Ferry::dialog_layer`), which keeps what it found until it's opened on another project: the fields, the lines found grouped by file, and opening one (`Ferry::open_found`, `Pane::open_line`); the search is ferry-core's `find_in`, run off the UI thread and stopped by dropping it. With Replace: its field, the ticks, and each line as it will be. A document's match (Include documents) opens in the preview: `Pane::show_document` hands a `Look` to `Preview::look_for`, and the reader finds the same text itself and goes to that match (`look` and `land` in `pdf/find.rs` and `epub_peek/find.rs`, `OfficeView::look`). |
| `space.rs`                                                                 | What takes space, in the same dialog: a folder's sizes as a list or a map. |
| `code_index.rs`, `app/code_index.rs`, `settings/code.rs`                   | fsd's code folders: what the app asks of fsd goes through `code_index::Api` (a test sets its own as `code_index::Seam`), the offer as a git project opens in the Editor, the menu's and Find in folder's "Index this folder", and Settings > Search's list. |
| `app/replace.rs`                                                           | Replace in folder, once asked: files with changes not saved are changed in their tabs, the rest by ferry-core's `find_in::replace` as a job. `app/history.rs` undoes both in one step. |
| `ask.rs`, `ask/`                                                           | A question in a dialog over the window (`Ask`), before deleting; an archive's or PDF's password (`ask::password`); the name of a file about to be made (`ask::name`).                                                                                                                                                                                                                                                                                              |
| `servers.rs`                                                               | The form that adds or changes a server connection.                                                                                                                                                                                                                                                                                                                                                                                                       |
| `text_field.rs`                                                            | A one-line text field with the system's text input. GPUI has none.                                                                                                                                                                                                                                                                                                                                                                                       |
| `widgets/`, `icons.rs`, `theme.rs`                                         | Icon buttons, word buttons, tick boxes, menus, tooltips; icons; colours by role, light and dark, in Arke's neutral greys, with an accent colour to choose (`Accent`, Blue by default).                                                                                                                                                                                                                                                                   |
| `folder.rs`, `places.rs`, `store.rs`                                       | Reading and sorting a folder and its words; the usual folders; `ferry.settings.json`. No GPUI in them, so they're unit-tested.                                                                                                                                                                                                                                                                                                                           |

### The window, panes and what goes where

- **`Ferry`** (app.rs) owns the tabs: `tabs`, with `tab_on` the one shown. A tab
  (`app/tab.rs`) is a tree of splits (`ferry_core::panes`, no GPUI) whose leaves
  are its panes, a `Pane` or a terminal, and `focus` is the one with the keyboard.
  `active_pane` is always a `Pane`: with a terminal focused, the one last used,
  which in a tab of only a terminal is one that isn't shown (`Tab::behind`).
  The sizes of a tab's splits are in its tree, kept with the session
  (`store::SavedTab`), not in `Prefs::sizes`. Go through all panes with `every`,
  the shown tab's with `tab()`. `Ferry` subscribes to each pane's `PaneEvent`s and
  does what needs both panes or the window: transfers, compare, the clipboard,
  undo, remembering.
- **The activity bar** down the left edge (`Ferry::activity_bar`) switches
  between the files (again: the sidebar shown or hidden), Search, Databases and
  the palette, with Backups, History and Settings at the bottom. A panel it
  opens is marked with `tool(..)`, so its button shows pressed.
- **A panel** (Find duplicates, Import photos…) replaces the panes:
  `show_panel(view, subscription)`. Each panel is its own view with its own
  event enum (`DupesEvent`, `ImportEvent`…), always with a `Close`. History and
  Backups are one panel with a tab for each (`Ferry::records`): the tab row and
  its Close are the app's, so `BackupsView` has no title or `Close` of its own.
- **A sync** (`SyncBar`, `sync.rs`) is between two panes of a tab: the folders are
  opened in them (`Ferry::open_sync`), marked as Compare marks them, and each
  pane has its part under its address bar (`SyncSide`): the folder synced has
  the ways to do it and the button, the one it's synced into what changes in it.
  The folder synced is always on the left: Swap exchanges the two panes. It ends
  when one of them closes (`stop_sync`).
- **In a pane** (the editor, a book, a database) a view replaces the pane's
  files while it's open: the pane holds `Option<(Entity<…>, Subscription)>` and
  its `render` returns that view instead.
- **Over the window**: Settings, the palette and the server form, in an
  absolute, occluding layer. Settings (`Ferry::settings`, `open_settings_at`)
  dims the window, closes on Escape or a click outside, and hands the keyboard
  back to the active pane. So do Find in folder and what takes space
  (`dialog_layer`), one at a time: showing a tab, a pane or a panel puts them away
  (`hide_dialog`), and `refocus` gives an open one the keyboard.
- **Settings** are `Prefs`, a GPUI global (`prefs(cx)`); change it with
  `cx.set_global(p)` and `remember` saves it. Add a field with
  `#[serde(default)]` so older `ferry.settings.json` files still load.
- **Undo**: anything that can be taken back pushes `(what, Undo)` onto
  `Ferry::undos` (from a pane through `PaneEvent::Did`). `ferry_core::undo` does
  the taking back, after checking things are still as they were left.

### The backend

Everything that touches files goes through ferry-core.

- **`AppState`** (`ferry_core::state`) holds what's connected: `state.mac` is
  the computer, `state.source(Some(id))` a phone or server.
- **`Device`** lists, reads, writes and removes. Writes and removes check the
  version and make a backup, so never go around them.
- **Paths are app paths**, `/a/b`, and `/C:/Users` on Windows. Convert with
  `platform::native` only where the file system or the user sees a path; use
  `device::dirname`, `basename` and `join` for the rest.
- **`platform`** has what differs between systems. Don't add `cfg`s to the UI
  for that; add a function to ferry-core's `platform.rs`.

A big view is split by subject: the struct, its constructor and `render` stay in
the module's own file, and each child module (`app/tabs.rs`…) adds an
`impl Ferry` block with `use super::*;`. Methods there are `pub(super)` (or
`pub(in crate::pane)` a level deeper) so the rest of the view can call them. Add
a method to the file of its subject, and a new subject as a new file.

## Patterns

### Slow work stays off the UI thread

Anything in ferry-core may block (a phone's folder, ffprobe, a server). Run it
on the background executor and come back with `update`; `Pane::load` is the
model:

```rust
self.asked += 1;
let asked = self.asked;
cx.spawn(async move |this, cx| {
    let read = cx
        .background_executor()
        .spawn(async move { folder::read(&dev, &path) })
        .await;
    let _ = this.update(cx, |this, cx| {
        if this.asked != asked {
            return; // a later folder was asked for meanwhile
        }
        // store the result, then
        cx.notify();
    });
})
.detach();
```

The `asked` counter keeps a slow answer from replacing a newer one. Never call
ferry-core from `render`: it runs on every frame that something changed.

### Output that keeps coming

A shell's output, a script's lines, fsd's changed folders, ffmpeg's frames come
from threads ferry-core starts. Send them through a channel and read it in a
spawned task: `futures::channel::mpsc::unbounded` for messages (`terminal.rs`,
`scripts.rs`, `follow_changes` in `app/devices.rs`), or a bounded
`std::sync::mpsc::sync_channel` read with `try_recv` on a timer when the
producer should wait (the player's frames).

For a progress that changes often (a transfer), keep it in an
`Arc<Mutex<Option<Progress>>>` the work writes and redraw on a timer while it
runs (`Ferry::tick`).

### Moving logic into ferry-core

Logic belongs in ferry-core, not in the view: a function with plain arguments
and a `Result`, events becoming callbacks (`impl Fn(Progress)`,
`impl FnMut(u32, &[u8])`), run off the UI thread by the caller. Modules made
that way: `dupes`, `import`, `undo`, `rename`, `terminal`, `scripts`,
`fsd_service`, `devices::wifi`.

## GPUI as used here

- **Views** implement `Render` and are made with `cx.new(...)`. `render` builds
  the tree each time; call `cx.notify()` after changing what it reads.
- **Headings stay at the top** while what's under them scrolls (`sticky.rs`): the
  sidebars' sections, and in every tree of folders the open ones the rows in view
  are in. In a scrolling column, put a heading and its rows in `sticky::under`
  (`sticky::nest` for rows with depths) and share one `Held`, the column's
  position, with `scrollbar::div_with`. A uniform list is made with
  `sticky::tree`; scroll it to a row with `scroll_to_item_with_offset`, as many
  rows down as the row is deep, or the folders staying cover it.
- **Trees** put an open folder whose only item is another folder on that one's row
  ("src / main / java", `folder::BETWEEN` between the names), wherever there's a
  tree: a pane's list, the Editor, SQL scripts, the sidebar, archives and file
  indexes. Closed, a folder's row has its own name alone; opening it opens those
  joined with it. The row is the deepest folder's (what's opened, renamed,
  dragged); its arrow closes the outermost. An archive keeps its own row. `folder::join_down` and
  `folder::Place` are the panes' way; a folder not read yet is opened down to
  where it branches in one read (`folder::read_down`).
- **Events** go through `cx.listener(|this, event, window, cx| ...)`. Views talk
  through `EventEmitter` and `cx.subscribe` (`subscribe_in` when the handler
  needs the window).
- **Keys** are actions (`actions!`), bound in a key context:
  `KeyBinding::new("alt-left", Back, Some("Pane"))`, handled by `.on_action` on
  an element with `.key_context("Pane")` and `.track_focus(..)`. `secondary-` is
  ⌘ on macOS and Ctrl elsewhere. Every module's `bind_keys` is called from
  `keys::bind_all`; a key that can be changed in Settings belongs in
  `keys::COMMANDS` too.
- **Bindings come before key listeners.** GPUI matches a key against the
  bindings of every context the focus is in before an element's `on_key_down`
  sees it. The terminal, which wants Enter, Tab and Ctrl keys for the shell,
  binds `NoAction` for them in its own deeper context (`terminal::bind_keys`).
  To catch any key (Settings > Keyboard), use `cx.intercept_keystrokes`.
- **Measuring**: `render` doesn't know its size. Draw a `canvas` that records
  its bounds into an `Rc<Cell<..>>` and use them on the next frame
  (`cx.on_next_frame` asks for one): the terminal's size, the player's seek bar,
  the editor's lines.
- **Long lists** use `uniform_list` (every row the same height; only rows in
  view are built). Give rows `.w_full()`, or they shrink to their text. Rows of
  varying height use `list` with a `ListState`. Its row function, and what that
  calls, must not read the `ListState` (`logical_scroll_top`, `splice`, `reset`,
  ...): GPUI holds it while laying the list out, and reading it there panics
  ("RefCell already mutably borrowed"). Keep what the rows need in a field set
  in `render` before the list, as the PDF reader keeps the top page
  (`PdfView::top`, set in `lay_out`). A long tree among other rows in a column that
  scrolls, where a list of its own can't be, uses `sticky::rows` (the database's
  tree in the sidebar): rows of one height, only those in view built, the open
  ones they're in staying at the top as `sticky::nest` has them. A field typed
  in a row out of view isn't drawn, so it gets no keys: scroll to it when it
  opens.
- **Scroll bars**: everything that scrolls has the slim bar from `scrollbar.rs`,
  shown while it scrolls and faded when still. End a scrolling div or
  `uniform_list` with `.scrollbars()` (`use crate::scrollbar::Scrollbars`). When
  something else keeps its position, pass that handle: `div_with(d, &h)` or
  `uniform(l, Some(&h))` (a `.scrollbars()` there would track its own handle and
  lose yours). A `list` is `scrollbar::list(id, l, &state)`, and a view that
  scrolls itself (the terminal, the hex view) uses `scrollbar::custom` with its
  position in pixels. The bar takes the element's place in the layout, so call
  it last, after every style.
- **The wheel's axis**: a div that scrolls up and down ends its
  `.overflow_y_scroll()` with `.wheel_on_axis()`
  (`use crate::scrollbar::WheelOnAxis`), and `scrollbar::uniform` does it for
  lists. Else GPUI turns a sideways scroll (a mouse's second wheel, Shift and
  the wheel) into up and down. A row that scrolls sideways inside a list needs
  it too, or the wheel moves the row and the list at once. Leave it off only a
  strip with nothing under it that scrolls (tabs), so the wheel moves it.
- **A text field** fills its width only in a column: wrap it in
  `div().flex_1().flex().flex_col()` inside a row.
- **Pictures**: `img(Arc<Image>)` for a file's bytes; `img(Arc<RenderImage>)`
  for pixels made here, which are BGRA (ffmpeg's `bgra` frames as they are;
  PDFium's RGBA swapped). Put it `absolute().inset_0()` with
  `ObjectFit::Contain` to fit a box.
- **Menus** are `deferred(anchored().position(..))`, closed by
  `on_mouse_down_out`. Related items go together, with a line between groups, in
  this order: opening it, looking at or editing what's in it, copying and moving
  it, changing it, Favourites and Properties, and deleting it last. A setting
  sits with what it sets. Where items come and go, list them as `parts` with
  `None` between groups and draw them with `pane::menu::tidy`, which leaves out
  the line of an empty group. **Drag and drop**: `.on_drag(value, preview)` and
  `.on_drop::<T>(..)`; files from the system arrive as `ExternalPaths`.
- **Traits for methods**: `focus_handle` needs `gpui::Focusable` in scope.
- **Light and dark**: the `Theme` global (`theme(cx)`), set again from
  `cx.observe_window_appearance`. Use the theme's colours, never fixed ones.
- **The look**: the window is a frame (`side`: the sidebar, tabs and the space
  around) with each pane on a raised sheet of paper (`bg`, 12 px corners,
  `t.raised()`). Colours are named by role: the text in `text`, `muted`,
  `subtle` and `disabled`; `line` for hairlines and `line_strong` for a
  control's edge; `hover` and `hover_strong` washes; `selected` (the accent,
  lightly) and `selected_idle` for the pane that isn't active; `overlay` with
  `t.floating()` for menus and tooltips and `t.dialog()` for dialogs, over
  `veil`. A state is its own colour, never an opacity. Sizes are in
  `theme::size`: rows 32 px (`row()`), menu rows 30, icon buttons 26; corners 4
  px for controls up to 24 px tall (`r4()`), 8 for rows, menu rows and cards
  (`r8()`), 12 for the paper, menus and dialogs (`r12()`), and `r6()`/`r2()`
  where GPUI's `rounded_md`/`rounded_sm` would go. Settings > General's Compact
  (`size::compact`, set with the theme in `app::look`) changes spacing only:
  rows 26 and the gap around the paper (`inset()`) 2 instead of 4, so take row
  heights and that gap from `theme::size`, never as numbers. Its text sizes are
  Settings > General's too: the app's sets the window's rem (`size::rem`, 4/3 of
  it, so `text_xs` is the size picked), so give text sizes in rems (`text_xs`,
  `text_sm`), and the code editor's is `size::code_text()` with lines
  `code_line()` tall. Tabs are 100 to 200 px wide. `widgets/` has the pieces
  built to these rules (`buttons`, `groups`, `menus`, `dialogs` with
  `dialog_box`, `empty_state` and `panel_label`, `fields`): use them before
  drawing a new one.
- **Layouts** (`settings::Layout`, Settings > General): Tiles is the look above,
  Studio has the panes flush with a line between them, Rail has the tabs in
  a list on the left (`RAIL_LIST`, its width) and Dock has them under the panes.
  Only `app.rs`'s frame and `tab_bar` know of them, and read the choice from
  `Prefs` while drawing. The New tab button is outside the strip that scrolls,
  so it stays at the right when the tabs don't fit. What draws on the frame beside the tabs takes its colour
  from the layout: in Studio the frame is `bg`, not `side`.
- **Tabs in the title bar** (`app/title.rs`, `Prefs::title_tabs`, saved as
  `tabs_in_title`, macOS only): on unless turned off in Settings > General. The
  window is opened with a transparent title bar, and the system draws only its
  three buttons, over the top left. GPUI decides that as the window opens, so
  drawing follows `Ferry::title_tabs` (how it was opened), never the setting.
  The app then moves the window itself (`app_owns_titlebar_drag`): an empty part
  of the top gets `Ferry::grip`, and what's drawn at the top left keeps clear of
  the buttons (`top`, `clear_of_buttons`), except in full screen, which has none.
  Windows and Linux would need buttons of our own, so they keep the system's bar.
- **Hover colours**: `.hover(|s| s.bg(..))` works, but
  `.hover(|s| s.text_color(..))` never shows, as text is laid out, its colour
  with it, before the pointer is known. Text that changes colour under the
  pointer keeps a `widgets::Hot` in its view: drawn in the hover colour while
  `hot.is(&id)`, followed with `hot.follow(id, on)` (and `cx.notify()` when it
  says so) in its `on_hover`.
- **Names for screen readers**: GPUI tells them only of an element with an
  `.id()` and a `.role()`, and builds what it tells only while one runs. What
  can be clicked gets both, by the helpers of `widgets::Named` (`button_named`,
  `toggle_named`, `check_named`, `fold_named`, or `named(role, words)`); the
  pieces in `widgets/` have them already. An id twice under the same parent
  panics in a debug build once a reader runs. A row of a list also says whether
  it's picked, its place and how many there are, as only the rows in view exist.
  A disabled button has no `on_click`. macOS shows some roles as others: an
  option of a list as text, a tab as a radio button.
- **Reaching a button**: an element that can always have the keyboard takes it
  from the files when it's clicked, so buttons can only while
  `reach::ring()` is set. `button_named` and its kin do that; after a plain
  `named` add `.reached()`, except on the rows of a list, which the arrow keys go
  through. A layer over the window has a key context of its own (`OverSettings`,
  `OverAsk`...), listed in `Ferry::covered`, so Tab stays in it.
- **Icons**: `svg().path(Icon::Back.path())` draws the icon in the element's
  text colour. To add one, add its drawing and name to `icons.rs`.

GPUI is before 1.0 and pinned (`=0.3.0`), with its platform backends, which are
crates of their own from 0.3 (`gpui_platform`, started with
`gpui_platform::application()`). Updating it is a change of its own, made with
the crates' source and examples (`~/.cargo/registry/src/*/gpui*/`) open beside
you. Ferry frees each picture once, after the last frame that draws it (a view's
`doomed` list, freed in its render): 0.2.2's Metal atlas freed a texture still
in use when an image was drawn again after its free, which 0.3 fixed.

## Platform notes

- **Windows' shell calls** (opening a file or address, the Trash) run the
  thread's message loop while they work, and with it GPUI's waiting tasks: made
  inside an update, the next task panics with "RefCell already borrowed". Make
  them in `background_executor()`, and open addresses with `cx.open_url`.
- **Windows' ConPTY** asks where the cursor is (`ESC [6n`) before it shows a
  shell's output; the terminal answers it (`TermView::got`). Without that the
  shell starts and shows nothing.
- **Keys typed** arrive as key-down events with `key_char` set; an IME's text
  goes to an element's input handler (`text_field.rs`, the editor).

## Rules

- **User data comes first.** Writes and deletes only through `Device`. Tests and
  trials use scratch folders and clean up, backups made included (the backups
  folder's files and their lines in `index.tsv`).
- **Buttons show icons**, and say what they do in a tooltip (`icon_button`).
  Words only where no picture is clear or the label is a value.
- **Whatever can be clicked has a name** a screen reader says (above).
  `app/window_tests.rs` fails for one without, in what it shows: add a new
  layer to it. Its window reads and writes none of the user's settings.
- **What can't be taken back is red**: deleting, forgetting, discarding changes
  (`danger_icon_button`, `danger_word_button`, `danger_menu_item`).
- **UI text** is plain, short and specific: what happened, what to do next. A
  computer is `platform::COMPUTER`, and keys are written as each system does
  (`pane::keys`, `keys::shown`).
- **Both light and dark mode** work.
- **Asked before it's done**: deleting, replacing, installing or removing a
  service, running SQL that destroys something, closing without saving. The
  question goes in a dialog over the window (`ask::Ask`: the button that does it
  has the focus, so Enter answers yes, Tab moves to Cancel, Esc cancels; it's
  red when nothing can bring it back, `danger`), not in a button that changes
  into the question. A question with more than two answers (closing a book with
  changes) stays in its view, and a mirror removing many items asks for "remove"
  to be typed.

## Adding a feature

1. **Find or move the logic into ferry-core** (see above), with tests there.
2. **Build the view here.** A panel, a view in a pane, or part of one; slow
   calls on the background executor; an event enum for what it tells the window.
   Keep code that draws nothing out of the view, and test it.
3. **Wire it**: a `PaneEvent` or an action (`app.rs`'s `actions!`), a menu item
   in `Pane::context_menu`, a palette entry (`Ferry::choices`), and a key in
   `keys::COMMANDS` if it deserves one.
4. **Run it and look**: `cargo run -- <a scratch folder>`, in light and dark
   mode, on scratch copies only. Then `cargo fmt`, `cargo clippy --all-targets`
   and `cargo test`, and the root's ferry-core tests when ferry-core changed.

## How it performs

A 100,000-row list on Windows with GPUI 0.2.2, scrolled 3 rows a frame:

- Launch to first frame: 0.54 s.
- Memory, all processes, private: about 110 MB.
- CPU per frame while scrolling: 2.1 ms, keeping up at 60 frames a second.

Ferry's slow parts (phones, servers, ffmpeg, scans) are in ferry-core.
