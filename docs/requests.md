# Requests

A request file opened in Ferry's editor sends its requests: ⌘↵ (Ctrl+Enter, and ⌃↵ on a Mac
too) sends the ones the selection touches, or the one the cursor is in, and shows the answers
under the text. Each answer gets a tab with its status, and its body (JSON laid out) or its
headers. Drag the strip's top edge to resize it; × closes it.

The Developer view (⌘2) lists the request files in the requests folder (`requests` in Ferry's
data folder, and the folders in it), each with its format; a click edits one. **+** makes a new
`.http` file there, with two requests to start from. A request file anywhere else runs the same
way when it's opened in the editor.

The files are read with hello_api's parsers (`hello_core`, copied into `vendor/hello_core`),
so they're read as hello_api's `http` reads them:

| File | Read as | One request is |
|---|---|---|
| `.http`, `.rest` | requests one after another, `###` between them | its `###` lines, request line, headers and body |
| `.bru` | a Bruno request | the whole file |
| `.curl`, or a curl command selected in any file | curl commands | a command, with the lines it goes on to (`\`) |
| `.json` with `_postman_id` or Postman's schema | a Postman collection (v2.0, v2.1) | from its name to the next request's |
| `.json`, `.yaml` with `opencollection` | an OpenCollection | from its name to the next one's |
| `.json`, `.yaml` with `openapi` or `swagger` | an OpenAPI 3 or Swagger 2 description | from its `operationId` (or summary) to the next |
| `.har`, or `.json` with `log.entries` | a HAR capture | from its URL to the next one's |

In a collection, a request is found by its name (or URL) in the text, in the order the
collection lists them. A request whose name isn't found isn't sent by a selection.

## Variables

`{{name}}` is filled in when a request is sent:

- in a `.http` file, from its `@name = value` lines (as VS Code's REST Client and JetBrains'
  HTTP client write them), which may use other variables: `@api = {{host}}/v1`. A line like
  that inside a body stays the body's;
- in a Postman collection, from its `variable` list, and in an OpenCollection from its
  environment;
- everywhere, hello_api's own: `{{$guid}}` (also `$randomUUID`, `$uuid`), `{{$timestamp}}`,
  `{{$isoTimestamp}}`, `{{$randomInt}}` (0 to 1000), `{{$randomFloat}}`, `{{$randomBoolean}}`.

A variable with no value stops the request and is named, so it can be set.

## How they're sent

- `.http` bodies are made as hello_api's runner makes them: `< file.json` is read beside the
  file (only for a file on the computer), `[form]` blocks and multipart bodies are put
  together with a boundary, and a body without a Content-Type gets one when it's JSON, XML,
  a form or a known file kind.
- `GRAPHQL url` (or `GQL`) posts `{"query", "variables", "operationName"}` as JSON, the query
  being the body or `### @graphql-file`, with `@graphql-variables` and `@graphql-operation`.
- Redirects are followed; an error status is an answer like any other. A request may take up
  to 60 s, and the first 16 MB of an answer are kept.
- TLS is rustls with the usual root certificates, as for WebDAV and S3.

## What isn't done

- Pre- and post-scripts (JavaScript, Lua) aren't run: the status line says so. They need
  hello_api's runner, which can't be linked into Ferry (its SQLite and Luau would clash with
  Ferry's), so Ferry sends the requests as written.
- gRPC requests are listed but not sent.
- `.flow` files and hello_api's environments (`-e`) aren't read.

## Code

`ferry_core::api` reads a file (`format`, `read`), picks requests by a selection's byte range
(`picked`), fills in variables (`filled`) and sends one (`send`, blocking, with ureq); its
tests send to a server on 127.0.0.1. The editor side is `ferry-ui/src/file_editor/requests.rs`.
To take a newer hello_core, copy hello_api's `crate/hello_core/src` over `vendor/hello_core/src`
(`vendor/README.md`).
