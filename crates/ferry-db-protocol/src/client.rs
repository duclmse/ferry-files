//! Ferry's side of the protocol: starts a driver, says hello, and makes calls on it, from any
//! number of threads at once.

use crate::wire::{mismatch, Envelope, Hello, Reply, Request};
use crate::{DriverInfo, Result, PROTOCOL_VERSION};
use serde::de::DeserializeOwned;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

/// How long a driver has to answer `hello`.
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
    calls: HashMap<u64, mpsc::Sender<Result<serde_json::Value>>>,
    /// Why no more replies will come: the driver stopped.
    gone: Option<String>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Client {
    /// Starts `exe serve` and says hello. Each line the driver writes to stderr goes to `log`.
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

    /// Says hello over pipes already open: `from` is what the driver writes, `to` what it reads.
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
        let waiting = c.waiting.clone();
        let who = title.to_string();
        std::thread::spawn(move || {
            for line in BufReader::new(from).lines() {
                let Ok(line) = line else { break };
                // Anything else on stdout is the driver's mistake; its replies still count.
                let Ok(reply) = serde_json::from_str::<Reply>(&line) else {
                    continue;
                };
                if let Some(tx) = lock(&waiting).calls.remove(&reply.id) {
                    let _ = tx.send(match reply.err {
                        Some(e) => Err(e),
                        None => Ok(reply.ok.unwrap_or(serde_json::Value::Null)),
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
        let hello: Hello = c.call_wait(Request::Hello { version }, Some(HELLO_WAIT))?;
        if hello.version != version {
            return Err(mismatch(title, version, hello.version));
        }
        c.info = hello.info;
        Ok(c)
    }

    /// What the driver said it is.
    pub fn info(&self) -> &DriverInfo {
        &self.info
    }

    /// Makes a call and waits for its reply, however long.
    pub fn call<T: DeserializeOwned>(&self, req: Request) -> Result<T> {
        self.call_wait(req, None)
    }

    fn gone(&self) -> String {
        lock(&self.waiting)
            .gone
            .clone()
            .unwrap_or_else(|| format!("The driver “{}” stopped.", self.info.title))
    }

    fn write(&self, id: u64, req: Request) -> std::io::Result<()> {
        let mut line = serde_json::to_vec(&Envelope { id, req })?;
        line.push(b'\n');
        let mut input = lock(&self.input);
        let w = input
            .as_mut()
            .ok_or_else(|| std::io::Error::other("closed"))?;
        w.write_all(&line)?;
        w.flush()
    }

    fn call_wait<T: DeserializeOwned>(&self, req: Request, wait: Option<Duration>) -> Result<T> {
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
        serde_json::from_value(got).map_err(|e| {
            format!(
                "The driver “{}” answered in a way Ferry can't read: {e}",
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
        serve_on, Applied, Cell, Column, Driver, Edit, Field, Full, Node, Opened, Page, Query,
        Session, Structure, TableRef,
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
    fn a_driver_that_says_another_version_serves_nothing() {
        let (driver_reads, mut ferry_writes) = std::io::pipe().unwrap();
        let (ferry_reads, driver_writes) = std::io::pipe().unwrap();
        let served = std::thread::spawn(move || {
            serve_on(Counting, BufReader::new(driver_reads), driver_writes)
        });
        let ask = |w: &mut std::io::PipeWriter, line: &str| {
            w.write_all(format!("{line}\n").as_bytes()).unwrap();
        };
        ask(
            &mut ferry_writes,
            r#"{"id":1,"req":{"op":"hello","version":999}}"#,
        );
        ask(&mut ferry_writes, r#"{"id":2,"req":{"op":"tree","at":[]}}"#);
        ask(&mut ferry_writes, "not json");
        drop(ferry_writes);
        let replies: Vec<Reply> = BufReader::new(ferry_reads)
            .lines()
            .map(|l| serde_json::from_str(&l.unwrap()).unwrap())
            .collect();
        served.join().unwrap().unwrap();
        let hello: Hello = serde_json::from_value(replies[0].ok.clone().unwrap()).unwrap();
        assert_eq!(hello.version, PROTOCOL_VERSION);
        assert!(replies[1].err.as_ref().unwrap().contains("don't match"));
        assert_eq!(replies[2].id, 0);
        assert!(replies[2].err.as_ref().unwrap().contains("couldn't read"));
    }

    #[test]
    fn calls_fail_plainly_once_the_driver_stops() {
        let (driver_reads, ferry_writes) = std::io::pipe().unwrap();
        let (ferry_reads, driver_writes) = std::io::pipe().unwrap();
        // Answers hello, then stops.
        std::thread::spawn(move || {
            let mut line = String::new();
            BufReader::new(driver_reads).read_line(&mut line).unwrap();
            let mut w = driver_writes;
            let hello = Hello {
                version: PROTOCOL_VERSION,
                info: Counting.info(),
            };
            let reply = Reply {
                id: 1,
                ok: Some(serde_json::to_value(hello).unwrap()),
                err: None,
            };
            writeln!(w, "{}", serde_json::to_string(&reply).unwrap()).unwrap();
        });
        let c = Client::over(ferry_reads, ferry_writes, "Counting").unwrap();
        let e = c
            .call::<Vec<Node>>(Request::Tree { at: vec![] })
            .unwrap_err();
        assert_eq!(e, "The driver “Counting” stopped. Connect again.");
    }
}
