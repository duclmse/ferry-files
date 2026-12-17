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
scripts/ferry.sh build db mysql      # scripts\ferry.ps1 on Windows
```

This builds it and copies it into Ferry's drivers folder. Turn it on in Settings >
Databases.

## Tests

```sh
cargo test -p ferry-db-mysql
FERRY_TEST_MYSQL=127.0.0.1:3306 FERRY_TEST_MYSQL_PASSWORD=… cargo test -p ferry-db-mysql -- --ignored
```
