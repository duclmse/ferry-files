//! Sending files to Ferry on another computer of the same network, and taking them from one.
//!
//! Two computers are paired once: both people see the same six digits and say so (`nearby::pair`).
//! From then on each knows the other by its certificate (`tls`), whatever address or name it has.
//! Only a paired computer can offer files, and each offer is asked about. The port is open only
//! while receiving is on, or while the Nearby panel is open, for pairing.
//!
//! What someone on the network could try, and what stops it, is in `docs/nearby.md`.

mod find;
mod identity;
mod pair;
mod receive;
mod send;
#[cfg(test)]
mod tests;
mod tls;
pub mod wire;

pub use find::Found;
pub use identity::{Paired, was_receiving};
pub use receive::Report;

use crate::device::Device;
use crate::platform;
use crate::transfer::Progress;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tls::{Me, Print, Sock};
use wire::{Answer, Hello, Number, OFFER, Offer, Reveal, SMALL};

/// How long the handshake and the first message may take, all told.
const HELLO: Duration = Duration::from_secs(10);
/// How long a person has to answer.
const ASKED: Duration = Duration::from_secs(150);
/// How long the other side waits for that: a little longer, so it hears a late yes.
const WAIT: Duration = Duration::from_secs(170);
/// The longest silence while files go over: one read from a slow phone, or unpacked first.
const IDLE: Duration = Duration::from_secs(10 * 60);
/// The longest wait for the other side to take more: a big file copied to its slow disk.
const SLOW: Duration = Duration::from_secs(30 * 60);
/// How many computers can be connected at once.
const MOST: usize = 8;
/// How much of a fingerprint is announced: 16 hex digits.
const SHORT: usize = 16;

/// What the app is told, on a thread of `nearby`'s.
pub enum Event {
    /// The computers found or paired changed.
    Changed,
    /// Both people compare `code`. An `answer` dropped is a no.
    Pairing {
        name: String,
        code: String,
        answer: Sender<bool>,
    },
    /// Paired with it, or why not.
    Paired(Result<String, String>),
    /// A paired computer offers files. An `answer` dropped is a no.
    Offer {
        from: String,
        /// The first of what's at its top.
        names: Vec<String>,
        /// How many more there are at its top.
        more: usize,
        files: u32,
        bytes: u64,
        answer: Sender<Take>,
    },
    /// The offer asked about last has ended without being taken: it was refused, nobody answered
    /// in time, or the other side left.
    OfferOver,
    /// An offer taken has ended, by its `Take::job`.
    Received {
        job: u32,
        from: String,
        report: Report,
    },
}

/// A yes to an offer.
pub struct Take {
    /// The app's number for it, given back in `Event::Received`.
    pub job: u32,
    /// The folder on this computer they go to.
    pub to: String,
    pub emit: Box<dyn FnMut(Progress) + Send>,
    pub stop: Arc<AtomicBool>,
}

/// What became of files sent.
#[derive(Default, Debug)]
pub struct Sent {
    pub saved: u32,
    /// Name and reason.
    pub failed: Vec<(String, String)>,
    /// What wasn't offered, and why.
    pub skipped: Vec<(String, String)>,
}

/// This computer among the others. One for the whole run; ends when dropped.
pub struct Nearby(Arc<Inner>);

struct Inner {
    state: Mutex<identity::State>,
    pc: Arc<Device>,
    emit: Box<dyn Fn(Event) + Send + Sync>,
    /// What was asked for: receiving is kept in the state, pairing lasts as long as the panel.
    pairing: AtomicBool,
    port: Mutex<Option<Port>>,
    finder: Mutex<Option<find::Finder>>,
    /// One pairing, and one offer asked about, at a time.
    pairing_now: AtomicBool,
    asking: AtomicBool,
    connected: AtomicUsize,
}

struct Port {
    number: u16,
    stop: Arc<AtomicBool>,
}

