# Plan: a connected computer downloads from a web address

You give Ferry a web address while a connected computer's folder is open (a
Ferry server reached through fsd's gRPC API), and that computer downloads the
file itself. Nothing passes through your own computer, and the download goes on
if you close Ferry.

Phases 1 to 3 are built; phase 4 isn't. How to use it is in
[fs/USAGE.md](fs/USAGE.md), 9.3. The questions at the end were settled as
planned: private addresses are refused altogether, plain http is allowed, and
files belong to fsd's account. What differs from the plan:

- `web_downloads` is turned on only in the config file while fsd is stopped, as
  `terminal` is: a client with the token could otherwise turn it on for itself.
- The dialog has a box for the SHA-256 as well.
- An IPv6 address of the same network can be a public one, which this can't tell
  from the rest of the internet; a firewall has to.

## What's there already

- `FetchFile` (`crates/fs-daemon/src/api/grpc_fetch.rs`) has one fsd copy a file
  straight from another. It answers once, at the end: no progress, and it ends
  with the call.
- `write_target` and `write_into` (`api/grpc_files.rs`) check that the path may
  be written, write to a temporary name beside it and rename, never over a file
  unless asked.
- `grpc_may_change` (`api/auth.rs`) lets only a login that may change files
  through. A limited user may not, and neither may anyone when no login is set.
- `ureq` 3.5 is in the workspace, for Ferry's servers. fsd has no HTTP client.

## The main risk

fsd would open addresses someone else names, from inside its own network. The
person asking already may write files there, but they'd gain a way to reach what
only that computer can: a router's page, a database with no password, a cloud
machine's credentials at `169.254.169.254`. So it's **off until turned on in
that computer's config**, and private addresses are refused even then.

| Attempt                                                        | What stops it                                                                                                                               |
| -------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------- |
| An address inside the network, or the computer itself          | Loopback, private, link-local, shared (100.64/10), multicast and reserved addresses are refused, IPv6's and IPv4 written inside IPv6 too.    |
| A public name that leads to a private address                  | The check is on the addresses the name gives, and the connection is made to those same ones, so a second lookup can't differ.                |
| A public page that redirects inside                            | Each redirect is looked up and checked the same way; 5 at most, never from https to http.                                                   |
| A proxy in the environment, which would do the lookup itself   | Proxy settings are ignored.                                                                                                                 |
| `file:`, `ftp:` or another scheme                              | Only `http` and `https`.                                                                                                                    |
| Filling the disk                                               | A size limit, counted as bytes arrive, whatever the server said; and free space is kept (below).                                            |
| A server that never ends or barely answers                     | 30 s to connect, 60 s without a byte. No limit on the whole time: a large file is slow.                                                    |
| A name that leads out of the folder, or a hidden or odd one    | The server's suggested name is cut to its last part and cleaned; the path is then checked by `write_target`.                                |
| Planting a program fsd would run                               | `protected_target` refuses the config file and the extensions folder, as for every write.                                                  |
| A program among the downloads                                  | Marked as downloaded, as a browser does, on macOS and Windows. Linux has no such mark. Never opened or unpacked.                            |
| Learning what's inside the network from the errors             | One message for every refused address, with no detail of what answered.                                                                      |
| Many downloads at once                                         | 3 at a time, 100 waiting.                                                                                                                   |

What's left: who may write files there can use that computer's connection and
its public address to download, which its log shows (host and path, never the
query, which may hold a key).

## How it would work

**Config**, in `[api]`, read as it changes:

```toml
web_downloads = false            # on: a client that may change files may use it
web_download_max_gb = 50
```

Allowing private addresses for a home NAS is left out of the first version (see
the questions).

**The calls** (`fs.proto`). A download belongs to fsd, not to the call that asked
for it:

