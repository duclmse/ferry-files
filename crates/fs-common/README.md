# fs-common

Code shared by fsd and its extensions.

| Module            | What                                                 |
| ----------------- | ---------------------------------------------------- |
| `extension`       | The `Extension` trait an extension implements        |
| `extension_stdio` | The protocol between fsd and an extension executable |
| `logger`          | Logging set-up (`tracing`)                           |
| `error`           | Shared error types                                   |

## Extensions

fsd starts an extension as `<exe> --config <path> run` and sends one JSON
`HostMessage` per line on its stdin; the extension answers with `ExtensionReply`
lines on stdout. Stdout belongs to the protocol, so extensions log to stderr,
which fsd copies into its own log. Stdin closing means shut down, so an
extension never outlives a crashed daemon.

An extension implements `Extension` and hands it to `extension_stdio::serve`;
fsd drives the same trait through the child process, so neither depends on the
other. [fs-ext-sftpd](../ext/fs-ext-sftpd/README.md) is one.

```sh
cargo test -p fs-common
```
