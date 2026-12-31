# Requests

A request file opened in Ferry's editor sends its requests: ⌘↵ (Ctrl+Enter, and
⌃↵ on a Mac too) sends the ones the selection touches, or the file's one
request, and shows the answers under the text. Of several, it marks the one the
cursor is in and asks: ↵ or ⌘↵ again sends it, ↑ and ↓ mark another, ⌘A marks
all, and Esc, typing or moving the cursor gives it up. Each answer gets a tab with its
status, and its body (JSON laid out) or its headers. The button before the
strip's × puts it beside the text, or under it again, and is remembered
(`Prefs::answers_beside`). Drag the edge between them to resize it, each place
keeping its own size; × closes it.

The ▶ in the gutter beside a request sends that one alone, wherever the cursor
is. In a `.http` file it's beside the request line; elsewhere it's where the
request starts (the table below), and a flow's step is sent without the steps
before it. Several that start on one line are chosen between first. The buttons
are found again a moment after typing (`editor/runs.rs` in ferry-ui,
`api::starts` in ferry-core); text over 8 MB has none.

The files are read by [ferry-request](../crates/ferry-request/README.md), which
began as hello_api's parsers:

| File                                            | Read as                                             | One request is                                  |
| ----------------------------------------------- | --------------------------------------------------- | ----------------------------------------------- |
| `.http`, `.rest`                                | requests one after another, `###` between them      | its `###` lines, request line, headers and body |
| `.bru`                                          | a Bruno request                                     | the whole file                                  |
| `.curl`, or a curl command selected in any file | curl commands                                       | a command, over its `\` and quoted lines        |
| `.json` with `_postman_id` or Postman's schema  | a Postman collection (v2.0, v2.1)                   | from its name to the next request's             |
| `.json`, `.yaml` with `opencollection`          | an OpenCollection                                   | from its name to the next one's                 |
| `.json`, `.yaml` with `openapi` or `swagger`    | an OpenAPI 3 or Swagger 2 description               | from its `operationId` (or summary) to the next |
| `.har`, or `.json` with `log.entries`           | a HAR capture                                       | from its URL to the next one's                  |
| `.flow`                                         | hello_api's flow: requests of other files, in order | a step (see Flows)                              |

`.http`, `.rest`, `.bru`, `.curl` and `.flow` files are coloured in the editor and
the preview, `{{variables}}` included; bodies and scripts in them have their own
language's colours (`ferry-core/src/preview/highlight/`: `http.rs`, `bruno.rs`,
`curl.rs`, `flow.rs`). Any other file can be shown as one of them from the
language menu. The JSON and YAML collections are coloured as JSON and YAML.

In a collection, a request is found by its name (or URL) in the text, in the
order the collection lists them. A request whose name isn't found isn't sent by
a selection.

## Variables

`{{name}}` is filled in when a request is sent:

- in a `.http` file, from its `@name = value` lines (as VS Code's REST Client
  and JetBrains' HTTP client write them), which may use other variables:
  `@api = {{host}}/v1`. A line like that inside a body stays the body's;
- in a Postman collection, from its `variable` list, and in an OpenCollection
  from its environment;
- everywhere, hello_api's own: `{{$guid}}` (also `$randomUUID`, `$uuid`),
  `{{$timestamp}}`, `{{$isoTimestamp}}`, `{{$randomInt}}` (0 to 1000),
  `{{$randomFloat}}`, `{{$randomBoolean}}`.

A variable with no value stops the request and is named, so it can be set. One a
script sets (`env.set`) is kept for the requests after it in the same run.

## Environments

Files beside the request file give it more variables, which beat the file's own:

- hello_api's: `NAME.env`, lines of `param.host = https://dev` (or `host = …`;
  `#` and `//` start comments), and `NAME.env.json`,
  `{"base_url": "…", "param": {"host": "…"}}`;
- JetBrains': `http-client.env.json`, `{"dev": {"host": "…"}, "prod": {…}}`, and
  `http-client.private.env.json` beside it, whose values win.

When there are any, the answers strip shows **Env: all**, and a click on it
picks the next environment for the next run. With **all**, every hello_api
`.env` file there is read, the first by name having a variable (as hello_api
does without `-e`); JetBrains' need a name. The status line names the
environment a run used.

