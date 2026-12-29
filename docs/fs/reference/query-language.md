# Query language

fsd reads voidtools Everything's search syntax, plus `fuzzy:` and the archive
scopes.

## 1. Everything Syntax - Complete Reference

### 1.1 Boolean Operators

| Syntax        | Meaning        | Example           |
| ------------- | -------------- | ----------------- |
| `A B` (space) | AND            | `main rs`         |
| `A\|B`        | OR             | `*.jpg\|*.png`    |
| `!A`          | NOT            | `!node_modules`   |
| `<A B>`       | Grouping       | `<c:\|d:\> *.mp3` |
| `"A B"`       | Literal phrase | `"program files"` |

Operator precedence (highest to lowest):

1. `<>` grouping
2. `!` NOT
3. space AND
4. `|` OR

Examples:

- `!A !B` = `(NOT A) AND (NOT B)`
- `A|B C` = `A OR (B AND C)`

`content:`, `fuzzy:` and `dupe:` choose how the whole query runs, so they cannot
appear inside `|` or after `!`; such queries are rejected with a query error
rather than evaluated with the wrong meaning.

### 1.2 Wildcards

| Wildcard | Meaning                 |
| -------- | ----------------------- |
| `*`      | Zero or more characters |
| `?`      | Exactly one character   |
| `*.`     | Files with no extension |

Double quotes only keep spaces and operators inside one term: `"my notes"`
matches names containing `my notes`. Add `wfn:` to match the whole filename.
Quotes inside a word do the same and are dropped, as in Everything:
`path:"my notes"` and `content:"two words"` are one term each.

