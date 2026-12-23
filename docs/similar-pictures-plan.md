# Similar pictures: plan

The duplicate finder (`ferry-core/src/dupes.rs`, `ferry-ui/src/dupes.rs`) finds
files with the same bytes. This adds a second mode, **Similar pictures**: the
same photo resized, recompressed, converted, edited a little, cropped or
mirrored, so the user keeps the best copy and puts the rest in the Trash.

It comes in three stages. Each one ships on its own, and each is worth having
without the next.

| Stage                        | Finds                                                   | Needs                    | Cost per picture                 |
| ---------------------------- | ------------------------------------------------------- | ------------------------ | -------------------------------- |
| 1. Perceptual hash           | resized, recompressed, converted, lightly edited        | nothing new              | decode + shrink                  |
| 2. AI embedding              | also crops, heavier edits, mirrored, burst shots        | a ~90 MB model, `candle` | decode + a small network         |
| 3. Point matching (optional) | tells "the same photo" from "a photo of the same thing" | a feature matcher        | only for the pairs stage 2 found |

Everything runs on this computer. No picture leaves it.

---

## Stage 1: perceptual hash

### How it works

1. Read the picture, then decode it and turn it upright from its EXIF
   orientation. That code is already there:
   `preview::thumbs::{orientation, upright}`, and `heif_still` for HEIF with
   libav.
2. Make it gray and shrink it to 32×32 with `fast_image_resize`, as the
   thumbnails are shrunk. A transparent picture is put on white first: an icon's
   transparent pixels are black, mostly, and without the white every icon hashed
   alike.
3. **pHash**: take a 2-D DCT of the 32×32. Keep the top-left 8×8 low
   frequencies, leaving out the first (DC) one. Each bit is 1 when its
   coefficient is above the median. That gives 64 bits. pHash stands up to
   brightness, contrast and compression changes better than dHash, at about the
   same cost.
4. A finer hash, `detail`, the same way from the 16×16 lowest frequencies: 256
   bits. Measured on 2,849 real pictures (below), pHash alone takes pages of one
   document and screens of one app for copies; the finer bits tell them apart.
5. Two pictures are similar when their hashes differ in at most **T** bits
   (Hamming distance) and their finer hashes in at most **4T** of 256. The
   default T is 4; the closeness choices are 2, 4, 8 and 12.

### Grouping

- A **BK-tree** over the hashes, with Hamming distance. For each picture, look
  up the others within T bits.
- Join the matches into groups with **union-find**. Then split any group with
  two members more than T apart or with finer hashes more than 4T apart, so a
  chain of close pairs (A~B~C…) doesn't swallow unrelated pictures. A group is
  split around its member with the most matches, which takes those it matches.
  (At first the split was at 2T: on real pictures, chains of text pages still
  made one group of 57.)
- Each group's suggested **keeper** is the most pixels, then the most bytes,
  then the oldest, then one on the computer. Today's `keeper` in ferry-ui
  prefers the computer, then the oldest. Similar pictures needs the resolution
  first, since the biggest copy is the one worth keeping.

### Where the code goes

| What                                                                        | Where                                     | Why                                                                               |
| --------------------------------------------------------------------------- | ----------------------------------------- | --------------------------------------------------------------------------------- |
| `phash(gray32: &[u8; 1024]) -> u64`, DCT, median                            | `crates/ferry-logic/src/similar.rs` (new) | Pure maths, nothing of the computer: belongs in ferry-logic (builds for wasm too) |
| `detail(gray32) -> [u64; 4]`, the finer hash                                | same file                                 | same                                                                              |
| `Near` (was `BkTree`), `groups_where(hashes, t, alike)` (union-find, split) | same file                                 | same                                                                              |
| Decode → upright → gray 32×32 → hash; reading the device; cache             | `crates/ferry-core/src/similar.rs` (new)  | Touches devices, files and decoders                                               |
| `find_similar(devs, hidden, t, stop, emit) -> Similar`                      | same                                      | Same shape as `dupes::find_dupes`                                                 |
| Mode switch, slider, side-by-side thumbnails, keeper                        | `crates/ferry-ui/src/dupes.rs`            | View only                                                                         |

`ferry_core::similar` re-exports the ferry-logic part under its own name, as the
other modules do.

### Listing the pictures

- On the computer, with fsd answering: ask fsd's index for pictures under the
  folder, with an extension filter over `thumbs::IMAGE_EXTS` plus HEIC/HEIF.
  This is the same route as `dupes::from_index`, and it doesn't walk the disk.
- Otherwise walk the folder as `find_dupes` does, keeping only the names
  `thumbs::supported` takes (leaving EPUB out). Skip files under 8 KiB: icons
  and the like.
- The limit is `MAX_FILES` (200,000), as now. If it's reached, the result says
  it's incomplete.

### Reading and decoding

- **Computer:** decode on every core, up to 8 threads. `image` 0.25 (zune-jpeg)
  can't decode a JPEG at reduced size, so JPEGs go through `jpeg-decoder`
  (`Decoder::scale`), at the smallest of 1/8, 1/4, 1/2 or whole that's still 256
  px across; what it can't read (CMYK, 16-bit gray) goes to `image`. Measured on
  generated 12 MP JPEGs, one thread: a full decode and the 1/8 decode take about
  the same 42 ms, but the 32×32 shrink starts from 504×378 instead of 4032×3024
  and a thread holds 0.6 MB instead of 36 MB. With 8 threads it went from 11.8
  to 7.1 ms a picture.
- **Phones and servers:** read one file at a time, as `dupes` does. Reading the
  whole file is the main cost, so there are two speed-ups:
  - The thumbnail cache (`thumbs::cached`): if a thumbnail of the file exists
    (same src, path, size and mtime), hash the thumbnail instead. It's upright
    and at least 32 px.
  - The JPEG's embedded EXIF thumbnail, from the first 64 KiB. This is **off by
    default**: an editor can leave a stale one, which would match the unedited
    original. It would be an "Accept quicker, less exact" switch, with phones'
    files only.