## Scripts

A `.http` request's Lua scripts run as hello_api runs them: `< { … }` before the
request line (a pre-script), `> { … }` after the request (a post-script), or
`< name.lua` / `> name.lua`, read beside the file. Each runs in a Lua 5.4 of its
own, with Lua's string, table, math and utf8 libraries and:

| Name                                                         | What it is                                                                            |
| ------------------------------------------------------------ | ------------------------------------------------------------------------------------- |
| `req`                                                        | the request as filled in: `url`, `method`, `headers` (names in small letters), `body` |
| `env.get(name)`, `env.set(name, value)`                      | the file's variables; those set reach the requests after it                           |
| `json.encode(v)`, `json.decode(text)`                        | JSON, a table numbered 1 to n being an array                                          |
| `print(…)`                                                   | a line under **Script**                                                               |
| `require(path)`                                              | what another `.lua` file returns (below)                                              |
| `response` (post-scripts)                                    | `status`, `ok` (2xx), `body`, `headers`, `response_time_ms`, `json()`                 |
| `expect`, `test`, `it`, `describe`, `results` (post-scripts) | hello_api's assertions                                                                |

A pre-script that returns a table with any of `url`, `method`, `headers` and
`body` changes the request (headers are added or replaced by name); `{{name}}`
it set is then filled in. If it fails, the request isn't sent. A post-script's
failed assertions are listed under **Script**, the tab is marked ✗ and the
status line counts them:

```http
### @name Log in
< {
  env.set("user", "ann")
}
POST {{host}}/login
Content-Type: application/json

{"user": "{{user}}"}

> {
  expect(response.status).toBe(200)
  local token = response.json().token
  expect(token).to.be.a("string")
  env.set("token", token)
}

### @name Me
GET {{host}}/me
Authorization: Bearer {{token}}
```

Assertions are Jest's and Chai's: `toBe`, `toEqual`, `toContain`, `toMatch` (a
Lua pattern), `toBeGreaterThan` and the like, `toBeTruthy`, `toBeNil`,
`toHaveLength`; `equal`, `include`, `above`, `below`, `least`, `most`, `a`,
`lengthOf`, `ok`, `exist`, `["true"]`, `["nil"]`; and `["not"]` before any. A
script is stopped after 10 s or 256 MB, and has no other files, no programs and no
network (no `io`, `os`, `package`, `dofile` or `loadfile`; `load` takes only text).

`require` shares code between scripts:

```lua
local sign = require("lib.sign") -- lib/sign.lua in the .http file's folder
local key = require("./key")     -- key.lua beside the script that says this
```

A path that starts with `./` or `../` is looked for from the folder of the file
it's in, and any other from the `.http` file's; `.lua` may be left out. The file
has to be in the `.http` file's folder or below it, and to be text. It sees the
same `env`, `req`, `response` and globals as the script, runs once however often
it's required, and gives what it returns (`true` when that's nothing). Up to 200
files, of 4 MB each. An error in one names it and its line. This
`require` is Ferry's own, so hello_api may not run a file that uses it.

### JavaScript and TypeScript

`> {% … %}` and `< {% … %}`, `.js` and `.ts` files, and the scripts of Postman
and Bruno collections run in Ferry, in [QuickJS](https://quickjs-ng.github.io/quickjs/)
(ES2023), with TypeScript's types taken out by [oxc](https://oxc.rs) first. This
is the `js` feature: on in ferry-ui, off in ferry-core. Where they can't run, the
requests are sent all the same and the status line says why.

A script can use `pm` (Postman's), `bru`, `req` and `res` (Bruno's), `test`,
`expect`, `fetch` and `console`, and import them from `sandbox:pm`,
`sandbox:test`, `sandbox:http` and `sandbox:crypto`, as in hello_api. In a script
that names `pm.`, `expect` is Chai's, and stops at the first failure; in others
it's Jest's, and goes on. JetBrains' `client`, `request`, `response` and `crypto`
hashes are there without an import.

- Variables are kept apart by where they're set, for the run and as text. Where a
  name is in several, the later here wins: `pm.globals`, the file's or
  collection's (`pm.collectionVariables`), JetBrains' `client.global`, the
  environment's (`pm.environment`, and what Lua's `env.set` sets),
  Bruno's `bru.setVar`, then the request's own (`pm.variables`,
  `request.variables`). A value a pre-script replaces is used in the parts of the
  request it left alone.