```proto
rpc StartDownload  (DownloadRequest)      returns (Download);
rpc WatchDownloads (WatchDownloadsRequest) returns (stream Download);
rpc CancelDownload (DownloadId)           returns (Done);

message DownloadRequest {
  string url = 1;
  string folder = 2;
  string name = 3;     // empty: the server's, else the address's last part
  string sha256 = 4;   // empty: not checked
}
message Download {
  string id = 1;
  string path = 2;
  string host = 3;     // never the whole address
  uint64 done = 4;
  uint64 total = 5;    // 0: not known
  State state = 6;     // WAITING, RUNNING, FINISHED, FAILED, CANCELLED
  string error = 7;
}
```

`WatchDownloads` sends the list as it is, then changes, at most 4 a second for
each. Each login sees and cancels its own; the token and the account see all.
An older fsd answers `UNIMPLEMENTED`, and Ferry says it needs updating. IPC's
messages don't change, so `PROTOCOL_VERSION` stays.

**Downloading**: `ureq`, on blocking threads, with a resolver of our own that
drops refused addresses. ureq asks it for every connection, redirects included,
and connects to what it gave. Its resolver interface is in a module ureq calls
`unversioned`, which may change in a minor version, so the version is pinned
(`~3.5`, as Ferry has it). The other choice, `reqwest`, is async like the rest of
fsd but is only a test dependency today and brings more code.

**Saving**: through `write_target` and `write_into`, extended to count bytes,
stop on a cancel and compare the SHA-256 before the rename. A taken name gets a
number, `file (2).zip`. A download stops when less than 1 GB, or 5% of the disk,
would stay free.

**After a restart of fsd**: unfinished downloads are gone, with their temporary
files. Going on from where one stopped is phase 4.

**In Ferry**: **Download from a web address…** in the menu of a folder on such a
server and in the command palette, shown only if that fsd offers it (a new field
in its `GetStats`). A dialog takes the address, filled from the clipboard if it
holds one, and the name. Progress shows with the other transfers, on again after
Ferry is restarted; Cancel stops it there. The address is sent as typed and not
kept in Ferry's history.

A login or cookies for the web address are left out: they'd be handed to another
computer.

## Phases

1. **The address check** (`fs-daemon/src/api/web/address.rs`): which addresses
   are refused, schemes, redirects, names. Pure code with tests for every range,
   and odd forms (`http://2130706433/`, `[::ffff:127.0.0.1]`, a trailing dot, a
   login in the address).
2. **Downloading in fsd**: the client, the queue, the config, limits, the mark
   (Ferry's `mark_received` moves to fs-protocol, so both use one).
3. **gRPC and Ferry**: the three calls, `servers/fsd_grpc.rs`, the menu, dialog
   and progress, `docs/fs/USAGE.md` 9.3 and the security table above.
4. **Later, if wanted**: going on after a restart (`Range` with `If-Range`),
   private addresses from a list in the config, the same from fsd's web page and
   `fs download`.

Phases 1 to 3 belong in one release: the first two do nothing a person can see.

## Tests

- A local server in the tests that redirects, stalls, lies about its length,
  sends too much, breaks off, and suggests names such as `../../x`. It's on
  loopback, which is refused, so the check takes the allowed addresses as a
  parameter that only tests can fill, not a config key.
- A resolver that gives a public address first and a private one next.
- No login, a limited user, and the setting off: each refused.
- Cancelled, out of space, wrong SHA-256: no file and no temporary file left.
- By hand: a real https download on a second computer, with Ferry closed partway.

## Questions to settle

1. **Private addresses**: refused altogether (planned), or a list in the config
   such as `["192.168.1.20"]` from the start? A home server that downloads from
   another one needs it.
2. **Plain http**: allowed (planned), as many mirrors have nothing else? Anyone on
   the way can then change the file; the SHA-256 box is the answer to that.
3. **An fsd that serves everyone** on its computer writes as its own account, so
   the file belongs to that account, as with `WriteFile` today. Is that enough?
