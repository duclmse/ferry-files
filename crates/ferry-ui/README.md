# ferry-ui

The Ferry app: its window, panes, sidebar, previews and dialogs, drawn with
[GPUI](https://gpui.rs). The work itself (devices, transfers, search, previews'
decoding) is [ferry-core](../ferry-core/README.md)'s; this crate only shows it,
running each slow call off the UI thread.

It's a member of the root workspace, but a plain `cargo build` or `cargo test` at
the root leaves it out, as it needs GPUI's build tools. Build, test and lint it
here, or at the root with `-p ferry-ui`:

```sh
cargo run --release
cargo test && cargo clippy --all-targets
cargo build --no-default-features   # without fsd, archive and libav
```

Features (all on by default) pass through to ferry-core: `fsd` (searching the
computer), `archive` (RAR, 7z, tar, ISO) and `libav` (ffmpeg's libraries in the
app).

| Where                                                               | What                                                                  |
| ------------------------------------------------------------------- | --------------------------------------------------------------------- |
| `main.rs`, `app.rs`, `app/`                                         | Start-up, the window, sidebar, menus, transfers' progress             |
| `pane.rs`, `pane/`                                                  | A pane: list, thumbnails and columns, tabs, filter, drag and drop     |
| `preview.rs`, `preview/`, `player/`, `pdf/`, `epub_peek/`, `hex.rs` | The preview and the media player                                      |
| `editor/`, `diff_view/`, `terminal.rs`, `db/`, `books/`             | The views a pane can hold besides files                               |
| `sync.rs`, `dupes.rs`, `batch.rs`, `import.rs`, `backups.rs`        | Panels for sync, duplicates, renaming many, importing photos, backups |
| `settings/`, `servers.rs`, `wifi.rs`, `ask.rs`, `ask/`              | Settings, connections, and the dialogs over the window                |
| `text_field.rs`, `widgets.rs`, `theme.rs`, `icons.rs`, `keys.rs`    | Shared widgets, light and dark themes, shortcuts                      |

How it's laid out, how to add a feature, and the UI rules (icon buttons with
tooltips, asking twice before destroying):
[docs/gpui.md](../../docs/gpui.md).
