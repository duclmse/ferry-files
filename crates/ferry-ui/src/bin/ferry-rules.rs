//! Runs the script rules turned on in Ferry's Settings > Scripts while the app isn't open, for a
//! login item or a service. Only one runner runs them at a time: started beside the app, this
//! one waits until the app quits, and the app's waits for this one. It's built with the app, so
//! it has the same ferry-core (its features: what scripts can open), and goes in the bundle.

use std::sync::Arc;
use std::time::Duration;

use ferry_core::device::Device;
use ferry_core::scripts::rules::{self, Runner};

const HELP: &str = "ferry-rules: runs the script rules turned on in Ferry's Settings > Scripts, \
until stopped.

  ferry-rules          run them, printing what each run tells
  ferry-rules --list   list the rules and whether each runs

Only one runner runs the rules: beside Ferry, this one waits until Ferry quits. Device rules \
don't run here (only Ferry sees phones connect).";

/// How often the folder rules' folders are listed again, and the rules found again (a script
/// edited, a rule turned on in the app).
const LOOK_EVERY: Duration = Duration::from_secs(60);

fn main() {
    let arg = std::env::args().nth(1);
    match arg.as_deref() {
        None => run(),
        Some("--list") => list(),
        Some("-h" | "--help") => println!("{HELP}"),
        Some(other) => {
            eprintln!("ferry-rules: unknown option {other}\n\n{HELP}");
            std::process::exit(2);
        }
    }
}

fn places() {
    if !rules::use_kept_places() {
        eprintln!(
            "ferry-rules: Ferry hasn't said where scripts are yet. Open Settings > Scripts in Ferry once, then start this again."
        );
        std::process::exit(1);
    }
}

fn list() {
    places();
    match rules::list() {
        Err(e) => {
            eprintln!("ferry-rules: {e}");
            std::process::exit(1);
        }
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

fn run() {
    places();
    let pc = Arc::new(Device::new(Box::new(ferry_core::local::Local)));
    let runner = Runner::start(pc, |ran| {
        for (text, error) in ran.notes() {
            if error {
                eprintln!("{text}");
            } else {
                println!("{text}");
            }
        }
    });
    #[cfg(feature = "fsd")]
    {
        let r = runner.clone();
        ferry_core::fsd::follow(move |dirs| r.folders((!dirs.is_empty()).then_some(dirs)));
    }
    loop {
        std::thread::sleep(LOOK_EVERY);
        runner.refresh();
        runner.folders(None);
    }
}