- Can't decode it (corrupt, unknown format)? It drops out and is counted in "N
  pictures couldn't be read". It isn't shown as an error.

### Cache

- SQLite at `dirs::cache_dir()/ferry-files/similar.sqlite`. It's beside the
  thumbnails, and safe to delete.
- Table
  `pictures(src TEXT, path TEXT, size INT, mtime INT, w INT, h INT, phash INT, detail BLOB, how TEXT, used INT, PRIMARY KEY(src, path))`
  (stage 2 adds `emb BLOB, model TEXT`). `how` names how the hashes were made
  (`phash-3`): a row of another is read again. A table without `detail` is
  dropped and made again. `src` is the same key as the thumbnails' ("pc" or the
  device's name).
- A row counts only when its size and mtime still match. Otherwise the picture
  is hashed again.
- Rows for files that have gone are dropped when a search over their folder
  doesn't see them.
- The size is capped with the same least-recently-used trim as
  `thumbs::trim_caches` (by row count: 3,000,000, so that a trim to 80% still
  holds a drive of 2,000,000 pictures).

### UI (ferry-ui `dupes.rs`)

- A segmented switch at the top: **Same content** | **Similar pictures**.
- In Similar pictures mode:
  - **Closeness** chips, Strict (2), Close (4), Loose (8) and Looser (12), set
    T; each one's tooltip gives its bits. Changing it regroups from the hashes
    already found, with nothing read again, and unticks pictures no longer in a
    group.
  - Each group is a row of thumbnail tiles, each with its check box, name,
    dimensions, size, its folder when there are several, and a button that shows
    it in its folder. Thumbnails come from the pane's cache (4 made at a time, a
    phone's only when its thumbnails are on) and are freed with the panel.
  - The keeper (the first) has a "Keep" badge while it's unticked.
  - "Keep one in each group", "Delete…" and the confirmation work as now.
    Deletes go through the existing `delete_now` path: the Trash on the
    computer, `Device::remove` with its backup elsewhere. Nothing new deletes.
- The status line reads "12,431 pictures, 318 groups, 2.1 GB could be freed · 41
  s", plus "N couldn't be read" when some couldn't.
- Progress uses the existing `emit` words: "Reading pictures: 4,210 of 12,431".

### Tests (stage 1)

- **ferry-logic:**
  - `phash` of a known 32×32 gives a known hash.
  - Brightness +10% changes at most 4 bits; an inverted picture changes nearly
    all of them (56 or more).
  - BK-tree lookups match a brute-force check on 10,000 random hashes.
  - The group split stops a chain from merging.
  - Pages of text with one layout are far apart in their finer hash.
- **ferry-core:** make a picture (gradient plus shapes, made in the test) and
  write these variants to a scratch folder:
  - half size, JPEG quality 50, PNG copy, +15% brightness: these **are** grouped
    with it;
  - a different picture: **not** grouped;
  - mirrored: **not** grouped. This is stage 1's documented limit; stage 2
    changes it.

  Also check that the keeper is the biggest, and that a second run reads nothing
  (the cache hits); that two transparent icons aren't hashed alike; and that a
  cache from before the finer hash is made again.

- **ferry-ui:** switching mode, moving the slider regroups without a search,
  "Keep one" ticks the right ones.
- **Timing:** `cargo run --release -p ferry-core --example similar_bench` makes
  300 12 MP JPEGs in a scratch folder (one in ten a half-size copy) and searches
  them twice; `--dir PATH` reads a real folder instead, `--show N` lists the
  groups with each picture's two distances.

### Measured (stage 1)

On an M-series Mac with 6 performance and 2 efficiency cores:

- 300 generated 12 MP JPEGs: 2.1 s cold (7.1 ms a picture), 0.01 s warm, the 30
  copies found and nothing else. 10,000 photos would take about 70 s cold.
- A folder of projects, 2,849 pictures (PNG mostly, icons, screenshots, scans,
  photos): 30 s cold, 27 s warm. Without fsd the walk is the time, not the
  hashing.

What the distances were there (pHash of 64, then finer of 256):

| Pictures                              | pHash | finer |
| ------------------------------------- | ----- | ----- |
| one copy resized or in another format | 0–2   | 0–2   |
| an icon shrunk to 96–180 px           | 0–2   | 4–14  |
| other screens of one app              | 0–6   | 8–28  |
| other pages of one document           | 2–8   | 30–60 |
| unrelated                             | ~32   | ~128  |

With pHash alone at T = 8 there were 265 groups, the biggest 57 pages of text;
at T = 4 still a group of 33 pages. With the finer hash and T = 4 there are 196
groups, the biggest the 17 sizes of one app icon, and no document or screenshot
groups. Loose (8) brings some screens of one app back, Looser (12) the pages.

---

## Stage 2: AI embedding (DINOv2)

### Why this model

- **DINOv2 ViT-S/14** (`facebook/dinov2-small`): 22M parameters, a 384-number
  vector per picture, Apache-2.0 code and weights.
- It's trained without labels to recognise the same object or scene. That makes
  it good at "the same photo, cropped or edited", and less likely than CLIP to
  group two different pictures that merely show the same kind of thing (two
  different cats).
- CLIP stays a later, separate feature: searching photos by words.

_To check before building:_ the licence on the exact weights file used, and that
`candle-transformers`' `dinov2` module loads `dinov2-small`'s safetensors as
they are, or with a documented conversion.

### Running it

- **`candle`** (`candle-core`, `candle-nn`, `candle-transformers`): Hugging
  Face's pure-Rust ML library.
  - No C library to ship, and the Metal backend on macOS for the GPU (`metal`
    feature), with the CPU elsewhere.
  - CUDA is left out: it would tie the build to NVIDIA's toolkit.
- Behind a ferry-core cargo feature **`ai`**: off in ferry-core, on in ferry-ui,
  as `libav` and `archive` are. Without it, the mode offers stage 1 only and
  says so.
