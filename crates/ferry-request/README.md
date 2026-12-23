# ferry-request

The request files Ferry reads, turned into the requests they hold and written
back. It sends nothing: [ferry-core](../ferry-core/README.md)'s `api` does, and
[docs/requests.md](../../docs/requests.md) says how they run in the editor.

It began as hello_api's parser crate, `hello_core` (commit `9edad7c`), with
`assert_framework.lua` from its `hello_client`. It's Ferry's own code now, and
isn't kept in step with hello_api.

## Where things are

| Module                     | What                                                                                |
| -------------------------- | ----------------------------------------------------------------------------------- |
| `client_parser`            | `.http` and `.rest` files; errors name the line                                     |
| `metadata`                 | A request's `###` lines: `@name value`, `#tag`                                      |
| `http_request`             | What `client_parser` reads: borrowed from the text                                  |
| `protocol`, `types`        | What every format is turned into: `TestCase`, with an HTTP, GraphQL or gRPC request |
| `adapters::curl`           | curl commands                                                                       |
| `adapters::bruno`          | Bruno's `.bru` files (their syntax in `bru_parser`)                                 |
| `adapters::postman`        | Postman collections                                                                 |
| `adapters::opencollection` | OpenCollection, JSON or YAML                                                        |
| `adapters::openapi`        | OpenAPI and Swagger, JSON or YAML                                                   |
| `adapters::har`            | HAR files                                                                           |
| `LUA_ASSERTIONS`           | `assert_framework.lua`: `expect`, `test` and the like for Lua post-scripts          |

The crate is Rust 2024; the others are 2021.

## Tests

```sh
cargo test -p ferry-request
```
