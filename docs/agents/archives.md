# Archives

ZIP, RAR, 7z, tar and ISO files. Paths are in `crates/ferry-core/src` unless
they say otherwise; the crate that reads and writes ZIPs is in
[crates.md](crates.md). The root `AGENTS.md` applies here too.

- **Archives open as folders.** `/a/b.zip!/docs/c.txt` is a file in an archive:
  `Device` lists, stats and reads such paths through
  `crates/ferry-core/src/inside.rs` (streamed from the archive, a compressed
  file unpacked into this run's scratch folder). A ZIP's files can be written,
  renamed, deleted and merged in (`inside/change.rs`, `inside/merge.rs`): each
  change writes the whole ZIP anew, the other entries copied as they are, and
  puts it in the old one's place with `Device::write_from`, which backs that up.
  Files copied or moved in, about or out (`inside/into.rs`, `transfer/zips.rs`)
  change the ZIP once for all of them, and originals go only after the copies read
  back right, with a backup. Every other archive is only read
  (`inside::can_change`, `inside::fixed`). Copying out of a ZIP keeps it open
  between files (`inside/held.rs`), and streams its big files (`transfer/unzip.rs`);
  a new file of 1 MB or less from it is written under its own name
  (`Device::write_copy`), never over one there, as a temporary name and a rename for
  each took about half as long again. A crash can leave one cut short, so resuming
  compares those with the ZIP's (`There` in `transfer.rs`). A UI action that changes a ZIP calls
  `ask::signed::first` before, which warns when `inside::signed` finds a
  signature. Code
  that opens one of the computer's files by its native path must check
  `inside::is_inside` first (the pane's `on_disk`), or it looks for a file that
  isn't on the disk.
- **RAR, 7z, tar and ISO** (`preview/archive/packed.rs`, feature `archive`) are read with
  `crates/ext/ferry-ext-archive`, RAR with `rarchive` (in Rust; pinned, as it's
  young: fuzz it before moving to another version). Ferry only reads RAR.
  - `zipped`, `pdfium::zipped_reader` and scripts' `ferry.zip`/`ferry.unzip`
    pass an archive to `packed` by its name, so it's read as a ZIP is.
  - Another device's archive is read where it is, a range at a time
    (`DeviceReader`); a plain tar's or stored RAR file is read in place
    (`packed::span`). Only a RAR's compressed file needs the archive copied to
    the scratch folder, as `rarchive` reads only files on the computer.
  - A disc image's UDF is read with `libmkiso`, pinned as it's young; its ISO 9660
    with `iso/iso9660.rs`, as `libmkiso` refuses a whole disc for one odd record
    (libarchive's for an empty file, macOS's own).
  - Several files copied out of a RAR, 7z or compressed tar come from one go through it
    (`packed::each`, `transfer/packed.rs`), as `extract` starts again for each. Those that
    don't come are then copied one at a time, which says what's wrong with each.
  - Convert to ZIP writes through `Device::write_from`, never over a file.
  - A locked ZIP, RAR or 7z (or PDF) asks for its password in a dialog
    (`ask/password.rs` in ferry-ui), kept for the run only, never saved (`preview::password`);
    `password::with` gives it to the readers, and
    `ferry_ext_archive::with_password` passes it on.
