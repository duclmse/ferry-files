# Working on the GPUI version

`crates/ferry-gpui` is Ferry's file browser drawn with [GPUI](https://gpui.rs), the GPU UI
framework Zed is built on, instead of the web view. It is an experiment. It uses the same backend
as the Tauri app, `crates/ferry-core`, so a file listed, opened or copied here goes through the
same code (and the same backups) as in the Tauri app.

So far it browses this computer's files. It has:

- the places in the sidebar;
- back, forward, up and refresh;
- sorting by column;
- keyboard selection;
- opening a folder in place, or a file in its own app.

Phones, servers, previews, transfers and the rest are still only in the Tauri app.

## Why it's built apart

ferry-gpui is not a member of the repo's workspace (`exclude` in the root `Cargo.toml`). It has
its own `[workspace]`, `Cargo.lock` and `target/`.

The reason is GPUI's pinned versions. GPUI pins some of its dependencies to exact versions below
the ones in Ferry's lock (for example `core-foundation` 0.10.0 against Ferry's 0.10.1). In one
workspace, adding it would move those versions for the Tauri app too.

Two things follow from this:

- **ferry-core gets its own resolution.** It is a path dependency of ferry-gpui, so it is resolved
  again in ferry-gpui's lock. Its `workspace = true` dependencies (`rusqlite`) still come from the
  root `Cargo.toml`.
- **Nothing is shared with the root `target/`.** The first build compiles GPUI and all of
  ferry-core, which takes a few minutes. Later builds are incremental.

Don't add it back to the workspace.

## Build, run, test

Run these in `crates/ferry-gpui`:

```sh
cargo run --release          # run it (a debug build works too, but draws more slowly)
cargo test                   # its own tests (folder.rs: sorting, words, reading a folder)
cargo clippy --all-targets   # keep it free of warnings
cargo fmt                    # rustfmt; there are no view! macros, so no leptosfmt
```

Changes to ferry-core are tested at the root: `cargo test -p ferry-core` (and with
`--features fsd`). A change there must keep the Tauri app building
(`cd src-tauri && cargo test --lib`) and ferry-gpui building (`cargo build` here).

On Windows, the window draws with DirectX. On macOS it uses Metal, and needs Xcode's command-line
tools. On Linux it uses Vulkan under Wayland or X11, and needs their development packages: Zed's
Linux build instructions list them. Only Windows has been tried so far.

`cargo build` also warns that `proc-macro-error2`, a dependency of GPUI's, has code a future Rust
will reject. That's GPUI's to fix; it isn't a warning in this crate's code.

## How it's put together

| File | What it does |
| --- | --- |
| `main.rs` | Starts the app: assets, the Quit action and its key, the menu, the window, and one `ferry_core::state::AppState`. |
| `browser.rs` | The window's one view (`Browser`): sidebar, toolbar, column headings, the list and the status line, with its actions and key bindings. |
| `folder.rs` | Reading a folder through a `Device`, sorting, and the words shown (kind, size, date). No GPUI, so it's unit-tested. |
| `places.rs` | The sidebar's places, as app paths, with the disks from `ferry_core::platform::drives()`. |
| `icons.rs` | The icons: 16×16 SVG line drawings served to GPUI by name (`AssetSource`). |
| `theme.rs` | Light and dark colours, following the system as the web view's `styles/base.css` does. |

### The backend

Everything that touches files goes through ferry-core, exactly as in the Tauri app.

- **`AppState`** (`ferry_core::state`) holds what's connected. `state.mac` is the computer's
  files, and `state.source(Some(id))` gives the device a phone or server id names.
- **`Device`** (`ferry_core::device`) is how files are listed, read, written and removed. Writes
  and removes check the version and make a backup, so never go around them (the root
  `AGENTS.md`, "User data comes first").
- **Paths are app paths**, `/a/b` everywhere, and `/C:/Users` on Windows. Convert with
  `platform::native` only where the file system or the user sees a path (`shown_path` in
  `browser.rs`), and use `device::dirname`, `basename` and `join` for the rest.
- **`platform`** has what differs between systems, such as `open` (a file in its default app),
  `drives` and `COMPUTER`. Don't add `cfg`s to the UI; add a function to ferry-core's
  `platform.rs`.

### Slow work stays off the UI thread