- `import … from "./x"`, `import("./x")` and `require("./x")` take `.js`,
  `.ts`, `.mjs`, `.mts`, `.cjs`, `.cts` and `.json` files (the ending may be left
  out) in the request file's or collection's folder or below it, read by Ferry:
  up to 200, of 4 MB each. `require` runs CommonJS files (`module.exports`); an
  ES module is imported. A script can read, and so send away, any such file there
  whose name it knows. Packages (`node_modules`) aren't read.
- `sandbox:kv` lasts for the run, in memory; `sandbox:sqlite` is an empty
  database in memory for each script.
- `pm.sendRequest` and `fetch` are sent by Ferry, up to 20 for a script, and
  listed under **Script**.
- A script is stopped after 10 s, not counting its own requests, or when it
  holds 512 MB of memory; its database, at 256 MB, and each of the 3 more it may
  open with `bun:sqlite` at 64 MB.
- What a browser has, as it has it: `console`, timers, `TextEncoder`,
  `TextDecoder`, `URL`, `URLSearchParams`, `Headers`, `Request`, `Response`,
  `Blob`, `File`, `FormData`, `AbortController`, `EventTarget`, `Event`,
  `DOMException`, `structuredClone`, `performance`, `atob`, `btoa`, and
  `fetch`, which sends http and https only, and text bodies.
- `crypto.subtle`: SHA-1 and SHA-2 digests; HMAC; AES-GCM (12-byte IV,
  128-bit tag), AES-CBC and AES-CTR; RSASSA-PKCS1-v1_5, RSA-PSS and
  RSA-OAEP (up to 8192 bits); ECDSA and ECDH on P-256 and P-384; Ed25519;
  PBKDF2 and HKDF. Keys go in and out as raw, PKCS #8, SPKI and JWK.
- `Intl` (`NumberFormat`, `DateTimeFormat` with time zones, `PluralRules`,
  `Collator`, `ListFormat`, `RelativeTimeFormat`, `DisplayNames`, `Segmenter`,
  `Locale`) and `toLocaleString` are ICU4X's, with its data for every locale
  built in. Units' names (`style: "unit"`) are English in every locale, and
  Chinese, Japanese and Thai text isn't split into words.
- Node's `Buffer`, `process` (its `env` empty, `exit` ending the script),
  `require`, and the modules `buffer`, `crypto` (hashes, HMAC, random bytes,
  PBKDF2, HKDF, AES ciphers, signatures and keys from PEM), `events`,
  `assert`, `util`, `path`, `querystring`, `string_decoder`, `url` and `zlib`
  (gzip and deflate; not brotli or streams), with or without `node:`.
- Bun's `Bun` (`CryptoHasher`, `sleep`, `gzipSync`, `escapeHTML`,
  `deepEquals`, `inspect`, `randomUUIDv7`, `Cookie`…) and `bun:sqlite`, in
  memory only.
- In TypeScript, an import only of types needs `import type`: any other import is
  kept, and fails when the file exports no such value.
- Not there: `pm.visualizer` (it says so under **Script**), JetBrains'
  `TextStreamResponse`, `jwt` and common blocks (`={% … %}`), and Node's and
  Bun's modules that reach files, programs, the network or the computer (`fs`,
  `child_process`, `net`, `http`, `os`, `Bun.file`, `Bun.spawn`…).

QuickJS has no files, programs or network of its own, and Ferry gives a script
none: no `fs`, `child_process`, `os` or `std`, no workers or WebAssembly, and
`process.env` is empty. What it
can reach is what Ferry hands it, the same on every system: the request and its
answer, the variables, the files it may import, and the time. Whatever it sees it
can send away with `pm.sendRequest`.

## How they're sent

- `.http` bodies are made as hello_api's runner makes them: `< file.json` is
  read beside the file (only for a file on the computer), `[form]` blocks and
  multipart bodies are put together with a boundary, and a body without a
  Content-Type gets one when it's JSON, XML, a form or a known file kind.
