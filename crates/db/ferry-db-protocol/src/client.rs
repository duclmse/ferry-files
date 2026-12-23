//! Ferry's side of the protocol: starts a driver, greets it, and makes calls on it, from any
//! number of threads at once.

use crate::wire::{self, Answer, Request, mismatch, pb};
use crate::{DriverInfo, PROTOCOL_VERSION, Result};
use prost::Message;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

/// How long a driver has to answer the greeting and `hello`.
const HELLO_WAIT: Duration = Duration::from_secs(10);

/// A driver's process, or anything else speaking the protocol.
pub struct Client {
    /// The driver's stdin; None once it's closed.
    input: Mutex<Option<Box<dyn Write + Send>>>,
    waiting: Arc<Mutex<Waiting>>,
    next: AtomicU64,
    child: Mutex<Option<Child>>,
    info: DriverInfo,
}

#[derive(Default)]
struct Waiting {
    calls: HashMap<u64, mpsc::Sender<Result<pb::reply::Res>>>,
    /// Why no more replies will come: the driver stopped.
    gone: Option<String>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Client {
    /// Starts `exe serve` and greets it. Each line the driver writes to stderr goes to `log`.
    /// `title` names the driver in messages.
    pub fn spawn(exe: &Path, title: &str, log: impl Fn(&str) + Send + 'static) -> Result<Client> {
        let mut child = Command::new(exe)
            .arg("serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Couldn't start the driver “{title}”: {e}"))?;
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            let _ = child.kill();
            return Err(format!("Couldn't start the driver “{title}”."));
        };
        // Its last message, to say why it stopped.
        let last = Arc::new(Mutex::new(String::new()));
        let said = last.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                log(&line);
                if !line.trim().is_empty() {
                    *lock(&said) = line;
                }
            }
        });
        Client::start(stdout, stdin, Some(child), last, title, PROTOCOL_VERSION)
    }

    /// Greets a driver over pipes already open: `from` is what the driver writes, `to` what it
    /// reads.
    pub fn over(
        from: impl Read + Send + 'static,
        to: impl Write + Send + 'static,
        title: &str,
    ) -> Result<Client> {
        Client::start(from, to, None, Arc::default(), title, PROTOCOL_VERSION)
    }

    fn start(
        from: impl Read + Send + 'static,
        to: impl Write + Send + 'static,
        child: Option<Child>,
        last: Arc<Mutex<String>>,
        title: &str,
        version: u32,
    ) -> Result<Client> {
        let mut c = Client {
            input: Mutex::new(Some(Box::new(to))),
            waiting: Arc::default(),
            next: AtomicU64::new(1),
            child: Mutex::new(child),
            info: DriverInfo {
                name: String::new(),
                title: title.to_string(),
                fields: vec![],
            },
        };
        let gone = || c.gone();
        {
            let mut input = lock(&c.input);
            let w = input.as_mut().ok_or_else(gone)?;
            w.write_all(wire::greeting(version).as_bytes())
                .and_then(|()| w.flush())
                .map_err(|_| gone())?;
        }
        let (greeted, greeting) = mpsc::channel();
        let waiting = c.waiting.clone();
        let who = title.to_string();
        std::thread::spawn(move || {
            let mut from = BufReader::new(from);
            let line = wire::read_line(&mut from).unwrap_or_default();
            let theirs = match wire::greeted(&line) {
                Some(v) => v,
                // A driver of version 1 speaks JSON lines, and answers this greeting with an
                // error in JSON.
                None if line.first() == Some(&b'{') => 1,
                None => 0,
            };
            let _ = greeted.send(theirs);
            if theirs != version {
                return;
            }
            // A frame that isn't a reply is the driver's mistake; its other replies still count.
            while let Ok(Some(frame)) = wire::read_frame(&mut from) {
                let Ok(reply) = pb::Reply::decode(&frame[..]) else {
                    continue;
                };
                if let Some(tx) = lock(&waiting).calls.remove(&reply.id) {
                    let _ = tx.send(match reply.res {
                        Some(pb::reply::Res::Err(e)) => Err(e),
                        Some(res) => Ok(res),
                        None => Err(format!(
                            "The driver “{who}” answered in a way Ferry can't read."
                        )),
                    });
                }
            }
            let said = lock(&last).clone();
            let mut w = lock(&waiting);
            w.gone = Some(if said.is_empty() {
                format!("The driver “{who}” stopped. Connect again.")
            } else {
                format!("The driver “{who}” stopped: {said}")
            });
            // Its calls get the message above.
            w.calls.clear();
        });
        let silent = || {
            format!("The driver “{title}” didn't answer. Check that it's a Ferry database driver.")
        };
        match greeting.recv_timeout(HELLO_WAIT) {
            Ok(v) if v == version => {}
            Ok(0) | Err(_) => return Err(silent()),
            Ok(theirs) => return Err(mismatch(title, version, theirs)),
        }
        c.info = c.call_wait(Request::Hello, Some(HELLO_WAIT))?;
        Ok(c)
    }

    /// What the driver said it is.
    pub fn info(&self) -> &DriverInfo {
        &self.info
    }

    /// Makes a call and waits for its reply, however long.
    pub fn call<T: Answer>(&self, req: Request) -> Result<T> {
        self.call_wait(req, None)
    }

    fn gone(&self) -> String {
        lock(&self.waiting)
            .gone
            .clone()
            .unwrap_or_else(|| format!("The driver “{}” stopped.", self.info.title))
    }

    fn write(&self, id: u64, req: Request) -> std::io::Result<()> {
        let call = pb::Call {
            id,
            req: Some(req.into()),
        };
        let mut input = lock(&self.input);
        let w = input
            .as_mut()
            .ok_or_else(|| std::io::Error::other("closed"))?;
        wire::write_frame(w, &call)
    }

    fn call_wait<T: Answer>(&self, req: Request, wait: Option<Duration>) -> Result<T> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        {
            let mut w = lock(&self.waiting);
            if let Some(g) = &w.gone {
                return Err(g.clone());
            }
            w.calls.insert(id, tx);
        }
        if self.write(id, req).is_err() {
            lock(&self.waiting).calls.remove(&id);
            return Err(self.gone());
        }
        let got = match wait {
            None => rx.recv().map_err(|_| self.gone()),
            Some(d) => rx.recv_timeout(d).map_err(|e| match e {
                mpsc::RecvTimeoutError::Timeout => {
                    lock(&self.waiting).calls.remove(&id);
                    format!(
                        "The driver “{}” didn't answer. Check that it's a Ferry database driver.",
                        self.info.title
                    )
                }
                mpsc::RecvTimeoutError::Disconnected => self.gone(),
            }),
        }??;
        T::from_res(got).ok_or_else(|| {
            format!(
                "The driver “{}” answered in a way Ferry can't read.",
                self.info.title
            )
        })
    }

    /// Asks the driver to stop what it's doing, without waiting for it to say it has.
    pub fn cancel(&self) {
        // 0 is never a call's id, so the reply is dropped.
        let _ = self.write(0, Request::Cancel);
    }
}

