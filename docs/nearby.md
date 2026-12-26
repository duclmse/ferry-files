# Nearby computers

Ferry sends files to Ferry on another computer of the same network, with no
server between them and no account. The code is `crates/ferry-core/src/nearby.rs`
and `nearby/`; the panel and its part of the app are
`crates/ferry-ui/src/nearby.rs` and `src/app/nearby.rs`.

## Using it

1. Open **Nearby computers** on both (the button on the Devices heading, or the
   command palette).
2. On one, click **Pair…** beside the other. Both show six digits: when they're
   the same, click **Same number** on both. This is done once.
3. On the one that takes files, tick **Receive files from paired computers**. It
   stays on, after Ferry is started again too, until it's unticked.
4. On the other, pick files or folders, on any device, and choose **Send to a
   nearby computer…**. The offer waits in the notifications there: save it in
   Downloads or the open folder, or decline it.

## How it works

| Part          | What it does                                                                                                    |
| ------------- | --------------------------------------------------------------------------------------------------------------- |
| `find.rs`     | Announces this computer and finds others by multicast DNS (`_ferry-files._tcp.local.`), as printers do.         |
| `tls.rs`      | TLS 1.3 over TCP. Each computer makes its own certificate and is known by that certificate's SHA-256.           |
| `pair.rs`     | The six digits.                                                                                                 |
| `identity.rs` | `nearby.json`: the certificate, its key, this computer's name and the paired ones. Only its user can read it.   |
| `wire.rs`     | The messages, and the checks on them.                                                                           |
| `send.rs`     | Lists what was picked and sends it.                                                                             |
| `receive.rs`  | Saves it through `Device`.                                                                                      |

The port is open only while receiving is on, or while the panel is open. Its
number is kept, so a firewall's rule for it goes on working.

Pairing: the computer that connects sends the hash of a random number, the other
answers with its own random number, then the first number is shown and checked
against the hash. The digits come from both numbers, both certificates and the
TLS connection itself.

## What someone on the network could try

| Attempt                                         | What stops it, or doesn't                                                                                                                                                                                                                                         |
| ----------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Reading or changing files on the way            | TLS 1.3, to a certificate known from pairing.                                                                                                                                                                                                                     |
| Standing between two computers as they pair     | The digits differ. Each side is held to its number before it hears the other's, so there's one guess in a million, and people see each one. Digits made from the connection alone could be matched by trying a million keys. It rests on people comparing them. |
| Passing for a paired computer                   | Announcements can be made up, but only say where to try. The certificate decides.                                                                                                                                                                                 |
| Asking to pair again and again                  | Only while the panel is open, one at a time.                                                                                                                                                                                                                      |
| Offering files unasked                          | Only paired computers can, and nothing is saved before someone says so. The offer is a row, not a dialog, so an Enter typed for something else doesn't take it.                                                                                                   |
| A path out of the folder (`../`), or into a ZIP | Each part of a path is checked, and a folder called `x.zip!` gets another name.                                                                                                                                                                                   |
| Replacing a file                                | Never: a name that's taken gets a number.                                                                                                                                                                                                                         |
| A program among the files                       | Files are marked as come from another computer, as a browser marks downloads, where the system has such a mark.                                                                                                                                                  |
| Huge messages                                   | 16 KB, and 32 MB for a paired computer's offer; 100,000 items, 64 folders deep. The fuzz target `nearby` throws damaged ones at the readers.                                                                                                                      |
| A computer that was forgotten                   | It's refused at its next connection: TLS sessions are never resumed.                                                                                                                                                                                              |

What's left:

- While it's findable, everyone on the network sees this computer's name and an
  id that stays the same.
- Someone can hold all eight connections, for 10 seconds each, and so keep
  others from connecting.
- The key is in a file, not the system's keychain: a program run by the same user
  can read it, as it can SSH's.
- Someone who was paired and has the other computer's key can offer files until
  it's forgotten here.

## Choices

- **TCP, not QUIC**: far less code taking bytes from the network. One stream at
  a time, so many small files go slower over a poor network.
- **Not rustyfiles' protocol**, though the idea came from there: its digits come
  from the connection alone. The two can't talk to each other.
- **IPv4 only**, and private addresses only.
- A file is received into the temporary folder and then saved, so there must be
  room there for the largest one.
- Links are skipped, permissions and tags don't go along, and an interrupted
  send starts again from the beginning.
- A Ferry that's killed, not quit, stays in others' lists for a while.
- The app looks for others until it's quit once the panel was opened, though
  it announces itself only as said above.

## Tests

`cargo test -p ferry-core nearby` runs two Ferrys against each other on
127.0.0.1. `cargo test -p ferry-core nearby -- --ignored` announces and finds one
on the real network. `scripts/ferry.sh fuzz nearby` fuzzes the messages.