- `GRAPHQL url` (or `GQL`) posts `{"query", "variables", "operationName"}` as
  JSON, the query being the body or `### @graphql-file`, with
  `@graphql-variables` and `@graphql-operation`.
- `GRPC grpc://host:port/package.Service/Method` (`grpcs://` for TLS) makes a
  single call. Its body is the message as JSON, made into protobuf by the
  `.proto` file `### @grpc-proto-file` names (beside the request file, imports
  from its folder), and the answer comes back as JSON. `### @grpc-service` names
  the service instead of the address, and `### @grpc-metadata-NAME value` lines
  and header lines are its metadata. A gRPC error is shown with the HTTP status
  it means (NOT_FOUND as 404, UNAVAILABLE as 503) and its code and message as
  the body. Ferry built without its `grpc` feature says it can't send them.
- Redirects are followed; an error status is an answer like any other. A request
  may take up to 60 s, and the first 16 MB of an answer are kept.
- TLS is rustls with the usual root certificates, as for WebDAV and S3.

## Flows

A `.flow` file runs requests written in other files, each step after those it
depends on, and passes values of one's answer to the steps after it:

```text
flow { name: Sign up }

env {
  base_url: https://api.example.com
}

step register {
  file: auth/register.http
  entry: Register
  capture {
    user_id: res.body.id
    token: res.headers.X-Token
  }
}

parallel notify {
  depends_on: register
  step email { file: email/welcome.http }
  step profile { file: profiles/create.http }
}

step finish {
  file: onboard/complete.http
  depends_on: notify
}
```

- `file` is read from the flow's folder; `entry` names its request (without it,
  the first). The step runs that request as its file would, scripts and all.
- `depends_on` is a step or a `parallel` group, or `[a, b]`; steps that depend
  on nothing run in the order they're written.
- `capture` takes `res.status`, `res.headers.NAME` (in any case), `res.body` or
  `res.body.a.b` (a number picks from a list: `res.body.items.0`). The Script
  pick lists what each step captured, and what its answer hadn't.
- `env` gives variables, which beat those of the step files (`@name = value`);
  an environment beside the flow beats both.
- The JSON form, as hello_api reads it, works too:
  `{"name": …, "env": {…}, "nodes": [{"type": "step", "id": …, "file": …}, {"type": "parallel", "id": …, "steps": […]}]}`.

⌘↵ with nothing selected marks the whole flow, and ↵ runs it; ↑ and ↓ mark one
step instead. A selection runs the steps it
touches, which may lack what earlier steps capture (the variable left is named).
A flow runs only from the computer's files, as its steps are files beside it.

## What isn't done

- JavaScript and TypeScript scripts run in QuickJS, not V8 as hello_api's
  (`hello_sandbox`): slower where a script computes much. `Intl`'s units are
  English, and it doesn't split Chinese, Japanese or Thai into words.
- Lua scripts run in Ferry's own Lua 5.4, not hello_api's Luau, so Luau's own
  syntax (types, `+=`, `continue`) isn't understood.
- gRPC streams (from either side) aren't sent, nor calls found by the server's
  reflection rather than a `.proto` file.
- A `parallel` group's steps run one after another, not at once as hello_api
  runs them.
- hello_api's `-c` config file (defaults, timeout, collection scripts) isn't
  read, nor JetBrains' `$shared` environment.

## Code

`ferry_core::api` reads a file (`format`, `read`), picks requests by a
selection's byte range (`picked`), fills in variables (`filled`) and sends one
(`send`, blocking, with ureq), or runs one with its scripts (`run`, the scripts
in `api/lua.rs`, what they import in `api/imports.rs`, and in `api/js.rs` with its runner `api/js.js`, what scripts have of browsers, Node and Bun in `api/js/web.js`, `Intl` in `api/js/intl.rs`, `crypto.subtle` in `api/js/subtle.rs`, and `api/typescript.rs`; gRPC in `api/grpc.rs`, with protox and prost-reflect), and
reads flows (`api/flow.rs`, its own reader, as hello_api's knows no places in
the text); its tests send to a server on 127.0.0.1. The parsers and the scripts'
assertions (`assert_framework.lua`) are in `crates/ferry-request`. The editor
side is `ferry-ui/src/file_editor/requests.rs`.
