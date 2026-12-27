# Rule events

Each `--@on` line a script has is a rule
([Scripting](scripting.md#rules-scripts-that-run-by-themselves)). This page
tells, for each kind: what starts it, what its run gets in `ferry.event`, how
often it's looked at, and who runs it: the app, or Ferry Service (fsd) when it
runs the rules.

All rules share what [What keeps rules safe](scripting.md#what-keeps-rules-safe)
says: one runs at a time, at most 30 times an hour, for at most 10 minutes, and
never asks.

## How the rules see things

There are three ways a rule's event comes:

- **Told.** fsd tells which folders changed, and the app tells of devices,
  copies and the preview. These come at once.
- **Looked at.** The computer's state (disks, power, network, idle time, a
  folder's size, free space) is looked at now and then, only for the kinds an
  active rule uses: a computer with no `network` rule never asks what network
  it's on.
- **On a change, not while it lasts.** A state rule runs when the state starts:
  `low-space` runs as the disk gets low, not at each look while it stays low. It
  runs again only once the state has ended and started again.

Folder rules' folders are also listed again every minute, whatever fsd says, as
fsd may not be running or may not see a change (a network share).

The clipboard is looked at every second, only while a `clipboard` rule is on.

The runner checks for its other looks every 15 seconds, so a time given (`idle 10m`)
is met within about 15 seconds.

## Writing times and amounts

The same words work in every kind:

- **How long** (`every`, `idle`, `stale`, `search ... every`): a number and `s`,
  `m`, `h`, `d` or `w`, or the unit's name: `90s`, `10m`, `2h`, `30d`, `2w`,
  `10min`, `2hours`, `1.5h`, and several together, `1h30m`. A unit alone is one
  of it (`every hour`). `every` takes whole minutes, and a plain number there is
  minutes (`every 45`).
- **How much** (`grown`, `low-space`): `500MB`, `20GB`, `1.5TB`, `4GiB`, `10%`.
- **A time of day** (`daily`, `weekly`...): `09:30`, `21:30`, `9am`, `9:30pm`,
  `12am` (midnight), `12pm`, `noon`, `midnight`. `daily` also takes an hour
  alone: `daily 9`.

A number and its unit may be written apart: `idle 10 min`,
`grown ~/Downloads 20 GB`, `stale ~/Downloads 30 days *.dmg`, `daily 9 am`.

Left out, `idle` waits 10 minutes, `stale` 30 days, `low-space` 10% of your home
folder's disk, and `daily` runs at midnight.

## Who runs which

While Ferry Service runs the rules, the app runs only the kinds only it can see.
Everything else runs in whichever of the two holds the rules (the other leaves
them, so nothing runs twice).

| Kind                                                    | Runs in                                            |
| ------------------------------------------------------- | -------------------------------------------------- |
| `device`, `copied`, `transfer-failed`, `opened`, `quit` | the app only                                       |
| `clipboard`                                             | the app only                                       |
| `deleting`, `conflict`                                  | the app, while the delete or copy waits            |
| `indexed`                                               | whichever runs the rules, when it's built with fsd |
| every other kind                                        | whichever runs the rules                           |

The computer's rules (fsd run for the whole computer) run as its account:
`idle`, for one, can't be known there on Windows, as a service has no person
using it (see [Conditions](#conditions)).

## Schedules

| Line                                | Runs                                                                      |
| ----------------------------------- | ------------------------------------------------------------------------- |
| `daily [TIME]`                      | every day at `TIME`, midnight when left out                               |
| `hourly [:MM]`                      | every hour, at `MM` minutes past (`:15`), on the hour when left out       |
| `weekdays [TIME]`                   | Monday to Friday                                                          |
| `weekends [TIME]`                   | Saturday and Sunday                                                       |
| `weekly [DAYS] [TIME]`              | on `DAYS` (`mon`, `mon,thu`, `mon-fri`), Sunday when left out             |
| `monthly [DAY] [TIME]`              | on that day of the month (`15`, `15th`), the 1st when left out            |
| `yearly`                            | on 1 January at midnight                                                  |
| `cron "MIN HOUR DAY MONTH WEEKDAY"` | at the minutes a crontab schedule names; `@hourly`, `@daily`... alone too |
| `every TIME`                        | every `TIME` after the last run                                           |

All but `daily` and `every` are cron schedules, so their runs have `kind`
`cron`, and one missed while nothing ran rules runs once later, if it was in the
last day. A time left out is midnight.

## Files

A file rule takes one name template or several: `*` stands for any run of
characters, `?` for one, and case doesn't matter. Give several as words
(`*.zip *.rar`), or in one word split by `;` (`"*.zip;*.rar"`, as Everything
writes them); a file fitting any of them counts. Quote one with spaces:
`"My *.pdf"`. Left out, every file fits.

```lua
--@on added "~/Downloads" *.zip *.cbz *.rar *.cbr *.7z *.cb7
```

One rule with several templates is one switch in **Settings > Scripts** and one
count of 30 runs an hour; a line for each is a rule for each.

### `added FOLDER [PATTERN...]`, `changed FOLDER [PATTERN...]`

When files fitting a `PATTERN` appear in `FOLDER` or the folders in it, once
they've stayed the same for 2 seconds (so a download is finished). `changed`
also runs when such a file changes. Unfinished downloads (`.crdownload`,
`.part`, `.download`, `.tmp`...) and Office's `~$` files wait until they're
renamed. A file renamed, or moved from one folder in `FOLDER` to another, isn't
new: the `renamed` rule has it. One moved in from outside `FOLDER` is.

| Field    |                   |
| -------- | ----------------- |
| `paths`  | the files         |
| `folder` | the rule's folder |

### `removed FOLDER [PATTERN...]`

When files or folders fitting a `PATTERN` go from `FOLDER` or the folders in it,
whoever took them: another program, the Finder, a sync. A folder that goes takes
the files the rule knew in it, and those fitting the pattern are in `paths` too.

| Field    |                   |
| -------- | ----------------- |
| `paths`  | where they were   |
| `folder` | the rule's folder |

The files are gone: the script can only note them, or put something back from
elsewhere. One moved out of `FOLDER` counts as removed.

### `renamed FOLDER [PATTERN...]`

When a file or folder in `FOLDER` is renamed, or moved to another folder in it.
`PATTERN` is matched against the old name and the new one: either fits.

| Field    |                                  |
| -------- | -------------------------------- |
| `paths`  | the new paths                    |
| `old`    | the old paths, in the same order |
| `folder` | the rule's folder                |

The file system says only that one name went and another came, so they're
paired: a file with the same size and time, a folder with the same time. One
with the same name (moved) is taken first, then one in the same folder
(renamed). A folder paired takes the files in it, which aren't paired again.
What goes and comes in different looks (a minute apart, or with fsd off) isn't
paired: it's `removed` and `added`.

### `grown FOLDER SIZE`

When `FOLDER` and the folders in it come to hold more than `SIZE`: `500MB`,
`20GB`, `1.5TB` (in 1000s, as the Finder counts) or `4GiB` (in 1024s).

| Field    |                   |
| -------- | ----------------- |
| `folder` | the rule's folder |
| `bytes`  | its size          |

Looked at every 5 minutes. With fsd, the size is its count (quick, from the
index), with the folders it leaves out walked; without it, the folder is walked,
up to 200,000 entries. A walk cut short that's still under the size says
nothing, as the rest may be over.

A rule that has run before doesn't run at the app's start for a folder that's
still over: it ran as it grew. A new rule runs at its first look if the folder
is already over.

### `stale FOLDER [AGE] [PATTERN...]`

Once a day, with the files in `FOLDER` and the folders in it, fitting a
`PATTERN`, not changed for `AGE`: `30d`, `2w`, `12h`, `90m` (30 days when left
out). A word after the folder that doesn't start with a number, or that has `*`,
`?` or `;` in it (`2024*.pdf`), is a pattern, not an age.

| Field    |                                     |
| -------- | ----------------------------------- |
| `paths`  | the files, oldest first, up to 2000 |
| `folder` | the rule's folder                   |

Looked at every hour, and run only when the rule last ran more than a day ago,
so a script that leaves its files where they are isn't run again each hour for
them. Names starting with a dot, and the folders that do, are left out; so are
unfinished downloads. A walk stops at 200,000 entries.

## Disks and space

### `disk [mounted|ejected] [NAME]`, `mounted [NAME]`, `ejected [NAME]`

When a disk whose name fits `NAME` (any, when left out) is mounted or ejected: a
USB stick, a memory card, a disk image, a network share. With `mounted` or
`ejected`, only that: `mounted` is `disk mounted` for short. `disk mounted`
alone is any disk mounted.

| Field    |                        |
| -------- | ---------------------- |
| `device` | the disk's name        |
| `folder` | where it's mounted     |
| `change` | `mounted` or `ejected` |

Looked at every 15 seconds. The disks there at the first look are known, not
new. A mounted disk's run has `ferry.dir` on the disk; an ejected one's is your
home folder, as the disk is gone.

### `low-space [FOLDER] [AMOUNT]`

When the disk `FOLDER` is on (your home folder's, when left out) gets less free
than `AMOUNT`: a percent of the disk (`10%`, 1% to 99%) or a size (`20GB`); 10%
when left out. A word alone that starts with a number is the amount; any other
is the folder.

| Field    |                   |
| -------- | ----------------- |
| `folder` | the rule's folder |
| `bytes`  | the space free    |

Looked at every minute. A disk already low at the first look runs the rule then.

## The computer

### `idle [TIME]`

When nobody has used the keyboard or mouse for `TIME` (`10m`, `1h`; 10 minutes
when left out). It runs once as the time is reached, and again only after
someone used the computer.

On a Mac it's the system's input idle time; on Windows, the person's session's
(not a service's); on Linux, `xprintidle` (X11; it isn't installed everywhere,
and Wayland doesn't answer it). Where it can't be known, the rule never runs.

### `wake`

When the computer wakes from sleep. The runner notices that the clock moved over
a minute past a wait: a computer whose clock is set forward by more than that
runs it too.

### `power [battery|plugged]`, `battery`, `plugged`

When the computer is plugged in or goes on battery: only on battery with
`battery`, only plugged in with `plugged`, either when left out. `battery` and
`plugged` alone are short for those.

| Field    |                        |
| -------- | ---------------------- |
| `change` | `battery` or `plugged` |

Looked at every 15 seconds. A computer with no battery never runs it.

### `network [joined|left] [NAME]`

When the computer joins or leaves a network whose name fits `NAME` (any, when
left out). Leaving one and joining another runs `left`, then `joined`. With
`joined` or `left`, only that: `network joined "router 4:5f:a6:*"`.

| Field    |                    |
| -------- | ------------------ |
| `name`   | the network's name |
| `change` | `joined` or `left` |

Looked at every 30 seconds. A network is named:

- `Wi-Fi NAME`, when the system gives the Wi-Fi network's name. Recent macOS
  often hides it from programs, so on a Mac it's usually the next.
- `router 4:5f:a6:c1:d7:85`: the hardware address of the network's router, which
  stays the same when the computer's own address changes. A wired network is
  named this way too.
- `router 192.168.1.1`, when the router's address can't be found.

So `--@on network "router 4:5f:a6:*"` is home's network. Trying the rule (the
**eye button**) gives the script the network the computer is on now in
`ferry.event.name`: print it to see what to write.

### `indexed`

When Ferry Service finishes a crawl (a disk added, a rebuild, the index made the
first time). Looked at every minute, through fsd's statistics. The first look
only notes the last crawl, so a rule runs for the crawls that end after the
rules started looking.

## The app

### `device [NAME]`, `copied [FOLDER]`, `deleting [FOLDER]`, `conflict`

See [Scripting](scripting.md#rules-scripts-that-run-by-themselves).

### `transfer-failed`

When a copy or move fails, or ends having skipped files. One you stop doesn't
count.

| Field    |                                                                   |
| -------- | ----------------------------------------------------------------- |
| `paths`  | the files and folders copied or moved                             |
| `folder` | where they were going                                             |
| `device` | the device they're on                                             |
| `error`  | what the app said: the error, or which files were skipped and why |

`ferry.items` are the files, on their device, so the script can try another way,
or note them.

### `opened [PATTERN...]`

When the preview shows one file fitting a `PATTERN` for 1.5 seconds: passing
files with the arrow keys doesn't run it for each. Only the last file shown
counts, and a folder never does.

| Field    |            |
| -------- | ---------- |
| `paths`  | the file   |
| `folder` | its folder |
| `device` | its device |

### `clipboard [files|text] [PATTERN...]`, `clipboard picture`

When something is copied, in any program, Ferry included.

| Line                        | Runs when                                             |
| --------------------------- | ----------------------------------------------------- |
| `clipboard`                 | anything is copied                                    |
| `clipboard files [PATTERN]` | files are copied, at least one with a name that fits  |
| `clipboard text [PATTERN]`  | text is copied, and the whole of it fits              |
| `clipboard picture`         | a picture is copied                                   |

A text's pattern is tried without the spaces and empty lines around the text:
`clipboard text https://*` is a copied link, `*invoice*` any text with that word.
A text over 2,000 characters fits only `*`.

| Field             |                                                                       |
| ----------------- | --------------------------------------------------------------------- |
| `change`          | `files`, `text` or `picture`                                          |
| `paths`, `folder` | the files copied, and their folder                                    |
| `text`            | the text                                                              |
| `picture`, `name` | the picture's bytes, and a name to save it under, such as `picture.png` |

What was on the clipboard before the rule was on doesn't count, and of two copies
within a second only the last is seen. A script can read what was copied but
can't change the clipboard. The list of runs says that a rule ran, never what was
copied.

What a password manager marks as private is left alone on macOS and Windows.
**Linux can't tell**, so a rule there sees passwords too; it also can't see the
same thing copied twice.

```lua
-- Keeps each link copied in a file.
--@on clipboard text https://*
local file = ferry.join(ferry.dir, "links.txt")
local old = ferry.exists(file) and ferry.read(file) or ""
ferry.write(file, old .. ferry.event.text .. "\n")
```

### `quit`

As the app quits, before it lets go of phones and servers. All `quit` rules have
10 seconds together, as the app waits for them, and a rule still running then is
stopped. They're not counted in the hour's runs, are never held (one whose
`--@if` doesn't hold is left out), and their errors go to the app's log, as no
window is left to show them. fsd never runs them: closing the app isn't its
quitting.

## Chains

### `after SCRIPT`

After the script `SCRIPT` (its name, `tidy`, or with its folder, `photos/tidy`;
a pattern fits too) ran as a rule, whatever started it, and whether or not it
failed.

| Field                              |                                      |
| ---------------------------------- | ------------------------------------ |
| `after`                            | the script that ran, with its folder |
| `error`                            | its error, if it failed              |
| `paths`, `old`, `folder`, `device` | its event's                          |

A chain is one rule's: up to five rules follow the first, a rule already in the
chain isn't run again (two scripts each `after` the other run once each), and
every run counts against the first rule's 30 an hour, so a chain can't run more
than its start could.

## Conditions

A script's `--@if` lines hold all its rules until each holds:

| Line            | Holds while                                    |
| --------------- | ---------------------------------------------- |
| `--@if power`   | the computer is plugged in (or has no battery) |
| `--@if idle 5m` | nobody has used it for 5 minutes               |

A rule's event that comes while it doesn't hold waits; more of its events add
their files to it. It runs once, with them all, when the condition holds (looked
at every 15 seconds). A held event is kept only while the runner runs: one held
as the app quits is lost.

Where the computer can't say (`idle` on a Windows service, Linux without
`xprintidle`), a condition holds, so a rule isn't held for ever.

```lua
-- Shrinks new photos, but only while the computer is plugged in and nobody's using it.
--@on added "~/Pictures/Import" *.jpg
--@if power
--@if idle 5m
```

## Trying a rule

The **eye button** runs a rule as a trial with an event made up for it:

| Kind                              | Its trial's event                                      |
| --------------------------------- | ------------------------------------------------------ |
| `removed`, `renamed`              | the folder's three newest files (`old`: "old NAME")    |
| `grown`                           | the folder's size now                                  |
| `stale`                           | the files that are that old now                        |
| `disk`                            | the first disk, `mounted`                              |
| `low-space`                       | the free space now                                     |
| `power`, `network`                | the power and network now (`name`: the network's name) |
| `transfer-failed`                 | an example file, "the disk is full"                    |
| `after`                           | the script it follows                                  |
| `opened`                          | an example file                                        |
| `clipboard`                       | an example, never what's on the clipboard now          |
| `idle`, `wake`, `indexed`, `quit` | nothing but its kind                                   |
