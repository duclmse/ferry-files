# ferry-db-protocol

What Ferry's database drivers give and take: the types (tables, columns, pages,
edits), the protocol an extension driver speaks, Ferry's `Client` for it, and
an SDK for writing one.

## Writing a driver

An extension is an executable named `ferry-db-<name>`. Implement `Driver` and
`Session`, then call `serve` from `main`:

- Ferry starts it as `<exe> serve` and sends one JSON request per line on stdin;
  the driver answers one line per request on stdout, with the request's id.
- Stdout carries only the protocol: log to stderr, which Ferry keeps in its log.
- Stdin closing means shut down.
- Versions are compared first; a mismatch says which side to update.
- The password comes over stdin, never on the command line or in the
  environment.
- Through an SSH server, `host` and `port` are the tunnel's end on this computer,
  and `ssh_host` and `ssh_port` (`SSH_HOST`, `SSH_PORT`) name the database server
  itself, for checking its certificate.

`src/bin/ferry-db-csv.rs` is a small example: a folder of CSV files as
read-only tables. The PostgreSQL, MySQL and Redis drivers depend on no other
Ferry crate.

To use a driver, put the built executable in Ferry's drivers folder (Settings >
Databases) and turn it on there by name.

```sh
cargo test -p ferry-db-protocol
```

More: [docs/databases.md](../../../docs/databases.md).
