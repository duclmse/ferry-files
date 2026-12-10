# Working on Ferry (crates/ferry-ui)

`crates/ferry-ui` is Ferry, the app, drawn with [GPUI](https://gpui.rs), the GPU
UI framework Zed is built on. It sits on `crates/ferry-core`, so a file listed,
opened or copied goes through ferry-core's code, and its backups.

This guide is for working on that crate: how it's built and laid out, the
patterns it follows, the GPUI behaviour that isn't obvious, and how to add a
feature. The root `AGENTS.md` applies here too.

## What it has

- **Sidebar**: the computer's usual folders and its disks; phones on USB (adb,
  MTP, iPhone), looked for when USB, adb's list or the mounts change
  (`usb::watch`, `adb::watch`, `platform::watch_mounts`; every minute in case),
  with Connect, their quick folders once connected, and Disconnect; phones over
  Wi-Fi (pairing, connecting by address); favourites; sync pairs; workspaces.
  Its width is dragged at its right edge and remembered.
- **Servers** in the sidebar: adding (+) and changing SFTP, SMB and NFS, WebDAV,
  FTP, S3, Everything and fsd connections with a form (the type picked from a
  dropdown, and an optional name shown in place of the address), their passwords
  in the system's keychain, connecting them at launch and when clicked, their
  quick folders, unmounting shares, and removing them. The list is kept in
  `connections.json` with the app's data (`servers::conns` in ferry-core; the
  name is `label`). A server that couldn't be connected is a single red row,
  without the arrow, with the reason in its tooltip; clicking it tries again.
- **Panes**: one, or two side by side, each with tabs. Each tab has its own
  history (back, forward, up), the path as buttons from the left (the middle
  folders become "…" when it's too long, the folder itself always shows;
  pressing the space after them, or ⌘L, makes it a text field with the whole
  path selected: `~` expands, a list under it shows the subfolders matching
  what's typed (↑ ↓ to move, Tab to complete, Enter to go, Escape or clicking
  away to cancel), on the computer, phones and servers alike;
  `pane/pathbar.rs`), and a list, thumbnails or columns. Sorting by column or
  from the folder's menu (Sort by), selection with the mouse and keys, typing
  the start of a name to pick it, Escape to clear. Every tab comes back at
  launch; named workspaces keep sets of tabs. A tab is a folder's files, a
  database or a Search tab (`TabKind`, with its icon and name in the strip); a
  database tab comes back as its file on the computer or its kept connection,
  connected again, and a Search tab with its search run again (`Reopen`), each
  when the tab is first shown. A search's results stay in all four views: the
  column view starts with them, and the Editor's tree lists them. Closing a tab,
  a side, a workspace or the window with unsaved edits stops at the tab that has
  them. Each pane has its tab strip at its top, even with one tab: the folder's
  name, × to close, + at the end for a new tab. Drag a tab along the strip
  (dropped on a tab it goes there, on the empty end it goes last) or to the
  other pane's strip or body, where it's shown last; an accent line shows where
  it lands. With one pane, dragging a tab to the right edge (a zone that shows
  while dragging) splits: the new pane has that tab. A pane whose last tab is
  dragged out closes, with no question, as the tab moved (`move_between` in
  `app.rs`); × on the last tab of the second pane closes it too. The one tab
  left of the only pane has no ×. The first pane's strip ends with the button
  that splits the window into two panes or joins them.
- **Resizing**: the gap between the two sides is dragged to share the width
  another way; the terminal's top edge, and the left columns of a book, a
  database, the PDF reader and the EPUB preview's Find, are dragged too. Sizes
  are kept in settings (`Prefs::sizes`, `split.rs`).
- **Filter and search** (⌘F): the folder filtered by name as you type, with
  kind, size and date; Enter searches the subfolders too (an Everything server's
  own index when it has one), each found file showing the folder it's in.
- **Search** (the activity bar) in the sidebar's place, anywhere on the computer
  with fsd, its results opened in a new tab.
