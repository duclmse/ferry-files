//! Terminals: a shell in a pseudo-terminal (ConPTY on Windows) on a device that has a command
//! line (this computer, a phone over adb, an SFTP server over ssh), so programs can ask for input
//! and draw full-screen. Each has an id; what the shell prints goes to the `out` callback given
//! when it opened, from a thread of its own, and its end to `exit`.

use crate::device::Device;
use portable_pty::{CommandBuilder, MasterPty, PtySize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

struct Term {
    writer: Mutex<Box<dyn Write + Send>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    killer: Mutex<Box<dyn portable_pty::ChildKiller + Send + Sync>>,
    /// The shell's process, when it's one of the computer's own: elsewhere it's what reaches the
    /// device (`ssh`, `adb`), which says nothing of what runs there.
    shell: Option<u32>,
}

static TERMS: LazyLock<Mutex<HashMap<u32, Arc<Term>>>> = LazyLock::new(Default::default);
static NEXT: AtomicU32 = AtomicU32::new(1);

fn terms() -> std::sync::MutexGuard<'static, HashMap<u32, Arc<Term>>> {
    TERMS.lock().unwrap_or_else(|e| e.into_inner())
}

fn term(id: u32) -> Result<Arc<Term>, String> {
    terms()
        .get(&id)
        .cloned()
        .ok_or_else(|| "This terminal has ended.".to_string())
}

fn size(rows: u16, cols: u16) -> PtySize {
    PtySize {
        rows: rows.clamp(2, 500),
        cols: cols.clamp(10, 1000),
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// `c` (from `Transport::shell`) as a command for the pseudo-terminal.
fn builder(c: &std::process::Command) -> CommandBuilder {
    let mut b = CommandBuilder::new(c.get_program());
    b.args(c.get_args());
    for (k, v) in c.get_envs() {
        match v {
            Some(v) => b.env(k, v),
            None => b.env_remove(k),
        }
    }
    if let Some(d) = c.get_current_dir() {
        b.cwd(d);
    }
    b.env("TERM", "xterm-256color");
    b.env("COLORTERM", "truecolor");
    b
}

/// Starts a shell in `dir` on `dev`, `rows` by `cols` characters. Gives the terminal's id. What
/// it prints goes to `out` with the id (a part may end mid-character), and its exit code, when it
/// ended by itself, to `exit`. Slow: it starts a program.
pub fn open(
    dev: &Device,
    dir: &str,
    rows: u16,
    cols: u16,
    mut out: impl FnMut(u32, &[u8]) + Send + 'static,
    exit: impl FnOnce(u32, Option<u32>) + Send + 'static,
) -> Result<u32, String> {
    let cmd = dev
        .shell(dir)
        .ok_or("This device has no command line.")?
        .map_err(|e| e.to_string())?;
    let pair = portable_pty::native_pty_system()
        .openpty(size(rows, cols))
        .map_err(|e| format!("Couldn't open a terminal: {e}"))?;
    let mut child = pair.slave.spawn_command(builder(&cmd)).map_err(|e| {
        format!(
            "Couldn't start {}: {e}",
            cmd.get_program().to_string_lossy()
        )
    })?;
    // The shell has its own copy now; holding ours would keep the terminal open after it ends.
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let t = Term {
        writer: Mutex::new(writer),
        master: Mutex::new(pair.master),
        killer: Mutex::new(child.clone_killer()),
        shell: child.process_id().filter(|_| dev.kind() == "pc"),
    };
    terms().insert(id, Arc::new(t));
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 16 * 1024];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            out(id, &buf[..n]);
        }
        let code = child.wait().ok().map(|s| s.exit_code());
        terms().remove(&id);
        exit(id, code);
    });
    Ok(id)
}

/// Types `data` (text and the keys' escape sequences) into terminal `id`.
pub fn write(id: u32, data: &[u8]) -> Result<(), String> {
    let t = term(id)?;
    let mut w = t.writer.lock().unwrap_or_else(|e| e.into_inner());
    w.write_all(data)
        .and_then(|_| w.flush())
        .map_err(|e| format!("Couldn't type into the terminal: {e}"))
}

/// Tells terminal `id` it's now `rows` by `cols` characters.
pub fn resize(id: u32, rows: u16, cols: u16) -> Result<(), String> {
    let t = term(id)?;
    let r = t
        .master
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .resize(size(rows, cols));
    r.map_err(|e| e.to_string())
}

/// Whether a program runs in terminal `id`'s shell, in front of its prompt (one sent to the
/// background isn't seen). None when that can't be told: on another device, and on Windows.
pub fn busy(id: u32) -> Option<bool> {
    let Ok(t) = term(id) else {
        // It ended, and what ran in it too.
        return Some(false);
    };
    let master = t.master.lock().unwrap_or_else(|e| e.into_inner());
    crate::platform::in_front(master.as_ref())
        .zip(t.shell)
        .map(|(now, shell)| now != shell)
}

