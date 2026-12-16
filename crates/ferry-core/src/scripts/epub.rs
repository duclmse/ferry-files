//! `ferry.epub`: a script reads and changes an EPUB, with the same edits as the book editor.
//!
//! The book is read into memory and changed there. Nothing is written until the script calls
//! `book:save()`, through `Device::write`, which refuses if the file changed meanwhile and backs
//! up the one it replaces; or `book:save_as(path)`, a new file. So a script that stops halfway
//! leaves the book as it was. In a trial the edits are made in memory and saving only says so.

use super::*;
use crate::books::epub::{media_guess, Book, ChapterRef, Meta, Query};

/// Biggest book opened: it's held in memory whole, unpacked.
const BOOK_MAX: u64 = 512 * 1024 * 1024;

/// What `ferry.epub` needs from the run.
pub(super) struct Ctx {
    pub(super) dev: Arc<Device>,
    pub(super) changed: Changed,
    pub(super) pretend: Option<Arc<Pretend>>,
    /// Every book opened, for `unsaved`.
    pub(super) opened: Mutex<Vec<Arc<Open>>>,
}

/// One book a script opened.
pub(super) struct Open {
    path: String,
    b: Mutex<State>,
}

struct State {
    book: Book,
    /// The book's `rev` when it was last written, anywhere.
    saved: u32,
}

impl Open {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.b.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// When the script ends: a line for each book it changed and didn't save.
pub(super) fn unsaved(cx: &Ctx) -> Vec<String> {
    let all = std::mem::take(&mut *cx.opened.lock().unwrap_or_else(|e| e.into_inner()));
    all.iter()
        .filter(|o| {
            let s = o.state();
            s.book.rev != s.saved
        })
        .map(|o| {
            format!(
                "{} was changed but not saved: book:save() writes it.",
                device::basename(&o.path)
            )
        })
        .collect()
}

/// `ferry.epub(path)`: opens the book at `path` on the script's device.
pub(super) fn open_fn(lua: &Lua, cx: Arc<Ctx>) -> mlua::Result<mlua::Function> {
    func(lua, move |lua, path: String| {
        let e = cx
            .dev
            .stat(&path)
            .map_err(fail)?
            .ok_or_else(|| fail(format!("No such file: {path}")))?;
        if e.dir {
            return Err(fail(format!("{path} is a folder, not a book.")));
        }
        if e.size > BOOK_MAX {
            return Err(fail(format!(
                "{path} is bigger than {} MB, which is as much as ferry.epub opens.",
                BOOK_MAX / 1024 / 1024
            )));
        }
        let (data, version) = cx.dev.read(&path).map_err(fail)?;
        let book =
            Book::open(&data, path.clone(), version).map_err(|e| fail(format!("{path}: {e}")))?;
        let o = Arc::new(Open {
            path,
            b: Mutex::new(State {
                saved: book.rev,
                book,
            }),
        });
        cx.opened
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(o.clone());
        handle(lua, cx.clone(), o)
    })
}

/// The chapter a script names: by its number in the reading order (from 1), its path in the
/// book, or its table from `book:chapters()`.
fn chapter(b: &Book, v: &Value) -> mlua::Result<ChapterRef> {
    let mut all = b.chapters().map_err(fail)?;
    let path = match v {
        Value::Integer(n) => {
            let at = usize::try_from(*n).ok().and_then(|n| n.checked_sub(1));
            return match at.filter(|&i| i < all.len()) {
                Some(i) => Ok(all.swap_remove(i)),
                None => Err(fail(format!(
                    "There's no chapter {n}: the book has {}.",
                    all.len()
                ))),
            };
        }
        Value::String(s) => s.to_str()?.to_string(),
        Value::Table(t) => t.get::<Option<String>>("path")?.unwrap_or_default(),
        _ => String::new(),
    };
    if path.is_empty() {
        return Err(fail(
            "Name a chapter by its number, its path, or its table from book:chapters().",
        ));
    }
    all.into_iter()
        .find(|c| c.path == path)
        .ok_or_else(|| fail(format!("{path} isn't one of the book's chapters.")))
}

/// A place in the contents, as `book:toc()` numbers them, from 1.
fn entry_at(b: &Book, n: i64) -> mlua::Result<usize> {
    let len = b.toc().map_err(fail)?.len();
    usize::try_from(n)
        .ok()
        .and_then(|n| n.checked_sub(1))
        .filter(|&i| i < len)
        .ok_or_else(|| {
            fail(format!(
                "There's no contents entry {n}: the book has {len}."
            ))
        })
}

/// Refuses an option not in `known`: a misspelt one would otherwise change what the script does
/// without a word.
fn only(opts: &Table, known: &[&str]) -> mlua::Result<()> {
    for pair in opts.pairs::<Value, Value>() {
        let name = show(&pair?.0);
        if !known.contains(&name.as_str()) {
            return Err(fail(format!(
                "There's no option “{name}” here, only {}.",
                known.join(", ")
            )));
        }
    }
    Ok(())
}

/// `find` and the options of `book:find` and `book:replace`; and the one chapter to look in.
fn query(
    b: &Book,
    find: String,
    replace: String,
    opts: Option<&Table>,
) -> mlua::Result<(Query, Option<String>)> {
    if find.trim().is_empty() {
        return Err(fail("Say what to find: spaces alone can't be looked for."));
    }
    let on = |name: &str| -> mlua::Result<bool> {
        Ok(match opts {
            Some(o) => o.get::<Option<bool>>(name)?.unwrap_or(false),
            None => false,
        })
    };
    let mut one = None;
    if let Some(o) = opts {
        only(o, &["case", "word", "regex", "keep_case", "chapter"])?;
        let c: Value = o.get("chapter")?;
        if !c.is_nil() {
            one = Some(chapter(b, &c)?.path);
        }
    }
    let q = Query {
        find,
        replace,
        match_case: on("case")?,
        whole_word: on("word")?,
        regex: on("regex")?,
        preserve_case: on("keep_case")?,
    };
    Ok((q, one))
}

fn meta_table(lua: &Lua, m: Meta) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set("title", m.title)?;
    t.set("creators", m.creators)?;
    t.set("language", m.language)?;
    t.set("publisher", m.publisher)?;
    t.set("date", m.date)?;
    t.set("identifier", m.identifier)?;
    t.set("subjects", m.subjects)?;
    t.set("description", m.description)?;
    Ok(t)
}