- **Alternative if candle disappoints:** ONNX Runtime through `ort` with
  `load-dynamic`, loaded at runtime like PDFium. That's one more library for
  `ferry.sh libs` and `ferry.ps1` to fetch, together.

### Steps per picture

1. Decode, turn upright, then resize the short side to 224 and center-crop to
   224×224. Use ImageNet mean/std normalisation, as DINOv2 was trained with.
2. Run the model and take the CLS token (384 floats). L2-normalise it.
3. **Mirrors:** also embed the picture flipped left-to-right. This doubles the
   model's cost, so it's an option ("Also find mirrored copies", on by default).
   A pair's similarity is the larger of a·b and a·flip(b).
4. **Rotations without an EXIF tag:** an option, off by default, embedding the
   90°, 180° and 270° turns. That's four times the cost.
5. Batch 16–32 pictures per run of the model. Decoding runs on rayon threads and
   feeds the batches through a bounded channel, so memory stays flat.

### Storing and comparing

- Store each embedding as f16, 768 bytes, in the cache's `emb` column, with
  `model` naming the model and the preprocessing version. Another model or
  version means embedding again.
- 100,000 pictures take about 77 MB of embeddings.
- **Nearest neighbours:**
  - Start with blocked brute force: the matrix product of the normalised
    embeddings, done with candle on the GPU, in blocks of 4,096. For each
    picture, keep the pairs above the threshold.
  - That's about 100,000² × 384 multiply-adds for 100k pictures. It's fine on
    the GPU; on the CPU it gets slow past roughly 30k pictures (to measure).
  - If measured times are too long, switch to an HNSW index (`instant-distance`
    or `hnsw_rs`) and keep the top 10 neighbours of each picture.
- **Default threshold:** cosine about 0.90 for "the same photo". That value is a
  guess; set it from the test set below. The slider covers 0.80–0.98.
- **Grouping:** union-find with the same chain split as stage 1.

### Combining with stage 1

- Stage 1 runs first. Its groups are certain matches and need no model.
- Stage 2 adds pairs stage 1 missed. In the UI, each group says why it was
  formed: "Resized copy" when stage 1 found it, "Looks the same (AI)" when only
  stage 2 did.

### Getting the model

- It's downloaded the first time the user turns on **"Find crops and edits with
  AI (downloads 90 MB)"** in Settings > Media, or answers yes when first asked
  in the duplicate finder.
- It's fetched from Hugging Face at a fixed revision. The SHA-256 is pinned in
  the source and checked before use. A mismatch deletes the file and says so.
- It's kept in `dirs::data_local_dir()/ferry-files/models/` (the data folder,
  not the cache, so a cache cleanup doesn't cost another download). Settings
  shows its size, with a Remove button.
- It isn't bundled in the app, and it isn't committed.

### Tests (stage 2)

- **Unit tests, no model needed:** preprocessing gives a 224×224 normalised
  tensor; f16 round-trip; blocked brute force matches a naive check; the flip
  rule.
- **With the model,** as an `#[ignore]` test run with
  `FERRY_TEST_MODEL=/path/to/model`:
  - a crop of 80% of the picture, a mirrored copy, +20% saturation, and a
    picture with text stamped on it **are** grouped with the original;
  - two different photos of a similar scene (made from two different generated
    pictures) are **not** grouped.
- **Choosing the threshold:** a set of about 200 pairs from the user's own
  pictures, kept out of the repo. Pick the threshold with no false matches at
  the default.

### As built (stage 2)

Where it differs from the plan above, the built version wins.

- **Model:** `facebook/dinov2-small` at revision `ed25f3a3`, Apache-2.0;
  88,249,960 bytes, SHA-256 pinned in `similar/ai.rs`. Its safetensors use
  transformers' tensor names, so `similar/dino.rs` is our own forward pass on
  `candle-core` and `candle-nn` (no `candle-transformers`). It differs from
  candle-transformers' `dinov2` in two ways: eps 1e-6 and the exact (erf) GELU.
  With those two set as candle's are, the outputs matched candle's on the same
  weights (largest difference 0). The 37×37 position table is resized to 16×16
  once, at load, bicubic as PyTorch does it.
- **Input:** short side to 256 (Lanczos3, `thumbs::resized`), centre crop 224,
  alpha over white, ImageNet mean/std. The output is the CLS token after the
  last norm, L2-normalised.
- **Mirrors: no flip embedding.** DINOv2 already sees a mirrored photo 0.96
  alike, so step 3's option was dropped. Rotations without an EXIF tag are still
  left out: a 90° turn is 0.39.
- **Measured on real city photos** (likeness to the original): crop 80% 0.94,
  crop 60% 0.91, corner crop 70% 0.81, mirrored 0.96, +40% saturation 0.999,
  text stamped 0.995, 320 px copy 0.99. Other photos of the same city:
  0.14–0.31.
- **Speed** (M-series Mac, batches of 16): Metal 25 ms a picture, CPU 62 ms; the
  model loads in about 60 ms. 2,849 pictures took 113 s cold (decoding included)
  and 27 s with the cache.
- **Pairs:** blocked matmul (tiles of 2,048, upper triangle), kept from 0.80
  (`Likeness::min`) in `Similar::looks`, so the AI chips regroup without the
  model. They're kept in memory, never in the cache. A block's likenesses stay
  on the GPU: only each row's best comes back, then the rows with a pair (at
  2,000,000 pictures every likeness would be 7.6 TB). On the Mac's GPU, 40,000
  random vectors took 0.73 s (0.91 s copying every likeness back: its memory is
  shared, so the products are most of it).