/// Ends terminal `id`'s shell. Fine when it has already ended.
pub fn close(id: u32) {
    if let Some(t) = terms().remove(&id) {
        let _ = t.killer.lock().unwrap_or_else(|e| e.into_inner()).kill();
    }
}

/// The line that goes to `dir` in the shell on a device: PowerShell's on Windows' own computer,
/// else a POSIX shell's (a Mac's or Linux's, a phone's over adb, an SFTP server's).
pub fn cd_line(on_computer: bool, dir: &str) -> String {
    if on_computer && cfg!(windows) {
        format!(
            "Set-Location -LiteralPath '{}'\r",
            crate::platform::native(dir)
                .to_string_lossy()
                .replace('\'', "''")
        )
    } else {
        format!("cd '{}'\r", dir.replace('\'', r"'\''"))
    }
}

/// What's typed to run `command`, one line, in the shell once it's in `dir`: not at all when it
/// can't go there, as the command would then run in another folder.
pub fn run_line(on_computer: bool, dir: &str, command: &str) -> String {
    // A line's end or an escape in a name or pasted text would type something else.
    let clean = |s: &str| s.chars().filter(|c| !c.is_control()).collect::<String>();
    let (go, command) = (clean(&cd_line(on_computer, dir)), clean(command));
    let command = command.trim();
    if on_computer && cfg!(windows) {
        format!("{go}; if ($?) {{ {command} }}\r")
    } else if command.contains([';', '&', '|']) {
        // Several commands in one: all of them wait for the `cd`.
        format!("{go} && eval '{}'\r", command.replace('\'', r"'\''"))
    } else {
        format!("{go} && {command}\r")
    }
}

// The test runs `sh`.
#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_command_runs_only_in_its_folder() {
        assert_eq!(
            run_line(true, "/it's", " code .\nrm x\x1b "),
            "cd '/it'\\''s' && code .rm x\r"
        );
        let run = |dir: &str, command: &str| {
            let line = run_line(true, dir, command);
            let out = std::process::Command::new("sh")
                .args(["-c", line.trim_end()])
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        assert_eq!(run("/", "pwd; echo 'it'\\''s' | cat"), "/\nit's\n");
        for command in [
            "echo a",
            "echo a; echo b",
            "false || echo b",
            "echo a & wait",
        ] {
            assert_eq!(run("/not there", command), "", "{command}");
        }
    }

    #[test]
    fn a_program_in_front_of_the_prompt_is_seen() {
        let pair = portable_pty::native_pty_system()
            .openpty(size(24, 80))
            .unwrap();
        // `-i`: each program gets a group of its own only in an interactive shell.
        let mut c = std::process::Command::new("sh");
        c.arg("-i").current_dir("/").env_remove("ENV");
        let child = pair.slave.spawn_command(builder(&c)).unwrap();
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().unwrap();
        std::thread::spawn(move || std::io::copy(&mut reader, &mut std::io::sink()));
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let t = Term {
            writer: Mutex::new(pair.master.take_writer().unwrap()),
            master: Mutex::new(pair.master),
            killer: Mutex::new(child.clone_killer()),
            shell: child.process_id(),
        };
        terms().insert(id, Arc::new(t));
        let comes = |want: bool| {
            (0..200).any(|_| {
                std::thread::sleep(std::time::Duration::from_millis(25));
                busy(id) == Some(want)
            })
        };
        assert!(comes(false), "at its prompt");
        write(id, b"sleep 30\r").unwrap();
        assert!(comes(true), "a program runs");
        // ⌃C ends it.
        write(id, &[3]).unwrap();
        assert!(comes(false), "back at its prompt");
        close(id);
        assert_eq!(busy(id), Some(false));
    }

    #[test]
    fn runs_a_shell_in_a_terminal() {
        let mut c = std::process::Command::new("sh");
        c.args(["-c", "stty size; printf 'hi\\n'; read x; echo got $x"])
            .current_dir("/");
        let pair = portable_pty::native_pty_system()
            .openpty(size(24, 80))
            .unwrap();
        let mut child = pair.slave.spawn_command(builder(&c)).unwrap();
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().unwrap();
        let mut w = pair.master.take_writer().unwrap();
        w.write_all(b"yes\r").unwrap();
        let mut out = String::new();
        let _ = reader.read_to_string(&mut out);
        assert_eq!(child.wait().unwrap().exit_code(), 0);
        assert!(out.contains("24 80"), "{out:?}");
        assert!(out.contains("got yes"), "{out:?}");
    }
}