impl Drop for Port {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Wakes the thread that waits for a connection.
        let me = SocketAddr::from((Ipv4Addr::LOCALHOST, self.number));
        let _ = TcpStream::connect_timeout(&me, Duration::from_secs(1));
    }
}

/// A flag held by one at a time.
struct Turn<'a>(&'a AtomicBool);

impl<'a> Turn<'a> {
    fn take(flag: &'a AtomicBool) -> Option<Self> {
        (!flag.swap(true, Ordering::AcqRel)).then_some(Turn(flag))
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn hold<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn short(print: &Print) -> String {
    hex::encode(print)[..SHORT].to_string()
}

impl Paired {
    /// As `Found::id`.
    pub fn id(&self) -> &str {
        self.print.get(..SHORT).unwrap_or(&self.print)
    }
}

impl Nearby {
    /// Opens it with what's kept in `dir`, making this computer's certificate the first time.
    /// Receives if that was left on. `pc` is this computer's files.
    pub fn open(
        dir: PathBuf,
        pc: Arc<Device>,
        emit: impl Fn(Event) + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let state = identity::State::open(&dir, &platform::computer_name())?;
        Ok(Nearby(Arc::new(Inner {
            state: Mutex::new(state),
            pc,
            emit: Box::new(emit),
            pairing: AtomicBool::new(false),
            port: Mutex::new(None),
            finder: Mutex::new(None),
            pairing_now: AtomicBool::new(false),
            asking: AtomicBool::new(false),
            connected: AtomicUsize::new(0),
        })))
    }

    pub fn name(&self) -> String {
        hold(&self.0.state).name().to_string()
    }

    pub fn rename(&self, name: &str) -> Result<(), String> {
        hold(&self.0.state).set_name(name)?;
        self.0.follow()
    }

    pub fn receiving(&self) -> bool {
        hold(&self.0.state).receiving()
    }

    /// Takes offers from paired computers, or no longer.
    pub fn set_receiving(&self, on: bool) -> Result<(), String> {
        hold(&self.0.state).set_receiving(on)?;
        self.0.follow()
    }

    /// Whether another computer can ask to pair: while the Nearby panel is open. It's only noted
    /// here, at once; call `start` after, which can take a second. So a panel closed and opened
    /// again quickly ends as it was left, whichever `start` runs last.
    pub fn set_pairing(&self, on: bool) {
        self.0.pairing.store(on, Ordering::Release);
    }

    /// Opens or closes the port as was asked for, and starts looking for others.
    pub fn start(&self) -> Result<(), String> {
        self.0.follow()
    }

    pub fn paired(&self) -> Vec<Paired> {
        hold(&self.0.state).paired().to_vec()
    }

    /// Forgets a computer paired, by its `print`: it can't connect any more.
    pub fn forget(&self, print: &str) -> Result<(), String> {
        hold(&self.0.state).forget(print)
    }

    /// The computers on the network now. One that's paired has the name it was paired by.
    pub fn found(&self) -> Vec<Found> {
        let mut all = hold(&self.0.finder)
            .as_ref()
            .map(|f| f.found())
            .unwrap_or_default();
        let s = hold(&self.0.state);
        for f in &mut all {
            if let Some(p) = s.paired().iter().find(|p| p.id() == f.id) {
                f.name = p.name.clone();
            }
        }
        all
    }

    /// Pairs with a computer found. It takes until both people answered; the app is asked with
    /// `Event::Pairing`. Returns its name.
    pub fn pair(&self, with: &Found, stop: Arc<AtomicBool>) -> Result<String, String> {
        let i = &*self.0;
        let _turn = Turn::take(&i.pairing_now).ok_or(BUSY_PAIRING)?;
        let id = with.id.clone();
        let mut l = i.connect(&with.at, stop, move |p| short(p) == id)?;
        let watch = l.watch.clone();
        let me = i.me().print();
        let mut talk = || -> io::Result<Result<String, String>> {
            let mine = pair::nonce().map_err(io::Error::other)?;
            let hello = Hello::Pair {
                name: hold(&i.state).name().to_string(),
                commit: hex::encode(pair::commitment(&me, &l.peer, &mine)),
            };
            wire::write(&mut l.stream, &hello)?;
            let first: Answer = wire::read(&mut l.stream, SMALL)?;
            if !first.yes {
                return Ok(Err(said(&first, "It can't pair now.")));
            }
            let theirs: Number = wire::read(&mut l.stream, SMALL)?;
            let nonce = unhex(&theirs.nonce)?;
            let reveal = Reveal {
                nonce: hex::encode(mine),
            };
            wire::write(&mut l.stream, &reveal)?;
            let code = pair::code(&l.binding, &me, &l.peer, &mine, &nonce);
            i.agree(&mut l.stream, &watch, &l.peer, &theirs.name, code)
        };
        talk().unwrap_or_else(|e| Err(watch.why(&e)))
    }

    /// Offers `paths` on `dev` to the paired computer `print`, and sends them once its person said
    /// yes.
    pub fn send(
        &self,
        print: &str,
        dev: &Device,
        paths: &[String],
        emit: impl FnMut(Progress),
        stop: Arc<AtomicBool>,
    ) -> Result<Sent, String> {
        let s = hold(&self.0.state);
        let to = s.paired().iter().find(|p| p.print == print).cloned();
        drop(s);
        let to = to.ok_or("That computer isn't paired any more.")?;
        let at = self.found().into_iter().find(|f| f.id == to.id());
        let at = at.ok_or_else(|| {
            format!(
                "{} isn't on this network. Turn on receiving in Ferry there.",
                to.name
            )
        })?;
        self.0.send(&to, &at.at, dev, paths, emit, stop)
    }
}

impl Drop for Nearby {
    fn drop(&mut self) {
        hold(&self.0.port).take();
        hold(&self.0.finder).take();
    }
}

const BUSY_PAIRING: &str = "Another computer is being paired. Finish that first.";

/// The reason in an answer, fit to show.
fn said(a: &Answer, or: &str) -> String {
    match wire::shown(&a.why, 200) {
        w if w.is_empty() => or.to_string(),
        w => w,
    }
}

fn no(why: &str) -> Answer {
    Answer {
        yes: false,
        why: why.to_string(),
    }
}

fn yes() -> Answer {
    Answer {
        yes: true,
        why: String::new(),
    }
}

fn unhex(s: &str) -> io::Result<[u8; 32]> {
    let mut out = [0; 32];
    hex::decode_to_slice(s, &mut out).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "The other computer sent a number Ferry can't read.",
        )
    })?;
    Ok(out)
}