/// `m` with the fields `t` has.
fn with_meta(mut m: Meta, t: &Table) -> mlua::Result<Meta> {
    only(
        t,
        &[
            "title",
            "creators",
            "language",
            "publisher",
            "date",
            "identifier",
            "subjects",
            "description",
        ],
    )?;
    for (name, to) in [
        ("title", &mut m.title),
        ("language", &mut m.language),
        ("publisher", &mut m.publisher),
        ("date", &mut m.date),
        ("identifier", &mut m.identifier),
        ("description", &mut m.description),
    ] {
        if let Some(v) = t.get::<Option<String>>(name)? {
            *to = v;
        }
    }
    for (name, to) in [("creators", &mut m.creators), ("subjects", &mut m.subjects)] {
        match t.get::<Value>(name)? {
            Value::Nil => {}
            Value::String(s) => *to = vec![s.to_str()?.to_string()],
            Value::Table(l) => *to = l.sequence_values().collect::<mlua::Result<_>>()?,
            _ => return Err(fail(format!("{name} takes a list of names."))),
        }
    }
    Ok(m)
}

/// Adds method `name` to `t`: `f` gets the book and what the script passed after `book:`.
fn method<A: mlua::FromLuaMulti, R: IntoLuaMulti>(
    lua: &Lua,
    t: &Table,
    o: &Arc<Open>,
    name: &str,
    f: impl Fn(&Lua, &mut Book, A) -> mlua::Result<R> + 'static,
) -> mlua::Result<()> {
    let o = o.clone();
    let call = func(lua, move |lua, mut args: mlua::MultiValue| {
        // Called with `.` instead of `:`, what should be the book is the first argument.
        if !matches!(args.pop_front(), Some(Value::Table(b)) if b.contains_key("save_as")?) {
            return Err(fail("Call a book's functions with a colon: book:save()."));
        }
        f(lua, &mut o.state().book, A::from_lua_multi(args, lua)?)
    })?;
    t.set(name, call)
}

