# Working on the GPUI version

`crates/ferry-gpui` is Ferry Files drawn with [GPUI](https://gpui.rs), the GPU
UI framework Zed is built on, instead of the web view. It is the Tauri app being
ported, a part at a time. It uses the same backend, `crates/ferry-core`, so a
file listed, opened or copied here goes through the same code (and the same
backups) as in the Tauri app.

## What's ported

- **Sidebar**: the computer's usual folders and its disks; phones on USB (adb,
  MTP, iPhone), looked for every 3 seconds, with Connect, their quick folders
  once connected, and Disconnect. A phone that goes from USB is disconnected,
  and panes showing it go home.
- **Servers** in the sidebar: adding (+) and changing SFTP, SMB and NFS,
  WebDAV, FTP, S3, Everything and fsd connections with the web view's form,
  their passwords in the system's keychain, connecting them at launch and when
  clicked, their quick folders, unmounting shares, and removing them. The list
  is kept in `connections.json` with the app's data (`servers::conns` in
  ferry-core); the Tauri app keeps its own in the web view's storage, so the
  two lists aren't shared.
- **Panes**: one, or two side by side. Each has its own history (back, forward,
  up), the path as buttons, sorting by column, and selection with the mouse (⌘
  or Ctrl, Shift) and keys. A list, or thumbnails (made and cached as in the
  Tauri app, as their tiles come into view).
- **Favourites** in the sidebar (the computer's folders, added from the context
  menu), and the **panes as they were left** (folders, views, preview, one or
  two), kept in `gpui.json` with the app's data (`store.rs`). Only the
  computer's folders are remembered: a phone or server gets a new id each time.
- **Filter and search** (⌘F): the folder filtered by name as you type; Enter
  searches the subfolders too (an Everything server's own index when it has
  one), each found file showing the folder it's in.
- **File commands**: open (a folder in place; a file in its own app, a phone's
  as a copy), new folder, rename, delete (to the Trash on the computer;
  elsewhere with a backup, after asking), copy, cut and paste, copy or move to
  the other pane, with progress and Stop. From the context menu and from keys.
- **Preview** beside the list: pictures (big photos shrunk, as in the Tauri
  app), text and code in colour, a PDF's first page (when PDFium is there), and
  what's known about the rest.
- Light and dark mode, following the system.

## Not ported yet

In about the order they matter, with where the Tauri app has them:

- **Views**: columns (`src/app/views.rs`), tabs (`pane.rs`), workspaces and
  sync pairs in the sidebar (`sidebar.rs`).
- **Search** by kind, size and date, Replace with, and fsd's search of the
  computer (the palette: `search.rs`, `palette.rs`, `fsd.rs`).
- **The PDF reader** (`pdf_view.rs`, `pdf.rs`): all pages, zoom, the outline,
  find and selecting text. ferry-core has it all; only the first page is drawn
  here.
- **The players** (`video.rs`): GPUI has no video element, so playing means
  decoding frames (ffmpeg, which ferry-core already runs) and sound.
- **The text editor** (`editor.rs`), **the EPUB reader and editor**
  (`reading.rs`, `epub.rs`, `src/epub/`; a book's pages are HTML, which GPUI
  can't show), **the Databases view** (`db.rs`, `db/`), **scripts**, **the
  terminal**, **duplicates**, **photo import**, **compare and sync**,
  **backups**, **settings** and **Wi-Fi pairing**.
- **Drag and drop**, **undo**, and the **keyboard shortcuts** the Tauri app has
  beyond these (`keymap.rs`).

## Why it's built apart

ferry-gpui is not a member of the repo's workspace (`exclude` in the root
`Cargo.toml`). It has its own `[workspace]`, `Cargo.lock` and `target/`.

The reason is GPUI's pinned versions. GPUI pins some of its dependencies to
exact versions below the ones in Ferry's lock (for example `core-foundation`
0.10.0 against Ferry's 0.10.1). In one workspace, adding it would move those
versions for the Tauri app too.

Two things follow from this:

- **ferry-core gets its own resolution.** It is a path dependency of ferry-gpui,
  so it is resolved again in ferry-gpui's lock. Its `workspace = true`
  dependencies (`rusqlite`) still come from the root `Cargo.toml`.
- **Nothing is shared with the root `target/`.** The first build compiles GPUI
  and all of ferry-core, which takes a few minutes. Later builds are
  incremental.

Don't add it back to the workspace.

## Build, run, test

Run these in `crates/ferry-gpui`:

```sh
cargo run --release [-- FOLDER]  # run it, on FOLDER if given (a debug build draws more slowly)
cargo test                   # its own tests (folder.rs, preview.rs)
cargo clippy --all-targets   # keep it free of warnings
cargo fmt                    # rustfmt; there are no view! macros, so no leptosfmt
```

Changes to ferry-core are tested at the root: `cargo test -p ferry-core` (and
with `--features fsd`). A change there must keep the Tauri app building
(`cd src-tauri && cargo test --lib`) and ferry-gpui building (`cargo build`
here).

PDFium is found as the Tauri app finds it: a debug build looks in
`src-tauri/libs/pdfium` (`scripts/fetch-pdfium.sh`), a release build beside the
program, so copy `pdfium.dll` (or `libpdfium.so`, `libpdfium.dylib`) into
`target/release` to see PDFs there.

On Windows, the window draws with DirectX. On macOS it uses Metal, and needs
Xcode's command-line tools. On Linux it uses Vulkan under Wayland or X11, and
needs their development packages: Zed's Linux build instructions list them. Only
Windows has been tried so far.

`cargo build` also warns that `proc-macro-error2`, a dependency of GPUI's, has
code a future Rust will reject. That's GPUI's to fix; it isn't a warning in this
crate's code.

## How it's put together

| File            | What it does                                                                                                                                                      |
| --------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `main.rs`       | Starts the app: assets, key bindings, the menu, the window and one `ferry_core::state::AppState`, which closes phones' sessions on quitting.                      |
| `app.rs`        | The window (`Ferry`): the sidebar, the panes, looking for devices, connecting them, the app's clipboard and the transfers with their progress.                    |
| `pane.rs`       | A pane (`Pane`): one folder on one device, with its history, selection, file commands, context menu and notices. It tells the window what it needs (`PaneEvent`). |
| `preview.rs`    | The preview beside a pane's list.                                                                                                                                 |
| `servers.rs`    | The form that adds or changes a server connection. The window keeps the list and connects.                                                                        |
| `text_field.rs` | A one-line text field with the system's text input (new folder, rename, filter, forms), passwords as dots. GPUI has none.                                         |
| `widgets.rs`    | Icons, icon buttons with tooltips, word buttons, menus.                                                                                                           |
| `folder.rs`     | Reading a folder through a `Device`, sorting, and the words shown (kind, size, date). No GPUI, so it's unit-tested.                                               |
| `places.rs`     | The computer's usual folders, as app paths.                                                                                                                       |
| `store.rs`      | What's remembered between runs: the favourites and the panes as they were left.                                                                                   |
| `icons.rs`      | The web view's icons (`src/app/icons.rs`), served to GPUI by name (`AssetSource`).                                                                                |
| `theme.rs`      | The web view's colour tokens (`styles/base.css`), light and dark, as a GPUI `Global`.                                                                             |

### The backend

Everything that touches files goes through ferry-core, exactly as in the Tauri
app.

- **`AppState`** (`ferry_core::state`) holds what's connected. `state.mac` is
  the computer's files, and `state.source(Some(id))` gives the device a phone or
  server id names.
- **`Device`** (`ferry_core::device`) is how files are listed, read, written and
  removed. Writes and removes check the version and make a backup, so never go
  around them (the root `AGENTS.md`, "User data comes first").
- **Paths are app paths**, `/a/b` everywhere, and `/C:/Users` on Windows.
  Convert with `platform::native` only where the file system or the user sees a
  path, and use `device::dirname`, `basename` and `join` for the rest.
- **`platform`** has what differs between systems, such as `open` (a file in its
  default app), `drives` and `COMPUTER`. Don't add `cfg`s to the UI; add a
  function to ferry-core's `platform.rs`.

### Slow work stays off the UI thread

Listing a phone's folder can take seconds, and anything in ferry-core may block.
`Pane::load` shows the pattern to follow (and `Pane::work` wraps it for the file
commands):

```rust
cx.spawn(async move |this, cx| {
    let read = cx
        .background_executor()
        .spawn(async move { folder::read(&dev, &path) }) // ferry-core, on a background thread
        .await;
    this.update(cx, |this, cx| {
        if this.asked != asked {
            return; // a later folder was asked for meanwhile
        }
        // ...store the result, then
        cx.notify();
    })
})
.detach();
```

The `asked` counter keeps a slow answer from replacing a newer one. Never call
ferry-core from `render`: `render` runs every frame that something changes.

### GPUI as used here

- **Views** are structs that implement `Render`, made with `cx.new(...)`.
  `render` builds the element tree from scratch each time; call `cx.notify()`
  after changing the state it reads.