/// Whether `ip` can be on the same network: a private address, not one of the internet's.
fn is_near(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local() || ip.is_loopback(),
        IpAddr::V6(_) => false,
    }
}

impl Inner {
    fn me(&self) -> Me {
        hold(&self.state).me.clone()
    }

    fn follow(self: &Arc<Self>) -> Result<(), String> {
        let mut port = hold(&self.port);
        // Read once the port is held: whoever has it last goes by what was asked last.
        let wanted = self.pairing.load(Ordering::Acquire) || hold(&self.state).receiving();
        if !wanted {
            port.take();
        } else if port.is_none() {
            *port = Some(self.listen()?);
        }
        let number = port.as_ref().map(|p| p.number);
        drop(port);
        // Tests stay off the network.
        if platform::TESTING {
            return Ok(());
        }
        let (id, name) = {
            let s = hold(&self.state);
            (short(&s.me.print()), s.name().to_string())
        };
        let mut finder = hold(&self.finder);
        if finder.is_none() {
            let me = Arc::downgrade(self);
            *finder = Some(find::Finder::new(id.clone(), move || {
                if let Some(me) = me.upgrade() {
                    (me.emit)(Event::Changed);
                }
            })?);
        }
        match finder.as_ref() {
            Some(f) => f.announce(&id, &name, number),
            None => Ok(()),
        }
    }