- **From 20,000 pictures, pairs by SimHash bands** (`ai::by_bands`): each
  vector's side of many random planes through 0, cut into bands of about log₂ n
  bits; only vectors with a band the same are compared, on the CPU. Enough bands
  that 99% of the pairs 0.90 alike (the loosest the panel groups by) share one:
  2,000,000 vectors take 100 bands of 20 bits. On random vectors, on the Mac's
  GPU:

  | Vectors   | Bands             | Every pair   | Found at 0.90 / 0.94 / 0.97 |
  | --------- | ----------------- | ------------ | --------------------------- |
  | 55,000    | 0.27 s            | 0.69 s       | 98.8% / 100% / 100%         |
  | 220,000   | 1.4 s (CPU 1.7 s) | 10.9 s       | 99.1% / 99.99% / 100%       |
  | 2,200,000 | 29 s              | about 30 min | 99.0% / 100% / 100%         |

  SimHash searched with `Near` instead (16 of 64 bits, for 99% at 0.90) was no
  faster than every pair: 9.3 s at 220,000, 6 min at 1,100,000. Not measured on
  the model's own vectors, which lean one way (unrelated pictures are 0.14–0.31
  alike, not 0): their bands' buckets are fuller than random vectors', so
  slower. Embedding 2,000,000 pictures is still about 14 hours at 25 ms each.

- **Crowds.** On screenshots, diagrams and document pages, the model sees what a
  picture shows, not its text:
  - two pages of one document are 0.98–0.998 alike;
  - any two dialog windows are about 0.95.

  Without a guard, a folder of 2,849 such pictures made a group of 282 at 0.90.
  So an AI pair counts only when neither picture has more than `CROWD` (4) pairs
  at that likeness that aren't copies by their hashes. A copy or an edit stands
  out from a picture's other neighbours; a page among its book's doesn't. With
  the guard there, the biggest group was 17, made by the hashes.

- **Default likeness 0.94** (`Likeness::alike`), with chips Off / Close 0.97 /
  Alike 0.94 / Loose 0.90 beside the closeness ones. At 0.90–0.92 that folder
  still grouped diagrams that look alike (0.92). At 0.94 and above, what was
  left was mostly real edits: a game's raw and processed textures, a product
  photo in another colour (0.957), app screenshots in two languages.
- **Not yet measured on a photo library:** there was none on the test Mac. The
  default should be checked on one (burst shots especially), with the bench:
  `FERRY_AI_MODEL=… cargo run --release -p ferry-core --features ai --example similar_bench -- --dir DIR --ai 1 --show 50`.
- **Each group's reason:** a group with a picture that's no copy of any other in
  it by their hashes (`similar::is_copy`) says "with crops or edits the AI
  found" (`ai_found` in `dupes.rs`).
- **No download prompt in the finder:** the AI chips' tooltip and the search's
  note send the user to Settings > Media instead.
- **The model file:** `dirs::data_local_dir()/ferry-files/models/`, or
  `FERRY_AI_MODEL` (tests, the bench). Settings > Media downloads it (with
  progress and Stop), shows its size, and removes it after asking. A damaged
  file is deleted when it's loaded, and the message says to download it again.
- **Tests:**
  - without the model: the cubic weights and the position table; pixels; the
    input crop; f16; blocked pairs against naive pairs; a damaged model deleted;
    the crowd rule;
  - with it, `#[ignore]`, `FERRY_AI_MODEL=…`
    (`the_ai_model_groups_crops_and_edits_the_hashes_miss`): crop, mirror, +20%
    saturation and a stamp join the original; a striped picture doesn't. A
    second run reads and embeds nothing.

### Bigger models

`dinov2-small` is the default. `dinov2-base` can be offered as a choice; large
and giant aren't worth it here. The figures below come from the DINOv2 paper and
the model cards; none of them has been measured on our machines.

| Model                   | Parameters | Numbers per picture | Weights (fp32) | Cost against small |
| ----------------------- | ---------- | ------------------- | -------------- | ------------------ |
| ViT-S/14 `dinov2-small` | 21M        | 384                 | ~88 MB         | 1×                 |
| ViT-B/14 `dinov2-base`  | 86M        | 768                 | ~350 MB        | ~4×                |
| ViT-L/14 `dinov2-large` | 300M       | 1024                | ~1.2 GB        | ~13×               |
| ViT-g/14 `dinov2-giant` | 1.1B       | 1536                | ~4.5 GB        | ~50×               |

- **Copies** (crops, re-encodes, colour edits, mirrors, burst frames nearly
  alike) are what this mode is for, and small finds them well: the pictures are
  nearly the same, so the model only has to see past edits. Base adds little
  there, for 4× the time and the download.
- **Similar scenes** (other shots of one place or thing, another angle, a moment
  later) are where base is better: it ranks "the same scene" above "the same
  kind of scene" more reliably.
- Offer base when the user wants similar shots grouped and not only copies, and
  when there's a GPU (Metal through candle): on the CPU alone, 4× small's time
  makes the first scan of a big library take hours. The embeddings are cached,
  so only the first scan pays.
- Large and giant cost 13–50× the time and gigabytes of download for a gain in
  duplicate matching that's hard to see. They suit a server's photo search, not
  a file manager's.

#### As built: base offered

- **Model:** `facebook/dinov2-base` at revision `f9e44c81`, Apache-2.0;
  346,345,912 bytes, SHA-256 pinned in `similar/ai.rs`. Its config is small's
  but for 768 numbers and 12 heads, which `dino.rs` reads from the weights, so
  the same forward pass loads it.
- **Choosing:** `similar::Model` (small, base). Settings > Media has a row per
  model: choose it, download it, stop or remove it; the palette offers the same.
  The choice is the `ai_model` pref ("" is small). Find similar pictures looks
  with the model chosen; one not downloaded means the hashes alone, as before.
- **Cache:** `emb_how` names the model (`dinov2-small-1`, `dinov2-base-1`), so a
  vector of the other model isn't used and the picture is looked at again; its
  hashes still count. 768 numbers are 1.5 KB a picture as f16.
