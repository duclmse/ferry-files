# ferry-db-parquet

A Ferry database driver for Parquet files, built on
[ferry-db-protocol](../ferry-db-protocol/README.md). It only reads them.

- The file is one table, called after the file, browsed, sorted and filtered as any
  other, and queried in SQLite's SQL. `rowid` is the row's place in the file.
- A query reads the columns it asks for, and passes over the row groups whose least
  and greatest values rule its condition out.
- `parquet_columns`, `parquet_row_groups` and `parquet_metadata` say how the file is
  made: types, encodings, sizes, who wrote it.

## Values

| In the file                          | Shown as                                                                         |
| ------------------------------------ | -------------------------------------------------------------------------------- |
| DATE, TIME, TIMESTAMP                | Text (`2024-10-04 22:13:20.5`); a UTC one says so in its column's type            |
| DECIMAL                              | A number up to 15 digits, longer ones as text; compare those with `CAST(x AS REAL)` |
| UINT64 past what SQLite counts to    | Text                                                                             |
| LIST, MAP, STRUCT                    | JSON text, for `json_extract`                                                    |
| BYTE_ARRAY that doesn't say it's text | Bytes: `CAST(x AS TEXT)` reads it as text                                       |
| INTERVAL                             | Its days and milliseconds; the `parquet` crate doesn't give its months           |

Encrypted files aren't read, nor a folder of Parquet files as one table. At most
2,000 columns are shown. Sorting a big file writes a temporary copy of its rows.

## Use

```sh
scripts/ferry.sh build db parquet      # scripts\ferry.ps1 on Windows
```

This builds it and copies it into Ferry's drivers folder. Turn it on in Settings >
Databases, then open a `.parquet` file.

## Tests

```sh
cargo test -p ferry-db-parquet
```
