# ferry-db-mysql

A Ferry database driver for MySQL and MariaDB, built on
[ferry-db-protocol](../ferry-db-protocol/README.md).

- Two connections per session: one runs the SQL typed in the query box, so
  `USE`, variables and transactions carry from one statement to the next; the
  other browses the tree and tables and saves edits. Cancel is `KILL QUERY`
  from a third.
- Read-only until the connection allows changes: the session is set
  `READ ONLY`, and only reading statements are accepted.

## Use

```sh
cargo build --release -p ferry-db-mysql
```

Copy `target/release/ferry-db-mysql` into Ferry's drivers folder (Settings >
Databases) and turn it on there.

## Tests

```sh
cargo test -p ferry-db-mysql
FERRY_TEST_MYSQL=127.0.0.1:3306 FERRY_TEST_MYSQL_PASSWORD=… cargo test -p ferry-db-mysql -- --ignored
```