/// The book's table, its functions called with `:`.
fn handle(lua: &Lua, cx: Arc<Ctx>, o: Arc<Open>) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set("path", o.path.as_str())?;

    // The book and its files.
    method(lua, &t, &o, "meta", |lua, b, ()| {
        meta_table(lua, b.meta().map_err(fail)?)
    })?;
    method(lua, &t, &o, "set_meta", |_, b, new: Table| {
        let was = b.meta().map_err(fail)?;
        let m = with_meta(was.clone(), &new)?;
        if m != was {
            b.set_meta(&m).map_err(fail)?;
        }
        Ok(())
    })?;
    method(lua, &t, &o, "files", |lua, b, ()| {
        let out = lua.create_table()?;
        for name in b.file_names() {
            let f = lua.create_table()?;
            f.set("size", b.file(&name).map_or(0, <[u8]>::len))?;
            let listed = b.media_type(&name);
            let kind = if listed.is_empty() {
                media_guess(&name).to_string()
            } else {
                listed
            };
            f.set("type", kind)?;
            f.set("name", name)?;
            out.push(f)?;
        }
        Ok(out)
    })?;
    method(lua, &t, &o, "file", |lua, b, name: String| {
        let data = b
            .file(&name)
            .ok_or_else(|| fail(format!("{name} isn't in the book.")))?;
        lua.create_string(data)
    })?;
    method(
        lua,
        &t,
        &o,
        "set_file",
        |_, b, (name, data): (String, mlua::LuaString)| {
            b.replace_file(&name, data.as_bytes().to_vec())
                .map_err(fail)
        },
    )?;
    method(lua, &t, &o, "cover", |_, b, ()| Ok(b.cover_path()))?;
    method(
        lua,
        &t,
        &o,
        "set_cover",
        |_, b, (data, ext): (mlua::LuaString, String)| {
            b.set_cover(data.as_bytes().to_vec(), ext.trim_start_matches('.'))
                .map_err(fail)
        },
    )?;
    method(lua, &t, &o, "remove_cover", |_, b, ()| {
        b.remove_cover().map(drop).map_err(fail)
    })?;
    method(lua, &t, &o, "check", |lua, b, ()| {
        let out = lua.create_table()?;
        for i in b.check() {
            let e = lua.create_table()?;
            e.set("serious", i.serious)?;
            e.set("text", i.text)?;
            out.push(e)?;
        }
        Ok(out)
    })?;

    // Chapters.
    method(lua, &t, &o, "chapters", |lua, b, ()| {
        let out = lua.create_table()?;
        for c in b.chapters().map_err(fail)? {
            let e = lua.create_table()?;
            e.set("path", c.path)?;
            e.set("title", c.label)?;
            e.set("depth", c.depth)?;
            out.push(e)?;
        }
        Ok(out)
    })?;
    method(lua, &t, &o, "text", |_, b, c: Value| {
        b.plain_text(&chapter(b, &c)?.path).map_err(fail)
    })?;
    method(lua, &t, &o, "source", |_, b, c: Value| {
        b.text(&chapter(b, &c)?.path).map_err(fail)
    })?;
    method(
        lua,
        &t,
        &o,
        "set_source",
        |_, b, (c, source): (Value, String)| {
            let path = chapter(b, &c)?.path;
            b.replace_file(&path, source.into_bytes()).map_err(fail)
        },
    )?;
    method(
        lua,
        &t,
        &o,
        "add_chapter",
        |_, b, (title, opts): (String, Option<Table>)| {
            let (mut after, mut html) = (Value::Nil, None);
            if let Some(o) = &opts {
                only(o, &["after", "html"])?;
                after = o.get("after")?;
                html = o.get::<Option<String>>("html")?;
            }
            let after = if after.is_nil() {
                let last = b.chapters().map_err(fail)?.pop();
                last.ok_or_else(|| fail("This book has no chapters to add one after."))?
            } else {
                chapter(b, &after)?
            };
            b.all_or_none(|b| {
                let path = b.add_chapter(&after.path, &title)?;
                if let Some(html) = html {
                    b.add_to_body(&path, &html)?;
                }
                Ok(path)
            })
            .map_err(fail)
        },
    )?;
    method(
        lua,
        &t,
        &o,
        "rename_chapter",
        |_, b, (c, title): (Value, String)| {
            let c = chapter(b, &c)?;
            // Its heading too, when it says the same, as in the book editor.
            b.all_or_none(|b| {
                b.rename_chapter(&c.path, &title)?;
                b.rename_heading(&c.path, &c.label, &title).map(drop)
            })
            .map_err(fail)
        },
    )?;
    method(
        lua,
        &t,
        &o,
        "move_chapter",
        |_, b, (c, to): (Value, i64)| {
            let c = chapter(b, &c)?;
            let to = chapter(b, &Value::Integer(to))?.path;
            let all = b.chapters().map_err(fail)?;
            let at = |p: &str| all.iter().position(|c| c.path == p).unwrap_or(0);
            let (from, to) = (at(&c.path), at(&to));
            b.all_or_none(|b| {
                (0..from.abs_diff(to)).try_for_each(|_| b.move_chapter(&c.path, to > from))
            })
            .map_err(fail)
        },
    )?;
    method(lua, &t, &o, "remove_chapter", |_, b, c: Value| {
        let path = chapter(b, &c)?.path;
        b.remove_chapter(&path).map_err(fail)
    })?;

    // Find and replace, in the chapters' words.
    method(
        lua,
        &t,
        &o,
        "find",
        |lua, b, (find, opts): (String, Option<Table>)| {
            let (q, one) = query(b, find, String::new(), opts.as_ref())?;
            let found = b.find(&q).map_err(fail)?;
            let out = lua.create_table()?;
            let mut total = 0;
            for h in found.hits {
                if one.as_ref().is_some_and(|p| *p != h.path) {
                    continue;
                }
                total += h.count;
                let e = lua.create_table()?;
                e.set("path", h.path)?;
                e.set("title", h.label)?;
                e.set("count", h.count)?;
                let lines = h
                    .snippets
                    .into_iter()
                    .map(|s| format!("{}{}{}", s.before, s.text, s.after));
                e.set("matches", lua.create_sequence_from(lines)?)?;
                out.push(e)?;
            }
            Ok((out, total))
        },
    )?;
    method(
        lua,
        &t,
        &o,
        "replace",
        |_, b, (find, with, opts): (String, String, Option<Table>)| {
            let (q, one) = query(b, find, with, opts.as_ref())?;
            match one {
                Some(path) => b.replace_in_chapter(&q, &path),
                None => b.replace_all(&q),
            }
            .map_err(fail)
        },
    )?;

    // The table of contents.
    method(lua, &t, &o, "toc", |lua, b, ()| {
        let out = lua.create_table()?;
        for c in b.toc().map_err(fail)? {
            let e = lua.create_table()?;
            e.set("title", c.label)?;
            e.set("path", c.path)?;
            e.set("id", c.fragment)?;
            e.set("depth", c.depth)?;
            out.push(e)?;
        }
        Ok(out)
    })?;
    method(lua, &t, &o, "fill_toc", |_, b, ()| {
        Ok(b.complete_toc().map_err(fail)?.chapters)
    })?;
    method(
        lua,
        &t,
        &o,
        "add_bookmark",
        |_, b, (c, title): (Value, String)| {
            let path = chapter(b, &c)?.path;
            b.add_bookmark(&path, &title).map_err(fail)
        },
    )?;
    method(
        lua,
        &t,
        &o,
        "rename_entry",
        |_, b, (n, title): (i64, String)| {
            let at = entry_at(b, n)?;
            b.rename_toc(at, &title).map_err(fail)
        },
    )?;
    method(lua, &t, &o, "remove_entry", |_, b, n: i64| {
        let at = entry_at(b, n)?;
        b.remove_toc(at).map_err(fail)
    })?;
    for (name, inward) in [("indent_entry", true), ("outdent_entry", false)] {
        method(lua, &t, &o, name, move |_, b, n: i64| {
            let at = entry_at(b, n)?;
            b.shift_toc(at, inward).map_err(fail)
        })?;
    }

    // Writing it.
    let (c, q) = (cx.clone(), o.clone());
    t.set(
        "save",
        func(lua, move |_, _: Value| {
            let mut s = q.state();
            if !s.book.dirty {
                return Ok(false);
            }
            if let Some(p) = &c.pretend {
                p.act(Would::Write(q.path.clone()))?;
            } else {
                let bytes = s.book.to_bytes().map_err(fail)?;
                let w = c
                    .dev
                    .write(&q.path, &bytes, Some(&s.book.version), false)
                    .map_err(fail)?;
                s.book.version = w.version;
                c.changed.fetch_add(1, Ordering::Relaxed);
            }
            s.book.dirty = false;
            s.saved = s.book.rev;
            Ok(true)
        })?,
    )?;
    let (c, q) = (cx, o);
    t.set(
        "save_as",
        func(lua, move |_, (_, path): (Value, String)| {
            let mut s = q.state();
            if let Some(p) = &c.pretend {
                p.act(Would::Create(path))?;
            } else {
                let bytes = s.book.to_bytes().map_err(fail)?;
                c.dev.write(&path, &bytes, None, true).map_err(fail)?;
                c.changed.fetch_add(1, Ordering::Relaxed);
            }
            s.saved = s.book.rev;
            Ok(())
        })?,
    )?;
    lua.load(LIFT).set_name("ferry.epub").call(t)
}
