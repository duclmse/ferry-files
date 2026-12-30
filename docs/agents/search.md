# Find in folder and Replace in folder

Paths are in `crates/ferry-core/src` unless they say otherwise. The root
`AGENTS.md` applies here too.

- **fsd's code index only narrows** Find in folder (`find_in/indexed.rs`): the results
  must be those of reading the folder. `find_in/pieces.rs` asks only for what every
  match holds, and drops a whole `any_of` group rather than one alternative; the files
  answered are listed by Ferry's own walk (`walk::on_disk_of`), so its rules stay the
  only ones. Check a change to either with `find_in`'s tests, the ignored one too.
- **Replace in folder** (`crates/ferry-core/src/find_in/replace.rs`) writes a file
  only when its stamp is the one searched, it decodes to the same bytes again and every
  listed line reads as it did, and changes nothing but the matches' bytes. What the
  search didn't list is never changed. Each file gets a backup of its own
  (`Device::backup_anew`), which Undo puts back only over what was written. A file with
  changes not saved is changed in its tab, never on disk (`ferry-ui/src/app/replace.rs`).
  A document's lines (`find_in/documents.rs`, searched only when asked) are its words, not
  its bytes: Replace refuses them.
