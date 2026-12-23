//! fsd's index read a page at a time in its own order (IPC's `Rows`), for SQL over the running
//! fsd's index (ferry-ui's live `files` table), and the fsd search that holds the rows a query's
//! conditions want.

use super::{Client, Request, Response};
use crate::platform::{app_path, native};
use std::path::Path;
use std::time::Duration;

/// How long fsd has to answer for a page.
const TIME: Duration = Duration::from_secs(30);

/// A row of fsd's index.
#[derive(Clone, Debug)]
pub struct Row {
    /// An app path; inside an archive, `archive!/inner`.
    pub path: String,
    pub name: String,
    pub extension: Option<String>,
    pub size: u64,
    /// Unix seconds; 0 when fsd doesn't know.
    pub mtime: i64,
    pub ctime: i64,
    pub dir: bool,
    pub link: bool,
    /// [`fs_protocol::attrib`] bits.
    pub attrib: u32,
    /// The archive (an app path) it's inside.
    pub archive: Option<String>,
}

/// A connection to fsd, kept for reading many pages.
pub struct Rows {
    rt: tokio::runtime::Runtime,
    fsd: Client,
}

impl Rows {
    pub fn connect() -> Result<Rows, String> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let fsd = rt.block_on(async {
            tokio::time::timeout(Duration::from_secs(3), Client::connect())
                .await
                .ok()
                .and_then(Result::ok)
        });
        let fsd = fsd
            .ok_or("Ferry Service isn't running. Install in Settings > Search starts it again.")?;
        Ok(Rows { rt, fsd })
    }

    /// Up to `max` of the rows `query` (fsd's search syntax; empty for all) finds, from entry
    /// number `from` on, and the number to ask for the next page from; None after the last.
    pub fn page(
        &mut self,
        query: &str,
        from: u32,
        max: u32,
    ) -> Result<(Vec<Row>, Option<u32>), String> {
        let ask = Request::Rows {
            query: query.to_string(),
            from,
            limit: max,
        };
        let fsd = &mut self.fsd;
        let answer = self.rt.block_on(async {
            tokio::time::timeout(TIME, fsd.request(ask))
                .await
                .map_err(|_| "Ferry Service took too long to answer.".to_string())?
        })?;
        match answer {
            Response::Rows(r) => Ok((r.hits.into_iter().map(row).collect(), r.next)),
            _ => Err("Ferry Service answered something else.".into()),
        }
    }

    /// fsd's counts, named: `files` and `folders` are what its crawls counted, not the
    /// index's rows this moment.
    pub fn stats(&mut self) -> Result<Vec<(&'static str, u64)>, String> {
        let fsd = &mut self.fsd;
        let answer = self.rt.block_on(async {
            tokio::time::timeout(Duration::from_secs(3), fsd.request(Request::Stats))
                .await
                .map_err(|_| "Ferry Service took too long to answer.".to_string())?
        })?;
        match answer {
            Response::Stats(s) => Ok(vec![
                ("files", s.total_files),
                ("folders", s.total_dirs),
                ("content_indexed", s.content_indexed),
                ("archive_entries", s.archive_entries_indexed),
                ("archives", s.archives_crawled),
                ("events", s.events_processed),
                ("last_crawl", s.last_crawl_secs),
            ]),
            _ => Err("Ferry Service answered something else.".into()),
        }
    }
}

fn row(h: fs_protocol::ipc_protocol::SearchHitDto) -> Row {
    Row {
        path: app_path(Path::new(&h.path)),
        name: h.name,
        extension: h.extension,
        size: h.size_bytes,
        mtime: h.mtime,
        ctime: h.ctime,
        dir: h.is_dir,
        link: h.is_symlink,
        attrib: h.attrib_bitmask,
        archive: h.archive_path.map(|a| app_path(Path::new(&a))),
    }
}