- **Levels** (`Model::likeness`: min, Close, Alike, Loose, Same photo) are per
  model, and for now base's are small's. On the made-up pictures nothing told
  them apart:
  - the test's edits, likeness to the original, small / base: crop 0.968 /
    0.975, mirror 0.982 / 0.987, +20% saturation 0.997 / 0.997, a stamp 0.942 /
    0.937;
  - 200 of the bench's pictures (gradients with noise, so all much alike): the
    pairs that aren't copies sat at the same places, base 0.002–0.004 higher at
    the top (99th percentile 0.947 / 0.949; at 0.94 or more, 486 / 610 pairs);
  - Same photo's check (`same.rs`, `MATCH` 0.5) gave the same answers on base's
    patches.
- **Speed** (M-series Mac, Metal, 1600×1200 JPEGs, decoding included): small
  26.9 ms a picture, base 60.8 ms, so 2.3× rather than 4×.
- **To do on real photos:** whether base groups other shots of one scene better,
  and its own levels. Measure with
  `similar_bench --dir PATH --ai base --looks A:B` against `--ai small`.
- `facebook/dinov2-with-registers-*` give cleaner features for the same cost.
  Checked (small's header and config, not run): `dino.rs` doesn't load them as
  it is. The tensor names are the same, plus `embeddings.register_tokens`
  (1×4×dim), so two changes would be needed:
  - the 4 register tokens go in after the CLS once the positions are added (they
    get no position), and the patches start after them (`patch_vectors`);
  - the config asks for `interpolate_antialias` and `interpolate_offset` 0.0,
    where plain DINOv2's resize of the position table has no antialiasing
    (`positions_for`). Shrinking 37×37 to 16×16 with antialiasing is another
    filter, so it'd need checking against transformers' output, which needs
    PyTorch (not on this Mac).

  Worth it only if real photos show base or small falling short; until then it
  stays out.

---

## As built: grouping fast, and groups shown as they're found

- **The near-hash lookup** was a BK-tree: with 64-bit hashes it looked at most
  of the tree for each picture, and 210,000 pictures took 63 s to group at
  closeness 4. `ferry_logic::similar::Near` is a multi-index instead: the hash
  is cut into blocks (3 to 16, chosen by a cost estimate: wider ones for more
  pictures), each with a sorted table, and two hashes within T bits have some
  block within T/blocks bits (pigeonhole), so only those are compared.
  `regroup_pairs` asks it for every picture's pairs on all cores. Measured on
  random hashes, release build, on the Mac it was written on:

  | Pictures  | T=4   | T=8    | T=12        |
  | --------- | ----- | ------ | ----------- |
  | 52,500    | 19 ms | 38 ms  | 330 ms      |
  | 210,000   | 54 ms | 268 ms | 1.7 s       |
  | 2,000,000 | 1.4 s | 9.3 s  | about 7 min |

  2,000,000 is past the panel's 200,000 (`MAX_FILES`); `examples/drive_bench.rs`
  searches a whole drive without it, and groups 2,000,000 made-up hashes. Before
  blocks wider than 16 bits, 2,000,000 took 10 s at T=4 and 79 s at T=8.

  Real photos cluster more than random hashes; not measured on them.

- **The panel regroups off the UI thread** when there are 2,000 pictures or more
  (`QUICK` in `dupes.rs`), saying "Grouping…"; only the last closeness picked is
  shown.
- **Groups so far** (`find_similar`'s `so_far`): the cached pictures' groups
  before the rest are read, more every 2 s while reading (longer when grouping
  takes long: at most a fifth of the time), and the hashes' groups before the AI
  model compares. The panel keeps the groups shown in their places, the
  thumbnails and what's chosen, and offers no Delete or Keep one per group until
  the search ends. Find duplicates does the same (`find_dupes`' `so_far`): files
  up to 64 KiB once their starts are compared, then each size once read whole,
  the biggest first; those groups are final as shown.

## As built: the last result of each folder set

A finished search's result is kept in `similar.sqlite` (`similar::last`, table
`results`): the pictures with their hashes, the AI's pairs and the pairs checked
for one photo, deflated, keyed by the folders searched (device and path, in any
order) and whether hidden files were looked at. The last 32 results are kept,
Duplicates' among them. Opening the panel, or picking other folders, shows the
result kept for them, marked with when it was found; nothing can be deleted from
it, as `Device::remove` doesn't check that a file is still the one the search
saw, so it asks for a search first.

A new search loads the kept result and compares its groups with the new ones at
the same closeness and likeness (`ferry_logic::similar::changes`, pictures told
apart by folder and path): each group is new, changed or the same, and the old
groups with no picture in a group now are gone. Headings say "new" or "changed
since the last search", and the summary counts them. The pictures the panel
deletes are dropped from both, so they aren't reported as changes.

- **What's listed:** once there is something to compare with, the summary offers
  "All groups", "New or changed" and "No longer groups". The last lists the old
  groups, only to look at: none of their pictures can be picked.
- **Same photo's checks carry over:** a pair the last search checked is not
  checked again when both pictures are unchanged (same folder, path, size and
  time), so only the new pairs cost time.
- **Duplicates** (same files) are kept the same way (`dupes::keep`,
  `dupes::kept`), by the folders, hidden files and the smallest size, and
  compared group by group.
- **At the size of a drive** (`examples/last_bench`, release, M-series Mac,
  2,000,000 made-up pictures and 200,000 AI pairs): kept in 4.3 s, off the UI
  thread, as 134 MB (67 bytes a picture: the hashes don't deflate); loaded in
  0.8 s, 0.6 s of it reading and inflating its 272 MB. Paths of real drives
  repeat more than these, so they'd take less.

## As built: CUDA

- The model ran on the CPU off the Mac: candle 0.11 has Metal and CUDA, no
  Vulkan or WGPU, so AMD and Intel GPUs on Windows and Linux stay on the CPU.
- The `cuda` feature (ferry-core, ferry-ui; `ferry.sh build --cuda`,
  `ferry.ps1 build -Cuda`) adds candle's CUDA backend, and `dino::device` takes
  the first NVIDIA GPU after Metal. Off by default: candle compiles its kernels
  with `nvcc`, so a build with it needs the CUDA toolkit.
- It starts where CUDA isn't. candle-core 0.11 asks cudarc for
  `dynamic-linking`, which links the driver's library, cuBLAS, cuBLASLt, cuRAND
  and NVRTC into the program, so it wouldn't start without them. candle-kernels
  links `libcudart` the same way. `vendor/` has both crates (`[patch.crates-io]`
  in the root and in ferry-ui), with cudarc's `dynamic-loading` instead, which
  opens each library when first used, and CUDA's runtime linked statically
  (`cudart_static`). The bundle carries no CUDA library.
- A library cudarc can't find panics when first called. `dino::device` asks
  cudarc for each one first (`is_culib_present`) and takes the CPU if any is
  missing; then it opens the GPU inside `catch_unwind`, for a library that lacks
  a function. Without a GPU, `Device::new_cuda` fails and it's the CPU too.
- _Not yet built or run:_ there is no NVIDIA GPU or CUDA toolkit on the Mac it
  was written on, so neither the patched link nor the CPU fallback has run. To
  check on one: build with `--cuda`, run it where CUDA isn't installed (it
  should start and find similar pictures on the CPU), then
  `cargo test -p ferry-core --features cuda` and the ignored AI test with
  `FERRY_AI_MODEL`, then `similar_bench --ai small` for the time a picture.

## Stage 3: confirming a match is one photo

Stage 2 also groups two photos of one thing taken a moment apart, or two renders
of one product, when the user wants only copies.

- For each pair stage 2 found, match points in both pictures and fit one
  transform. Many matches that agree on one transform mean the same photo
  (cropped, scaled or mirrored); few mean a different photo.
- **Options:** rust-cv's `akaze` and `cv` crates, or `imageproc`'s corners with
  BRIEF descriptors; or DINOv2's own patch tokens, with no new dependency.
- In the UI it's another choice beside the AI ones: **Same photo**.

### As built (stage 3)

Where it differs from the plan above, the built version wins.

- **Points: DINOv2's patches,** with no new dependency. The whole picture is
  stretched to 224×224 (`ai::whole`), which gives 16×16 patch vectors of 384
  numbers (`Embedder::patches`). Patches that are each other's best match, with
  a cosine of 0.5 or more, are paired (`align::mutual_matches`).
- **Fit:** an axis-aligned scale and shift, mirrored or not, from every two
  matches, scored by how many matches it puts within one patch, then refined by
  least squares (`align::fits`, in ferry-logic). The patches remember where in
  the picture they are, so "nothing moved" often scores well even for a crop. So
  the four best distinct fits are each tried, and the pixels decide.
- **The pixels decide, not the hashes.** The pHash and detail hash of the two
  lined-up parts were 30–46 detail bits apart even on clean crops, so they were
  dropped. Instead:
  1. The fit must keep the pictures' shape (the two stretches, in pixels, within
     10% of each other) and show at least a tenth of each.
  2. Both parts lose 8% on each side (`INSET`), as the fit is only good to a
     patch.
  3. The part of the second is moved and stretched until it best matches the
     first (`align::register`: coordinate descent on its middle, width and
     height). This is done first on 32×32 grays, from five starting scales, and
     then on 64×64. Each grid point is the mean of 3×3 samples. The pictures are
     grays 512 px on the long side, read at a 640 px short side.
  4. The verdict is the correlation of the 64×64 parts after each point loses
     the mean of the 5×5 around it, so edges and texture count, not colour or
     light. One photo is 0.98 or more (`same::SAME`).
- **Measured** (`examples/similar_pair.rs`, three city photos and real pairs):

  | Pair                                         | Likeness                |
  | -------------------------------------------- | ----------------------- |
  | crops to 80% and 60%, corner crop 70%        | 0.994–0.998             |
  | mirrored, mirrored crop 75%                  | 0.997–1.000             |
  | saturation +40%, brighter                    | 0.998–1.000             |
  | half size at JPEG 40; crop 85% at JPEG 50    | 0.997–1.000             |
  | crop 90% squashed 5%                         | 0.998–0.999             |
  | crop 40%                                     | 0.45–0.94 (missed)      |
  | a caption stamped across a fifth of it       | 0.69–0.80 (missed)      |
  | a game's raw and processed textures          | 0.999 (an edit: joined) |
  | a product photo in another colour            | 0.980 (borderline)      |
  | one app's screen in two languages            | 0.94–0.97               |
  | a table in wood and in metal, rendered alike | 0.89                    |
  | other product renders, other slides          | 0.39–0.85               |
  | two shots of one street                      | 0.18                    |

  Leaving out the points that differ most (a trimmed correlation) would catch
  the stamp, but lifted the table to 0.95 and the screens to 0.99, so it isn't
  used.

- **Speed:** 20–140 ms a pair on an M-series Mac in release, most of it the
  registration. Each picture is read and given to the model once, 32 at a time,
  and let go after its last pair (`same::confirm`).
- **In the panel:** the AI chips gain **Same photo**. It takes the AI's pairs
  from 0.90 (`Likeness::same_from`), after the crowd rule (`similar::ai_pairs`),
  checks them with progress and Stop, and groups by the hashes plus the pairs
  that are one photo. Results are kept per pair for the search, so another
  closeness checks only new pairs, and Same photo picked again after Stop goes
  on.
- **Tests:** a mirrored crop with made-up patch vectors is one photo, and the
  same patches over another picture aren't (`same.rs`). With the model
  (`the_ai_model_…`, ignored), the crop and the mirror are confirmed, and the
  stamped copy and the striped picture are not.

---

## fsd: thumbnails now, hashes later

A server's pictures are what this is for: today Ferry reads each whole photo
over the network to hash it (or its own cached thumbnail, when it has one).

### Step A: thumbnails over gRPC (done)

- gRPC `Thumbnail(path, size)` gives a picture made small (JPEG, or PNG with
  transparency) and turned upright by its EXIF, with the picture's own upright
  size. It is fsd's `/fs/thumb` code, moved to `api/files/thumbnail.rs` for both
  APIs. Its rights are `ReadFile`'s, `api.downloads` included. An older fsd
  answers UNIMPLEMENTED.
- `/fs/thumb` now turns pictures upright too: it used to send a photo taken on
  its side lying down, since the thumbnail is encoded again without the EXIF.
- Ferry hashes a server's picture from that thumbnail, as it already does from
  its own cached ones; the pane's thumbnails of a server's files use it too. RAW
  and HEIF, which fsd doesn't decode, are still read.

### Step B: fsd computes the hashes, keeping none in memory (done)

- **On demand only.** fsd hashes a picture when a client asks, never while
  indexing: no background CPU on a NAS, and nothing added to the memory store or
  its entries. Its memory grows by the pictures being decoded at the time, no
  more.
- **Kept on disk, not in memory.** Ferry keeps every hash in its SQLite cache,
  keyed by server, path, size and modified time, so a second search asks fsd
  only for pictures that are new or changed. fsd keeps the hashes it made too,
  for a second client or one whose cache was cleared:
  `data_dir/picture_hashes.sqlite` (`api/files/hash_store.rs`), one row per path
  with its inode, size, modified time (nanoseconds) and `HOW`, used only while
  size, time and `HOW` match. SQLite's page cache is held at 2 MB, and a row is
  read when its picture is asked for, so fsd's memory doesn't grow with the
  rows. It's a cache: a file SQLite can't read, or of an older layout, is
  started again, and without it pictures are hashed as before;
  `[api] keep_picture_hashes = false` turns it off.
  - A picture modified within 2 s before it was looked at isn't kept, in fsd or
    in Ferry's cache: it may change again within its modified time's resolution
    (two seconds on FAT) with the same size, unseen (git's "racy" files).
  - A task started with the gRPC server follows the index's `Notice::Applied`
    folders, gathers them for 30 s, then looks at the rows of their own files: a
    file gone whose inode turns up in one of those folders with the same size
    and time was renamed, and its row takes the new path; other rows of files
    gone or changed are removed.
  - A picture asked for under a path with no row is looked up by its inode, size
    and time too, so a rename fsd didn't see keeps its hash. Windows gives no
    inode here: there a renamed picture is hashed again.
  - Every row is looked at, a block of 500 at a time, when a call comes a week
    or more after the last time, for what the follower missed (folders fsd
    doesn't watch, changes while it was stopped, notices it fell behind on).
- **The call.** gRPC
  `PictureHashes(PictureHashesRequest{paths}) returns (stream PictureHash)`: one
  request of at most 1024 paths, answered as each is hashed, in any order. A
  stream both ways was planned; a list per request does the same with a simpler
  server, as Ferry knows every path before it asks. Each answer has the path,
  its size and modified time (for Ferry's cache key), the upright width and
  height, the pHash, the four detail words and the hash's version (`phash-3`); a
  picture fsd can't read or decode comes back with a reason instead, and the
  rest go on. At most `DECODING` pictures are decoded at once, as for
  thumbnails; a client that drops the stream stops the work. Rights are
  `ReadFile`'s, `api.downloads` included. fsd's side is `api/files/hashing.rs`
  (the decode, in `spawn_blocking`) and `picture_hashes_call` in
  `grpc_files.rs`.
- **Ferry's side.** `Transport::picture_hashes` (only `FsdGrpc` answers; an
  older fsd's UNIMPLEMENTED is remembered). `similar::hashed_there` asks each
  server for its pictures the cache lacks, 256 at a time, and keeps an answer
  only if its version is this build's `HOW` and its size and modified time are
  the listed ones. The rest (refused, changed, HEIF, or without the vector the
  AI model asked for) are read as before: the cached thumbnail, fsd's thumbnail,
  then the file.
- **IPC stays as it is.** Ferry reads the computer's own files as fast as fsd
  would, so a local fsd adds nothing; no `PROTOCOL_VERSION` bump is needed.
- **The same hash on both sides.** A hash fsd makes must match one Ferry makes,
  or the cache and the groups mix two kinds. What both need goes in fs-protocol,
  behind a `pictures` feature (taking `image` and `jpeg-decoder`):
  - `phash` and `detail` from `ferry_logic::similar` (pure; the BK-tree and
    grouping stay in ferry-logic);
  - `gray` (the 32×32 resize) and the decode step, a JPEG scaled down in the
    decoder (`jpeg_small`) as ferry-core does now;
  - the RAW preview reader (`ferry_logic::raw`, pure), so fsd hashes RAWs from
    their JPEG as Ferry does. ferry-core re-exports it as `ferry_core::raw`.

  As built: `fs_protocol::pictures` (`hash`, `decode`, `exif`, `raw`), with the
  EXIF reader moved there from `thumbs.rs` too. ferry-logic keeps the distances,
  the BK-tree and the grouping.

  ferry-core then depends on fs-protocol always (the `fsd` feature adds its IPC
  client), and HOW moves with the code, so a change on one side shows as a new
  version and nothing is mixed.

- **The AI's vectors on the server.** With the AI model, Ferry asks for its
  vectors too (`PictureHashesRequest.model`: `small` or `base`; an unknown name
  is `INVALID_ARGUMENT`). fsd built with its `ai` feature (off by default:
  candle is a long build; `cuda` for an NVIDIA GPU) loads the model from
  `data_dir/models/dinov2-{small,base}.safetensors`, checked against the same
  SHA-256 as Ferry's download. fsd downloads nothing: whoever runs it puts the
  file there, which is what turns this on.
  - The model and the picture's input are `fs_protocol::pictures::{ai, dino}`,
    moved from ferry-core, so a vector made there is one Ferry would make.
    `Model` (names, sizes, `how`) is always in `pictures`; the model itself
    behind fs-protocol's `ai`.
  - The picture decoded for the hash is the model's input (`hashing::decoded`).
    Inputs are gathered into batches of up to 16 (what arrived while the last
    batch ran) and embedded in `spawn_blocking`, one batch at a time for the
    whole fsd. A loaded model is shared by calls and let go after 10 minutes
    unused (`embedding.rs`).
  - Answers carry `vector` (half floats, little-endian, as Ferry's cache keeps
    them) and `vector_how` (`dinov2-small-1`), or `vector_error`: no model file
    (saying where to put it), a model that failed, an fsd built without `ai`.
    The hash comes back either way.
  - Vectors are kept beside the hashes (table `vectors`, by path and `how`),
    only while their file's hash row stands: a new version drops them, a rename
    carries them along.
  - Ferry takes an answer only with a vector of the model it asked for, of the
    right length; else it reads the picture and embeds it itself.
- **Not done by fsd:** HEIF (no ffmpeg there). Those are still read as today;
  "Same photo" reads the two pictures it confirms.
- **Tests:** `pictures_are_hashed_as_ferry_hashes_them` (fs-daemon): fsd's hash
  equals `fs_protocol::pictures`', a non-picture and a missing file are answered
  with reasons, more than 1024 paths are refused.
  `a_servers_pictures_are_hashed_where_they_are` (ferry-core, a fake server):
  copies found from the server's hashes without reading, a changed or refused
  picture read instead, and a second search asks only for what the cache lacks.
  The same test with the AI model: a vector taken, one missing or of another
  model read instead. `a_vector_lives_as_long_as_its_pictures_hash` (fs-daemon's
  store); `a_missing_model_says_where_to_put_it` and
  `the_ai_model_is_loaded_once_and_embeds` (ignored, with `FERRY_AI_MODEL`).
  `hashes_pictures_on_a_live_fsd` (ignored, with `FERRY_FSD_GRPC`): Ferry's gRPC
  client against a scratch fsd gets the same hash, the listed size and modified
  time, reasons for the rest, and stops when told.

---

## Order of work

1. _Done._ **ferry-logic `similar.rs`:** pHash, BK-tree, groups, with tests.
2. _Done._ **ferry-core `similar.rs`:** listing (fsd index or walk), decoding,
   the thumbnail-cache shortcut, the SQLite cache, `find_similar` with progress
   and stop. Tests on generated pictures in a scratch folder.
3. _Done._ **ferry-ui `dupes.rs`:** mode switch, slider, thumbnail rows, the
   resolution-first keeper, status line, tests.
4. _Done (above), but on a folder of projects, not of photos; a photo library is
   still to try._ **Measure** on a real photo folder; tune T and the decode
   path. **Ship stage 1.**
5. _Done._ **ferry-core `ai` feature:** candle, the model download and check,
   preprocessing, embedding, f16 cache, blocked neighbours.
6. _Done (As built, stage 2)._ **Combine** with stage 1: the reason shown per
   group, the mirror and rotation options, Settings > Media.
7. _Times measured (As built, stage 2); the tuning on a photo library isn't done
   on this computer._ The thresholds stay as measured on the generated pairs and
   the project folder: `DEFAULT_CLOSENESS` 4, `Likeness::alike` 0.94, `SAME`
   0.98. **Ship stage 2.**
8. _Done (As built, stage 3)._ Stage 3.
9. _Done._ fsd, step A: gRPC thumbnails, used for a server's thumbnails and
   hashes.
10. _Done._ fsd, step B: fsd computes the hashes on demand, keeping none in
    memory.

Checks for each step: `cargo fmt` in the root and in ferry-ui; clippy clean for
ferry-core with and without `ai`; ferry-ui with default and
`--no-default-features`; ferry-logic for `wasm32-unknown-unknown`; the tests
above.

## Risks and open questions

- **Decode cost dominates** on big JPEGs and on phones. Reduced-size JPEG
  decoding and the thumbnail-cache shortcut are what keep it fast. Measure
  before adding anything cleverer.
- **Build time and size of candle** (measured; M-series Mac, release build of
  ferry-core):
  - `ai` adds 83 crates. A clean release build took 118 s without it, and 156 s
    more with it, the `similar_pair` example included.
  - candle and its crates take 106 s of CPU time: candle-core 43 s, tokenizers
    23 s, candle-nn 7 s, objc2-metal 6 s. Cargo runs them in parallel with other
    crates.
  - The program is about 1 MiB bigger (by a linker map of the example, 5.7 MiB
    in all): candle-core 0.85 MiB, plus gemm and the Metal kernels. The Metal
    shaders' source text is part of what's left over.
  - candle-core 0.11 always depends on `tokenizers` (for its GGUF models), and
    no feature turns that off. Nothing of it is linked; it only costs the 23 s.
    Dropping it would mean patching candle, which isn't worth it.
- **False matches** in burst shots and screenshots of the same app. The finer
  hash keeps screens and pages apart at the default; the looser choices let them
  in on purpose. Nothing is deleted without being ticked and confirmed.
- **RAW files** (done): they are seen through their biggest embedded JPEG
  preview (`fs_protocol::pictures::raw`, shared with fsd). For the TIFF kinds
  (DNG, CR2, NEF, ARW, ORF, RW2, PEF, SRW and others) it walks the directories.
  For Fuji's RAF it reads the header. Only the directories and the preview are
  read: a block at a time, from a phone or a server too.
  - The hashes, the AI and "Same photo" all use that preview. Thumbnails use it
    as well, whatever the RAW's size.
  - Canon's CR3 is ISO media boxes: its JPEG is the track whose first sample is
    one (the first track, full size), and the orientation is in `CMT1`, the TIFF
    in Canon's `uuid` box. Its smaller PRVW preview isn't used.
  - Not read: RAWs whose only JPEG is a small thumbnail (under 4 KB).
  - The preview pane shows a RAW as its preview, turned upright, at full size
    too (`thumbs::fitted`, `thumbs::original`). It names the size the RAW
    records. Turning and cropping aren't offered, because they would write a
    JPEG over the RAW.
- **Videos:** not part of this. A later "similar videos" could hash a few frames
  with libav.
