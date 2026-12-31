# Tests

Every test command, and what each needs. The root `AGENTS.md` applies here too.

```sh
cargo test -p ferry-core                      # the backend
cargo test -p ferry-core quick::tests::time -- --ignored --nocapture   # quick open's time for a key, and with FERRY_TEST_FOLDER=/folder its listing of that folder (only read)
FERRY_TEST_TREE=/folder cargo test -p ferry-core --release find_in::tests::timing -- --ignored --nocapture   # Find in folder timed on a folder's files (only read)
FERRY_TEST_PDFS=/folder cargo test -p ferry-core pdf::outline -- --ignored --nocapture   # the contents editor on your own PDFs (only read)
FERRY_TEST_PDFS=/folder cargo test -p ferry-core pdf::shrink -- --ignored --nocapture   # what making them smaller saves, and that they look the same (only read)
FERRY_TEST_PDFS=/folder cargo test -p ferry-core pdf::unlock -- --ignored --nocapture   # taking passwords off, and that they look the same (only read)
FERRY_TEST_PDFS=/folder cargo test -p ferry-core pdf::pages -- --ignored --nocapture   # taking pages out and merging, and that they look and read the same (only read)
FERRY_TEST_PICTURES=/scratch/folder cargo test -p ferry-core --features libav convert -- --ignored --nocapture   # pictures converted (it writes the new ones into that folder)
FERRY_TEST_MEDIA=/scratch/folder cargo test -p ferry-core --features libav real_media -- --ignored --nocapture   # videos and sounds converted (it writes the new ones into that folder)
cargo test -p ferry-core nearby -- --ignored  # Nearby computers found over the real network
cargo test -p ferry-core --features fsd       # and its fsd client
cargo test -p ferry-core --features grpc      # and its client of another computer's fsd over gRPC
FERRY_FSD_GRPC=https://localhost:7701 FERRY_FSD_TOKEN=… FERRY_FSD_DIR=/scratch/folder cargo test -p ferry-core --features grpc -- --ignored reads_and_changes_a_live_fsd hashes_pictures_on_a_live_fsd settings_tries_a_live_fsd_over_grpc   # against a scratch fsd it may change, its picture hashes, and as Settings' Connect tries it
FERRY_FSD_GRPC=… FERRY_FSD_TOKEN=… FERRY_FSD_DIR=… cargo test -p ferry-core --features grpc -- --ignored a_live_fsd_downloads_from_the_web   # and files it downloads itself (web_downloads on in its config; FERRY_WEB_URL: another file than a small page)
FERRY_AI_MODEL=/path/dinov2-small.safetensors FERRY_FSD_GRPC=… FERRY_FSD_TOKEN=… FERRY_FSD_DIR=… cargo test -p ferry-core --features grpc,ai -- --ignored hashes_pictures_on_a_live_fsd   # and its AI vectors (fsd built with ai, the model in its data folder's models)
cargo test -p ferry-core --features fsd fsd::tests::with_a_real_fsd -- --ignored   # Ferry against the workspace's fsd, on a scratch folder
cargo test -p ferry-core --features fsd find_in::indexed -- --ignored   # Find in folder through a scratch fsd's code index, against reading
cargo test -p ferry-core --features bun api::   # and request scripts in JavaScript (needs Bun, and bwrap on Linux: without them the tests say "not checked" and pass, or fail with FERRY_TEST_BUN=1)
cargo test -p ferry-db-protocol -p ferry-db-mysql -p ferry-db-postgres -p ferry-db-redis -p ferry-db-parquet   # the database drivers
cargo test -p ferry-zip                       # zip files, read and written
cargo test -p ferry-text                      # text files' encodings, shared with fsd
cargo test -p ferry-zip --features aes,fast   # and with AES-locked files, on zlib-rs, as Ferry and fsd have it
cargo test -p ferry-request                   # request files: .http, Postman, Bruno, curl and the like
cargo test -p ferry-ext-archive               # RAR, 7z, tar and ISO
cargo test -p ferry-core --features archive   # and ferry-core reading them as it reads a ZIP
FERRY_TEST_DISKS=/Volumes/A:/Volumes/B cargo test -p ferry-core moves_to_other_disks -- --ignored   # moves to disks of other kinds keep what a file carries (it makes and deletes a folder on each)
scripts/ferry.sh fuzz [TARGET...] [--secs N]  # damaged files thrown at the readers (fuzz/), a minute each
cargo test -p ferry-core --features libav     # ffmpeg's libraries in the app, against the ffmpeg program (needs libs/ffmpeg)
FERRY_AI_MODEL=/path/dinov2-small.safetensors cargo test -p ferry-core --features ai -- --ignored the_ai_model   # Find similar pictures' AI model, small or base (Settings > Media downloads them)
FERRY_AI_MODEL=/path/dinov2-small.safetensors cargo test -p fs-daemon --features ai -- --ignored the_ai_model   # and fsd making its vectors for gRPC (feature ai, off by default)
FERRY_TEST_MYSQL=127.0.0.1:3306 FERRY_TEST_MYSQL_PASSWORD=… cargo test -p ferry-db-mysql -- --ignored   # against a server
FERRY_TEST_REDIS=127.0.0.1:6379 cargo test -p ferry-db-redis -- --ignored
FERRY_TEST_PG="host=localhost user=postgres" cargo test -p ferry-db-postgres   # makes and drops databases of its own
cargo test -p ferry-ui && cargo clippy -p ferry-ui --all-targets   # the app: a plain cargo build or test at the root leaves it out
FERRY_TEST_FSID=/path/to/index.fsid cargo test -p ferry-ui real_index -- --ignored   # an index fsd wrote (only read)
scripts/ferry.sh run [--web]                  # the app with an fsd (and its web page), building what's stale
scripts/ferry.sh run --rebuild-fsd            # the app with a debug fsd built from here, on its own index and pipe, beside the installed service
scripts/ferry.sh run --clean                  # the app, after deleting ferry-core's and ferry-ui's debug builds
scripts/ferry.sh build --debug                # the app bundle (--rebuild-fsd to rebuild fsd)
scripts/ferry.sh build web                    # fsd's web page and its WebAssembly (web/NOTES.md)
scripts/ferry.sh run web                      # that page in the browser, with an fsd to serve it
scripts/ferry.sh libs                         # PDFium and ffmpeg into libs/ (libmtp too, on macOS)
scripts/ferry.sh build fs                     # fs alone, in a folder to install elsewhere
scripts/ferry.sh build ext [NAME...]          # fsd's extensions, into its extensions folder (--to DIR: another)
scripts/ferry.sh build db [NAME...]           # the database drivers, into Ferry's drivers folder (--to DIR: another)
scripts/ferry.sh install fs                   # what build fs made, with a config and a service
```

`with_a_real_fsd` builds fsd itself (`target/ferry-fsd`), so it's left out of
the usual tests. CI runs the ferry-core, ferry-request, ferry-zip, ferry-ext-archive and
ferry-logic tests, ferry-ui's tests and `scripts/ferry.sh build --debug`.

`fuzz/` is a workspace of its own, with a libFuzzer target for each kind of file
Ferry reads. It runs on the stable Rust (macOS and Linux); `fuzz.yml` runs it
weekly on a nightly one with the address sanitizer. A new reader gets a target
and an example in `fuzz/seeds`. A crash fixed gets its file, or one like it, as an
ordinary test. A size or count read from a file is checked before room is made
for it and added with `checked_add`: running out of memory ends the app, and a
panic can be caught but that can't.

Phone tests (`cargo run -p ferry-core --example smoke` and
`--example epub_smoke`) need a connected phone, and nothing else may be holding
MTP, this app included. Before quitting a running copy of the app, check that it
isn't the user's own session.
