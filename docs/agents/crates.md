# Which crate code goes in

The crates, what each may depend on, and what they share. The root `AGENTS.md`
applies here too.

The backend is `crates/ferry-core`, used by the app in `crates/ferry-ui` (see
`docs/gpui.md` for how that is laid out and how to add a feature). It must not
depend on GPUI: no UI handles, events or UI threads. A UI's action wraps a
ferry-core function, runs it off the UI thread and passes progress on;
ferry-core takes callbacks for that (`emit: impl Fn(Progress)` in `transfer`,
`fsd::follow(changed)`). Put new logic in ferry-core and only the view in
`ferry-ui`. SQLite is built in, and file indexes are the app's own driver
(`ferry-ui/src/db/fsid.rs`, the one kept there); database servers' and
Parquet's drivers (`crates/db`) are programs of their own, so ferry-core takes no
server's client library. Its `test-support` feature gives other crates' tests its sample
database (`db::testdb`).

Logic that needs nothing of the computer it runs on (no files, devices, threads,
clock or C libraries) goes in `crates/ferry-logic`: listed items and paths, find
and rename rules, fsd's query syntax and its completion, quick open's matching, EPUB books in memory,
diffs, Office documents, JSON, XML and CSS laid out or made small (`code`).
ferry-core re-exports each module under its old name (`ferry_core::fsd_query`,
`ferry_core::books::epub`) and keeps what touches devices (`rename::rename_all`,
`diff::apply`). ferry-logic must build for
`wasm32-unknown-unknown`, as fsd's web page runs it through its `web` feature
(`src/web.rs`, built only for the page, `web/NOTES.md`): the page's search
words, name order and completion, and its Word, EPUB, spreadsheet and CSV
previews. The page starts the module itself,
with no imports (fsd serves it as `/logic.wasm`, beside the page), so
ferry-logic takes no crate that decodes pictures or needs JavaScript glue
(wasm-bindgen): a picture's size comes from its header
(`office/picture_size.rs`). What reads zip files is behind its `zip` feature (on
by default).

Zip files are read and written by `crates/ferry-zip`, for Ferry, the page
(`ferry_logic::zip`) and fsd alike; don't add the zip crate back. It reads the
directory itself and unpacks an entry as it's read, with flate2 for deflate and
crc32fast for checksums alone, so nothing takes a whole zip or entry into
memory. `Pieces` is a file of which only the ranges fetched are known, and names
every range a read lacked, for the page to fetch together (`File::want` in
ferry-logic's `web` asks for the parts a reader will need before it reads them). It must
build for `wasm32-unknown-unknown` too. Files locked with ZipCrypto are read
always, and with WinZip's AES by its `aes` feature (on in ferry-core and fsd,
off for the page); it locks none. Its `fast` feature (on in ferry-core and fsd,
off for the page, which it would make bigger) has flate2 run on zlib-rs instead
of miniz_oxide, for every crate built with it: keep both passing the tests. The
scripts build fsd and the page again when it changes, and fsd's version counts
it.

How a text file is read (its encoding, and what counts as binary) is
`crates/ferry-text`, which ferry-logic re-exports as `encoding`; which files are
searched and the three-letter pieces fsd's code index files them under are
`fs_protocol::code`. Find in folder and the index share both: change them
together and bump `code::RULES`. The index only narrows what Ferry reads, never
loses a file (`docs/agents/fs.md`).

Ferry talks to fsd with the `fs-protocol` crate's client
(`crates/ferry-core/src/fsd.rs`, feature `fsd`), and depends on no other fs
crate; fsd doesn't depend on ferry-core either, and shares only ferry-zip with
it. Code both need goes in
`fs-protocol`, as the `.efu` file lists (`fs_protocol::efu`), the attribute bits
(`fs_protocol::attrib`) and Find similar pictures' hash
(`fs_protocol::pictures`, its `pictures` feature: decoding, pHash, EXIF and the
RAW preview reader, re-exported as `ferry_core::raw`) already do. A hash fsd
makes for Ferry (gRPC `PictureHashes`) must equal Ferry's own, so both take it
from there; a change to it changes its `HOW`. The AI model's vectors too
(`pictures::ai` and `dino`, fs-protocol's `ai` feature, fsd's `ai`): a change to
how they're made changes `Model::how`. ferry-core depends on fs-protocol always,
for that; its `fsd` feature adds the IPC client. The fs crates (`crates/fs-*`,
`crates/ext/fs-ext-sftpd`) follow `docs/agents/fs.md`. `crates/ferry-ui` is
a member of the workspace, with its `Cargo.lock` and `target/`, but not of
`default-members`, so a plain `cargo build` or `cargo test` at the root needs
nothing of GPUI's (`docs/gpui.md`); a new crate goes in both lists. GPUI pins
some versions, for every crate: after changing its version, look at what moved
in `Cargo.lock` for the fs crates. A change to fs's `ipc_protocol.rs` bumps its
`PROTOCOL_VERSION` and must keep ferry-core's `--features fsd` tests passing and
ferry-ui building in the same change. An fsd installed separately can speak
another version, so `fsd.rs` keeps its plain message for that ("update the older
one").
