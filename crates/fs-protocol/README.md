# fs-protocol

The wire contract between fsd and its clients (`fs`, and Ferry through
ferry-core's `fsd` feature). It's the only fs crate Ferry depends on.

| Module         | What                                                                                                            |
| -------------- | --------------------------------------------------------------------------------------------------------------- |
| `ipc_protocol` | The messages: a `u32` length, then a postcard envelope with magic `ZFS1` and `PROTOCOL_VERSION`; 16 MiB at most |
| `ipc_client`   | The client: connect to the socket or pipe, send a request, read the reply                                       |
| `query_paths`  | `~` and environment variables in a query's paths, filled in by the client                                       |
| `efu`          | Everything file lists (`.efu`), read and written                                                                |
| `attrib`       | The index's file attribute bits and their Windows mapping                                                       |

## Changing the protocol

Any change to `ipc_protocol.rs` (a variant or field added, moved or changed)
bumps `PROTOCOL_VERSION`. Add variants at the end of an enum, and keep
`bytes_other_clients_rely_on` passing unless the version moves. In the same
change, `cargo test -p ferry-core --features fsd` must pass and ferry-ui must
build. A client meeting another version gets `VersionMismatch`.

tokio stays at `net` and `io-util`: Ferry links this crate.

```sh
cargo test -p fs-protocol
```
