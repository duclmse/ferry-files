# ferry-db-postgres

A Ferry database driver for PostgreSQL (tokio-postgres and rustls), built on
[ferry-db-protocol](../ferry-db-protocol/README.md).

- Typed SQL streams through a portal. Cancel uses the server's cancel token.
- TLS `auto` verifies the certificate, except on this computer, where TLS is used
  when the server offers it. Through an SSH server, the certificate is checked
  against the database server's own name.
- Read-only until the connection allows changes: the session is set read-only and
  statements run in a `READ ONLY` transaction.

## Use

```sh
scripts/ferry.sh build db postgres      # scripts\ferry.ps1 on Windows
```

This builds it and copies it into Ferry's drivers folder. Turn it on in Settings >
Databases. Connections kept from when PostgreSQL was built
into Ferry then work as before, with their passwords.

## Tests

```sh
cargo test -p ferry-db-postgres
FERRY_TEST_PG="host=localhost port=5432 user=postgres" cargo test -p ferry-db-postgres
```

With `FERRY_TEST_PG`, whose role must be allowed to create databases, the server
tests run too, each in a database it makes and drops. `FERRY_TEST_PG_CA` names a
PEM file to check the server's certificate with.