- **File commands**: open (a folder in place; a file in its own app, a phone's
  as a copy), new folder, rename, rename several at once and Find and replace in
  names (⌥⌘F; ⌘R with the filter's words), delete (to the Trash on the computer;
  elsewhere with a backup, after asking), delete permanently, copy, cut and
  paste, copy or move to the other pane, drag and drop, with progress and Stop
  (Retry when stopped or failed; a copy between the computer's folders not
  finished at a quit is offered under the panes at the next launch, with Resume
  and Dismiss: `unfinished` in `ferry.settings.json`); Quick Look, Open in default app,
  Copy name, Copy path and Get Info. Undo, and the list of what can be undone.
  From the context menu, the palette (⇧⌘P) and keys, which can be changed in
  Settings > Keyboard, where + gives a command more keys (`more_keys` in
  `ferry.settings.json`).
- **Preview** beside the list, its width dragged at its left edge and
  remembered: pictures (big photos shrunk) with zoom, turns and ‹ › (or ← →) to
  the picture before or after, and full screen; text and code in colour; the PDF
  reader (every page, zoom, the outline, find, links, go to a page, turns,
  night, the Info tab, selecting text to copy) when PDFium is there; an EPUB's
  cover, contents and chapters (as text and pictures, a chapter at a time),
  searched, with Edit to open it in the pane; a ZIP's contents, and a file in it
  (a PDF, or a video or sound stored as it is, read in place a part at a time;
  anything else unpacked as it's read into a scratch file, at any size); any
  file's bytes; and what's known about the rest.
- **In a pane**: the Editor view (the pane's folder as a tree beside the text
  files open in tabs; • marks unsaved changes, a middle click closes a tab; the
  tree's right-click menu renames in place, and open files follow a rename; its
  right edge drags to resize it, one width for every pane; its items drag as a
  pane's do, onto its folders or another pane; a file that isn't text shows in
  the italic preview tab, which a double-click keeps open, and a double-click on
  the file opens it) and the text editor (find and replace with match case,
  whole word, regular expressions with `$1` in Replace, and preserve case
  (`ferry_core::find`); undo, Save through `Device::write`, CRLF files kept
  CRLF, and a status bar: saved or not, what's selected, line:column, line
  endings, encoding, language), the player (video and sound through ffmpeg;
  Space or K, ← or J, → or L and M play or pause, go back 5 s, on 10 s and turn
  the sound off; F full screen, C the subtitles off and on, and the subtitles
  button a menu of the files beside the video and those dropped on it (from the
  computer or the video's own place), two at once (the second at the top); click
  the picture to play or pause, hold it (or → or L) to play at the speed in
  Settings > Video, double-click its sides to go back or on; turn the video by
  quarters; it goes on from where a file was stopped, and plays in a window of
  its own), books (the Library, reading chapters as text on a quiet page of
  their own, scrolling on past the end into the next chapter (← and → too),
  editing their XHTML, Check, Find and replace, Save), and the terminal under
  the pane: a rounded sheet of its own inside the pane's, edged with the accent
  while it has the keyboard (the pane's sheet then isn't).
- **Panels**: Find duplicates, Import photos, compare the panes, Sync (and saved
  sync pairs), Run script, Backups (and Restore), Connect over Wi-Fi.
- **Settings** is a dialog over the window (about 760 by 560, sections on the
  left: General with the light or dark look and the accent colour, Files,
  Search, Keyboard…); Escape, the close button or a click on the dimmed part
  closes it.
- Upload (files picked on the computer, into a phone's or server's folder) and
  Download (a phone's or server's file, saved where asked), from the context
  menu; the work is ferry-core's `files::upload` and `files::download`.
- Tabs dragged along their strip, or to the other side (a side keeps one).
- The system clipboard: Copy puts the computer's files there for Finder (a
  phone's as names), and Paste pastes files copied in Finder since.
- The list's columns: right-click the header to show or hide Kind, Modified and
  Size, or go back to the default; drag a header onto another to move it, and
  its left edge to make it wider or narrower. Kept in settings.
- The list as a tree (Show as a tree, in the header's menu): a folder's arrow
  opens it in place, → and ← open, close and move between levels. Group by (the
  folder's menu) puts headings with counts in the list by name, kind, date or
  size; the other views keep the groups together. Both are kept for each tab.
- The sidebar's sections: a heading folds its section away, dragged onto another
  heading it moves there, and right-clicked it shows or hides sections. Kept in
  settings. Each heading but the first has a line above it. A heading's buttons
  (+, Wi-Fi, on Mac and Devices the refresh that looks for devices and disks
  again, and on Mac, Devices and Servers the search that opens the palette) show
  only while the pointer is over them. So do a row's own buttons (a favourite's
  ×, a server's search, unmount, edit and remove), drawn inside the row at its
  right end (`sidebar::row_buttons`; GPUI can't switch an element's display on
  hover, so they fade in over the name's end).
- The sidebar's folders (favourites, places, drives, a phone's or server's
  folders) open with their arrow into the folders in them; a phone's folders
  fold away under it. Show the current folder (the headings' menu) opens them
  down to where the active tab is. Items dragged from a list drop into them.
  Right-clicked, a folder opens here, in a new tab or the other pane, takes a
  paste, a new folder or text file, shows in Finder or Get Info, opens in the
  terminal, copies its path, joins or leaves Favourites, or ejects. One that
  isn't a device's top, a disk or a folder the device names is renamed or
  deleted in the list, picked in its parent folder.
- A font file (TTF, OTF, TTC, and WOFF and WOFF2, unpacked with `wuff`) in the
  preview: its letters, and a line at a few sizes, drawn in it.
- A text file in the preview is read a piece at a time as it's scrolled, up to 8
  MB, its lines wrapped and numbered or not (the buttons beside its name, kept
  in settings).
- Light and dark mode, following the system.

Things to know:

- **A book's chapters read as text.** GPUI can't show HTML, so the reader shows
  each chapter's headings, paragraphs and pictures (`books::blocks`), without
  the book's styles (so does the EPUB preview), and editing is of the chapter's
  XHTML in the editor. There is no visual chapter view. The Contents tab acts on
  the row picked with the buttons above the list (move, a level in or out, take
  out, rename) instead of a menu.
- **The player decodes with ffmpeg** (frames and samples, see
  `ferry_core::preview::ffmpeg::decode`). It needs an ffmpeg (the app's own in
  `libs/ffmpeg`, or one on the PATH). Played faster, the sound is higher
  (rodio's speed). The preview plays a video or sound inline
  (`preview/media_view.rs`, paused at first, ‹ › for the folder's media,
  decoding stops when the selection moves); the seek bar shows the time and a
  frame (`ffmpeg::decode::still`, one run at a time, newest ask wins) and is
  dragged to scrub; badges fade after a second; in full screen the controls
  overlay the picture and hide when the pointer rests (GPUI 0.2.2 can't hide the
  pointer itself). Settings > Video "Turn the controls with the video" moves the
  controls to the edge the video's bottom went to (they aren't rotated). Pop-out
  is a `WindowKind::PopUp` (always on top on macOS), sized to the video, with
  the subtitles carried.
- **Databases open in a pane**: a SQLite file from the list, or a connection
  from the Databases button (Postgres, SQLite, the extension drivers that are
  on, optionally through an SSH server), with tables, rows a page at a time,
  SQL, a table's structure, the diagram of tables and foreign keys, exports to
  Downloads (CSV, JSON, SQL), and, where changes are allowed, changing a cell,
  adding and deleting rows. A database's tree (tables, views, columns, SQL
  scripts) is in the Developer view, under its connection (or, for a file, its
  own row): `Ferry::dbs` lists the `DbView`s open in panes, and the sidebar
  draws each one's `DbView::side_rows`. A click on a kept connection only picks
  it; Connect in its menu shows the view already open for it, and connects again
  only when that session no longer answers.
- **Notices are at the bottom**, over the status bar: the pane's notice line,
  and the notes of the database view, books, the Library, Search, Duplicates,
  Backups and Settings. Form messages stay beside their buttons.
- **Lists are kept in `ferry.settings.json`** with the app's data (favourites, panes and
  tabs, workspaces, sync pairs, Wi-Fi addresses, settings), and servers in
  `connections.json`.
- **Saving fsd's results as `.efu`** is a button in the pane's line that says
  how many were found on the computer, not in the search line.
- **A script's shortcut** opens Run script and runs it there, rather than in the
  pane's notice, and needs ⌘, ⌃ or ⌥ (or is a function key), so typing in a
  field is never taken. It does nothing while Settings is open.
- **No screen reader names.** GPUI has no `aria-label` yet; buttons have
  tooltips only.

### Not done yet

To do, in about the order they matter:

- **Books**: the visual chapter editor (a book's pages are HTML, which GPUI
  can't show) and so adding an entry to the contents, which takes a place picked
  in it (`epub.rs`).

## Build, run, test

Run these in `crates/ferry-ui`:

```sh
cargo run --release [-- FOLDER]  # run it, on FOLDER if given (a debug build draws more slowly)
cargo test                       # its own tests
cargo clippy --all-targets       # keep it free of warnings
cargo fmt                        # rustfmt
cargo build --no-default-features  # without fsd: keep this building too
```

fsd (the palette's `:` search, folders that list again when fsd sees them
change, Settings > Search's index) is the `fsd` feature, on by default here.

Changes to ferry-core are tested at the root: `cargo test -p ferry-core` (and
with `--features fsd`). A change there must keep this crate building.

`scripts/build-ferry.sh [--debug] [--rebuild-fsd] [--fsd-features LIST] [--zip]`
(at the repo root; on Windows from Git Bash, or
`scripts/build-ferry.ps1 [-Debug] [-RebuildFsd] [-FsdFeatures LIST] [-Zip]` from
PowerShell) builds the app and bundles it into `target/<profile>/bundle/` here:
`Ferry.app` on macOS, a `Ferry` folder elsewhere. It builds fsd into `libs/fsd`
(when missing or older than its crates) and carries it as `ferry-fsd`, fetches
PDFium and ffmpeg into `libs/` when missing (on macOS, ffmpeg's libraries are
built from source, a few minutes the first time), and on macOS bundles libmtp
and libusb.

PDFium and ffmpeg: a debug build looks in `libs/pdfium` and `libs/ffmpeg` (its
`lib` and `bin`; `scripts/fetch-libs.sh`, or `.ps1` on Windows), a release build
in its bundle. ffmpeg on the PATH works too.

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

On Windows, the window draws with DirectX. On macOS it uses Metal, and needs
Xcode's command-line tools with the Metal toolchain
(`xcodebuild -downloadComponent MetalToolchain`); without it, build with
`--features gpui/runtime_shaders` and the shaders are compiled when the app
starts. On Linux it uses Vulkan under Wayland or X11, and needs their
development packages: Zed's Linux build instructions list them. Windows and
macOS have been tried.

`cargo build` warns that `proc-macro-error2`, a dependency of GPUI's, has code a
future Rust will reject. That's GPUI's to fix.

### Why it's built apart

ferry-ui isn't a member of the repo's workspace (`exclude` in the root
`Cargo.toml`): it has its own `[workspace]`, `Cargo.lock` and `target/`. GPUI
pins some dependencies below the versions in Ferry's lock, and in one workspace
those would move for the fs crates too. So ferry-core is resolved again in this
crate's lock, and the first build compiles GPUI and all of ferry-core. Don't add
it back to the workspace.

## How it's put together

| File                                                                                  | What it does                                                                                                                                                                                                                                                                                                                                                                                          |
| ------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `main.rs`                                                                             | Starts the app: assets, keys (`keys::bind_all`), the window, one `AppState` (phones' sessions closed on quitting).                                                                                                                                                                                                                                                                                    |
| `app.rs`, `app/`                                                                      | The window (`Ferry`): its state, start and drawing in `app.rs`; the rest by subject in `app/` (`tabs`, `sidebar`, `activity`, `events`, `transfers`, `compare`, `devices`, `servers`, `panels`, `commands`, `workspaces`, `history`). `app/sidebar.rs` puts the sections together; each section is its own file in `app/sidebar/` (`places`, `saved`, `devices`, `servers`, and `tree` for the rows). |
| `app_icon.rs`                                                                         | The app's icon on each system, in the accent colour (the Dock on macOS; the windows on Windows and X11; the app id on Linux).                                                                                                                                                                                                                                                                         |
| `split.rs`                                                                            | Parts dragged to resize: the edge (`split::edge`), a left column with its edge (`split::column`), the listener that follows the pointer (`split::follow`, checking the edge's key, as every drag-move listener hears every drag of its type) and the sizes in `Prefs::sizes`, saved when let go.                                                                                                      |
| `pane.rs`, `pane/`                                                                    | A pane: its state and drawing in `pane.rs`; by subject in `pane/` (`load` (listing a folder), `nav`, `pathbar` (the path bar), `commands`, `menu`, `filter`, `compare`, `drag`, `shown`, `columns`, `keys`, `words`, `helpers`, `terminal`, `code` (the Editor view), `view` with `view/bars` and `view/thumbs`; tests in `tests`).                                                                   |
| `preview.rs`, `preview/`, `pdf.rs`, `pdf/`                                            | The preview beside a pane's list (`preview/`: `loading`, `text`, `pictures`, `fonts`); the PDF reader (`pdf/`: `draw`, `view`, `select`, `find`, `side`).                                                                                                                                                                                                                                             |
| `editor.rs`, `editor/`                                                                | The text editor (in a pane), also used for a book's chapter (`save_to`); `editor/` has `moves`, `edits`, `find`, `file`, `mouse`, `text`, `draw` and `input` (the IME input handler).                                                                                                                                                                                                                 |
| `player.rs`, `player/`, `books.rs`, `books/`, `db.rs`, `db/connect.rs`                | Shown in a pane in place of the files: the player (`player/`: `playback`, `tracks` (subtitles), `input`, `resume`, `audio`, `controls`, `still`, `badge`, `shape` (the plain arithmetic)), a book (`books/`: `panels`, `save`, `info`, `find`, `text`, and the Library panel, `library`), a database (and the connection panel).                                                                      |
| `terminal.rs`                                                                         | The terminal under a pane (`vt100` screen, keys to bytes).                                                                                                                                                                                                                                                                                                                                            |
| `backups.rs`, `dupes.rs`, `import.rs`, `sync.rs`, `scripts.rs`, `batch.rs`, `wifi.rs` | Panels shown in place of the panes: Backups, Find duplicates, Import photos, Sync, Run script, Rename several, Connect over Wi-Fi.                                                                                                                                                                                                                                                                    |
| `settings.rs`, `settings/`                                                            | Settings, the dialog (`Prefs`, a global kept in `ferry.settings.json`): General (look, accent colour), Files, Search (fsd), Keyboard.                                                                                                                                                                                                                                                                           |
| `keys.rs`                                                                             | The commands whose keys can be changed, and binding every module's keys with the changes.                                                                                                                                                                                                                                                                                                             |
| `search.rs`                                                                           | Search (the activity bar), in the sidebar's place: anywhere on the computer with fsd; Open in a new tab puts the results in a pane's tab (`Pane::show_found`).                                                                                                                                                                                                                                        |
| `palette.rs`                                                                          | The command palette (⇧⌘P): actions, places, and fsd's search.                                                                                                                                                                                                                                                                                                                                         |
| `ask.rs`                                                                              | A question in a dialog over the window (`Ask`), before deleting.                                                                                                                                                                                                                                                                                                                                      |
| `servers.rs`                                                                          | The form that adds or changes a server connection.                                                                                                                                                                                                                                                                                                                                                    |
| `text_field.rs`                                                                       | A one-line text field with the system's text input. GPUI has none.                                                                                                                                                                                                                                                                                                                                    |
| `widgets.rs`, `icons.rs`, `theme.rs`                                                  | Icon buttons, word buttons, tick boxes, menus, tooltips; icons; colours by role, light and dark, in Arke's neutral greys, with an accent colour to choose (`Accent`, Blue by default).                                                                                                                                                                                                                |
| `folder.rs`, `places.rs`, `store.rs`                                                  | Reading and sorting a folder and its words; the usual folders; `ferry.settings.json`. No GPUI in them, so they're unit-tested.                                                                                                                                                                                                                                                                                  |

### The window, panes and what goes where

- **`Ferry`** (app.rs) owns the panes: `tabs[side]` holds each side's tabs and
  `panes[side]` the one shown. It subscribes to each pane's `PaneEvent`s and
  does what needs both panes or the window: transfers, compare, the clipboard,
  undo, remembering.
- **The activity bar** down the left edge (`Ferry::activity_bar`) switches
  between the files (again: the sidebar shown or hidden), Search, Databases and
  the palette, with Backups, History and Settings at the bottom. A panel it
  opens is marked with `tool(..)`, so its button shows pressed.
- **A panel** (Find duplicates, Sync…) replaces the panes:
  `show_panel(view, subscription)`. Each panel is its own view with its own
  event enum (`DupesEvent`, `SyncEvent`…), always with a `Close`. History and
  Backups are one panel with a tab for each (`Ferry::records`): the tab row and
  its Close are the app's, so `BackupsView` has no title or `Close` of its own.
- **In a pane** (the editor, a book, the player, a database) a view replaces the
  pane's files while it's open: the pane holds
  `Option<(Entity<…>, Subscription)>` and its `render` returns that view
  instead.
- **Over the window**: Settings, the palette and the server form, in an
  absolute, occluding layer. Settings (`Ferry::settings`, `open_settings_at`)
  dims the window, closes on Escape or a click outside, and hands the keyboard
  back to the active pane.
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
`scripts.rs`, `app.rs`'s `follow_fsd`), or a bounded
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
`fsd_service`, `books::library`, `devices::wifi`.

## GPUI as used here

- **Views** implement `Render` and are made with `cx.new(...)`. `render` builds
  the tree each time; call `cx.notify()` after changing what it reads.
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
  (`PdfView::top`, set in `lay_out`).
- **Scroll bars**: everything that scrolls has the slim bar from `scrollbar.rs`,
  shown while it scrolls and faded when still. End a scrolling div or
  `uniform_list` with `.scrollbars()` (`use crate::scrollbar::Scrollbars`). When
  something else keeps its position, pass that handle: `div_with(d, &h)` or
  `uniform(l, Some(&h))` (a `.scrollbars()` there would track its own handle and
  lose yours). A `list` is `scrollbar::list(id, l, &state)`, and a view that
  scrolls itself (the terminal, the hex view) uses `scrollbar::custom` with its
  position in pixels. The bar takes the element's place in the layout, so call
  it last, after every style.
- **A text field** fills its width only in a column: wrap it in
  `div().flex_1().flex().flex_col()` inside a row.
- **Pictures**: `img(Arc<Image>)` for a file's bytes; `img(Arc<RenderImage>)`
  for pixels made here, which are BGRA (ffmpeg's `bgra` frames as they are;
  PDFium's RGBA swapped). Put it `absolute().inset_0()` with
  `ObjectFit::Contain` to fit a box.
- **Menus** are `deferred(anchored().position(..))`, closed by
  `on_mouse_down_out`. **Drag and drop**: `.on_drag(value, preview)` and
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
  (`size::compact`, set with the theme in `app::look`) makes every corner
  square, rows 26 and the gap around the paper (`inset()`) 4 instead of 8, so
  take corners, row heights and that gap from `theme::size`, never as numbers.
  Tabs are 100 to 150 px wide. `widgets.rs` has the pieces built to these rules
  (buttons, menus, `dialog_box`, `empty_state`, `panel_label`): use them before
  drawing a new one.
- **Icons**: `svg().path(Icon::Back.path())` draws the icon in the element's
  text colour. To add one, add its drawing and name to `icons.rs`.

GPUI is before 1.0 and pinned (`=0.2.2`). Updating it is a change of its own,
made with the crate's source and examples (`~/.cargo/registry/src/*/gpui-*/`)
open beside you.

## Platform notes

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