    fn listen(self: &Arc<Self>) -> Result<Port, String> {
        let on = match platform::TESTING {
            true => Ipv4Addr::LOCALHOST,
            false => Ipv4Addr::UNSPECIFIED,
        };
        let before = hold(&self.state).port();
        let listener = TcpListener::bind((on, before))
            .or_else(|_| TcpListener::bind((on, 0)))
            .map_err(|e| format!("Couldn't open a port to receive on: {e}"))?;
        let number = listener.local_addr().map_err(|e| e.to_string())?.port();
        if number != before {
            hold(&self.state).set_port(number)?;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (me, ended) = (Arc::downgrade(self), stop.clone());
        std::thread::Builder::new()
            .name("nearby-port".into())
            .spawn(move || {
                for tcp in listener.incoming() {
                    if ended.load(Ordering::Relaxed) {
                        return;
                    }
                    let Some(me) = me.upgrade() else { return };
                    match tcp {
                        Ok(tcp) => me.came(tcp),
                        // Out of file handles, say: not again at once.
                        Err(_) => std::thread::sleep(Duration::from_millis(200)),
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Port { number, stop })
    }

    /// A computer connected.
    fn came(self: Arc<Self>, tcp: TcpStream) {
        let near = tcp.peer_addr().is_ok_and(|a| is_near(a.ip()));
        if !near || self.connected.fetch_add(1, Ordering::AcqRel) >= MOST {
            if near {
                self.connected.fetch_sub(1, Ordering::AcqRel);
            }
            return;
        }
        let me = self.clone();
        let started = std::thread::Builder::new()
            .name("nearby-peer".into())
            .spawn(move || {
                struct Gone(Arc<Inner>);
                impl Drop for Gone {
                    fn drop(&mut self) {
                        self.0.connected.fetch_sub(1, Ordering::AcqRel);
                    }
                }
                let me = Gone(me);
                me.0.answer(tcp);
            });
        if started.is_err() {
            self.connected.fetch_sub(1, Ordering::AcqRel);
        }
    }

    fn answer(self: &Arc<Self>, tcp: TcpStream) {
        let Ok(sock) = Sock::new(tcp, HELLO, Arc::new(AtomicBool::new(false))) else {
            return;
        };
        let known = Arc::downgrade(self);
        let allowed = move |p: &Print| {
            known.upgrade().is_some_and(|me| {
                me.pairing.load(Ordering::Relaxed) || hold(&me.state).knows(p).is_some()
            })
        };
        let Ok(mut l) = tls::accept(&self.me(), sock, allowed) else {
            return;
        };
        let talked = match wire::read(&mut l.stream, SMALL) {
            Ok(Hello::Pair { name, commit }) => self.answer_pair(&mut l, &name, &commit),
            Ok(Hello::Send) => self.answer_send(&mut l),
            Err(e) => Err(e),
        };
        if talked.is_ok() {
            l.close();
        }
    }

    fn answer_pair(&self, l: &mut tls::Server, name: &str, commit: &str) -> io::Result<()> {
        if !self.pairing.load(Ordering::Relaxed) {
            return wire::write(&mut l.stream, &no(tls::NOT_PAIRED));
        }
        let Some(_turn) = Turn::take(&self.pairing_now) else {
            return wire::write(
                &mut l.stream,
                &no("It's pairing with another computer now."),
            );
        };
        let commit = unhex(commit)?;
        let mine = pair::nonce().map_err(io::Error::other)?;
        wire::write(&mut l.stream, &yes())?;
        let number = Number {
            name: hold(&self.state).name().to_string(),
            nonce: hex::encode(mine),
        };
        wire::write(&mut l.stream, &number)?;
        let reveal: Reveal = wire::read(&mut l.stream, SMALL)?;
        let theirs = unhex(&reveal.nonce)?;
        let me = self.me().print();
        if pair::commitment(&l.peer, &me, &theirs) != commit {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let code = pair::code(&l.binding, &l.peer, &me, &theirs, &mine);
        let watch = l.watch.clone();
        let r = self.agree(&mut l.stream, &watch, &l.peer, name, code);
        let r = r.unwrap_or_else(|e| Err(watch.why(&e)));
        (self.emit)(Event::Paired(r));
        Ok(())
    }

    /// Asks the person here whether the code is the same there, tells the other side, hears its
    /// answer, and keeps the other computer when both said yes.
    fn agree<S: io::Read + io::Write>(
        &self,
        stream: &mut S,
        watch: &tls::Watch,
        peer: &Print,
        name: &str,
        code: String,
    ) -> io::Result<Result<String, String>> {
        let name = wire::computer(name);
        watch.within(ASKED + WAIT);
        let (answer, heard) = channel();
        (self.emit)(Event::Pairing {
            name: name.clone(),
            code,
            answer,
        });
        let mine = ask(&heard, watch).unwrap_or(false);
        wire::write(
            stream,
            &Answer {
                yes: mine,
                why: String::new(),
            },
        )?;
        if !mine {
            return Ok(Err(format!("Not paired with {name}.")));
        }
        let theirs: Answer = wire::read(stream, SMALL)?;
        if !theirs.yes {
            return Ok(Err(format!("{name} said no, or didn't answer.")));
        }
        if let Err(e) = hold(&self.state).pair(peer, &name) {
            return Ok(Err(e));
        }
        (self.emit)(Event::Changed);
        Ok(Ok(name))
    }

    fn answer_send(&self, l: &mut tls::Server) -> io::Result<()> {
        // Asked again here: it may have got in because pairing was open.
        let from = hold(&self.state).knows(&l.peer).map(|p| p.name.clone());
        let Some(from) = from else {
            return wire::write(&mut l.stream, &no(tls::NOT_PAIRED));
        };
        if !hold(&self.state).receiving() {
            return wire::write(&mut l.stream, &no("Receiving is off in Ferry there."));
        }
        let Some(turn) = Turn::take(&self.asking) else {
            return wire::write(
                &mut l.stream,
                &no("Another offer is being asked about there. Try again soon."),
            );
        };
        l.watch.within(Duration::from_secs(60));
        wire::write(&mut l.stream, &yes())?;
        let offer: Offer = wire::read(&mut l.stream, OFFER)?;
        let offer = match wire::check(offer) {
            Ok(o) => o,
            Err(why) => return wire::write(&mut l.stream, &no(&why)),
        };
        l.watch.within(ASKED + Duration::from_secs(20));
        let tops = || offer.items.iter().filter(|i| !i.path.contains('/'));
        let names: Vec<String> = tops().take(5).map(|i| wire::shown(&i.path, 60)).collect();
        let (answer, heard) = channel();
        (self.emit)(Event::Offer {
            from: from.clone(),
            more: tops().count() - names.len(),
            names,
            files: offer.files,
            bytes: offer.bytes,
            answer,
        });
        let Some(mut take) = ask(&heard, &l.watch) else {
            (self.emit)(Event::OfferOver);
            return wire::write(&mut l.stream, &no("They said no, or didn't answer."));
        };
        let job = take.job;
        drop(turn);
        l.watch.stop_on(take.stop.clone());
        l.watch.idle(IDLE);
        let mut report = Report {
            to: take.to.clone(),
            ..Report::default()
        };
        if let Err(why) = receive::room(&self.pc, &take.to, &offer) {
            report.lost = Some(why);
            (self.emit)(Event::Received { job, from, report });
            return wire::write(&mut l.stream, &no("There's no room for them there."));
        }
        let r = match wire::write(&mut l.stream, &yes()) {
            Ok(()) => {
                let emit = &mut take.emit;
                let watch = l.watch.clone();
                receive::receive(&mut l.stream, &watch, &offer, &self.pc, &take.to, emit)
            }
            Err(e) => Report {
                lost: Some(l.watch.why(&e)),
                ..report
            },
        };
        let lost = r.lost.is_some();
        let done = receive::done(&r);
        (self.emit)(Event::Received {
            job,
            from,
            report: r,
        });
        match lost {
            true => Err(io::ErrorKind::ConnectionAborted.into()),
            false => wire::write(&mut l.stream, &done),
        }
    }

    /// Connects to the computer `allowed` takes, at the first of `at` where it answers.
    fn connect(
        &self,
        at: &[SocketAddr],
        stop: Arc<AtomicBool>,
        allowed: impl Fn(&Print) -> bool + Send + Sync + Clone + 'static,
    ) -> Result<tls::Client, String> {
        let me = self.me();
        let mut last = "It has no address on this network.".to_string();
        for a in at.iter().filter(|a| is_near(a.ip())) {
            if stop.load(Ordering::Relaxed) {
                return Err("Stopped.".into());
            }
            let tcp = match TcpStream::connect_timeout(a, Duration::from_secs(4)) {
                Ok(t) => t,
                Err(e) => {
                    last = format!(
                        "Couldn't reach it at {}: {e}. A firewall there may block Ferry.",
                        a.ip()
                    );
                    continue;
                }
            };
            let sock = Sock::new(tcp, HELLO, stop.clone()).map_err(|e| e.to_string())?;
            let watch = sock.watch.clone();
            match tls::connect(&me, sock, allowed.clone()) {
                Ok(l) if allowed(&l.peer) => return Ok(l),
                Ok(_) => last = tls::NOT_PAIRED.into(),
                Err(e) => last = watch.why(&e),
            }
        }
        Err(last)
    }

    fn send(
        &self,
        to: &Paired,
        at: &[SocketAddr],
        dev: &Device,
        paths: &[String],
        emit: impl FnMut(Progress),
        stop: Arc<AtomicBool>,
    ) -> Result<Sent, String> {
        let stopped = || stop.load(Ordering::Relaxed);
        let picked = send::pick(dev, paths, &stopped)?;
        let offer = Offer {
            items: picked.all.iter().map(|s| s.item.clone()).collect(),
        };
        let print = to.print.clone();
        let mut l = self.connect(at, stop.clone(), move |p| hex::encode(p) == print)?;
        let watch = l.watch.clone();
        let talk = || -> io::Result<Result<Sent, String>> {
            wire::write(&mut l.stream, &Hello::Send)?;
            let a: Answer = wire::read(&mut l.stream, SMALL)?;
            if !a.yes {
                return Ok(Err(said(&a, "It takes no files now.")));
            }
            watch.within(WAIT + Duration::from_secs(60));
            wire::write(&mut l.stream, &offer)?;
            let a: Answer = wire::read(&mut l.stream, SMALL)?;
            if !a.yes {
                return Ok(Err(said(&a, "They said no.")));
            }
            watch.idle(SLOW);
            let mut failed = send::send(&mut l.stream, dev, &picked.all, emit)?;
            let done: wire::Done = wire::read(&mut l.stream, SMALL * 4)?;
            for (name, why) in done.failed {
                let name = wire::shown(&name, 60);
                if !failed.iter().any(|(n, _)| wire::shown(n, 60) == name) {
                    failed.push((name, wire::shown(&why, 120)));
                }
            }
            Ok(Ok(Sent {
                saved: done.saved,
                failed,
                skipped: Vec::new(),
            }))
        };
        let mut sent = talk().unwrap_or_else(|e| Err(watch.why(&e)))?;
        sent.skipped = picked.skipped;
        Ok(sent)
    }
}

/// Waits for a person's answer: None when they close the question, take too long, or the other
/// side is gone.
fn ask<T>(heard: &Receiver<T>, watch: &tls::Watch) -> Option<T> {
    let until = std::time::Instant::now() + ASKED;
    loop {
        match heard.recv_timeout(Duration::from_millis(200)) {
            Ok(a) => return Some(a),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(_) if watch.stopped() || std::time::Instant::now() > until => return None,
            Err(_) => {}
        }
    }
}