- **Events** go through `cx.listener(|this, event, window, cx| ...)`, which
  hands the handler the view's state.
- **Keys** are actions (`actions!`). Bind them with
  `KeyBinding::new("alt-left", Back, Some("Pane"))`, then handle them with
  `.on_action(cx.listener(Self::back))` on an element that has
  `.key_context("Pane")` and `.track_focus(&self.focus)`. `secondary-` means ⌘
  on macOS and Ctrl elsewhere. Menus write keys as each system does (`keys` in
  `pane.rs`).
- **Views talk through events**: a pane emits `PaneEvent`s and the window
  subscribes (`cx.subscribe`). A text field emits `FieldEvent::Submit` or
  `Cancel`.
- **Menus** are `deferred(anchored().position(..))`, closed by
  `on_mouse_down_out`.
- **Pictures**: `img(Arc<Image>)` for a file's bytes (PNG, JPEG…);
  `img(Arc<RenderImage>)` for pixels drawn here (BGRA frames), as a PDF's page
  is.
- **Long lists** use `uniform_list`: every row is the same height, and only the
  rows in view are built, so drawing a folder of 100,000 files costs what a
  screenful does. Scroll it with its `UniformListScrollHandle`.
- **Light and dark**: the `Theme` global (`theme(cx)`), set again from
  `cx.observe_window_appearance`. Use the theme's colours, never fixed ones.
- **Icons**: `svg().path(Icon::Back.path())` draws the icon in the element's
  text colour. To add one, add its drawing and name to `icons.rs`.

GPUI is before 1.0 and its API changes between releases. The version is pinned
(`=0.2.2`); updating it is a change of its own, made with the crate's examples
(`~/.cargo/registry/src/*/gpui-*/examples/`) open beside you.

## Rules carried over from the Tauri app

The root `AGENTS.md` applies here too. These rules matter most:

- **User data comes first.** Writes and deletes only through `Device`. Tests use
  scratch folders and clean up afterwards (see
  `reads_a_folder_without_hidden_files`).
- **Buttons show icons.** Each says what it does in a tooltip (`icon_button`).
  GPUI has no `aria-label` yet, so screen readers can't name these buttons.
  That's a known gap, so don't build anything that depends on a screen reader.
- **UI text** is plain, short and specific: say what happened and what to do
  next.
- **Both light and dark mode** work.

## Adding a feature

1. **Check ferry-core has the logic.** The backend modules (`device`, `devices`,
   `servers`, `preview`, `books`, `db`, `transfer`, `files`, `fsd`) are there.
   Some of the Tauri app's work is still in its commands in `src-tauri`, and
   must move to ferry-core before this UI can use it:
   - connecting servers (the `*_connect` commands in `src-tauri/src/servers/`;
     phones are `ferry_core::devices::connect`);
   - watching for USB devices (`devices/watch.rs`);
   - the EPUB editor's commands and the library (`books/`);
   - scripts (`scripts.rs`);
   - the terminal;
   - finding duplicates;
   - importing photos;
   - the Backups panel (`safety.rs`);
   - settings;
   - installing fsd (`fsd_service.rs`);
   - the file commands that do more than call ferry-core (`files.rs`,
     `files/preview.rs`).
2. **To move some**, take the body of the Tauri command (what it runs inside
   `blocking(...)`) into a ferry-core function with plain arguments and a
   `Result`. Leave the command calling it. ferry-core's
   `transfer::compare_report` and `preview::ffmpeg::open` were made that way.
   Progress becomes a callback (`impl Fn(Progress)`), not an event. Run
   `cargo test -p ferry-core` and the Tauri app's tests.
3. **Build the UI here**, calling ferry-core from a background task as above.
   Keep logic that doesn't draw anything in a module without GPUI, and test it.
4. **Run it and look**: `cargo run --release -- <a scratch folder>`, in both
   light and dark mode. Try file commands on scratch copies only.

## How it compares

A 100,000-row list scrolled 3 rows a frame on Windows (Edge's WebView2 against
GPUI 0.2.2, the same list virtualised in both):

|                                | Web view     | GPUI         |
| ------------------------------ | ------------ | ------------ |
| Launch to first frame          | 1.3 s        | 0.54 s       |
| Memory, all processes, private | about 256 MB | about 110 MB |
| CPU per frame while scrolling  | 5 to 6.7 ms  | 2.1 ms       |

Both kept up at 60 frames a second. Ferry's slow parts (phones, servers, ffmpeg,
scans) are in ferry-core and are the same in both UIs.