A term containing `/` or `\` searches full paths, as if `path:` were given
(`nopath:` turns this off), and finds them wherever the text appears. With an
explicit `path:`, a term that starts at a root (`/`, `\`, `C:`) is read from the
start of the path: `path:/zzqx` is what sits in `/zzqx`, while `path:zzqx` and
`path:*/zzqx*` find it anywhere.

The clients (`fs`, its TUI and Ferry) fill in path shorthand before sending a
search, from the user's own environment rather than that of the account fsd runs
as (`fs_protocol::query_paths`): `~` at the start of a path is the home folder,
and environment variables are written as the system writes them, `%NAME%` on
Windows and `$NAME` or `${NAME}` elsewhere. Only paths are touched: the value of
`parent:` (`dir:`), `under:` (`ancestor:`) and `archiveof:`, and a term
containing `/` or `\`, so `parent:~/Documents`, `~/src/*.rs` and
`%APPDATA%\Code` work, while `~notes`, `$HOME` alone, `regex:` patterns and
`content:` text stay as typed. Variables that aren't set stay as typed too. A
home folder with a space in it is quoted for fsd. fsd itself expands nothing, so
other IPC, REST or gRPC clients send whole paths.

Wildcards match the **whole filename** by default (controlled by `wfn:`
modifier). With `path:` they match the whole path, so `path: */src/*.rs` finds
`.rs` files anywhere under a `src` directory (`*` also matches `/`).

### 1.3 Modifiers

Keywords, modifiers and functions alike, ignore case and hyphens, as
Everything's do: `no-path:` is `nopath:`, `parent-count:` is `parentcount:`. A
word whose keyword is none of them is searched as typed (`a-b:c`).

A modifier applies to the term after it (`case: Foo`) or to a value attached to
it (`case:Foo`, `archive:*.rs`). `dir:` and `regex:` with an attached value are
functions instead (`dir:` is then `parent:`), and a single letter with a value
(`i:\data`) is a drive.

| Modifier       | Aliases                    | Effect                                                                                                                       |
| -------------- | -------------------------- | ---------------------------------------------------------------------------------------------------------------------------- |
| `case:`        | `cs:`                      | Case-sensitive matching                                                                                                      |
| `nocase:`      | `i:`                       | Case-insensitive (default), for any letter with upper and lower case (`CAFÉ` finds `café`)                                   |
| `path:`        |                            | Match against full path + filename. `path:src` (or `path: src`): the path contains `src`; `path:/src`: it starts with `/src` |
| `nopath:`      |                            | Match filename only (default)                                                                                                |
| `file:`        | `files:`                   | Files only                                                                                                                   |
| `folder:`      | `folders:`, `dir:`         | Folders only                                                                                                                 |
| `regex:`       |                            | Treat term as regex (`regex: a.b` or `regex:a.b`); matches the filename, or the full path with `path:`                       |
| `noregex:`     |                            | Disable regex                                                                                                                |
| `wildcards:`   |                            | Enable wildcard matching                                                                                                     |
| `nowildcards:` |                            | Disable wildcard matching                                                                                                    |
| `wfn:`         | `wholefilename:`           | Match whole filename                                                                                                         |
| `nowfn:`       | `nowholefilename:`         | Match anywhere in filename                                                                                                   |
| `wholeword:`   | `ww:`, `w:`, `wholewords:` | Match whole words only                                                                                                       |
| `nowholeword:` | `noww:`, `nowholewords:`   | Match anywhere (default)                                                                                                     |
| `ascii:`       | `utf8:`, `noascii:`        | Accepted for compatibility; no effect                                                                                        |
| `diacritics:`  | `nodiacritics:`            | Accepted for compatibility; accents always match exactly                                                                     |
| `archive:`     |                            | Inner archive entries only (`archive_path IS NOT NULL`); `archive:*.rs` is `archive: *.rs`                                   |
| `noarchive:`   |                            | Real filesystem files only (`archive_path IS NULL`)                                                                          |

### 1.4 Functions

#### Date/Time Functions

| Function    | Aliases         | Description                                                                |
| ----------- | --------------- | -------------------------------------------------------------------------- |
| `dm:<date>` | `datemodified:` | Date modified                                                              |
| `dc:<date>` | `datecreated:`  | Date created                                                               |
| `da:<date>` | `dateaccessed:` | Date accessed; approximated with date modified (no access time is indexed) |
| `rc:<date>` | `recentchange:` | Not supported (query error)                                                |
| `dr:<date>` | `daterun:`      | Not supported (query error)                                                |

#### Size Functions

| Function      | Description |
| ------------- | ----------- |
| `size:<size>` | File size   |

#### Name/Path Functions

| Function           | Aliases                     | Description                                                                                                                                                            |
| ------------------ | --------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ext:<list>`       |                             | Extension, semicolon-delimited: `ext:jpg;png;gif`                                                                                                                      |
| `parent:<path>`    | `dir:`                      | Files in exactly this folder, not its subfolders. Ignores ASCII case, so `parent:c:\windows` finds `C:\Windows\notepad.exe`                                            |
| `under:<path>`     | `ancestor:`                 | Everything inside this folder and its subfolders, not the folder itself: a path prefix ending in a separator, ignoring ASCII case. Everything 1.5 calls it `ancestor:` |
| `child:<name>`     |                             | Folders containing a child with this name                                                                                                                              |
| `startwith:<text>` | `startswith:`               | Filename starts with text (ignores case unless `case:`)                                                                                                                |
| `endwith:<text>`   | `endswith:`                 | Filename ends with text (ignores case unless `case:`)                                                                                                                  |
| `len:<n>`          | `length:`                   | Filename length in characters; `len:5..10` for a range                                                                                                                 |
| `depth:<n>`        | `parents:`, `parent-count:` | Folder depth from root; `depth:1..2` for a range                                                                                                                       |
| `root:`            |                             | Top-level entries (one level below the filesystem root)                                                                                                                |

#### Attribute Functions

| Function         | Description                                     |
| ---------------- | ----------------------------------------------- |
| `attrib:<attrs>` | File attributes (see attribute constants below) |
| `type:<list>`    | Same as `ext:`                                  |

#### Content Functions

| Function             | Description                                                                           |
| -------------------- | ------------------------------------------------------------------------------------- |
| `content:<text>`     | Full-text search via Tantivy, in its query syntax: `content:"+a +b"` needs both words |
| `utf8content:<text>` | Same as `content:`                                                                    |
| `ansicontent:<text>` | Same as `content:`                                                                    |

#### Folder Stat Functions

| Function               | Description                 |
| ---------------------- | --------------------------- |
| `childcount:<n>`       | Not supported (query error) |
| `childfilecount:<n>`   | Not supported (query error) |
| `childfoldercount:<n>` | Not supported (query error) |
| `empty:`               | Not supported (query error) |

#### Duplicate Functions

| Function        | Description                                                                                                              |
| --------------- | ------------------------------------------------------------------------------------------------------------------------ |
| `dupe:`         | Same filename as another file (`namedupe:`); `dupe:size`, `dupe:dm` (or `dupe:date`) and `dupe:dc` pick another property |
| `namepartdupe:` | Not supported (query error)                                                                                              |
| `sizedupe:`     | Same size                                                                                                                |
| `dmdupe:`       | Same date modified                                                                                                       |
| `dcdupe:`       | Same date created                                                                                                        |
| `dadupe:`       | Not supported (query error)                                                                                              |
| `attribdupe:`   | Not supported (query error)                                                                                              |

Only `dupe:` takes a value, the property to compare; any other value is an
error. The other dupe functions take none. Narrow them with separate terms, as
in `sizedupe: *.mp4`. Each `...dupe:` may also be written without the `e`
(`namedup:`, `sizedup:`, `dmdup:`, `dcdup:`).

#### Result Control

| Function                    | Description                                                                                                                 |
| --------------------------- | --------------------------------------------------------------------------------------------------------------------------- |
| `count:<n>`                 | Limit results to N                                                                                                          |
| `sort:<field>[-asc\|-desc]` | Order results by `name`, `size`, `dm` or `dc`. Without a direction, names run A-Z, sizes and dates largest and newest first |

`sort:` also takes `date`, `datemodified` or `date-modified` for `dm`,
`datecreated` or `date-created` for `dc`, and `-ascending` or `-descending` as
the direction (`sort:date-created-ascending`).

#### Archive Functions (fs extension)

| Function           | Description                                                                                                                 |
| ------------------ | --------------------------------------------------------------------------------------------------------------------------- |
| `archiveof:<path>` | All indexed inner files of a specific outer archive. `*` and `?` match the whole archive path, ignoring case unless `case:` |

#### fs Extensions (not in voidtools Everything)

| Function       | Description                                   |
| -------------- | --------------------------------------------- |
| `fuzzy:<term>` | Fuzzy filename match using nucleo SIMD scorer |

### 1.5 Type Macros

| Macro     | Aliases                                      | Expands to                                                                                                                                                                                                                                                                                                                     |
| --------- | -------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `audio:`  |                                              | `ext:aac;ac3;aif;aifc;aiff;au;cda;dts;fla;flac;it;m1a;m2a;m3u;m4a;mid;midi;mka;mod;mp2;mp3;mpa;ogg;opus;ra;rmi;s3m;snd;umx;voc;wav;wma;xm`                                                                                                                                                                                     |
| `zip:`    | `archives:`                                  | `ext:7z;ace;arj;bz2;cab;gz;gzip;jar;r00;r01;r02;r03;r04;r05;r06;r07;r08;r09;rar;tar;taz;tgz;xz;z;zip`                                                                                                                                                                                                                          |
| `doc:`    | `document:`, `documents:`                    | `ext:c;chm;cpp;csv;cxx;doc;docm;docx;dot;dotm;dotx;h;hpp;htm;html;hxx;ini;java;lua;mht;mhtml;nfo;odp;ods;odt;pdf;potm;potx;ppam;pps;ppsm;ppsx;ppt;pptm;pptx;ps;py;rb;rc;rs;rtf;sldm;sldx;sql;svg;tex;toml;txt;vb;xlam;xls;xlsb;xlsm;xlsx;xltm;xltx;xml;yaml;yml`                                                               |
| `exe:`    | `executable:`, `executables:`                | `ext:bat;cmd;exe;msi;ps1;sh`                                                                                                                                                                                                                                                                                                   |
| `pic:`    | `picture:`, `pictures:`, `image:`, `images:` | `ext:ani;arw;avif;bmp;cr2;cr3;dng;gif;heic;heif;ico;jfif;jpeg;jpg;jxl;nef;orf;pcx;png;psd;raf;raw;rw2;svg;tga;tif;tiff;webp`                                                                                                                                                                                                   |
| `video:`  |                                              | `ext:3g2;3gp;3gp2;3gpp;amr;amv;asf;avi;bdmv;bik;d2v;divx;drc;dsa;dsm;dss;dsv;evo;f4v;flc;fli;flic;flv;hdmov;ifo;ivf;m1v;m2p;m2t;m2ts;m2v;m4b;m4p;m4v;mkv;mov;mp2v;mp4;mp4v;mpe;mpeg;mpg;mpls;mpv2;mpv4;mqv;ogm;ogv;pss;pva;qt;ram;ratdvd;rm;rmm;rmvb;roq;rp;rpm;rsf;rts;smk;srt;swf;tp;tpr;ts;vob;vp6;webm;wm;wmp;wmv;wmx;wvx` |
| `source:` | `src:`                                       | `ext:ahk;asm;c;cc;cpp;cs;css;go;h;hpp;hs;html;java;js;json;lua;m;pas;php;pl;py;rb;rs;sql;swift;toml;ts;vb;xml;yaml;yml`                                                                                                                                                                                                        |
| `font:`   | `fonts:`                                     | `ext:fon;otf;ttc;ttf;woff;woff2`                                                                                                                                                                                                                                                                                               |

The first six are Everything's built-in filters, except that `pic:` also has
what phones and cameras save now (HEIC, AVIF, JPEG XL, camera raw) and SVG,
which Everything's list predates. `svg` is in `doc:` as well, as in Everything.
`source:` and `font:` are fs additions. `archive:` is not an alias of `zip:`: it
is the modifier for files inside archives (§1.3).

### 1.6 Function Value Syntax

#### Comparison Operators

| Syntax                | Meaning               |
| --------------------- | --------------------- |
| `function:value`      | Equal to value        |
| `function:<value`     | Less than             |
| `function:<=value`    | Less than or equal    |
| `function:>value`     | Greater than          |
| `function:>=value`    | Greater than or equal |
| `function:start..end` | Range (inclusive)     |
| `function:start-end`  | Range (inclusive)     |

#### Size Values

| Suffix   | Meaning   |
| -------- | --------- |
| _(none)_ | Bytes     |
| `kb`     | Kilobytes |
| `mb`     | Megabytes |
| `gb`     | Gigabytes |
| `tb`     | Terabytes |

`k`, `m`, `g` and `t` work too. Ranges are `1mb..2mb` or `1mb-2mb`.

Size constants:

- `empty` = 0 bytes
- `tiny` = 0 < size ≤ 100 KB
- `small` = 100 KB < size ≤ 1 MB
- `medium` = 1 MB < size ≤ 100 MB
- `large` = 100 MB < size ≤ 1 GB
- `huge` = 1 GB < size ≤ 10 GB
- `gigantic` = size > 10 GB

#### Date Values

Absolute: `YYYY`, `YYYY-MM`, `YYYY-MM-DD`, `YYYY-MM-DDThh:mm`,
`YYYY-MM-DDThh:mm:ss`, `YYYYMMDD`, in local time. Each value is a period (a year,
month, day, minute or second), and comparisons and ranges use the whole period:

- `dm:2024-01-01` is that whole day; `dm:<=2024-01-01` includes all of it,
  `dm:>2024-01-01` starts on Jan 2.
- `dm:2024-01-01T10:00` is that whole minute.
- `dm:2024-01-01..2024-12-31`, `dm:2024-01-01-2024-12-31` and `dm:2024` are all
  of 2024.
- Comparisons and ranges also take constants: `dm:>=lastweek`,
  `dm:yesterday..today`.

Relative constants: `today`, `yesterday`, `thisweek`, `lastweek`, `thismonth`,
`lastmonth`, `thisyear`, `lastyear`, `last7days`, `last30days`, month names
(`january`–`december`, `jan`–`dec`), day names (`monday`–`sunday`, `mon`–`sun`),
`last<N>hours`, `last<N>minutes`, `last<N>days`, `last<N>weeks`,
`last<N>months`.

A month or day name is the most recent one, counting the current month or today:
in January 2026, `dm:december` is December 2025 and `dm:january` is January 2026.

> **Important:** Date constants are resolved at **query-execution time**, not
> parse time. `dm:today` always means the current calendar day when the query
> runs.

#### Attribute Constants

| Letter | Attribute                          |
| ------ | ---------------------------------- |
| `A`    | Archive                            |
| `C`    | Compressed                         |
| `D`    | Directory                          |
| `E`    | Encrypted                          |
| `H`    | Hidden                             |
| `I`    | Not supported (query error)        |
| `L`    | Reparse point / symlink (also `J`) |
| `N`    | Normal                             |
| `O`    | Offline                            |
| `P`    | Sparse                             |
| `R`    | Read only                          |
| `S`    | System                             |
| `T`    | Temporary                          |

### 1.7 Character Escape Macros

| Macro    | Character                      |
| -------- | ------------------------------ |
| `quot:`  | `"`, `apos:`, `'`, `amp:`, `&` |
| `lt:`    | `<`, `gt:`, `>`                |
| `#<n>:`  | Unicode codepoint (decimal)    |
| `#x<n>:` | Unicode codepoint (hex)        |

---

## 2. How a query runs

Code: `crates/fs-daemon/src/query/` (the tests beside each file show what each
query becomes).

1. User macros from `[macros]` in the config are replaced where a token starts,
   outside quotes, in one pass (no recursion):

   ```toml
   [macros]
   work = "path:/home/user/projects"
   pics = "pic: dm:thismonth"
   ```

2. The text is split into tokens (`parser/lexer.rs`). `!` negates only at the
   start of a word, so `a.zip!/b` stays one term. Character escapes (`quot:` →
   `"`) expand only at a word boundary and give literal text.
3. A recursive-descent parser (`parser/grammar.rs`) builds the tree:

   ```
   expr     := or_expr
   or_expr  := and_expr ("|" and_expr)*
   and_expr := not_expr (not_expr)*      ← a space is AND
   not_expr := "!" atom | atom
   atom     := "<" expr ">" | quoted_phrase | term
   term     := modifier* (function | word_pattern)
   ```

   A `word:` is a modifier, a function, a type macro (`audio:`), a Windows path
   (`c:\`), or otherwise plain text with its colon.

4. The evaluator (`evaluator/plan.rs`, `execute.rs`) plans the tree against the
   store, and runs what the store can't express as post-filters:

   | The query has     | It runs as                                                                                                                                            |
   | ----------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------- |
   | nothing special   | a store search                                                                                                                                        |
   | `content:`        | Tantivy finds the paths, then the store filters them                                                                                                  |
   | `fuzzy:<term>`    | the other conditions pick candidates; nucleo scores them in parallel against the term, keeping those above `search.fuzzy_threshold` (0.7), best first |
   | `dupe:<property>` | values held by more than one file, then the files with them (`dupes.rs`)                                                                              |

5. `count:`, then `limit` and `offset`, cut the results.

## 3. Compatibility Notes

### Intentional deviations from Everything

| Feature                   | Everything            | fs                  | Reason                   |
| ------------------------- | --------------------- | ------------------- | ------------------------ |
| `content:`                | Unindexed, slow       | Indexed via Tantivy | Core feature             |
| `size:tiny`…`gigantic`    | 10 KB up to 128 MB    | 100 KB up to 10 GB  | Today's file sizes       |
| ID3/FLAC tag functions    | Supported             | Not supported       | Out of scope             |
| Image dimension functions | Supported             | Not supported       | Out of scope             |
| `frn:` / `fsi:`           | NTFS-specific         | Not supported       | Not cross-platform       |
| `shell:`                  | Windows shell folders | Not supported       | Windows-only             |
| `runcount:` / `dr:`       | Run history           | Not supported       | fsd keeps no run history |

### Additions beyond Everything

| Feature                   | Description                                          |
| ------------------------- | ---------------------------------------------------- |
| `fuzzy:`                  | Nucleo SIMD fuzzy match - first-class query function |
| `archive:` / `noarchive:` | Scope queries to inner ZIP entries or real files     |
| `archiveof:`              | Find all inner files of a specific ZIP               |
| `content:` indexing       | Tantivy-backed                                       |
| gRPC / REST / IPC APIs    | Everything only has HTTP + SDK                       |