/// A condition of an SQL query on the rows, which [`query`] passes on to fsd.
#[derive(Clone, Debug, PartialEq)]
pub enum Cond {
    /// In this folder (an app path), not below it.
    Folder(String),
    /// This path.
    Path(String),
    /// A path that starts with this text.
    Starts(String),
    Name(String),
    Extension(String),
    /// `file` or `folder`.
    Kind(String),
    /// Bytes compared with `<`, `<=`, `=`, `>=` or `>`.
    Size(&'static str, i64),
}

/// fsd's search for rows of which those `conds` all hold are among, perhaps with others: a
/// condition fsd's syntax can't say exactly is left out, never narrowed, so the caller checks
/// each row again. Empty for every row.
pub fn query(conds: &[Cond]) -> String {
    conds.iter().filter_map(term).collect::<Vec<_>>().join(" ")
}

fn term(c: &Cond) -> Option<String> {
    Some(match c {
        // The top folder, or a folder inside an archive, which fsd names otherwise.
        Cond::Folder(dir) if dir.trim_end_matches('/').is_empty() || dir.contains("!/") => {
            return None;
        }
        Cond::Folder(dir) => format!("parent:{}", quoted(&native_text(dir)?)?),
        Cond::Path(p) => {
            // Inside an archive, the folder is the archive's own entry.
            if p.contains("!/") {
                return None;
            }
            let (dir, name) = p.rsplit_once('/')?;
            let terms: Vec<String> = [Cond::Folder(dir.into()), Cond::Name(name.into())]
                .iter()
                .filter_map(term)
                .collect();
            if terms.is_empty() {
                return None;
            }
            terms.join(" ")
        }
        Cond::Starts(text) => {
            // What follows the last slash only starts a name.
            let (dir, _) = text.rsplit_once('/')?;
            if dir.is_empty() || dir.contains("!/") {
                return None;
            }
            format!("under:{}", quoted(&native_text(dir)?)?)
        }
        // fsd reads a name with a slash as a path, wildcards as patterns, and `x:` as a
        // modifier.
        Cond::Name(n) if n.is_empty() || n.contains(['/', '\\', '*', '?', '[', ':']) => {
            return None;
        }
        Cond::Name(n) => format!("wfn:{}", quoted(n)?),
        // fsd's `ext:` is lowercase and splits at `;`.
        Cond::Extension(x) if x.is_empty() || x.contains([';', ':']) || x != &x.to_lowercase() => {
            return None;
        }
        Cond::Extension(x) => format!("ext:{}", quoted(x)?),
        Cond::Kind(k) if k == "file" => "file:".into(),
        Cond::Kind(k) if k == "folder" => "folder:".into(),
        Cond::Kind(_) => return None,
        Cond::Size(op, n) => {
            let n = u64::try_from(*n).ok()?;
            match *op {
                "<" | "<=" | ">" | ">=" | "=" => format!("size:{op}{n}"),
                _ => return None,
            }
        }
    })
}

fn native_text(app: &str) -> Option<String> {
    native(app).to_str().map(String::from)
}

/// `text` in quotes, as fsd reads it back exactly; None when it can't be: fsd's syntax has no
/// way to quote a quote, and reads Everything's escapes (`quot:`, `#65:` …) inside quotes too.
fn quoted(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let escapes = ["quot:", "apos:", "amp:", "lt:", "gt:"];
    if text.contains(['"', '#']) || escapes.iter().any(|e| lower.contains(e)) {
        return None;
    }
    Some(format!("\"{text}\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conditions_become_fsd_terms_or_are_left_out() {
        let q = |c: Vec<Cond>| query(&c);
        assert_eq!(q(vec![]), "");
        #[cfg(unix)]
        {
            assert_eq!(q(vec![Cond::Folder("/a b/c".into())]), r#"parent:"/a b/c""#);
            assert_eq!(
                q(vec![Cond::Path("/a/b.txt".into())]),
                r#"parent:"/a" wfn:"b.txt""#
            );
            assert_eq!(q(vec![Cond::Path("/b.txt".into())]), r#"wfn:"b.txt""#);
            assert_eq!(q(vec![Cond::Folder("/".into())]), "");
            assert_eq!(q(vec![Cond::Starts("/a/b/ph".into())]), r#"under:"/a/b""#);
        }
        assert_eq!(q(vec![Cond::Starts("/ph".into())]), "");
        assert_eq!(q(vec![Cond::Path("/a.zip!/b.txt".into())]), "");
        assert_eq!(
            q(vec![
                Cond::Kind("file".into()),
                Cond::Size(">=", 10),
                Cond::Extension("jpg".into())
            ]),
            r#"file: size:>=10 ext:"jpg""#
        );
        for left_out in [
            Cond::Name("a*b".into()),
            Cond::Name("say \"hi\"".into()),
            Cond::Name("x #65: y".into()),
            Cond::Folder("/x/Quot:y".into()),
            Cond::Name("a:b".into()),
            Cond::Extension("JPG".into()),
            Cond::Kind("link".into()),
            Cond::Size(">", -1),
        ] {
            assert_eq!(q(vec![left_out.clone()]), "", "{left_out:?}");
        }
    }
}