impl Drop for Client {
    /// Closes the driver's stdin, which tells it to stop, and gives it a moment to.
    fn drop(&mut self) {
        lock(&self.input).take();
        if let Some(mut child) = lock(&self.child).take() {
            for _ in 0..20 {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::Format;
    use crate::{
        Applied, Cell, Column, Driver, Edit, Field, Full, Node, Opened, Page, Query, Session,
        Structure, TableRef, serve_on,
    };
    use std::sync::atomic::AtomicBool;

    /// A driver whose one table counts up, and whose SQL waits until it's cancelled.
    struct Counting;

    struct CountingSession {
        allow: bool,
        cancelled: AtomicBool,
    }

    impl Driver for Counting {
        fn info(&self) -> DriverInfo {
            DriverInfo {
                name: "counting".into(),
                title: "Counting".into(),
                fields: vec![Field::new("to", "Count to", "number", "10")],
            }
        }

        fn connect(
            &self,
            fields: &HashMap<String, String>,
            allow: bool,
        ) -> Result<Box<dyn Session>> {
            if fields.get("to").map(String::as_str) != Some("10") {
                return Err("Count to 10.".into());
            }
            Ok(Box::new(CountingSession {
                allow,
                cancelled: AtomicBool::new(false),
            }))
        }
    }

    impl Session for CountingSession {
        fn tree(&self, at: &[String]) -> Result<Vec<Node>> {
            Ok(match at {
                [] => vec![Node::new("main", "schema", "", false)],
                _ => vec![Node::new("numbers", "table", "", true)],
            })
        }
        fn structure(&self, _: &TableRef) -> Result<Structure> {
            Err("none".into())
        }
        fn count(&self, _: &TableRef) -> Result<u64> {
            Ok(10)
        }
        fn open(&self, query: Query, rows: usize) -> Result<Opened> {
            if let Query::Sql { .. } = query {
                while !self.cancelled.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                return Err("Cancelled.".into());
            }
            Ok(Opened {
                cursor: Some(1),
                columns: vec![Column {
                    name: "n".into(),
                    decl: Some("integer".into()),
                }],
                page: self.fetch(1, rows)?,
                changed: None,
                paging: Some("offset".into()),
                ms: 0,
            })
        }
        fn fetch(&self, _: u32, rows: usize) -> Result<Page> {
            Ok(Page {
                rows: (1..=rows.min(10) as i64)
                    .map(|n| vec![Cell::int(n)])
                    .collect(),
                done: rows >= 10,
            })
        }
        fn close_cursor(&self, _: u32) {}
        fn cell(&self, _: u32, row: u64, _: usize) -> Result<Full> {
            Ok(Full::text(&(row + 1).to_string()))
        }
        fn cancel(&self) {
            self.cancelled.store(true, Ordering::SeqCst);
        }
        fn apply(&self, _: u32, edits: Vec<Edit>, dry_run: bool) -> Result<Applied> {
            if !self.allow && !dry_run {
                return Err("Read-only.".into());
            }
            Ok(Applied {
                sql: vec!["UPDATE numbers SET n = n".into()],
                changed: if dry_run { 0 } else { edits.len() as u64 },
                backup: None,
            })
        }
        fn export(&self, _: Query, _: Format, _: &Path) -> Result<u64> {
            Ok(0)
        }
    }

    /// A client talking to `Counting` served on another thread, over pipes.
    fn pair(version: u32) -> Result<Client> {
        let (driver_reads, ferry_writes) = std::io::pipe().unwrap();
        let (ferry_reads, driver_writes) = std::io::pipe().unwrap();
        std::thread::spawn(move || {
            serve_on(Counting, BufReader::new(driver_reads), driver_writes).unwrap()
        });
        Client::start(
            ferry_reads,
            ferry_writes,
            None,
            Arc::default(),
            "Counting",
            version,
        )
    }

    fn connect(c: &Client, allow: bool) -> Result<()> {
        c.call(Request::Connect {
            fields: [("to".to_string(), "10".to_string())].into(),
            allow,
        })
    }

    fn table() -> TableRef {
        TableRef {
            schema: "main".into(),
            name: "numbers".into(),
        }
    }

    #[test]
    fn a_session_is_served_over_the_pipes() {
        let c = pair(PROTOCOL_VERSION).unwrap();
        assert_eq!(c.info().title, "Counting");
        assert_eq!(c.info().fields[0].key, "to");
        // Nothing is served before connecting.
        let e = c.call::<Vec<Node>>(Request::Tree { at: vec![] });
        assert_eq!(e.unwrap_err(), "The driver isn't connected yet.");
        let wrong = c.call::<()>(Request::Connect {
            fields: HashMap::new(),
            allow: false,
        });
        assert_eq!(wrong.unwrap_err(), "Count to 10.");
        connect(&c, false).unwrap();
        assert_eq!(
            connect(&c, false).unwrap_err(),
            "This driver's process already has a session open."
        );
        let tree: Vec<Node> = c.call(Request::Tree { at: vec![] }).unwrap();
        assert_eq!(tree[0].kind, "schema");
        assert_eq!(
            c.call::<u64>(Request::Count { table: table() }).unwrap(),
            10
        );
        let opened: Opened = c
            .call(Request::Open {
                query: Query::Table {
                    table: table(),
                    sort: None,
                    filter: None,
                },
                rows: 4,
            })
            .unwrap();
        assert_eq!(opened.page.rows.len(), 4);
        assert_eq!(opened.page.rows[3], vec![Cell::int(4)]);
        assert!(!opened.page.done);
        let page: Page = c
            .call(Request::Fetch {
                cursor: 1,
                rows: 50,
            })
            .unwrap();
        assert!(page.done);
        let full: Full = c
            .call(Request::Cell {
                cursor: 1,
                row: 2,
                col: 0,
            })
            .unwrap();
        assert_eq!(full.text.as_deref(), Some("3"));
        c.call::<()>(Request::CloseCursor { cursor: 1 }).unwrap();
        let apply = |dry_run| {
            c.call::<Applied>(Request::Apply {
                cursor: 1,
                edits: vec![Edit::Delete { row: 0 }],
                dry_run,
            })
        };
        assert_eq!(apply(true).unwrap().changed, 0);
        assert_eq!(apply(false).unwrap_err(), "Read-only.");
        // A driver's error that isn't the expected type is said plainly.
        let e = c.call::<u64>(Request::Tree { at: vec![] }).unwrap_err();
        assert!(e.contains("can't read"), "{e}");
    }

    #[test]
    fn cancel_stops_a_query_that_is_running() {
        let c = Arc::new(pair(PROTOCOL_VERSION).unwrap());
        connect(&c, true).unwrap();
        let running = {
            let c = c.clone();
            std::thread::spawn(move || {
                c.call::<Opened>(Request::Open {
                    query: Query::Sql {
                        sql: "SELECT forever".into(),
                        confirmed: false,
                    },
                    rows: 10,
                })
            })
        };
        // Other calls are answered while it runs.
        assert_eq!(
            c.call::<u64>(Request::Count { table: table() }).unwrap(),
            10
        );
        std::thread::sleep(Duration::from_millis(50));
        assert!(!running.is_finished());
        c.cancel();
        assert_eq!(running.join().unwrap().unwrap_err(), "Cancelled.");
    }

    #[test]
    fn versions_that_differ_say_which_to_update() {
        // Ferry newer than the driver.
        let e = pair(PROTOCOL_VERSION + 1).err().unwrap();
        assert!(e.contains("Update the driver “Counting”"), "{e}");
        assert!(mismatch("CSV", 1, 2).contains("Update Ferry"));
        assert_eq!(
            mismatch("CSV", 3, 2),
            "Ferry speaks version 3 of the database driver protocol, and “CSV” speaks version \
             2. Update the driver “CSV”, so the two match."
        );
    }

    #[test]
    fn a_driver_greeted_with_another_version_serves_nothing() {
        let (driver_reads, mut ferry_writes) = std::io::pipe().unwrap();
        let (ferry_reads, driver_writes) = std::io::pipe().unwrap();
        let served = std::thread::spawn(move || {
            serve_on(Counting, BufReader::new(driver_reads), driver_writes)
        });
        ferry_writes.write_all(b"ferry-db 999\n").unwrap();
        let hello = pb::Call {
            id: 1,
            req: Some(Request::Hello.into()),
        };
        // Not read: the driver has stopped serving.
        let _ = wire::write_frame(&mut ferry_writes, &hello);
        let mut answer = Vec::new();
        BufReader::new(ferry_reads)
            .read_to_end(&mut answer)
            .unwrap();
        served.join().unwrap().unwrap();
        assert_eq!(answer, wire::greeting(PROTOCOL_VERSION).as_bytes());
    }

    #[test]
    fn a_request_the_driver_cant_read_is_answered_with_why() {
        let (driver_reads, mut ferry_writes) = std::io::pipe().unwrap();
        let (ferry_reads, driver_writes) = std::io::pipe().unwrap();
        let served = std::thread::spawn(move || {
            serve_on(Counting, BufReader::new(driver_reads), driver_writes)
        });
        ferry_writes
            .write_all(wire::greeting(PROTOCOL_VERSION).as_bytes())
            .unwrap();
        // Not a Call, then a Call without its request.
        ferry_writes.write_all(&[2, 0xff, 0xff]).unwrap();
        wire::write_frame(&mut ferry_writes, &pb::Call { id: 3, req: None }).unwrap();
        drop(ferry_writes);
        let mut from = BufReader::new(ferry_reads);
        assert_eq!(
            wire::greeted(&wire::read_line(&mut from).unwrap()),
            Some(PROTOCOL_VERSION)
        );
        let mut replies = vec![];
        while let Some(f) = wire::read_frame(&mut from).unwrap() {
            replies.push(pb::Reply::decode(&f[..]).unwrap());
        }
        served.join().unwrap().unwrap();
        assert_eq!(replies.iter().map(|r| r.id).collect::<Vec<_>>(), [0, 3]);
        for r in replies {
            let Some(pb::reply::Res::Err(e)) = r.res else {
                panic!("not an error")
            };
            assert!(e.starts_with("The driver couldn't read the request"), "{e}");
        }
    }

    #[test]
    fn a_json_driver_of_version_1_is_told_to_update() {
        let (driver_reads, ferry_writes) = std::io::pipe().unwrap();
        let (ferry_reads, mut driver_writes) = std::io::pipe().unwrap();
        // As version 1 answered a line it couldn't read.
        std::thread::spawn(move || {
            let mut line = String::new();
            BufReader::new(driver_reads).read_line(&mut line).unwrap();
            writeln!(
                driver_writes,
                r#"{{"id":0,"err":"The driver couldn't read the request"}}"#
            )
            .unwrap();
        });
        let e = Client::over(ferry_reads, ferry_writes, "Old")
            .err()
            .unwrap();
        assert_eq!(e, mismatch("Old", PROTOCOL_VERSION, 1));
        assert!(e.contains("Update the driver “Old”"), "{e}");
    }

    #[test]
    fn ferry_of_version_1_is_told_to_update() {
        let (driver_reads, mut ferry_writes) = std::io::pipe().unwrap();
        let (ferry_reads, driver_writes) = std::io::pipe().unwrap();
        let served = std::thread::spawn(move || {
            serve_on(Counting, BufReader::new(driver_reads), driver_writes)
        });
        ferry_writes
            .write_all(b"{\"id\":1,\"req\":{\"op\":\"hello\",\"version\":1}}\n")
            .unwrap();
        let mut line = String::new();
        BufReader::new(ferry_reads).read_line(&mut line).unwrap();
        served.join().unwrap().unwrap();
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["id"], 1);
        assert_eq!(v["ok"]["version"], PROTOCOL_VERSION);
        assert_eq!(v["ok"]["info"]["title"], "Counting");
    }

    #[test]
    fn a_program_that_isnt_a_driver_is_said_plainly() {
        let (_driver_reads, ferry_writes) = std::io::pipe().unwrap();
        let (ferry_reads, mut driver_writes) = std::io::pipe().unwrap();
        writeln!(driver_writes, "usage: something else").unwrap();
        drop(driver_writes);
        let e = Client::over(ferry_reads, ferry_writes, "Else")
            .err()
            .unwrap();
        assert!(e.contains("didn't answer"), "{e}");
    }

    #[test]
    fn calls_fail_plainly_once_the_driver_stops() {
        let (driver_reads, ferry_writes) = std::io::pipe().unwrap();
        let (ferry_reads, driver_writes) = std::io::pipe().unwrap();
        // Answers the greeting and hello, then stops.
        std::thread::spawn(move || {
            let mut from = BufReader::new(driver_reads);
            wire::read_line(&mut from).unwrap();
            let mut w = driver_writes;
            w.write_all(wire::greeting(PROTOCOL_VERSION).as_bytes())
                .unwrap();
            let call =
                pb::Call::decode(&wire::read_frame(&mut from).unwrap().unwrap()[..]).unwrap();
            let reply = wire::reply(call.id, Ok(Counting.info().into_res()));
            wire::write_frame(&mut w, &reply).unwrap();
        });
        let c = Client::over(ferry_reads, ferry_writes, "Counting").unwrap();
        let e = c
            .call::<Vec<Node>>(Request::Tree { at: vec![] })
            .unwrap_err();
        assert_eq!(e, "The driver “Counting” stopped. Connect again.");
    }
}
