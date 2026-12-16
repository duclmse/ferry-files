# ferry-db-redis

A Ferry database driver for Redis and Valkey, built on
[ferry-db-protocol](../ferry-db-protocol/README.md).

- Each numbered database is a schema (`db0`, `db1`, …) with one table, `keys`:
  a row per key, with its type, time to live, size and value.
- The filter is a key pattern (`user:*`), as SCAN takes it.
- The query box runs one command at a time, typed as for redis-cli.
- Read-only until the connection allows changes: only reading commands run.
  Edits are made under WATCH in one MULTI.

## Use

```sh
cargo build --release -p ferry-db-redis
```

Copy `target/release/ferry-db-redis` into Ferry's drivers folder (Settings >
Databases) and turn it on there.

## Tests

```sh
cargo test -p ferry-db-redis
FERRY_TEST_REDIS=127.0.0.1:6379 cargo test -p ferry-db-redis -- --ignored
```