Listing a phone's folder can take seconds, and anything in ferry-core may block. `Browser::load`
shows the pattern to follow:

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

The `asked` counter keeps a slow answer from replacing a newer one. Never call ferry-core from
`render`: `render` runs every frame that something changes.

### GPUI as used here

- **Views** are structs that implement `Render`, made with `cx.new(...)`. `render` builds the
  element tree from scratch each time; call `cx.notify()` after changing the state it reads.
- **Events** go through `cx.listener(|this, event, window, cx| ...)`, which hands the handler the
  view's state.
- **Keys** are actions (`actions!`). Bind them with `KeyBinding::new("alt-left", Back,
  Some("Browser"))`, then handle them with `.on_action(cx.listener(Self::back))` on an element
  that has `.key_context("Browser")` and `.track_focus(&self.focus)`. `secondary-` means ⌘ on
  macOS and Ctrl elsewhere.
- **Long lists** use `uniform_list`: every row is the same height, and only the rows in view are
  built, so drawing a folder of 100,000 files costs what a screenful does. Scroll it with its
  `UniformListScrollHandle`.
- **Light and dark**: `Theme::for_appearance(window.appearance())`, refreshed from
  `cx.observe_window_appearance`. Use the theme's colours, never fixed ones.
- **Icons**: `svg().path(Icon::Back.path())` draws the icon in the element's text colour. To add
  one, add its drawing and name to `icons.rs`.

GPUI is before 1.0 and its API changes between releases. The version is pinned (`=0.2.2`);
updating it is a change of its own, made with the crate's examples
(`~/.cargo/registry/src/*/gpui-*/examples/`) open beside you.

## Rules carried over from the Tauri app

The root `AGENTS.md` applies here too. These rules matter most:

- **User data comes first.** Writes and deletes only through `Device`. Tests use scratch folders
  and clean up afterwards (see `reads_a_folder_without_hidden_files`).
- **Buttons show icons.** Each says what it does in a tooltip (`tool_button`). GPUI has no
  `aria-label` yet, so screen readers can't name these buttons. That's a known gap, so don't
  build anything that depends on a screen reader.
- **UI text** is plain, short and specific: say what happened and what to do next.
- **Both light and dark mode** work.

## Adding a feature

1. **Check ferry-core has the logic.** The backend modules (`device`, `devices`, `servers`,
   `preview`, `books`, `db`, `transfer`, `files`, `fsd`) are there. Some of the Tauri app's work
   is still in its commands in `src-tauri`, and must move to ferry-core before this UI can use it:
   - connecting phones and servers (`devices/connect.rs`, the `*_connect` commands in
     `servers/`);
   - watching for USB devices (`devices/watch.rs`);
   - the EPUB editor's commands and the library (`books/`);
   - scripts (`scripts.rs`);
   - the terminal;
   - finding duplicates;
   - importing photos;
   - the Backups panel (`safety.rs`);
   - settings;
   - installing fsd (`fsd_service.rs`);
   - the file commands that do more than call ferry-core (`files.rs`, `files/preview.rs`).
2. **To move some**, take the body of the Tauri command (what it runs inside `blocking(...)`)
   into a ferry-core function with plain arguments and a `Result`. Leave the command calling it.
   ferry-core's `transfer::compare_report` and `preview::ffmpeg::open` were made that way.
   Progress becomes a callback (`impl Fn(Progress)`), not an event. Run
   `cargo test -p ferry-core` and the Tauri app's tests.
3. **Build the UI here**, calling ferry-core from a background task as above. Keep logic that
   doesn't draw anything in a module without GPUI, and test it.
4. **Run it and look**: `cargo run --release`, in both light and dark mode.

## How it compares

A 100,000-row list scrolled 3 rows a frame on Windows (Edge's WebView2 against GPUI 0.2.2, the
same list virtualised in both):

| | Web view | GPUI |
| --- | --- | --- |
| Launch to first frame | 1.3 s | 0.54 s |
| Memory, all processes, private | about 256 MB | about 110 MB |
| CPU per frame while scrolling | 5 to 6.7 ms | 2.1 ms |

Both kept up at 60 frames a second. Ferry's slow parts (phones, servers, ffmpeg, scans) are in
ferry-core and are the same in both UIs.
