//! fsd's extension `rules`: runs the script rules from inside fsd, so they run while the app is
//! closed (`ferry_core::scripts::service`). fsd started by the user runs the user's rules (those
//! Settings > Scripts shows), one started for the whole computer the computer's. Only one runner
//! runs a user's rules at a time: while this one does, the app's runs only those for devices and
//! copies, which only the app sees. It's built with the app, so it has the same ferry-core (its
//! features: what scripts can open), and goes in the bundle; installing Ferry Service puts it
//! where fsd looks.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use ferry_core::device::Device;
use ferry_core::scripts::rules::{self, Runner};
use ferry_core::scripts::service::{self, ExtensionReply, HostMessage};

const HELP: &str = "ferry-rules: Ferry's script rules, run by fsd as its extension \"rules\".

  ferry-rules --config FSD_CONFIG run        as fsd starts it: fsd's messages on stdin
  ferry-rules --config FSD_CONFIG validate   check what it would run, as fsd does
  ferry-rules ask [--ipc PATH] --in FILE     ask fsd's rules what FILE says (JSON), and print
                                             the answer: the app runs this as an administrator
  ferry-rules list                           list your rules and whether each runs

Run by fsd for the whole computer (as root, or Windows' system account), it runs the scripts in \
the folders its config names in [extensions.rules] scripts = [...], instead of a user's.";

/// How often the folder rules' folders are listed again, and the rules found again (a script
/// edited).
const LOOK_EVERY: Duration = Duration::from_secs(60);
/// How often the rules' settings file is looked at, for a change the app made.
const SETTINGS_EVERY: Duration = Duration::from_secs(3);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["--config", config, "run"] => run(config.into()),
        ["--config", config, "validate"] => validate(config.into()),
        ["ask", rest @ ..] => ask(rest),
        ["list"] | ["--list"] => list(),
        ["-h" | "--help"] => println!("{HELP}"),
        _ => {
            eprintln!("ferry-rules: unknown arguments {args:?}\n\n{HELP}");
            std::process::exit(2);
        }
    }
}

fn fail(e: impl std::fmt::Display) -> ! {
    eprintln!("ferry-rules: {e}");
    std::process::exit(1)
}

fn ask(rest: &[&str]) {
    let (mut ipc, mut file) = (None, None);
    let mut it = rest.iter();
    while let Some(w) = it.next() {
        match *w {
            "--ipc" => ipc = it.next().map(PathBuf::from),
            "--in" => file = it.next().map(PathBuf::from),
            other => fail(format!("unknown argument {other}")),
        }
    }
    let Some(file) = file else {
        fail("ask needs --in FILE");
    };
    #[cfg(feature = "fsd")]
    match service::ask_fsd(ipc.as_deref(), &file) {
        Ok(out) => println!("{out}"),
        Err(e) => fail(e),
    }
    #[cfg(not(feature = "fsd"))]
    {
        let _ = (ipc, file);
        fail("this ferry-rules was built without Ferry Service");
    }
}

/// fsd's `validate`: what's wrong, a line each on stdout, failing when there's anything.
fn validate(config: PathBuf) {
    if let Err(e) = service::setup(&config) {
        println!("{e}");
        std::process::exit(1);
    }
    let problems = match rules::list() {
        Ok(_) => rules::refused(),
        Err(e) => vec![e],
    };
    for p in &problems {
        println!("{p}");
    }
    if !problems.is_empty() {
        std::process::exit(1);
    }
}

fn list() {
    rules::use_kept_places();
    match rules::list() {
        Err(e) => fail(e),
        Ok((found, all_off)) => {
            if all_off {
                println!("All rules are off (Settings > Scripts).");
            }
            if found.is_empty() {
                println!("No script has a --@on line.");
            }
            for r in found {
                let state = match (&r.trigger, r.active()) {
                    (Err(e), _) => format!("can't run: {e}"),
                    (_, true) if all_off => "on, held by All rules off".into(),
                    (_, true) => "runs".into(),
                    _ if !r.enabled => "off".into(),
                    _ => "on, but try it again first (it changed or was never tried)".into(),
                };
                println!("{}: {} ({state})", r.script.full_name(), r.on);
            }
        }
    }
}

fn settings_time() -> Option<SystemTime> {
    let file = ferry_core::platform::rules_dir().join("rules.json");
    std::fs::metadata(file).and_then(|m| m.modified()).ok()
}

/// As fsd's extension: fsd's messages on stdin, the replies on stdout, what the runs tell on
/// stderr (fsd's log, by its INFO and ERROR in front). Ends when fsd closes stdin or says so.
fn run(config: PathBuf) {
    let computer = match service::setup(&config) {
        Ok(c) => c,
        Err(e) => fail(e),
    };
    for p in rules::refused() {
        eprintln!("WARN {p}");
    }
    let pc = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
    let runner = Runner::start(pc.clone(), |ran| {
        for (text, error) in ran.notes() {
            eprintln!("{} {text}", if error { "ERROR" } else { "INFO" });
        }
    });
    #[cfg(feature = "fsd")]
    {
        let r = runner.clone();
        ferry_core::fsd::follow(move |dirs| r.folders((!dirs.is_empty()).then_some(dirs)));
    }
    {
        let r = runner.clone();
        std::thread::spawn(move || {
            let (mut seen, mut looked) = (settings_time(), std::time::Instant::now());
            loop {
                std::thread::sleep(SETTINGS_EVERY);
                let now = settings_time();
                if now != seen {
                    seen = now;
                    r.refresh();
                }
                if looked.elapsed() >= LOOK_EVERY {
                    looked = std::time::Instant::now();
                    r.refresh();
                    r.folders(None);
                }
            }
        });
    }
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let msg: HostMessage = match serde_json::from_str(&line) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("WARN fsd sent what ferry-rules can't read: {e}");
                continue;
            }
        };
        let reply = match msg {
            HostMessage::Shutdown => break,
            HostMessage::Reload { id } => {
                if let Err(e) = service::reload(&config, computer) {
                    eprintln!("ERROR {e}");
                }
                runner.refresh();
                ExtensionReply {
                    id,
                    ok: true,
                    output: String::new(),
                }
            }
            HostMessage::Command { id, command } => {
                match service::answer(&command, computer, &pc, &runner) {
                    Ok(output) => ExtensionReply {
                        id,
                        ok: true,
                        output,
                    },
                    Err(output) => ExtensionReply {
                        id,
                        ok: false,
                        output,
                    },
                }
            }
        };
        let Ok(text) = serde_json::to_string(&reply) else {
            continue;
        };
        if writeln!(out, "{text}").and_then(|_| out.flush()).is_err() {
            break;
        }
    }
    rules::stop();
}
