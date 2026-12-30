# Phones, other computers, git and tags

Paths are in `crates/ferry-core/src` unless they say otherwise. The root
`AGENTS.md` applies here too.

- **libmtp** is loaded at runtime with libloading, using hand-written struct
  layouts for libmtp 1.1.x on 64-bit macOS and Linux. Check the libmtp headers
  before changing them. On Windows, `devices/wpd.rs` is compiled as the `mtp`
  module instead and must keep the same API (`detect`, `Detected`, `Mtp::open`,
  `stop_copies`, `MTP_HINT`). On macOS a phone is opened with libmtp's
  `NO_RELEASE_INTERFACE` flag (`ffi::close_safely`): without it, a phone that
  doesn't answer crashes the app inside libusb. Keep it.
- **Nearby computers** (`crates/ferry-core/src/nearby.rs`, `docs/nearby.md`) opens
  a port to the network, so everything read there is hostile: check a length
  before making room and a path before using it (`wire.rs`), save only through
  `Device`, and never over a file. Only a paired certificate may offer files, and
  each offer is asked about. Don't make the pairing digits without the commitment
  (`pair.rs`), and keep TLS sessions from resuming. A change to the messages gets
  another ALPN. Update the doc's table with what a change lets someone try.
- **git is only read** (`crates/ferry-core/src/git.rs`): status, a file as the
  last commit has it and blame, for folders someone else may have made. Run it
  only through `base` with `own_settings`' arguments, `--literal-pathspecs` for a
  path and `output_within`'s limits, with no textconv, external diff or filter,
  and never fetching from a partial clone's remote.
- **Tags** (`files/tags.rs`) are the file's own attributes, never a list of
  Ferry's. Setting one goes through `Device::set_tags`.
